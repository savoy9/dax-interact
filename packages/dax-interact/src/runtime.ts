import type { Binding, BindingSuggestions, InteractionRequest, InteractiveQuery, ModelSchema, PreparedQuery, QueryAnalysis, RewriteResult, TimingMetrics } from "./contracts.js";
import { configJson, requestJson, schemaJson } from "./json.js";
import { defaultRuntimeUrl } from "./runtime-url.js";

interface Bridge {
  PrepareQuery(dax: string, config: string | null, schema: string | null): string;
  RewritePrepared(handle: number, request: string): string;
  ReleaseQuery(handle: number): boolean;
  Rewrite(dax: string, request: string, schema: string | null): string;
  AnalyzeQuery(dax: string, config: string | null, schema: string | null): string;
  SuggestBindings(dax: string, config: string | null, schema: string | null): string;
  BuildSchemaFromInfoViews(tables: string, columns: string, relationships: string, measures: string,
    caseSensitive: boolean, collation: string | null): string;
}

async function load(url: string): Promise<Bridge> {
  const { dotnet } = await import(/* @vite-ignore */ url);
  const runtime = await dotnet.create();
  const exports = await runtime.getAssemblyExports("DaxInteract.Wasm.dll");
  return exports.DaxInteract.Wasm.Bridge;
}

const runtimes = new Map<string, Promise<Bridge>>();
const now = () => performance.now();
const metrics = (): TimingMetrics => ({ wasmBootMs: 0, schemaWaitMs: 0, prepareMs: 0, rewriteMs: 0, totalMs: 0 });
type Query = string | InteractiveQuery;
interface Registration {
  key: string;
  dax: string;
  settings: string | null;
  handle: number;
  current?: PreparedQuery;
  explicit: boolean;
}
function template(query: Query): InteractiveQuery {
  return typeof query === "string" ? { dax: query } : query;
}
function config(query: InteractiveQuery) {
  return query.parameters ? project(() => configJson(query)) : null;
}

function hasDefault(binding: Binding) {
  if (binding?.onEmpty === "error" || !binding) return false;
  if (binding.kind !== "scalar" && binding.onEmpty !== "useDefault") return true;
  const v = binding.default;
  if (binding.onEmpty === "elide" || v == null) return false;
  if (typeof v !== "object") return true;
  return "kind" in v ? v.kind !== "set" || v.values.length > 0 : v.length > 0;
}

function project(serialize: () => string) {
  try { return serialize(); }
  catch (error) {
    if (!(error instanceof TypeError)) throw error;
    throw new DaxInputError({ status: "refused", metrics: metrics(),
      appliedStrategy: { usedSchema: false, boundParameters: [], injectedSites: 0 },
      diagnostics: [{ code: "DAXR1004_INVALID_REQUEST", severity: "error", span: { line: 1, col: 1, length: 0 },
        message: error.message, fixHint: "Check the input against the DAX contract." }] });
  }
}

export class DaxInputError extends Error {
  constructor(readonly result: Extract<RewriteResult, { status: "refused" }>) {
    super(`${result.diagnostics[0].code}: ${result.diagnostics[0].message}`);
  }
}

function decode<T>(json: string): T {
  const result = JSON.parse(json);
  if (result.status === "refused") throw new DaxInputError(result);
  return result;
}

function notify<T>(observer: ((value: T) => void) | undefined, value: T) {
  try { observer?.(value); }
  catch (error) { console.error("dax-interact observer failed", error); }
}

// Skip quoted text, bracketed identifiers and DAX comments (including @dax-interact hints).
function needsBinding(dax: string) {
  if (!dax.includes("@")) return false;
  return dax.replace(/"(?:""|[^"])*"|'(?:''|[^'])*'|\[(?:\]\]|[^\]])*\]|(?:--|\/\/)[^\r\n]*|\/\*[\s\S]*?\*\//g, "").includes("@");
}

type InfoTable = readonly object[] | {
  columns?: readonly { name: string }[];
  rows: readonly (object | readonly unknown[])[];
};

function infoRows(table: InfoTable) {
  if (!("rows" in table)) return table;
  return table.rows.map(row => {
    if (!Array.isArray(row)) return row;
    if (!table.columns) throw new Error("Row arrays require column metadata.");
    return Object.fromEntries(table.columns.map(({ name }, index) => [name, row[index]]));
  });
}

