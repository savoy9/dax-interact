# dax-interact

ESM SDK for preparing, analyzing and rewriting interactive Fabric DAX. It does not execute visual queries. The adapter targets the optional `@microsoft/fabric-interaction-manager` ^1.5.0 peer without importing it at runtime.

## Browser setup

Serve `dist/_framework` intact alongside the ESM files. With Vite or another bundler, copy the entire directory to `public/dax/_framework` and pass the absolute URL to `dotnet.js` as below. Serve `.wasm` as `application/wasm`. `runtimeUrl` can be omitted for unbundled ESM and Node.

```ts
import { DaxClient, defineInteractiveQuery, fromFabric } from "dax-interact";

const client = new DaxClient({
  runtimeUrl: new URL("/dax/_framework/dotnet.js", location.origin).href,
  executeQuery: dax => connector.executeQuery({ query: dax }),
  onSchemaError: console.warn,
  onMetrics: console.debug,
});
void client.preload().catch(console.error); // Start alongside authentication.
const query = defineInteractiveQuery({
  dax: `EVALUATE CALCULATETABLE(ROW("Sales", [Sales]), TREATAS(@Types, 'Account'[Type]))`,
  parameters: {
    Types: { kind: "filterValues", column: { table: "Account", column: "Type" },
      default: ["Retail"], onEmpty: "useDefault" },
  },
  defaultDax: `EVALUATE CALCULATETABLE(ROW("Sales", [Sales]), TREATAS({"Retail"}, 'Account'[Type]))`,
});
const initial = await client.rewrite(query);
if (initial.status !== "refused") await connector.executeQuery({ query: initial.dax });
void client.hydrateInBackground(); // Start after initial visuals settle.

// In the target loader, use the manager's fields and ResolvedTargetInteractions.
const request = fromFabric(configuration.fields, state);
const result = await client.rewrite(query, request);
if (result.status === "refused") throw new Error(JSON.stringify(result.diagnostics));
await connector.executeQuery({ query: result.dax });
```

`rewrite` accepts a DAX string, a query definition or a prepared handle. With no active interactions, parameters, sort or cursor, a plain query bypasses WASM completely. For templates, generate `defaultDax` at build time with `client.rewrite(templateWithoutDefaultDax)` and keep it synchronized with the template. Never supply untrusted DAX. A bypass does not lint or produce a cursor hash.

`prepare(query)` returns `{handle, analysis, metrics}`. Reuse `rewrite(handle, request)` to force the engine path, including for the first page. Pass the returned `stateHash` with `startAt.values` for inclusive paging. A capped `TOPN` supports dynamic ordering but refuses a matching cursor; use an uncapped template for `START AT`. Release registrations with `client.release(handle)` or `client.dispose()` on teardown. The client keeps 256 active plans in LRU order. Explicit handles retain their templates until released, so eviction and schema changes trigger lazy re-preparation. Boot and schema waits can overlap, so the timing components need not sum to `totalMs`.

Required (`onEmpty: "error"`) bindings and unresolved placeholders in `defaultDax` always go through the engine. Invalid JSON at the WASM boundary returns `DAXR1004_INVALID_REQUEST`; `prepare` and `analyzeQuery` surface it as `DaxInputError` with the refusal in `error.result`. A failed schema refresh never caches a refusal.

`fromFabric(fields, selection)` also accepts a single `SemanticSelection`. Multiple selections in a contribution are ORed, predicates within a selection are ANDed, and separate sources intersect. Positive exact selections use identity keys and preserve tuple correlations. Other same-table alternatives use `anyOf`; an active empty Fabric set matches no rows, unlike a cleared source. Top N retains the incoming ranking scope and an ascending entity tie-breaker. Pass normalized model dates or timezone-free timestamps with up to millisecond precision. `singleQuery` emits paired `__hl_` measures; for `dualQuery` execute `highlightDax` separately.

The connector returns `{table}` with row objects, `{rows}` or `{columns: [{name}], rows: [...]}` for positional rows. Four parallel `INFO.VIEW` requests share one promise; the default timeout is 10 seconds. An unavailable schema yields `DAXR3001_SCHEMA_UNAVAILABLE` on engine calls. Retry hydration or use `DaxClient.fromCachedSchema(json, options)` with a prior `client.exportSchemaJson()` result (null before success). Scope caches by model, permissions and schema version. Supply model `caseSensitive` and `collation` in client options when known.

`hydrateInBackground()` maps Fabric column types `Text`, `Integer` and `True/False` to `string`, `int64` and `boolean` in the exported schema. Existing types such as `Number`, `Date` and `Currency` stay distinct. Predicates, parameter bindings and cursors also recognize the original labels in older cached schemas.

## Opt-in browser worker

