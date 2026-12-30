import type { BindingSuggestions, InteractionRequest, InteractiveQuery, ModelSchema, PreparedQuery, QueryAnalysis, QueryConfig, RewriteResult, SlicerOptions, SlicerQuery, TimingMetrics } from "./contracts.js";
import { canBypass } from "./bypass.js";
import { configJson, refusedInput, requestJson, schemaJson, slicerJson } from "./json.js";
import { createEngine } from "./engine.js";
import { acquire, coolingDown, peek, release, SchemaEntry, SharedSchemaProvider } from "./schema-provider.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";
export { SchemaInvalidatedError, SharedSchemaProvider } from "./schema-provider.js";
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
  return !!query.parameters || query.bindings !== undefined || query.expectedOutputs !== undefined || query.targets !== undefined;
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
  sharedSchema?: { readonly provider: SharedSchemaProvider; readonly scope: string };
  executeQuery?: (dax: string) => Promise<{ table: InfoTable }>;
  timeoutMs?: number;
  caseSensitive?: boolean;
  collation?: string;
  onMetrics?: (metrics: Readonly<TimingMetrics>) => void;
  /** Development only: receive a detached snapshot including available planner decisions. */
  onInspect?: (event: RewriteInspection) => void;
  onSchemaError?: (error: unknown) => void;
}

const missingConnector = () => new Error("Schema hydration requires executeQuery.");

