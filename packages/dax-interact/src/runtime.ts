import type { BindingSuggestions, InteractionRequest, InteractiveQuery, ModelSchema, PreparedQuery, QueryAnalysis, QueryConfig, RewriteResult, SlicerOptions, SlicerQuery, TimingMetrics } from "./contracts.js";
import { canBypass } from "./bypass.js";
import { configJson, refusedInput, requestJson, schemaJson, slicerJson } from "./json.js";
import { createEngine } from "./engine.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";
const now = () => performance.now();
const metrics = (): TimingMetrics => ({ wasmBootMs: 0, schemaWaitMs: 0, prepareMs: 0, rewriteMs: 0, totalMs: 0 });
type Query = string | InteractiveQuery;
function absentOrEmpty(items: readonly unknown[] | undefined) {
  return items == null || (Array.isArray(items) && items.length === 0);
}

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
function hasConfig(query: QueryConfig) {
  return !!query.parameters || query.bindings !== undefined || query.expectedOutputs !== undefined;
}
function config(query: QueryConfig, runtime = false) {
  return hasConfig(query) ? project(() => configJson(query, runtime)) : null;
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

/** A completed rewrite, not a query execution. Contains full DAX and selected values. */
export interface RewriteInspection {
  query: InteractiveQuery;
  request: InteractionRequest;
  result: RewriteResult;
}

export interface ClientOptions {
  schema?: ModelSchema;
  executeQuery?: (dax: string) => Promise<{ table: InfoTable }>;
  timeoutMs?: number;
  caseSensitive?: boolean;
  collation?: string;
  onMetrics?: (metrics: Readonly<TimingMetrics>) => void;
  /** Development only: receive a detached snapshot including available planner decisions. */
  onInspect?: (event: RewriteInspection) => void;
  onSchemaError?: (error: unknown) => void;
}

function inspection(query: InteractiveQuery, request: InteractionRequest, result: RewriteResult,
  entry?: Registration, json?: string): RewriteInspection | undefined {
  try {
    const { explanation } = result;
    if (!request.explain) delete result.explanation;
    const snapshot = structuredClone(explanation ? { ...result, explanation } : result);
    const original: InteractiveQuery = { dax: entry?.dax ?? query.dax };
    if (query.defaultDax !== undefined) original.defaultDax = query.defaultDax;
    let input: InteractionRequest;
    if (json === undefined && result.status === "refused") {
      // SDK refusals can include values (e.g. NaN) that cannot cross the JSON boundary.
      const { input: refused, ...projected } = refusedInput(request, query);
      input = refused;
      if (entry?.settings && !request.config) Object.assign(original, JSON.parse(entry.settings));
      else if (hasConfig(projected)) Object.assign(original, projected);
    } else {
      // Reuse projected inputs rather than cloning host methods or reactive proxies.
      input = JSON.parse(json ?? requestJson(request));
      if (request.explain === undefined) delete input.explain;
      else input.explain = request.explain;
      const settings = entry ? entry.settings : config(request.config ?? query, true);
      if (request.config) input.config = settings ? JSON.parse(settings) : {};
      else if (settings) Object.assign(original, JSON.parse(settings));
    }
    return { query: original, request: input, result: snapshot };
  } catch {
    // A host object's getters can throw. Never log private data or fail the rewrite.
    return undefined;
  }
}

async function inspect(observer: (event: RewriteInspection) => void, event: RewriteInspection) {
  try {
    await observer(event);
  } catch {
    // Even a rejected observer may contain private query data. Never log it or fail the rewrite.
  }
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
    const settings = config(query, true);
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

  private finish(result: RewriteResult, timing: TimingMetrics, start: number, request: InteractionRequest,
    query?: InteractiveQuery, entry?: Registration, json?: string): RewriteResult {
    timing.totalMs = now() - start;
    const completed = { ...result, metrics: timing };
    const observer = this.options.onInspect;
    const event = observer && query && inspection(query, request, completed, entry, json);
    notify(this.options.onMetrics, timing);
    if (observer && event) void inspect(observer, event);
    return completed;
  }

  async prepare(query: Query): Promise<PreparedQuery> {
    const start = now(), timing = metrics();
    await this.ready(timing);
    this.checkOpen();
    const q = template(query);
    const entry = this.registration(q);
    const { analysis } = this.plan(entry, timing);
    const original = this.options.onInspect && { dax: entry.dax, defaultDax: q.defaultDax };
    entry.references++;
    let released = false;
    timing.totalMs = now() - start;
    notify(this.options.onMetrics, timing);
    return {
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
        return this.run(request, timing, start, () => entry, original);
      },
      release: () => {
        if (released || this.disposed) return false;
        released = true;
        if (--entry.references === 0) this.evict(entry);
        return true;
      },
    };
  }

  async rewrite(query: Query, request: InteractionRequest = {}): Promise<RewriteResult> {
    this.checkOpen();
    const start = now(), timing = metrics();
    const settings = request.config;
    const q = template(query);
    if (settings && hasConfig(q)) throw new Error("Supply config once, before preparation.");
    const base = settings ? { dax: q.dax, defaultDax: q.defaultDax, parameters: settings.parameters,
      bindings: settings.bindings, expectedOutputs: settings.expectedOutputs } : q;
    if (absentOrEmpty(request.filters) && absentOrEmpty(request.highlights) && absentOrEmpty(request.orderBy) &&
        !request.startAt && !Object.keys(request.parameters ?? {}).length &&
        canBypass(base)) {
      const { onInspect } = this.options;
      return this.finish({ status: "ok", dax: base.defaultDax ?? base.dax, diagnostics: [], metrics: timing,
        ...((request.explain || onInspect) && { explanation: { decisions: [], summary: "No active interaction; skipped the planner." } }),
        appliedStrategy: { usedSchema: false, boundParameters: Object.keys(base.parameters ?? {}), injectedSites: 0 } }, timing, start, request, q);
    }
    await this.ready(timing);
    this.checkOpen();
    return this.run(request, timing, start, () => this.registration(base), q);
  }

  private run(request: InteractionRequest, timing: TimingMetrics, start: number,
    registration: () => Registration, query?: InteractiveQuery): RewriteResult {
    const onInspect = query && this.options.onInspect;
    let entry: Registration | undefined, json: string | undefined, result: RewriteResult;
    try {
      entry = registration();
      const { handle } = this.plan(entry, timing);
      const before = now();
      json = project(() => requestJson(request, !!onInspect));
      result = JSON.parse(this.bridge!.rewritePrepared(handle, json));
      timing.rewriteMs = now() - before;
    } catch (error) {
      if (!(error instanceof DaxInputError)) throw error;
      result = error.result;
    }
    return this.finish(result, timing, start, request, query, entry, json);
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

  /** Build one page of options using only the request's filters. Requires a schema. */
  async buildSlicerQuery(options: SlicerOptions, request: InteractionRequest = {}): Promise<SlicerQuery> {
    const bridge = await this.ready(metrics());
    this.checkOpen();
    return decode<SlicerQuery>(bridge.buildSlicerQuery(project(() => slicerJson(options, request)), this.schema));
  }

  dispose() {
    this.disposed = true;
    this.plans.clear();
    this.active.clear();
    this.bridge?.free();
    this.bridge = undefined;
  }
}