For pages updating many visuals, host the package's **entire `dist` directory** at `/dax/` on the same origin, preserving the JS modules and `_framework` together. Serve JS as modules and WASM as above. Use a browser with module workers and permit the worker and WASM in your content security policy. No cross-origin isolation or worker pool is required. The default `dax-interact` import and Node path do not create a worker.

```ts
import { DaxWorkerClient } from "dax-interact/worker";
import type { InteractionRequest } from "dax-interact";

const client = new DaxWorkerClient({
  workerUrl: new URL("/dax/worker-entry.js", location.origin),
  runtimeUrl: new URL("/dax/_framework/dotnet.js", location.origin).href,
  schema, // ModelSchema snapshot from the host, optional for syntax-only mode
});
try {
  await client.preload(); // can overlap other page startup work
  const { handle } = await client.prepare(query); // also preloads if needed
  const latest = new Map<string, symbol>();
  async function update(targetId: string, request: InteractionRequest) {
    const selection = Symbol();
    latest.set(targetId, selection);
    let result;
    try {
      result = await client.rewrite(handle, request, targetId);
    } catch (error) {
      if (error instanceof DOMException && error.name === "AbortError") return;
      throw error;
    }
    if (latest.get(targetId) !== selection) return;
    if (result.status === "refused") return showDiagnostics(targetId, result.diagnostics);
    const [primary, highlights] = await Promise.all([
      connector.executeQuery({ query: result.dax }),
      result.highlightDax === undefined ? undefined : connector.executeQuery({ query: result.highlightDax }),
    ]);
    if (latest.get(targetId) !== selection) return; // model requests can finish out of order
    if (result.appliedStrategy.highlightMode === "highlightOnly") {
      renderHighlights(targetId, primary); // keep the cached baseline
    } else {
      renderVisual(targetId, primary, highlights);
    }
  }
  await runUntilPageClosed(update); // host supplies the selection loop
  await client.release(handle);
} finally {
  client.dispose();
}
```

One client owns one module worker. Keep `executeQuery`, credentials and connector callbacks on the host. Use a browser with `structuredClone` and supply only plain, cloneable query and interaction data. For example, hydrate with a host `DaxClient` and parse its non-null `exportSchemaJson()` once for `schema`. The worker gets the snapshot at preload, not on each rewrite. Dispose and create a fresh client and Prepared Queries when the model or permissions change. Worker handles cannot be used by other clients or interchanged with numeric `DaxClient` handles. Repeated preparation of the same template shares the underlying registration; release it after all consumers finish.

Calls run in order. Omit `targetId` to keep every rewrite. Within a client, a new call with the same target ID rejects an older pending rewrite with `AbortError`, drops it if queued, and ignores its result if already running. This does not interrupt synchronous WASM or cancel model requests. A refused rewrite still resolves with diagnostics; invalid preparation can reject with `DaxInputError`.

`dispose()` immediately terminates the worker, freeing its entire runtime and rejecting outstanding calls. Startup failures, worker crashes and missing responses (`responseTimeoutMs`, default 60 seconds per dispatched command) also reject pending calls and close the client. There is **no automatic fallback**. If the host permits UI-thread work, catch startup failure, dispose, then explicitly create `new DaxClient({ runtimeUrl, schema })` and prepare again. Never retry a refusal as a fallback.

### Browser benchmark

After `npm run build` in this package, serve the **repository root** locally, e.g. `python -m http.server 8000 --bind 127.0.0.1`. Open <http://127.0.0.1:8000/packages/dax-interact/test/browser-bench.html> in a foreground tab. Repeat with `?worker-first` to reverse order. Use the same browser, device, cache settings and refresh rate. Cold startup measures construction through first preload in a fresh runtime, not necessarily a cold HTTP cache.

Each mode prepares 30 distinct copies of the same synthetic invoice KPI fixture. For 1, 10 and 30 targets, each selection alternates account type and waits for all results before starting the next selection on a new frame. After 10 warmups, 50 selections report milliseconds: `callP50/P95` from host call to result (including queueing and messaging), `lastP50/P95` from selection to last target ready, and `frameDelayP95/Max` for animation frame intervals above the median idle interval. Returned SDK metrics alone exclude worker messaging. No connector, model execution or rendering is timed. Moving work off the UI thread can increase total Time-to-Query.

## Dev and build checks

Use `analyzeQuery(query, client)` or `checkQueries({name: query}, client)` for in-memory diagnostics. The Node-only `checkFiles(files, options)` helper and Vite plugin throw on incompatible files and, in strict mode, warnings. Set `cli` to an executable path instead of loading WASM. Each `configs` entry accepts a binding config object or a JSON file path.

```ts
import { daxPlugin } from "dax-interact/build";

export default {
  plugins: [daxPlugin(["src/queries/sales.dax"], {
    schema: "model-schema.json", strict: true,
    configs: { "src/queries/sales.dax": "sales-bindings.json" },
  })],
};
```