export interface ClientOptions {
  /** Absolute URL to dotnet.js. Overrides Vite discovery and the adjacent _framework default. */
  runtimeUrl?: string;
  schema?: ModelSchema;
  executeQuery?: (dax: string) => Promise<{ table: InfoTable }>;
  timeoutMs?: number;
  caseSensitive?: boolean;
  collation?: string;
  onMetrics?: (metrics: Readonly<TimingMetrics>) => void;
  onSchemaError?: (error: unknown) => void;
}

export class DaxClient {
  private bridge?: Bridge;
  private schema: string | null;
  private hydration?: Promise<void>;
  private disposed = false;
  private readonly plans = new Map<string, Registration>();
  private readonly handles = new Map<number, Registration>();
  private readonly active = new Map<number, Registration>();

  constructor(private readonly options: ClientOptions = {}) {
    this.schema = options.schema ? project(() => schemaJson(options.schema!)) : null;
  }

  static fromCachedSchema(json: string, options: ClientOptions = {}) {
    return new DaxClient({ ...options, schema: JSON.parse(json) });
  }

  exportSchemaJson() { return this.schema; }

  private checkOpen() {
    if (this.disposed) throw new Error("DaxClient is disposed.");
  }

  async preload(): Promise<void> {
    this.checkOpen();
    if (this.bridge) return;
    const url = this.options.runtimeUrl ?? defaultRuntimeUrl();
    let loading = runtimes.get(url);
    if (!loading) {
      loading = load(url).catch(error => { runtimes.delete(url); throw error; });
      runtimes.set(url, loading);
    }
    this.bridge = await loading;
  }

  hydrateInBackground(): Promise<void> {
    this.checkOpen();
    if (this.schema) return Promise.resolve();
    return this.hydration ??= this.hydrate().catch(error => {
      // Core emits DAXR3001_SCHEMA_UNAVAILABLE whenever the schema is absent.
      notify(this.options.onSchemaError, error);
    }).finally(() => { this.hydration = undefined; });
  }

