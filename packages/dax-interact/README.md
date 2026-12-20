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

To explain a single rewrite, opt in on the request, not on the prepared query:

```ts
const { explanation } = await client.rewrite(query, { ...request, explain: true });
if (explanation) {
  console.log(explanation.summary);
  const resets = explanation.decisions.filter(d => d.code === "DAXR3010_FILTER_RESET");
}
```

Share **only `explanation`**, not the result, diagnostics or applied strategy. Decisions use stable `code` values and structural `role`s, with one-based `span.line` and `span.col` and a UTF-16 `length` in the original template. `binding.filter` marks a consumed parameter; `filter.evaluation`, `filter.reachable`, `filter.syntax`, `filter.intersect`, `filter.rank` and `filter.hint` identify actual placements. `output` distinguishes `dax` from `highlightDax`. Highlight choices carry `highlightMode`, including `DAXR3012_HIGHLIGHT_FALLBACK`. Read `reason` for guidance, not as a machine identifier. A reset is a possible context change, not a prediction of results. On refusal, earlier decisions describe attempted work only; `DAXR2004_AMBIGUOUS_FILTER_TARGET` explains how to disambiguate. A cold bypass has no planner decisions. Input errors before planning may have no explanation.

Required (`onEmpty: "error"`) bindings and unresolved placeholders in `defaultDax` always go through the engine. Invalid JSON at the WASM boundary returns `DAXR1004_INVALID_REQUEST`; `prepare` and `analyzeQuery` surface it as `DaxInputError` with the refusal in `error.result`. A failed schema refresh never caches a refusal.

`fromFabric(fields, selection)` also accepts a single `SemanticSelection`. Multiple selections in a contribution are ORed, predicates within a selection are ANDed, and separate sources intersect. Positive exact selections use identity keys and preserve tuple correlations. Other same-table alternatives use `anyOf`; an active empty Fabric set matches no rows, unlike a cleared source. Top N retains the incoming ranking scope and an ascending entity tie-breaker. Pass normalized model dates or timezone-free timestamps with up to millisecond precision. `singleQuery` emits paired `__hl_` measures; for `dualQuery` execute `highlightDax` separately.

The connector returns `{table}` with row objects, `{rows}` or `{columns: [{name}], rows: [...]}` for positional rows. Four parallel `INFO.VIEW` requests share one promise; the default timeout is 10 seconds. An unavailable schema yields `DAXR3001_SCHEMA_UNAVAILABLE` on engine calls. Retry hydration or use `DaxClient.fromCachedSchema(json, options)` with a prior `client.exportSchemaJson()` result (null before success). Scope caches by model, permissions and schema version. Supply model `caseSensitive` and `collation` in client options when known.

`hydrateInBackground()` maps Fabric column types `Text`, `Integer` and `True/False` to `string`, `int64` and `boolean` in the exported schema. Existing types such as `Number`, `Date` and `Currency` stay distinct. Predicates, parameter bindings and cursors also recognize the original labels in older cached schemas.

## Filter a Fabric target

Install `@microsoft/fabric-interaction-manager` 1.5 in the host. The optional
`dax-interact/fabric` entry point reads `getTargetState` on registration and
on each `subscribeTarget` notification. It uses `fromFabric` on the resolved
semantic selections, not the compiled DAX arguments of Fabric's managed query
factory. Fabric still decides which sources affect the target.

```ts
import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { DaxClient } from "dax-interact";
import { registerFabricTarget } from "dax-interact/fabric";

const manager = new InteractionManager({
  semanticModelId: "demo",
  fields: { product: { table: "Product", column: "Name", dataType: "string" } },
  components: { products: { kind: "slicer" }, trend: { kind: "visual", canHighlight: false } },
});
const target = {
  manager, targetId: "trend", client: new DaxClient(),
  query: `EVALUATE SUMMARIZECOLUMNS('Date'[Month], "Sales", [Sales])`,
  execute: (dax: string) => connector.executeQuery({ query: dax }),
};
const unregister = registerFabricTarget(target, state => {
  if (state.status === "loading") return;
  if (state.rewrite?.diagnostics.length) console.warn(state.rewrite.diagnostics);
  if (state.status === "ready") renderTrend(state.data);
  if (state.status === "error") console.error(state.error);
});

// From separate UI events, after the initial load:
const select = (value: string) => manager.replaceSourceSelection("products", [
  { predicates: [{ type: "set", fieldId: "product", values: [{ kind: "value", value }] }] },
]);
select("Bike");                 // select
select("Helmet");               // change
manager.clearSource("products"); // clear
// On teardown: unregister();
```

