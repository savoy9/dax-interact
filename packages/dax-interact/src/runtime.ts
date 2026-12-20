import type { Binding, InteractionRequest, InteractiveQuery, ModelSchema, PreparedQuery, QueryAnalysis, RewriteResult, TimingMetrics } from "./contracts.js";
import { configJson, requestJson, schemaJson } from "./json.js";
import { defaultRuntimeUrl } from "./runtime-url.js";

interface Bridge {
  PrepareQuery(dax: string, config: string | null, schema: string | null): string;
  RewritePrepared(handle: number, request: string): string;
  ReleaseQuery(handle: number): boolean;
  Rewrite(dax: string, request: string, schema: string | null): string;
  AnalyzeQuery(dax: string, config: string | null, schema: string | null): string;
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

interface SchemaEntry {
  promise: Promise<string>;
  controller: AbortController;
  hasReplacement(): boolean;
  reported?: WeakSet<DaxClient>;
  consumers: Set<() => void>;
  readers: number;
  release(): void;
}

const acquire = Symbol("acquire");

/** Host-owned, in-memory Model Schema cache. Use a distinct scope per model, permission context and version. */
export class SharedSchemaProvider {
  private readonly pending = new Map<string, SchemaEntry>();
  private readonly snapshots = new Map<string, SchemaEntry>();

  constructor(private readonly maxEntries = 16) {
    if (!Number.isSafeInteger(maxEntries) || maxEntries < 1) throw new RangeError("maxEntries must be a positive integer.");
  }

  invalidate(scope: string) {
    const entry = this.pending.get(scope) ?? this.snapshots.get(scope);
    if (!entry) return;
    this.pending.delete(scope);
    entry.controller.abort(new Error("Schema hydration invalidated."));
    this.discard(scope, entry);
  }

  private discard(scope: string, entry: SchemaEntry) {
    this.snapshots.delete(scope);
    for (const discard of entry.consumers) discard();
    entry.consumers.clear();
  }

  clear() {
    for (const scope of this.pending.keys()) this.invalidate(scope);
    for (const scope of this.snapshots.keys()) this.invalidate(scope);
  }

  private trim() {
    // Pinned entries outside the LRU window are trimmed on release, not at the expense of newer snapshots.
    let excess = this.snapshots.size - this.maxEntries;
    for (const [scope, entry] of this.snapshots) {
      if (excess-- <= 0) break;
      if (!entry.readers) this.discard(scope, entry);
    }
  }

  [acquire](scope: string, load: (signal: AbortSignal) => Promise<string>): SchemaEntry {
    const cached = this.snapshots.get(scope);
    if (cached) {
      this.snapshots.delete(scope);
      this.snapshots.set(scope, cached);
      return cached;
    }
    const pending = this.pending.get(scope);
    if (pending) return pending;

    // Publish the entry before calling host code. Only this generation may settle it.
    const controller = new AbortController();
    const promise = Promise.resolve().then(() => {
      controller.signal.throwIfAborted();
      return load(controller.signal);
    }).then(schema => {
      if (this.pending.get(scope) === entry) {
        this.pending.delete(scope);
        this.snapshots.set(scope, entry);
        this.trim();
      }
      return schema;
    }, error => {
      if (this.pending.get(scope) === entry) this.pending.delete(scope);
      throw error;
    });
    const entry = this.createEntry(scope, promise, controller);
    this.pending.set(scope, entry);
    return entry;
  }

  // Keep retained callbacks out of the loader's closure, which captures the initiating client.
  private createEntry(scope: string, promise: Promise<string>, controller: AbortController): SchemaEntry {
    const entry: SchemaEntry = {
      promise, controller, consumers: new Set(), readers: 0,
      hasReplacement: () => this.pending.has(scope) || this.snapshots.has(scope),
      release: () => {
        if (--entry.readers === 0 && this.snapshots.get(scope) === entry) this.trim();
      },
    };
    return entry;
  }
}

export interface ClientOptions {
  /** Absolute URL to dotnet.js. Overrides Vite discovery and the adjacent _framework default. */
  runtimeUrl?: string;
  schema?: ModelSchema;
  /** Opt into lazy hydration. The opaque scope must identify model, authorization context and schema version. */
  sharedSchema?: { provider: SharedSchemaProvider; scope: string };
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
  private hydration?: { promise: Promise<void>; explicit: boolean };
  private sharedEntry?: SchemaEntry;
  private disposed = false;
  private readonly plans = new Map<string, Registration>();
  private readonly handles = new Map<number, Registration>();
  private readonly active = new Map<number, Registration>();

  constructor(private readonly options: ClientOptions = {}) {
    if (options.sharedSchema) {
      const { provider, scope } = options.sharedSchema;
      if (typeof scope !== "string" || !scope.trim()) throw new TypeError("A nonempty shared schema scope is required.");
      if (options.schema) throw new TypeError("Use either a cached schema or shared schema hydration.");
      this.options = { ...options, sharedSchema: { provider, scope } };
    }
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
    return this.boot();
  }

  private async boot(): Promise<void> {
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
    return this.startHydration(true);
  }

