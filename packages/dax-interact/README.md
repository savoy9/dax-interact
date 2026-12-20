# dax-interact

ESM SDK for preparing, analyzing and rewriting interactive Fabric DAX. It does not execute visual queries. The adapter accepts `@microsoft/fabric-interaction-manager` 1.5.0 types without importing the manager at runtime.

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

`prepare(query)` returns `{handle, analysis, metrics}`. Reuse `rewrite(handle, request)` to force the engine path, including for the first page. Pass the returned `stateHash` with `startAt.values` for inclusive paging. A capped `TOPN` supports dynamic ordering but refuses a matching cursor; use an uncapped template for `START AT`. Release registrations with `client.release(handle)` or `client.dispose()` on teardown. The client retains the latest 256 registrations; a successful hydration refreshes syntax-only plans lazily. Boot and schema waits can overlap, so the timing components need not sum to `totalMs`.

`fromFabric(fields, selection)` also accepts a single `SemanticSelection`. Multiple selections in a contribution are ORed, predicates within a selection are ANDed, and separate sources intersect. Positive exact selections use identity keys and preserve tuple correlations. Other same-table alternatives use `anyOf`; an active empty Fabric set matches no rows, unlike a cleared source. Top N retains the incoming ranking scope and an ascending entity tie-breaker. Pass normalized model dates or timezone-free timestamps with up to millisecond precision. `singleQuery` emits paired `__hl_` measures; for `dualQuery` execute `highlightDax` separately.

The connector returns `{table}` with row objects, `{rows}` or `{columns: [{name}], rows: [...]}` for positional rows. Four parallel `INFO.VIEW` requests share one promise; the default timeout is 10 seconds. An unavailable schema yields `DAXR3001_SCHEMA_UNAVAILABLE` on engine calls. Retry hydration or use `DaxClient.fromCachedSchema(json, options)` with a prior `client.exportSchemaJson()` result (null before success). Scope caches by model, permissions and schema version. Supply model `caseSensitive` and `collation` in client options when known.

## Dev and build checks

Use `analyzeQuery(query, client)` or `checkQueries({name: query}, client)` for in-memory diagnostics. The Node-only helper throws on incompatible files and, in strict mode, warnings. It accepts a `cli` executable path instead of loading WASM.

```ts
import { checkFiles } from "dax-interact/build";

export default {
  plugins: [{
    name: "check-dax",
    async buildStart() {
      await checkFiles(["src/queries/sales.dax"], { schema: "model-schema.json", strict: true });
    },
  }],
};
```