The host executes only `ok` or `degraded` rewrites. Inspect `state.rewrite`
for diagnostics, including on `refused` (no execution). Active highlights,
invalid selections and host failures produce `error`, never a fallback query.
New selections and teardown suppress stale results and errors; they don't
cancel a host request already in flight. Only the latest selection enters
the engine after WASM startup or schema hydration. An eligible clear still
bypasses both waits. Observer exceptions are logged without stopping the load.

`client.rewrite(query, request, signal)` accepts an optional `AbortSignal`.
It checks for cancellation before starting and again before preparing or
rewriting after a wait. Cancellation does not stop shared startup or hydration.

Initial load and clear use the normal bypass when eligible. Otherwise
`client.rewrite` reuses the client's prepared plan keyed by DAX and bindings;
schema hydration invalidates it. Unregister before replacing the template
or switching models, then register with the new query or model-scoped client.
Only the subscription belongs to the target. Dispose the client once all
users of that model are finished.

### React

With React 18 or 19, use the same `target` options **instead of** registering
manually. Keep the manager and client stable between renders. Changing either,
`targetId`, or the query's `dax`, `defaultDax` or parameter bindings starts a
fresh load. Extra metadata on the query and its fields is ignored. Inline query
objects and `execute` callbacks are fine: the hook uses the latest committed
executor without reloading just because its identity changed. Unmounting
unsubscribes automatically.

```tsx
import { useFabricTarget } from "dax-interact/react";

function Trend() {
  const state = useFabricTarget(target);
  if (state.status === "loading") return <p>Loading...</p>;
  if (state.status === "error") return <p>{String(state.error)}</p>;
  return <>
    {state.rewrite.diagnostics.map((d, i) => <p key={i}>{d.message}</p>)}
    {state.status === "ready" && <TrendChart data={state.data} />}
  </>;
}
```

Neither React nor Interaction Manager is loaded by the base SDK.

## Cross-highlight results

Use `normalizeHighlightResult` in a highlight-capable Interaction Manager target loader after a successful rewrite. Pass the **applied** strategy, not the requested `auto`. The host executes the DAX and owns any cached baseline. Each table has `columns: [{ name, ...metadata }]` and positional `rows` with one cell per column. Use exact connector column names, including brackets when present.

```ts
import { normalizeHighlightResult } from "dax-interact";

// Inside the loader, after checking result.status !== "refused":
const { all, highlighted, matched } = normalizeHighlightResult({
  appliedStrategy: result.appliedStrategy,
  table: (await connector.executeQuery({ query: result.dax })).table,
  highlightTable: result.highlightDax === undefined ? undefined
    : (await connector.executeQuery({ query: result.highlightDax })).table,
  groupingKeys: ["Month", "ProductID"], // include hidden IDs, not just display labels
  measures: [
    { name: "Sales", paired: "__hl_Sales", highlight: "Sales", missing: null },
    { name: "Units", missing: 0 },
  ],
  cachedBaseline,     // { id, table } saved by the host
  expectedBaselineId, // independent ID for the baseline this load needs
});
return { all, highlighted }; // Interaction Manager target data; already aligned
```

`all` is the baseline without paired projections. `highlighted` has the same columns, metadata, row order and non-measure values, with mapped measures replaced. Return the pair directly, without a second `createHighlightData` pass. The adapter does not rescale or replace the baseline. `matched` is `null` when there is no highlight (`highlighted === all`); otherwise it has one boolean per baseline row. An active empty subset yields all `false`. Only absent groups use each measure's `missing` value (`null` by default or `0`); matched BLANKs (`null`) and numeric zeroes are preserved.

TypeScript infers table metadata such as `all.caption` and `highlighted.caption` from the baseline (`cachedBaseline.table` for `highlightOnly`, otherwise `table`), not from the subset.

- `singleQuery`: map every paired alias. By default `paired` prefixes the measure name with `__hl_` inside any connector brackets (`[Sales]` becomes `[__hl_Sales]`). Declared grouping keys and baseline measures can themselves start with `__hl_`. A paired row is present by default: all-BLANK measures alone cannot prove absence. If the host knows membership, supply `pairedPresence: boolean[]` in result order, or use a separate subset when membership matters.
- `dualQuery`: pass the `highlightDax` result as `highlightTable`. `highlightOnly`: `table` itself is the subset; supply a cached baseline with a nonempty `id` matching `expectedBaselineId`. Scope that ID to the query, model/data version, permissions, parameters, filters, sort and page, excluding the highlight. Do not use the rewrite's cursor `stateHash` as a baseline identity.
- Separate results use `highlight` (default `name`) for the subset measure column and match the full ordered `groupingKeys` tuple by value and type (strings, finite numbers, booleans and `null`). Use `[]` for a single-row KPI. Subset-only groups are ignored. Duplicate keys, ambiguous mappings, missing columns, malformed rows and stale identities throw errors.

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
