import type { Binding, BindingSuggestions, InteractionRequest, InteractiveQuery, ModelSchema, PreparedQuery, QueryAnalysis, RewriteResult, TimingMetrics } from "./contracts.js";
import { configJson, requestJson, schemaJson } from "./json.js";
import { createEngine } from "./engine.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";
const now = () => performance.now();
const metrics = (): TimingMetrics => ({ wasmBootMs: 0, schemaWaitMs: 0, prepareMs: 0, rewriteMs: 0, totalMs: 0 });
type Query = string | InteractiveQuery;
interface Registration {
  key: string;
  dax: string;
  settings: string | null;
  current?: { handle: number; analysis: QueryAnalysis };
  references: number;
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
  schema?: ModelSchema;
  executeQuery?: (dax: string) => Promise<{ table: InfoTable }>;
  timeoutMs?: number;
  caseSensitive?: boolean;
  collation?: string;
  onMetrics?: (metrics: Readonly<TimingMetrics>) => void;
  onSchemaError?: (error: unknown) => void;
}

export class DaxClient {
  private bridge?: WasmEngine;
  private loading?: Promise<void>;
  private schema: string | null;
  private hydration?: Promise<void>;
  private disposed = false;
  private readonly plans = new Map<string, Registration>();
  private readonly active = new Set<Registration>();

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
    return this.loading ??= createEngine().then(engine => {
      if (this.disposed) {
        engine.free();
        throw new Error("DaxClient is disposed.");
      }
      this.bridge = engine;
    }).finally(() => { this.loading = undefined; });
  }

  hydrateInBackground(): Promise<void> {
    this.checkOpen();
    if (this.schema) return Promise.resolve();
    return this.hydration ??= this.hydrate().catch(error => {
      // Core emits DAXR3001_SCHEMA_UNAVAILABLE whenever the schema is absent.
      if (!this.disposed) notify(this.options.onSchemaError, error);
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
      const schema = this.bridge!.buildSchemaFromInfoViews(data[0], data[1], data[2], data[3], caseSensitive, collation ?? null);
      decode<ModelSchema>(schema);
      // Refresh syntax-only plans on next use.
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

  private evict(entry: Registration) {
    if (entry.current) this.bridge!.releaseQuery(entry.current.handle);
    entry.current = undefined;
    this.active.delete(entry);
    if (!entry.references) this.plans.delete(entry.key);
  }

  private registration(query: InteractiveQuery): Registration {
    const settings = config(query);
    const key = JSON.stringify([query.dax, settings]);
    return this.plans.get(key) ?? { key, dax: query.dax, settings, references: 0 };
  }

  private plan(entry: Registration, timing: TimingMetrics) {
    if (!entry.current) {
      if (this.active.size >= 256) this.evict(this.active.values().next().value!);
      const start = now();
      entry.current = decode<NonNullable<Registration["current"]>>(
        this.bridge!.prepareQuery(entry.dax, entry.settings, this.schema));
      timing.prepareMs += now() - start;
      this.plans.set(entry.key, entry);
    }
    this.active.delete(entry);
    this.active.add(entry);
    return entry.current;
  }

  private finish<T extends PreparedQuery | RewriteResult>(result: T, timing: TimingMetrics, start: number): T {
    timing.totalMs = now() - start;
    notify(this.options.onMetrics, timing);
    return { ...result, metrics: timing };
  }

  async prepare(query: Query): Promise<PreparedQuery> {
    const start = now(), timing = metrics();
    await this.ready(timing);
    this.checkOpen();
    const entry = this.registration(template(query));
    const { analysis } = this.plan(entry, timing);
    entry.references++;
    let released = false;
    return this.finish<PreparedQuery>({
      analysis, metrics: timing,
      rewrite: async (request = {}) => {
        if (request.config) throw new Error("Supply config once, before preparation.");
        const start = now(), timing = metrics();
        this.checkOpen();
        if (this.hydration) {
          await this.hydration;
          timing.schemaWaitMs = now() - start;
          this.checkOpen();
        }
        if (released) throw new Error("PreparedQuery is released.");
        return this.run(request, timing, start, () => entry);
      },
      release: () => {
        if (released || this.disposed) return false;
        released = true;
        if (--entry.references === 0) this.evict(entry);
        return true;
      },
    }, timing, start);
  }

  async rewrite(query: Query, request: InteractionRequest = {}): Promise<RewriteResult> {
    this.checkOpen();
    const start = now(), timing = metrics();
    const settings = request.config;
    const q = template(query);
    if (settings && q.parameters) throw new Error("Supply config once, before preparation.");
    const base = settings ? { dax: q.dax, defaultDax: q.defaultDax, parameters: settings.parameters } : q;
    if (!request.filters?.length && !request.highlights?.length && !request.orderBy?.length &&
        !request.startAt && !Object.keys(request.parameters ?? {}).length &&
        (base.defaultDax !== undefined
          ? !needsBinding(base.defaultDax) && Object.values(base.parameters ?? {}).every(hasDefault)
          : !needsBinding(base.dax) && !Object.keys(base.parameters ?? {}).length)) {
      return this.finish<RewriteResult>({ status: "ok", dax: base.defaultDax ?? base.dax, diagnostics: [], metrics: timing,
        ...(request.explain && { explanation: { decisions: [], summary: "No active interaction; skipped the planner." } }),
        appliedStrategy: { usedSchema: false, boundParameters: Object.keys(base.parameters ?? {}), injectedSites: 0 } }, timing, start);
    }
    await this.ready(timing);
    this.checkOpen();
    return this.run(request, timing, start, () => this.registration(base));
  }

  private run(request: InteractionRequest, timing: TimingMetrics, start: number, registration: () => Registration): RewriteResult {
    try {
      const { handle } = this.plan(registration(), timing);
      const before = now();
      const result: RewriteResult = JSON.parse(this.bridge!.rewritePrepared(handle, project(() => requestJson(request))));
      timing.rewriteMs = now() - before;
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
    return decode<QueryAnalysis>(bridge.analyzeQuery(q.dax, configDocument ?? config(q), this.schema));
  }

  async suggestBindings(query: Query): Promise<BindingSuggestions> {
    const bridge = await this.ready(metrics());
    this.checkOpen();
    const q = template(query);
    return decode<BindingSuggestions>(bridge.suggestBindings(q.dax, config(q), this.schema));
  }

  dispose() {
    this.disposed = true;
    this.plans.clear();
    this.active.clear();
    this.bridge?.free();
    this.bridge = undefined;
  }
}