async function loadSchema(options: ClientOptions, entry: SchemaEntry, localEngine?: () => Promise<WasmEngine>) {
  const { executeQuery, timeoutMs = 10000, caseSensitive = false, collation } = options;
  if (!executeQuery) throw missingConnector();
  const { signal } = entry.controller;
  if (signal.aborted) throw entry.invalidation;
  let reason: Error | undefined;
  let stop!: (error: Error) => void;
  const stopped = new Promise<never>((_, reject) => {
    stop = error => reject(reason ??= error);
  });
  const invalidate = () => stop(entry.invalidation);
  signal.addEventListener("abort", invalidate, { once: true });
  const timer = setTimeout(() => stop(new Error("INFO.VIEW timed out.")), timeoutMs);
  try {
    const views = ["TABLES", "COLUMNS", "RELATIONSHIPS", "MEASURES"].map(async view => {
      if (reason) throw reason;
      const result = await executeQuery(`EVALUATE INFO.VIEW.${view}()`);
      if (reason) throw reason;
      return result;
    });
    // A shared flight must outlive disposal of its initiating client's engine.
    const boot = reason ? undefined : localEngine?.();
    const build = Promise.all([Promise.all(views), boot]).then(async ([results, local]) => {
      if (reason) throw reason;
      const assemble = (engine: WasmEngine) => {
        const data = results.map((result, index) => {
          if (entry.requireSnapshot) return JSON.stringify(result);
          const rows = infoRows(result.table);
          if (index === 0 && !rows.length) throw new Error("INFO.VIEW returned no tables.");
          return JSON.stringify(rows);
        });
        const json = entry.requireSnapshot
          ? engine.buildSchemaSnapshot(data[0], data[1], data[2], data[3], caseSensitive, collation ?? null)
          : engine.buildSchemaFromInfoViews(data[0], data[1], data[2], data[3], caseSensitive, collation ?? null);
        decode<ModelSchema>(json);
        return json;
      };
      if (local) return () => assemble(local);
      const engine = await createEngine();
      try {
        if (reason) throw reason;
        return assemble(engine);
      } finally {
        engine.free();
      }
    });
    return await Promise.race([build, stopped]);
  } finally {
    clearTimeout(timer);
    signal.removeEventListener("abort", invalidate);
  }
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
  private readonly local?: SchemaEntry;
  private readonly shared?: ClientOptions["sharedSchema"];
  private readonly observed = new WeakMap<Promise<void>, Promise<void>>();
  private readonly failed = new WeakSet<Promise<void>>();
  private readonly invalidated = new WeakSet<SchemaEntry>();
  private readonly lifetime = new AbortController();
  private planVersion?: symbol;
  private disposed = false;
  private readonly plans = new Map<string, Registration>();
  private readonly active = new Set<Registration>();

  constructor(private readonly options: ClientOptions = {}) {
    if (options.sharedSchema) {
      const { provider, scope } = options.sharedSchema;
      if (typeof scope !== "string" || !scope.trim()) throw new TypeError("A non-empty shared schema scope is required.");
      if (!(provider instanceof SharedSchemaProvider)) throw new TypeError("sharedSchema.provider must be a SharedSchemaProvider.");
      if (options.schema) throw new TypeError("Specify either sharedSchema or schema, not both.");
      this.shared = { provider, scope };
      this.options = { ...options };
    } else {
      const { schema } = options;
      this.local = new SchemaEntry(schema ? project(() => schemaJson(schema)) : null);
      if (schema) {
        this.options = { ...options, caseSensitive: options.caseSensitive ?? schema.caseSensitive,
          collation: options.collation ?? schema.collation };
      }
    }
  }

  static fromCachedSchema(json: string, options: ClientOptions = {}) {
    return new DaxClient({ ...options, schema: JSON.parse(json) });
  }

  exportSchemaJson() {
    if (!this.shared) return this.local!.json;
    return this.disposed ? null : this.shared.provider[peek](this.shared.scope);
  }

  private checkOpen() {
    if (this.disposed) throw new Error("DaxClient is disposed.");
  }

  private async untilDisposed(work: Promise<unknown>) {
    const { signal } = this.lifetime;
    let cancel: () => void;
    const disposed = new Promise<never>((_, reject) => {
      cancel = () => reject(new Error("DaxClient is disposed."));
      if (signal.aborted) cancel();
      else signal.addEventListener("abort", cancel, { once: true });
    });
    try {
      await Promise.race([work, disposed]);
    } finally {
      signal.removeEventListener("abort", cancel!);
    }
  }

  async preload(): Promise<void> {
    this.checkOpen();
    if (this.bridge) return;
    this.loading ??= createEngine().then(engine => {
      if (this.disposed) {
        engine.free();
        throw new Error("DaxClient is disposed.");
      }
      this.bridge = engine;
    }).finally(() => { this.loading = undefined; });
    await this.untilDisposed(this.loading);
  }

  hydrateInBackground(): Promise<void> {
    return this.hydrate("hydrate");
  }

  refreshSchema(): Promise<void> {
    return this.hydrate("refresh");
  }

  private hydrate(mode: "hydrate" | "refresh") {
    this.checkOpen();
    const shared = this.shared;
    const entry = shared ? shared.provider[acquire](shared.scope) : this.local!;
    const done = this.waitForSchema(entry, mode) ?? Promise.resolve();
    if (shared) void done.then(() => shared.provider[release](shared.scope, entry));
    return done;
  }

  private reportInvalidation(entry: SchemaEntry, wait?: Promise<void>) {
    // A refresh and warm reads can observe the same abort. A failed wait already reported its own error.
    if (this.disposed || this.invalidated.has(entry) || (wait && this.failed.has(wait))) return;
    this.invalidated.add(entry);
    notify(this.options.onSchemaError, entry.invalidation);
  }

  private waitForSchema(entry: SchemaEntry, mode: "read" | "hydrate" | "refresh") {
    if (entry.json && mode !== "refresh") return;
    if (mode === "read" && !entry.pending &&
        (!this.shared || this.shared.provider[coolingDown](this.shared.scope))) return;
    if (this.shared || mode === "refresh") entry.requireSnapshot = true;
    const load = () => loadSchema(this.options, entry, this.shared ? undefined : async () => {
      await this.preload();
      return this.bridge!;
    });
    // A missing connector is a client configuration error, not a failure of the scope.
    const flight = entry.pending ?? (this.shared && !this.options.executeQuery
      ? Promise.reject(missingConnector()) : entry.load(load));
    const observed = this.observed.get(flight);
    if (observed) return observed;
    const done = new Promise<void>(resolve => {
      const finish = () => {
        this.lifetime.signal.removeEventListener("abort", finish);
        resolve();
      };
      this.lifetime.signal.addEventListener("abort", finish, { once: true });
      void flight.then(() => {
        const { signal } = entry.controller;
        if (signal.aborted) this.reportInvalidation(entry, done);
        finish();
      }, error => {
        const { signal } = entry.controller;
        if (signal.aborted && error === entry.invalidation) this.reportInvalidation(entry, done);
        else if (!this.disposed) {
          this.failed.add(done);
          notify(this.options.onSchemaError, error);
        }
        finish();
      });
    });
    this.observed.set(flight, done);
    return done;
  }

  private async ready(timing: TimingMetrics, entry: SchemaEntry, wait: Promise<void> | undefined) {
    const start = now();
    const signal = entry.controller.signal;
    let awaitingFlight = !!wait;
    const invalidated = () => {
      if (!awaitingFlight) this.reportInvalidation(entry, wait);
    };
    try {
      // Pending flights report their own rejection. Watch the rest of the boot wait directly.
      signal.addEventListener("abort", invalidated, { once: true });
      const boot = this.bridge ? undefined : this.preload().then(() => { timing.wasmBootMs = now() - start; });
      const schema = wait?.then(() => {
        timing.schemaWaitMs = now() - start;
        awaitingFlight = false;
        if (signal.aborted) invalidated();
      });
      await this.untilDisposed(Promise.all([boot, schema]));
    } finally {
      signal.removeEventListener("abort", invalidated);
    }
  }

  private async withEngine<T>(timing: TimingMetrics, use: (bridge: WasmEngine, schema: string | null) => T) {
    this.checkOpen();
    const shared = this.shared;
    const entry = shared ? shared.provider[acquire](shared.scope) : this.local!;
    try {
      // Retries can reuse an entry, but each flight has its own notification outcome.
      const wait = this.waitForSchema(entry, "read");
      await this.ready(timing, entry, wait);
      this.checkOpen();
      if (entry.controller.signal.aborted) {
        this.reportInvalidation(entry, wait);
        this.checkOpen();
      }
      if (this.planVersion !== entry.version) {
        for (const plan of this.active) this.evict(plan);
        this.planVersion = entry.version;
      }
      return use(this.bridge!, entry.json);
    } finally {
      if (shared) shared.provider[release](shared.scope, entry);
    }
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

  private plan(entry: Registration, timing: TimingMetrics, schema: string | null) {
    if (!entry.current) {
      if (this.active.size >= 256) this.evict(this.active.values().next().value!);
      const start = now();
      entry.current = decode<NonNullable<Registration["current"]>>(
        this.bridge!.prepareQuery(entry.dax, entry.settings, schema));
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
    return this.withEngine(timing, (_, schema) => this.prepareHandle(query, timing, start, schema));
  }

  private prepareHandle(query: Query, timing: TimingMetrics, start: number, schema: string | null): PreparedQuery {
    const q = template(query);
    const entry = this.registration(q);
    const { analysis } = this.plan(entry, timing, schema);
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
        if (released) throw new Error("PreparedQuery is released.");
        if (this.local && !this.local.pending && this.planVersion === this.local.version)
          return this.run(request, timing, start, () => entry, this.local.json, original);
        return this.withEngine(timing, (_, current) => {
          if (released) throw new Error("PreparedQuery is released.");
          return this.run(request, timing, start, () => entry, current, original);
        });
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
      bindings: settings.bindings, expectedOutputs: settings.expectedOutputs, targets: settings.targets } : q;
    if (absentOrEmpty(request.filters) && absentOrEmpty(request.highlights) && absentOrEmpty(request.orderBy) &&
        request.targets === undefined && !request.startAt && !Object.keys(request.parameters ?? {}).length &&
        canBypass(base)) {
      const { onInspect } = this.options;
      return this.finish({ status: "ok", dax: base.defaultDax ?? base.dax, diagnostics: [], metrics: timing,
        ...((request.explain || onInspect) && { explanation: { decisions: [], summary: "No active interaction; skipped the planner." } }),
        appliedStrategy: { usedSchema: false, boundParameters: Object.keys(base.parameters ?? {}), injectedSites: 0 } }, timing, start, request, q);
    }
    return this.withEngine(timing, (_, schema) => this.run(request, timing, start, () => this.registration(base), schema, q));
  }

  private run(request: InteractionRequest, timing: TimingMetrics, start: number,
    registration: () => Registration, schema: string | null, query?: InteractiveQuery): RewriteResult {
    const onInspect = query && this.options.onInspect;
    let entry: Registration | undefined, json: string | undefined, result: RewriteResult;
    try {
      entry = registration();
      const { handle } = this.plan(entry, timing, schema);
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
    return this.withEngine(metrics(), (bridge, schema) => {
      const q = template(query);
      return decode<QueryAnalysis>(bridge.analyzeQuery(q.dax, configDocument ?? config(q), schema));
    });
  }

  async suggestBindings(query: Query): Promise<BindingSuggestions> {
    return this.withEngine(metrics(), (bridge, schema) => {
      const q = template(query);
      return decode<BindingSuggestions>(bridge.suggestBindings(q.dax, config(q), schema));
    });
  }

  /** Build one page of options using only the request's filters. Requires a schema. */
  async buildSlicerQuery(options: SlicerOptions, request: InteractionRequest = {}): Promise<SlicerQuery> {
    return this.withEngine(metrics(), (bridge, schema) =>
      decode<SlicerQuery>(bridge.buildSlicerQuery(project(() => slicerJson(options, request)), schema)));
  }

  dispose() {
    this.disposed = true;
    this.lifetime.abort();
    if (this.local?.pending) this.local.controller.abort();
    this.plans.clear();
    this.active.clear();
    this.bridge?.free();
    this.bridge = undefined;
  }
}