  private async hydrate() {
    const { executeQuery, timeoutMs = 10000, caseSensitive = false, collation } = this.options;
    if (!executeQuery) throw new Error("Schema hydration requires executeQuery.");
    let timer: ReturnType<typeof setTimeout> | undefined;
    const timeout = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("INFO.VIEW timed out.")), timeoutMs);
    });
    try {
      const views = ["TABLES", "COLUMNS", "RELATIONSHIPS", "MEASURES"].map(async view => {
        const { table } = await executeQuery(`EVALUATE INFO.VIEW.${view}()`);
        const rows = infoRows(table);
        if (view === "TABLES" && !rows.length) throw new Error("INFO.VIEW returned no tables.");
        return JSON.stringify(rows);
      });
      const [data] = await Promise.race([Promise.all([Promise.all(views), this.preload()]), timeout]);
      if (this.disposed) return;
      const schema = this.bridge!.BuildSchemaFromInfoViews(data[0], data[1], data[2], data[3], caseSensitive, collation ?? null);
      decode<ModelSchema>(schema);
      // Keep public handles valid; refresh their syntax-only plans on next use.
      for (const entry of this.active.values()) this.evict(entry);
      this.schema = schema;
    } finally {
      clearTimeout(timer);
    }
  }

  private async ready(timing: TimingMetrics) {
    this.checkOpen();
    const start = now();
    const boot = this.bridge ? undefined : this.preload().then(() => { timing.wasmBootMs = now() - start; });
    const wait = this.hydration?.then(() => { timing.schemaWaitMs = now() - start; });
    await Promise.all([boot, wait]);
    this.checkOpen();
    return this.bridge!;
  }

  private prepareCore(bridge: Bridge, dax: string, settings: string | null, timing: TimingMetrics) {
    const start = now();
    const plan = decode<PreparedQuery>(bridge.PrepareQuery(dax, settings, this.schema));
    timing.prepareMs += now() - start;
    return plan;
  }

  private evict(entry: Registration) {
    if (!entry.explicit) {
      this.release(entry.handle);
      return;
    }
    this.bridge!.ReleaseQuery(entry.current!.handle);
    entry.current = undefined;
    this.active.delete(entry.handle);
  }

  private plan(bridge: Bridge, query: InteractiveQuery | number, timing: TimingMetrics, explicit = false): Registration {
    if (typeof query !== "number") {
      const settings = config(query);
      const key = JSON.stringify([query.dax, settings]);
      const cached = this.plans.get(key);
      if (cached) return this.plan(bridge, cached.handle, timing, explicit);
      if (this.active.size >= 256) this.evict(this.active.values().next().value!);
      const current = this.prepareCore(bridge, query.dax, settings, timing);
      const entry = { key, dax: query.dax, settings, handle: current.handle, current, explicit };
      this.plans.set(key, entry);
      this.handles.set(entry.handle, entry);
      this.active.set(entry.handle, entry);
      return entry;
    }
    const entry = this.handles.get(query);
    if (!entry) throw new Error("Unknown or released handle.");
    this.active.delete(entry.handle);
    if (this.active.size >= 256) this.evict(this.active.values().next().value!);
    entry.current ??= this.prepareCore(bridge, entry.dax, entry.settings, timing);
    entry.explicit ||= explicit;
    this.active.set(entry.handle, entry);
    return entry;
  }

  private finish<T extends PreparedQuery | RewriteResult>(result: T, timing: TimingMetrics, start: number): T {
    timing.totalMs = now() - start;
    notify(this.options.onMetrics, timing);
    return { ...result, metrics: timing };
  }

  async prepare(query: Query): Promise<PreparedQuery> {
    const start = now(), timing = metrics();
    const bridge = await this.ready(timing);
    this.checkOpen();
    const entry = this.plan(bridge, template(query), timing, true);
    return this.finish({ ...entry.current!, handle: entry.handle }, timing, start);
  }

  async rewrite(query: Query | number, request: InteractionRequest = {}): Promise<RewriteResult> {
    this.checkOpen();
    const start = now(), timing = metrics();
    const settings = request.config;
    const q = typeof query === "number" ? undefined : template(query);
    if (settings && (!q || q.parameters)) throw new Error("Supply config once, before preparation.");
    const base = q && settings ? { dax: q.dax, defaultDax: q.defaultDax, parameters: settings.parameters } : q;
    if (base && !request.filters?.length && !request.highlights?.length && !request.orderBy?.length &&
        !request.startAt && !Object.keys(request.parameters ?? {}).length &&
        (base.defaultDax !== undefined
          ? !needsBinding(base.defaultDax) && Object.values(base.parameters ?? {}).every(hasDefault)
          : !needsBinding(base.dax) && !Object.keys(base.parameters ?? {}).length)) {
      return this.finish<RewriteResult>({ status: "ok", dax: base.defaultDax ?? base.dax, diagnostics: [], metrics: timing,
        ...(request.explain && { explanation: { decisions: [], summary: "No active interaction; skipped the planner." } }),
        appliedStrategy: { usedSchema: false, boundParameters: Object.keys(base.parameters ?? {}), injectedSites: 0 } }, timing, start);
    }
    const bridge = await this.ready(timing);
    this.checkOpen();
    const run = (handle: number): RewriteResult => {
      const before = now();
      const result = JSON.parse(bridge.RewritePrepared(handle, project(() => requestJson(request))));
      timing.rewriteMs += now() - before;
      return result;
    };
    try {
      const entry = this.plan(bridge, typeof query === "number" ? query : base!, timing);
      let result = run(entry.current!.handle);
      // The runtime registry is shared by clients and evicts the oldest handle.
      if (result.diagnostics.some(d => d.code === "DAXR1003_HANDLE")) {
        entry.current = this.prepareCore(bridge, entry.dax, entry.settings, timing);
        result = run(entry.current.handle);
      }
      return this.finish(result, timing, start);
    } catch (error) {
      if (error instanceof DaxInputError) return this.finish(error.result, timing, start);
      throw error;
    }
  }

  async analyzeQuery(query: Query, configDocument?: string): Promise<QueryAnalysis> {
    const bridge = await this.ready(metrics());
    this.checkOpen();
    const q = template(query);
    return decode<QueryAnalysis>(bridge.AnalyzeQuery(q.dax, configDocument ?? config(q), this.schema));
  }

  async suggestBindings(query: Query): Promise<BindingSuggestions> {
    const bridge = await this.ready(metrics());
    this.checkOpen();
    const q = template(query);
    return decode<BindingSuggestions>(bridge.SuggestBindings(q.dax, config(q), this.schema));
  }

  release(handle: number): boolean {
    const entry = this.handles.get(handle);
    if (!entry) return false;
    this.plans.delete(entry.key);
    this.active.delete(handle);
    this.handles.delete(handle);
    if (entry.current) this.bridge!.ReleaseQuery(entry.current.handle);
    return true;
  }

  dispose() {
    for (const handle of this.handles.keys()) this.release(handle);
    this.disposed = true;
  }
}