  private startHydration(explicit: boolean): Promise<void> {
    this.checkOpen();
    if (this.hydration) {
      this.hydration.explicit ||= explicit;
      return this.hydration.promise;
    }
    const shared = this.options.sharedSchema;
    if (shared) {
      this.sharedEntry = shared.provider[acquire](shared.scope, signal => this.hydrate(signal));
      this.sharedEntry.consumers.add(this.discardSchema);
      if (this.schema) return Promise.resolve();
    } else if (this.schema && !this.options.executeQuery) {
      return Promise.resolve();
    }
    const entry = this.sharedEntry;
    // Publish the per-client flight before invoking a potentially reentrant connector.
    const loading = entry?.promise ?? Promise.resolve().then(() => {
      this.checkOpen();
      return this.hydrate();
    });
    const promise = loading.then(schema => {
      if (!this.disposed && this.hydration === hydration) this.replaceSchema(schema);
    }, error => {
      if (this.disposed || this.hydration !== hydration) return;
      if (entry) this.discardSchema();
      else this.hydration = undefined;
      notify(this.options.onSchemaError, error);
    }).finally(() => {
      if (this.hydration === hydration) this.hydration = undefined;
      // Engine-only callers still have a chance to join a replacement after boot.
      if (hydration.explicit && !this.disposed && entry?.controller.signal.aborted && !entry.hasReplacement()) {
        this.reportInvalidation(entry);
      }
    });
    const hydration = { promise, explicit };
    this.hydration = hydration;
    return promise;
  }

  private reportInvalidation(entry: SchemaEntry) {
    entry.reported ??= new WeakSet();
    if (entry.reported.has(this)) return;
    entry.reported.add(this);
    notify(this.options.onSchemaError, entry.controller.signal.reason);
  }

  private readonly discardSchema = () => {
    this.sharedEntry?.consumers.delete(this.discardSchema);
    this.sharedEntry = undefined;
    this.hydration = undefined;
    this.replaceSchema(null);
  };

  private replaceSchema(schema: string | null) {
    if (schema === this.schema) return;
    // Keep public handles valid; rebuild their plans on next use.
    for (const entry of this.active.values()) this.evict(entry);
    this.schema = schema;
  }

  private async hydrate(signal?: AbortSignal) {
    const { executeQuery, timeoutMs = 10000, caseSensitive = false, collation } = this.options;
    if (!executeQuery) throw new Error("Schema hydration requires executeQuery.");
    let timer: ReturnType<typeof setTimeout> | undefined;
    let onAbort: () => void;
    const interrupted = new Promise<never>((_, reject) => {
      onAbort = () => reject(signal?.reason);
      signal?.addEventListener("abort", onAbort);
      timer = setTimeout(() => reject(new Error("INFO.VIEW timed out.")), timeoutMs);
    });
    try {
      const views = ["TABLES", "COLUMNS", "RELATIONSHIPS", "MEASURES"].map(async view => {
        signal?.throwIfAborted();
        const { table } = await executeQuery(`EVALUATE INFO.VIEW.${view}()`);
        const rows = infoRows(table);
        if (view === "TABLES" && !rows.length) throw new Error("INFO.VIEW returned no tables.");
        return JSON.stringify(rows);
      });
      const boot = signal?.aborted ? undefined : this.boot();
      const [data] = await Promise.race([Promise.all([Promise.all(views), boot]), interrupted]);
      const schema = this.bridge!.BuildSchemaFromInfoViews(data[0], data[1], data[2], data[3], caseSensitive, collation ?? null);
      decode<ModelSchema>(schema);
      return schema;
    } finally {
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort!);
    }
  }

  private async withRuntime<T>(timing: TimingMetrics, run: (bridge: Bridge) => T): Promise<T> {
    for (;;) {
      this.checkOpen();
      if (this.options.sharedSchema) void this.startHydration(false);
      const entry = this.sharedEntry;
      if (entry) entry.readers++;
      try {
        await this.waitForRuntime(timing);
        this.checkOpen();
        if (entry?.controller.signal.aborted) {
          // Join a replacement, but never restart a discarded scope on our own (e.g. after sign-out).
          if (entry.hasReplacement()) continue;
          this.reportInvalidation(entry);
          this.checkOpen();
        }
        return run(this.bridge!);
      } finally {
        entry?.release();
      }
    }
  }

  private async waitForRuntime(timing: TimingMetrics) {
    const start = now();
    const boot = this.bridge ? undefined : this.boot().then(() => { timing.wasmBootMs = now() - start; });
    const wait = this.schema ? undefined : this.hydration?.promise.then(() => { timing.schemaWaitMs += now() - start; });
    await Promise.all([boot, wait]);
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
    return this.withRuntime(timing, bridge => {
      const entry = this.plan(bridge, template(query), timing, true);
      return this.finish({ ...entry.current!, handle: entry.handle }, timing, start);
    });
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
    return this.withRuntime(timing, bridge => this.rewriteCore(bridge, typeof query === "number" ? query : base!, request, timing, start));
  }

  private rewriteCore(bridge: Bridge, query: InteractiveQuery | number, request: InteractionRequest, timing: TimingMetrics, start: number) {
    const run = (handle: number): RewriteResult => {
      const before = now();
      const result = JSON.parse(bridge.RewritePrepared(handle, project(() => requestJson(request))));
      timing.rewriteMs += now() - before;
      return result;
    };
    try {
      const entry = this.plan(bridge, query, timing);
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
    return this.withRuntime(metrics(), bridge => {
      const q = template(query);
      return decode<QueryAnalysis>(bridge.AnalyzeQuery(q.dax, configDocument ?? config(q), this.schema));
    });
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
    if (this.options.sharedSchema) this.discardSchema();
    this.disposed = true;
  }
}
