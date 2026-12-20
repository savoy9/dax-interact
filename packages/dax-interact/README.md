# dax-interact

ESM SDK for preparing, analyzing and rewriting interactive Fabric DAX. It does not execute visual queries. The adapter targets the optional `@microsoft/fabric-interaction-manager` ^1.5.0 peer without importing it at runtime.

## Browser setup

### Vite

Add the runtime plugin to `vite.config.ts` with Vite 6, 7 or 8. Vite is an optional peer: Node and manual hosting do not require it. The runtime plugin is independent of the `daxPlugin` query checks below.

```ts
import { defineConfig } from "vite";
import { daxRuntime } from "dax-interact/vite";

export default defineConfig({
  base: "/demo/", // Omit for a site served at /.
  plugins: [daxRuntime()],
});
```

Use `new DaxClient()` or the exported `preload()` without a `runtimeUrl` or a `public` directory. In development the plugin serves the installed SDK's runtime. `vite build` emits one content-versioned `_framework` tree with the original loader, boot metadata and referenced assets. Deploy the entire output under the configured `base`, not under each client-side route. After upgrading the SDK, restart the dev server and rebuild for production. If the plugin reports missing or mismatched files, reinstall `dax-interact` or rebuild the local SDK with `npm run build`.

See the [minimal Vite app](test/vite) for a parameterized rewrite. The browser test uses an installed Google Chrome via `playwright-core` and runs the app in development and static preview at `/` and `/demo/`.

### Manual hosting and other environments

Unbundled ESM and Node use the adjacent `dist/_framework` by default. To host the runtime yourself, copy that entire directory intact and pass an absolute `runtimeUrl` pointing to `dotnet.js`. An explicit URL takes precedence even with the Vite plugin enabled.

If WebAssembly streaming fails on a static host, inspect the `.wasm` requests in the browser's Network panel. Check for HTTP 200 and `Content-Type: application/wasm`. A `text/html` response often means an SPA fallback returned `index.html` instead of the asset: check the deployment base and serve static files before the fallback. For `application/octet-stream`, configure the host's `.wasm` MIME mapping.

```ts
import { DaxClient, defineInteractiveQuery, fromFabric } from "dax-interact";

const client = new DaxClient({
  // Manual hosting only: runtimeUrl: new URL("/dax/_framework/dotnet.js", location.origin).href,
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
