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

If a backend serves your page from another origin, configure Vite with `server: { cors: { origin: ["https://app.example"], credentials: true } }`, replacing the example with your trusted page origin. The .NET loader requests `blazor.boot.json` with credentials, so a wildcard origin or `cors: true` alone won't work. The plugin uses Vite's policy without widening it.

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

### Sharing lazy Model Schema hydration

Create one `SharedSchemaProvider` per host session. Bind each visual's client to an opaque, nonempty scope supplied by the host. **The scope must distinguish the model, effective authorization context and schema version.** A model ID alone is unsafe. Use a non-secret identifier, never a credential. The SDK compares scopes exactly; it does not authenticate users or authorize model access.

```ts
import { DaxClient, SharedSchemaProvider } from "dax-interact";

const provider = new SharedSchemaProvider(8); // maximum retained scopes; default 16
const scope = host.schemaScope; // issued for this model, permission context and version
const options = {
  sharedSchema: { provider, scope },
  executeQuery: (dax: string) => connector.executeQuery({ query: dax }),
  onSchemaError: console.warn,
};
const chart = new DaxClient(options);
const card = new DaxClient(options);
await Promise.all([chart.prepare(chartQuery), card.prepare(cardQuery)]); // four requests total

provider.invalidate(scope); // next use refreshes both clients' plans, preserving explicit handles
chart.dispose();
card.dispose();
provider.clear(); // sign-out: discard all scopes, including pending loads
```

Only `prepare`, `analyzeQuery`, engine-backed `rewrite` or explicit `hydrateInBackground()` request metadata. Construction, `preload()` and no-interaction bypasses do not. Without `sharedSchema`, hydration remains explicit and per client. With a connector, `hydrateInBackground()` refreshes even a cached snapshot. Interactions use the last good snapshot during refresh and rebuild affected plans on next use after a change. A failed refresh reports `onSchemaError` and keeps the snapshot. Use `schema` or `fromCachedSchema` separately, not together with `sharedSchema`. Treat an exported snapshot as scoped metadata too; the host owns any copies.

Within one provider and scope, the first caller supplies the connector, `runtimeUrl`, timeout (default 10 seconds), case sensitivity and collation for the whole flight. Use equivalent settings and a connector bound to that scope on every client. Other scopes load independently. A failed or timed-out attempt notifies each waiting client's `onSchemaError`, leaves syntax-only rewrites `degraded` with `DAXR3001_SCHEMA_UNAVAILABLE`, and retries on the next use. No failure is cached.

The provider retains successful snapshots in memory only, in least-recently-used order. In-flight requests and snapshots in active engine calls are allowed to finish outside the retention limit. Eviction or invalidation drops the snapshot and dependent plans. Invalidation stops further dispatch and ignores late results but cannot cancel requests already sent. Waiting engine calls join a replacement for the same scope if available. Otherwise each waiting client, including explicit `hydrateInBackground()` callers, receives one `onSchemaError` notification. Engine calls continue without a schema rather than restarting the discarded load. Dispose clients on teardown to release handles and detach from the provider. Disposing one visual does not cancel shared work or clear the cache.

For a model, permission or version switch, dispose the old visual clients and create new ones with the new scope and connector. Invalidate the old scope when it is no longer valid. On sign-out, dispose all clients and clear the provider before changing credentials. Do not reuse old clients or exported metadata across contexts. The provider never caches query results.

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
