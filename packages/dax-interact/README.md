# dax-interact

ESM SDK for preparing, analyzing and rewriting interactive Fabric DAX. It does not execute visual queries. The core SDK does not require `@microsoft/fabric-interaction-manager`. The offline `/verification/fabric` entry and the packaged [Rayfin helper](skills/dax-interact/targets.mjs) import this optional peer (^1.5.0) at runtime.

## Rayfin agent skill

Point your project agent at [`node_modules/dax-interact/skills/dax-interact/SKILL.md`](skills/dax-interact/SKILL.md) for query setup, diagnostics and [filter and cross-highlight examples](skills/dax-interact/examples.md). Install the tested tarball with `npm install ./dax-interact.tgz` and use the app's Interaction Manager v1.5. No global skill installation is needed.

The package declares a `rayfinDocs` guide. To check discovery in the app, run `npx rayfin docs search dax-interact --no-cache --json` and look for `dax-interact:SKILL.md` and `dax-interact:examples.md`, not just keyword hits. **Rayfin CLI 2.1.0 searches a trusted catalog that excludes this package.** Use the direct links above. A host that has reviewed the package can verify the installed guide separately with `@microsoft/rayfin-docs` 2.1.0:

```js
import { DocsService } from "@microsoft/rayfin-docs";

const docs = new DocsService({
  cache: false,
  discover: { from: process.cwd(), candidates: ["dax-interact"], trust: name => name === "dax-interact" },
});
console.log(docs.searchDocs("dax-interact").map(hit => hit.id));
```

## Node CLI

The npm package includes the WASM engine. With Node 22.3 or newer, no Rust installation is needed:

```sh
npm install dax-interact
npx dax-interact check queries --schema schema.json --strict --json
npx dax-interact explain DAXR1002_UNKNOWN_REFERENCE
npx dax-interact rewrite query.dax --request request.json --config config.json --json
npx dax-interact bench query.dax --request request.json --iterations 1000
```

Exit codes are 0 for success, 1 for incompatibility, strict warnings or refusal, and 2 for usage or input errors. `bench` measures prepared rewrites after 50 warm-ups. Node timings include the WASM JSON bridge and result decoding, not file I/O or query execution.

Run [`npx dax-interact init`](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#initialize-a-project) at the project root to write `dax-interact.config.json` from local inputs. It lists queries, snapshots and Rayfin catalogs without assigning models or choosing highlight outputs. Existing settings are preserved unless you pass `--force`, which replaces the entire file.

For [project checks](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#project-configuration), set the schema or per-query model, then run `npx dax-interact check --json` from the root or a subdirectory. The package ships `dax-interact/dax-interact.config.schema.json` for editors. Build scripts can `import { resolveProject } from "dax-interact/build"` and call `await resolveProject(root)` to get the same file selection and settings.

Use `explain CODE --json` for the [diagnostic reference](https://github.com/savoy9/dax-interact/blob/main/docs/diagnostics.md) entry matching a diagnostic's `code`. A leftover `/*__FILTER_ARGUMENTS__*/` comment produces an informational notice, not a strict warning.

See the [changelog and compatibility policy](https://github.com/savoy9/dax-interact/blob/main/CHANGELOG.md) for the SDK, CLI and diagnostic codes.

The package includes dependency licenses and attributions in `dist/THIRD-PARTY-NOTICES.txt` and `dist/COPYRIGHT-library.html`.

Create `schema.json` offline from a complete Rayfin v3 catalog (`node:sqlite`, Node 22.13+) or four saved `INFO.VIEW` results. Set `--case-sensitive` to the actual model setting. Use `--output` for atomic replacement, or omit it to print JSON.

```sh
npx dax-interact schema import --catalog ".schema/models/DATASET_ID/model.sqlite" --case-sensitive false --output schema.json
npx dax-interact schema import --tables tables.json --columns columns.json --relationships relationships.json --measures measures.json --case-sensitive false --output schema.json
```

Refresh a stale cache separately with `npx fabric-app-semantic-model-tools query-schema --alias sales --refresh` (replace `sales` with the connector alias). Check that refresh succeeded before importing. See [schema import](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#import-a-model-schema) for the Rayfin export commands and required fields.

Run `npx dax-interact schema diff old.json new.json queries --json` to [compare model schemas](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#compare-model-schemas) against one file or a directory. Omit `--json` for text. Exit 1 means at least one query newly fails `check` or drops to a weaker tier. Add `--strict` to count warnings as failures.

## Browser, worker and Node setup

Import the SDK directly from a page, module worker or Node. Vite 6–8 require no plugin, public directory or special CORS credentials. Deploy the full build under the configured base. For unbundled ESM, keep the single `.wasm` file adjacent to the generated JavaScript.

See the [minimal Vite app](https://github.com/savoy9/dax-interact/tree/main/packages/dax-interact/test/vite) for a parameterized rewrite. The browser test uses an installed Google Chrome via `playwright-core` and runs the app in development and static preview at `/` and `/demo/`.

To build from source, install Rust stable, `rustup target add wasm32-unknown-unknown` and `cargo install wasm-bindgen-cli --version 0.2.130 --locked`. Run `npm ci`, `npm run build`, `npm run typecheck` and `npm test` in this package. The locked Cargo build generates the WASM module; wasm-bindgen generates its ESM glue and declarations before TypeScript compilation.

For native comparisons, run `cargo build --release --locked -p dax-interact-cli` at the workspace root and set `DAX_INTERACT_CLI` to the absolute path of `target/release/dax-interact` (`.exe` on Windows) before `npm test`. CI requires this path. The native CLI and the WASM bridge share the Rust core; the SDK also checks independent reference outputs.

If WebAssembly streaming fails on a static host, inspect the `.wasm` requests in the browser's Network panel. Check for HTTP 200 and `Content-Type: application/wasm`. A `text/html` response often means an SPA fallback returned `index.html` instead of the asset: check the deployment base and serve static files before the fallback. For `application/octet-stream`, configure the host's `.wasm` MIME mapping.

```ts
import { DaxClient, defineInteractiveQuery, fromFabric } from "dax-interact";

const client = new DaxClient({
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

`client.rewrite` accepts a DAX string or a query definition. With no active interactions, parameters, sort or cursor, a plain query bypasses WASM completely. For templates, the [Vite plugin](#configured-vite-imports) can generate `defaultDax` from the template and its settings. Don't maintain a second DAX string by hand. Never supply untrusted DAX. A bypass does not lint or produce a cursor hash.

`const prepared = await client.prepare(query)` returns a `PreparedQuery` with `analysis` and `metrics`. Reuse `await prepared.rewrite(request)` to force the engine path, including for the first page. Pass the returned `stateHash` with `startAt.values` for inclusive paging. A capped `TOPN` supports dynamic ordering but refuses a matching cursor; use an uncapped template for `START AT`.

`prepared.analysis` is a snapshot taken at preparation. If you prepare before background schema hydration finishes, the snapshot stays syntax-only even when a rewrite refreshes the internal plan. After hydration, prepare again for updated lineage and types, or use `client.analyzeQuery(query)` for the current analysis.

For `outputColumns`, use zero-based `ordinal`, not the potentially duplicated `name`. Check `outputColumnsComplete` before relying on positions. Only `lineage.kind === "direct"` with `lineage.source.kind === "column"` identifies a model column; derived dependencies and unknowns are not filter targets. Successful rewrites can include `addedOutputColumns` at their final ordinals. See [output identity and connector naming](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#prepared-output-columns).

Call `prepared.release()` when finished and `client.dispose()` on teardown. Each client owns its engine and keeps 256 active plans in LRU order. Repeated preparations share a plan but can be released independently. Live prepared queries retain their templates across eviction and schema changes and re-prepare lazily. Boot and schema waits can overlap, so the timing components need not sum to `totalMs`.

To explain a single rewrite, opt in on the request, not on the prepared query:

```ts
const { explanation } = await client.rewrite(query, { ...request, explain: true });
if (explanation) {
  console.log(explanation.summary);
  const resets = explanation.decisions.filter(d => d.code === "DAXR3010_FILTER_RESET");
}
```

Share **only `explanation`**, not the result, diagnostics or applied strategy. Decisions use stable `code` values and structural `role`s, with one-based `span.line` and `span.col` and a UTF-16 `length` in the original template. `binding.filter` marks a consumed parameter; `filter.evaluation`, `filter.reachable`, `filter.syntax`, `filter.intersect`, `filter.rank` and `filter.hint` identify actual placements. `output` distinguishes `dax` from `highlightDax`. Highlight choices carry `highlightMode`, including `DAXR3012_HIGHLIGHT_FALLBACK`. Read `reason` for guidance, not as a machine identifier. A reset is a possible context change, not a prediction of results. On refusal, earlier decisions describe attempted work only; `DAXR2004_AMBIGUOUS_FILTER_TARGET` explains how to disambiguate. A cold bypass has no planner decisions. Input errors before planning may have no explanation.

Required (`onEmpty: "error"`) bindings, unresolved placeholders in `defaultDax`, named query bindings, targets and expected output contracts always go through the engine. Invalid JSON at the WASM boundary returns `DAXR1004_INVALID_REQUEST`; `prepare` and `analyzeQuery` surface it as `DaxInputError` with the refusal in `error.result`. A failed schema refresh never caches a refusal.

For [interaction targets](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#interaction-targets), prepare the mapping once and send host-resolved effects by ID. A named table VAR addresses the entire table, not individual measures. A literal selector such as `{ discriminators: { Panel: "categories" } }` can select several projections in a supported packet. Omitted targets keep global filters. Put `highlights` and `highlightOutputs` together in each participating target. One `highlightMode` applies to the whole packet. Selecting a ranked body value requires safe pairing: a separate query could drop a displayed winner.

```ts
const cards = await client.prepare({
  dax: `DEFINE VAR SalesCards = ROW("Sales", [Sales], "Orders", [Orders]) EVALUATE SalesCards`,
  targets: { totals: [{ tableVar: "SalesCards" }] },
});
try {
  const result = await cards.rewrite({
    filters: [{ kind: "set", column: { table: "Dates", column: "Year" }, values: [2025] }],
    targets: { totals: { filters: [{ kind: "set", column: { table: "Geo", column: "Country" }, values: ["Canada"] }] } },
  });
  if (result.status === "refused") throw new Error(JSON.stringify(result.diagnostics));
  await connector.executeQuery({ query: result.dax });
} finally { cards.release(); }
```

`fromFabric(fields, selection)` also accepts a single `SemanticSelection`. Multiple selections in a contribution are ORed, predicates within a selection are ANDed, and separate sources intersect. Positive exact selections use identity keys and preserve tuple correlations. Other same-table alternatives use `anyOf`; an active empty Fabric set matches no rows, unlike a cleared source. Top N retains the incoming ranking scope and an ascending entity tie-breaker. Pass normalized model dates or timezone-free timestamps with up to millisecond precision. For active highlights, [supply the target's output selection](#cross-highlight-results) alongside the predicates returned by `fromFabric`.

The connector returns `{table}` with row objects, `{rows}` or `{columns: [{name}], rows: [...]}` for positional rows. Supply one cell per declared column, including on object rows, using `null` for allowed blanks. Return complete `INFO.VIEW` results or reject the request: the SDK cannot distinguish unmarked omissions from legitimate schema removals.

Shared loads and `refreshSchema()` require JSON-serializable results, nonempty `TABLES` and `COLUMNS`, and a nonblank `DataType` string on every column. Omit `status` or return `"success"` or HTTP `200`. Boolean flags, relationship cardinalities and filter direction may be omitted but not explicitly `null`. `SortByColumn` may be `null` or name another column in the same table. The SDK rejects reported truncation, inconsistent row counts, duplicates and missing column references before replacing a snapshot. Initial, non-shared `hydrateInBackground()` accepts best-effort metadata without column types unless a refresh joins it, in which case the same four requests receive full snapshot validation.

Four parallel `INFO.VIEW` requests share one promise; the default timeout is 10 seconds. An unavailable schema yields `DAXR3001_SCHEMA_UNAVAILABLE` on engine calls. Retry hydration or use `DaxClient.fromCachedSchema(json, options)` with a prior `client.exportSchemaJson()` result (null before success). Scope caches by model, permissions and schema version. Supply model `caseSensitive` and `collation` in client options when known.

`hydrateInBackground()` maps Fabric column types `Text`, `Integer` and `True/False` to `string`, `int64` and `boolean` in the exported schema. Existing types such as `Number`, `Date` and `Currency` stay distinct. Predicates, parameter bindings and cursors also recognize the original labels in older cached schemas.

### Sharing metadata across visuals

Create one `SharedSchemaProvider` per host session. Give clients the same non-empty opaque `scope` **only** for the same model, effective permission context (including tenant, identity and roles) and schema version. The host authenticates requests, enforces access and assigns these keys. Never use just a model ID or put credentials in a key. The SDK neither inspects the key nor authorizes access.

```ts
import { DaxClient, SharedSchemaProvider } from "dax-interact";

const provider = new SharedSchemaProvider(8);
const scope = host.schemaScope; // Host-issued key for this model, permission context and version.
const visual = () => new DaxClient({
  sharedSchema: { provider, scope },
  executeQuery: dax => connector.executeQuery({ query: dax }),
  onSchemaError: console.warn,
});
const chart = visual(), grid = visual();
await Promise.all([chart.analyzeQuery(chartDax), grid.analyzeQuery(gridDax)]); // Four views total.
await chart.refreshSchema(); // Explicit reload for this scope, not a permission switch.
chart.dispose();
grid.dispose();
provider.invalidate(scope);
```

Construction, `preload()` and eligible no-interaction rewrites never fetch metadata. With `sharedSchema`, the first engine operation or `hydrateInBackground()` loads the four views. Concurrent consumers join that load. The initiator supplies the connector, timeout and model settings, so keep them consistent within a scope. Clients without `executeQuery` can join an existing load or use a snapshot; trying to start a load reports a local configuration error without delaying peers. Only validated schema JSON is shared, never engines, prepared queries, analysis or query results. `schema` and `fromCachedSchema` are local alternatives, not ways to seed the provider.

The provider retains at most `maxEntries` successful snapshots in memory (default 16, least recently used first for eviction). `size` counts retained snapshots; active calls can finish with an evicted snapshot. `exportSchemaJson()` reads the retained snapshot without fetching and returns `null` on a miss. Disposing a client releases its plans and stops its waits, not the provider's load or other clients. No persistent storage or prefetch is involved.

`hydrateInBackground()` is a no-op with a cached schema, including without sharing. `refreshSchema()` explicitly reloads using `executeQuery`; reads continue using the last good schema during refresh and after failure. Refresh preserves a supplied schema's `caseSensitive` and `collation` settings unless the client options override them. Changed metadata causes live handles to re-prepare on next use, not mutation of `prepared.analysis`. Both hydration methods settle without throwing for metadata errors: set `onSchemaError` to receive failures once per waiting client per load. A retry started by an error callback is a separate load and can report its own error.

Without a snapshot the engine uses the normal unavailable-schema behavior. After a failed shared load, implicit reads skip retries for 30 seconds so an outage does not stall every interaction. This includes failed refreshes: reads use the last good snapshot while available, and eviction does not reset the cooldown. The provider remembers only the last `maxEntries` failed scopes' retry deadlines, separately from successful snapshots. Explicit hydration and refresh can retry immediately; other readers join a retry already in progress. Success, invalidation and clearing remove the corresponding cooldown.

`provider.invalidate(scope)` drops one snapshot; `provider.clear()` drops all. Each waiting client receives one `SchemaInvalidatedError` via `onSchemaError` for the invalidation, even when a read and refresh overlap. Engine calls proceed without that schema. Already dispatched host requests may finish but cannot publish their results or restart hydration. A later use can load again. On model, permission or version changes, dispose old clients, invalidate the old scope and construct new clients with a new key and connector. At sign-out dispose all clients and clear the session provider. Invalidation cannot revoke previously exported JSON, captured analyses or host-held results.

## Inspect rewrites during development

**Development only.** Installing `onInspect` exposes full query text, model names and selected values to your subscriber. Treat it like enabling full query logging. For timings alone, use `onMetrics` instead.

```ts
import { DaxClient, type RewriteInspection } from "dax-interact";

function showRewrite({ query, request, result }: RewriteInspection) {
  const output = document.querySelector("#rewrite-preview");
  if (!output) return;
  output.textContent = [
    `${result.status} (${result.metrics.totalMs.toFixed(1)} ms)`,
    query.dax, JSON.stringify(request), result.dax, result.highlightDax,
    result.explanation?.summary,
    ...result.diagnostics.map(d => `${d.code}: ${d.fixHint}`),
  ].filter(Boolean).join("\n");
}

const client = new DaxClient({ onInspect: showRewrite });
```

Each completed `client.rewrite` or `prepared.rewrite` produces one detached snapshot, including `degraded` and `refused` results. `query` is the original template (a string becomes `{ dax }`), `request` includes the supplied values, and `result` includes the applied strategy and any available planner explanation. The caller still gets an explanation only with `explain: true`. A cold bypass, including `defaultDax`, still skips WASM. Thrown errors do not produce events.

This reports rewrites, **not execution**. The client keeps no event history and does not log, persist or transmit snapshots. Subscriber mutations and errors do not affect the rewrite.

## Slicer option queries

`client.buildSlicerQuery(options, request?)` returns DAX, not rows. It requires a loaded schema and throws `DaxInputError` for missing or ambiguous fields, invalid options or a mismatched cursor.

```ts
const options = {
  field: { table: "Customers", column: "Account Name" },
  key: { table: "Customers", column: "Key" },
  nonEmptyMeasure: { table: "Invoices", name: "Invoice line count" },
  search: "West", includeBlank: false, pageSize: 50,
};
const page = await client.buildSlicerQuery(options, request);
// For a connector returning positional rows in query column order:
const { table: { rows } } = await connector.executeQuery({ query: page.dax });
if (rows.length === options.pageSize) {
  const after = { stateHash: page.stateHash, values: rows[rows.length - 1] };
  const next = await client.buildSlicerQuery({ ...options, after }, request);
}
```

**Cascading is authored per slicer.** Omit `request` for an independent list, pass the current request for all its global filters, or pass `{ filters: chosenFilters }` for a subset. Resolve any packet `targets` into the intended filter list first: a slicer has no target mapping and rejects request `targets`. Other request properties are ignored. Only intersecting, unbound predicates are supported. Predicates targeting just the display or key are omitted unless `includeSelf: true`; mixed tuples stay intact. The IR has no source IDs, so choose filters upstream to distinguish two slicers on the same field.

For a cascading `topN` predicate, column and measure references in the trusted `orderBy` expression must resolve unambiguously, including in nested `incomingFilters`.

Ordinary filters follow model relationships. A Region filter does not normally narrow Customers through a shared Invoices fact table. To show customers with matching invoices, supply a model `nonEmptyMeasure` that returns **BLANK** for no matching data. It is evaluated per option under the chosen filters; zero and false count as data. No relationship is reversed and no measure is inferred.

Options are distinct display values, or distinct display/key pairs with a different same-table `key`. Choose a key that identifies one option. To select one of two identical labels, use `{ kind: "set", column: options.field, groupOnKeys: [options.key], values: [selectedKey] }`. Blank displays are included by default; `includeBlank: false` excludes only BLANK, not `""`. Nonempty `search` matches a literal, case-insensitive substring of nonblank displays, including literal `*`, `?` and `~`.

Pages default to 100 rows. `cursorFields` lists the returned columns in ascending order: display `SortByColumn` if present, display, then key, without duplicates. Each sorts blanks first. For object rows, read the last row in that order and preserve `null` for BLANK. `after` is **exclusive** and applied before `TOPN`, unlike rewrite's inclusive `startAt`. Restart without `after` when inputs change. A short or empty page ends the list.

Cursor values must match the ordered column types. If the schema lacks a known type, supply a `dataType` hint on `field` or `key` (for example, `"date"` for ISO dates). For a separate backing sort column, supply its type in the schema. The SDK rejects missing entries and integers outside JavaScript's safe integer range because rounding can skip or repeat options. For `Currency`, it also rejects values whose magnitude exceeds `Number.MAX_SAFE_INTEGER / 10000` or that round to the same JavaScript number as an adjacent four-decimal value.

## Loading a Fabric target

Use Interaction Manager v1.5's resolved state, not compiled DAX filters. For example, with a host-supplied `execute` returning a promise:

```ts
import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { DaxClient } from "dax-interact";
import { registerFabricTarget } from "dax-interact/target";

const fields = { product: { table: "Product", column: "Name", dataType: "string" } } as const;
const manager = new InteractionManager({
  semanticModelId: "demo", fields,
  components: { products: { kind: "slicer" }, trend: {} },
  rules: [{ sourceId: "products", targetId: "trend", targetEffect: "filter" }],
});
const options = {
  manager, fields, targetId: "trend", client: new DaxClient(), execute,
  query: `EVALUATE SUMMARIZECOLUMNS('Date'[Month], "Sales", [Sales])`,
};
const unregister = registerFabricTarget({ ...options, onState: console.log });
// After initial load, select "Bike", change to "Helmet", then clear:
function select(value: string) {
  manager.replaceSourceSelection("products", [{ predicates: [
    { type: "set", fieldId: "product", values: [{ kind: "value", value }] },
  ] }]);
}
// Call select("Bike"), select("Helmet"), manager.clearSource("products") on UI events.
// Call unregister() when the target goes away.
```

Alternatively, with React 18+ use the same options **instead** of registering manually:

```tsx
import { useFabricTarget } from "dax-interact/react";

function Trend() {
  const state = useFabricTarget(options);
  if (state.status === "loading") return <p>Loading...</p>;
  if (state.status === "error") return <p>{String(state.error)}</p>;
  if (state.status === "refused") return <pre>{JSON.stringify(state.rewrite.diagnostics)}</pre>;
  return <Chart rows={state.data} diagnostics={state.rewrite.diagnostics} />;
}
```

Eligible initial loads and clears skip planning. Complex predicate defaults and sets whose fields cannot be matched exactly go through Core instead of executing `defaultDax` unchecked. Filter changes reuse one target-owned prepared query. Refusals and unsupported highlights never call the executor; degraded results retain diagnostics. Publish UI changes from state, not inside `execute`: newer interactions and cleanup suppress late results and errors but do not cancel a running host request.

Treat options as immutable. Unregister and register again for a new template or model (supply the new model's manager and client); the hook handles replacements automatically. Keep manager and client identities stable between renders. Cleanup releases only this registration, never the shared client. Neither the base import nor `/target` imports React or the manager at runtime.

## Offline page coverage

Run `npx dax-interact coverage page.json [--json]` with the optional
`@microsoft/fabric-interaction-manager` v1.5 peer installed. Export the host's
`{ configuration: manager.configuration }` as JSON. The checker replays synthetic
selections and checks active filter/highlight routes against prepared DAX and
model snapshots. Each selection table needs a path to the query (for highlights,
to each selected output), unless an explicit filter binding consumes the probe.
Insufficient structural evidence is `unchecked`. A pass confirms placement, not
that values change: use live verification to test numerical responsiveness.
See the [page format, discovery and CI exceptions](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#offline-page-coverage).

In the SDK, pass the same options you would give `registerFabricTarget` (no
registration or rendering needed). Only `targetId`, `query` and the client's
cached schema are read. Include `bindingId` to choose a named use. The object
keys below are query IDs, not component or binding IDs. To reuse a named
template across registrations, pass the same `InteractiveQuery` object and
model snapshot for each target.

Registrations are for offline binding discovery only. The checker can report
a highlight rewrite for a named use even though the `registerFabricTarget`
runtime loader accepts filters only. It does not call or validate that loader.

```ts
import { checkPageCoverage } from "dax-interact/coverage";

const report = await checkPageCoverage({ configuration: manager.configuration }, {
  registrations: { detail: gridOptions },
  queries: { "queries/chart.dax": { query: chartQuery, schema } },
});
if (report.failed) console.error(report.sources, report.rows);
```

`queries` accepts DAX strings or `InteractiveQuery` templates with a model
snapshot per query. The optional `registry` on the page associates arbitrary
query IDs with components. Neither path invokes a connector or hydrates a model.

## Offline verification plans

`dax-interact/verification` generates candidate interactions and maps supplied query results, without executing DAX or deciding equivalence. It needs no project loader, manager, browser, WASM or model. Declare the available fields and resolved effects, or use `createFabricVerification(configuration)` from `dax-interact/verification/fabric` with an Interaction Manager v1.5 configuration instead.

```ts
import { createVerificationPlan, expandVerificationPlan, assessMeaningfulness } from "dax-interact/verification";

const plan = createVerificationPlan({
  targets: ["trend", "detail"],
  sources: {
    region: { fields: ["Region"], sourceEffect: "filter", effects: { trend: "filter", detail: "none" } },
    bars: { fields: ["Type"], sourceEffect: "auto", effects: { trend: "highlight", detail: "filter" } },
  },
});
const pick = (fieldId: string, value: string) => ({
  predicates: [{ type: "set", fieldId, values: [{ kind: "value", value }] }],
} as const);
// Synthetic example. Supply reviewed selections separately; the planner never samples values.
const { coverage, getCase } = expandVerificationPlan(plan, {
  sources: {
    region: { first: pick("Region", "West"), second: pick("Region", "East") },
    bars: { first: pick("Type", "Bike"), second: pick("Type", "Helmet") },
  },
  scenarios: {
    "multiSelect:bars": { notApplicable: "The chart only supports single selection." },
    "select:region": { sources: { region: { first: {
      predicates: [{ type: "set", fieldId: "Region", values: [{ kind: "blank" }] }],
    } } } },
    "combine:bars:region": {
      sources: { region: { first: pick("Region", "North") } },
      assertions: [{ output: "sales", kind: "changed" }],
    },
  },
}, { strict: true });
const testCase = getCase("combine:bars:region");
const assessment = assessMeaningfulness(testCase.assertions, { sales: { changed: false } });
// invalidTestCase: this probe didn't exercise the expected change, not a regression.
```

Each case starts empty. Sorted source IDs (URI-encoded in scenario IDs) give stable `baseline`, `select`, `clear`, `switch` and `multiSelect` cases. Each step replaces the source's entire selection; `[]` clears it. Set `multiSelect: false` to omit that candidate. A selection can contain multiple predicates, e.g. a label and its identity keys. A `set` with `values: []` stays active and matches nothing. Override individual slots for known empty intersections; other slots still use the source defaults.

Omitted effects mean `none`. Sources with no fields or no enabled targets produce no cases. Sources sharing an enabled target get a pairwise `combine` case, except that two `auto` sources switch in both directions instead of coexisting. This is not exhaustive routing coverage. The Fabric adapter returns `{ plan, resolve }`: `resolve(getCase(id))` replays the steps in a fresh manager and returns its final `ResolvedTargetInteractions` by target, including filters, highlight and ranking scope. Use the same configuration for planning and replay. The manager validates selection semantics; no application listeners run.

`coverage` reports `covered` (probes supplied), `notCovered` (missing slots), or `notApplicable` (nonempty public reason required). Strict mode throws on gaps. Only covered cases can be retrieved. Optional `nonempty` and `changed` assertions use host-supplied `rowCount` and `changed` relative to the host's chosen reference. Outcomes are `notRequested`, `notObserved`, `satisfied` or `invalidTestCase`. None implies that two implementations agree.

Storage is caller-owned. Save `JSON.stringify(plan)` at any path and pass the parsed object back to `expandVerificationPlan`. Keep plans and logical mapping documents apart from reviewed probes and sensitive captures. For a split layout, store `{ version, interactions }` and `scenarios` separately and reassemble with `{ ...header, scenarios }`; a private bundle can instead contain `{ plan, probes }`. Don't serialize `getCase` results or resolved states into public reports: they contain selections. The plan and coverage contain IDs, effects, steps and any public exclusion reasons, not probe values or observed rows.

### Mapping physical queries to logical outputs

`createQueryPlans` takes one covered case and a resolver (for example, the Fabric adapter's `resolve`). Each side is either a complete declarative `QueryPlan` for that scenario or a sync/async generator returning `QueryRequest[]`. The resolver runs once; generators receive isolated copies of the same structured-cloneable state. Call the application's existing factory directly, including any legacy marker handling it already owns. An adapter using `client.rewrite` should reject refusals and return the actual generated requests, including separate highlight queries when applicable. No adapter receives result rows.

```ts
import { createQueryPlans, mapQueryResults, type QueryPlan } from "dax-interact/verification";

// A covered baseline; make a separate declaration for each resolved scenario.
const baseline: QueryPlan = {
  version: 1, scenarioId: "baseline",
  requests: [{
    id: "kpis",
    dax: 'EVALUATE UNION(ROW("KPI", "Sales", "Value", [Sales]), ROW("KPI", "Margin", "Value", [Margin]))',
    resultSets: [{ id: "main", mappings: ["Sales", "Margin"].map(output => ({
      output, where: { column: "KPI", equals: output }, columns: [{ from: "Value", as: "Amount" }],
    })) }],
  }],
};
const plans = await createQueryPlans(getCase("baseline"), resolve, {
  reference: baseline,
  candidate: state => ["Sales", "Margin"].map(output => ({
    id: output, dax: existingKpiFactory(output, state),
    resultSets: [{ id: "main", mappings: [{ output, columns: [{ from: "Value", as: "Amount" }] }] }],
  })),
});
const mapped = mapQueryResults(plans.reference, [{
  requestId: "kpis", resultSet: "main",
  table: {
    columns: [{ name: "KPI", type: "text" }, { name: "Value", type: "fixedDecimal" }],
    rows: [["Sales", "123.4000"], ["Margin", null]],
  },
}]);
// mapped.outputs.Margin: { columns: [{ name: "Amount", type: "fixedDecimal" }], rows: [[null]] }
```

Both resulting plans are JSON data. Use `validateQueryPlan` when loading one independently. **Keep query plans private:** generated DAX can embed probe values. A matching scenario ID checks association, not that a declaration or factory used the correct filters. Keep the resolved scenario provenance separately.

- Declare result sets in request order. Supply exactly one table per `(requestId, resultSet)` in any arrival order. Keep positional cells and descriptors even for empty or all-BLANK results. Use `null` for BLANK, exact strings for currency and strings or `bigint` for large whole numbers. Omit unknown types rather than guessing from values. In-memory results need not be JSON.
- Select columns by exact unique header or zero-based position, in desired order. Use `as` to give distinct logical names. `where` matches one discriminator by strict equality, without coercion. Multiple outputs may read the same row (for example, baseline and selected projections). Keep strategy-specific highlight alignment and missing-value policies in the declared highlight normalizer, not a mapping callback.
- To split a logical table across queries, repeat its output name with compatible ordered names and types. Partitions concatenate in plan order, preserving row order and duplicates. A physical row cannot enter the same output twice. No aggregation, calculations, arbitrary predicates or application-source parsing.
- Inspect `accounting` and `complete` before comparing. A third KPI or an unused column makes the mapping incomplete. Each result set can declare `excludeRows: [{ where: { column: "KPI", equals: "Retired" }, reason: "Retired KPI" }]` and `excludeColumns: [{ column: "Sort", reason: "Presentation only" }]`. Accounting reports discriminator positions, actual exclusions with reasons and unmapped positions, not values. Completeness alone is not a pass.

The [offline examples](https://github.com/savoy9/dax-interact/blob/main/packages/dax-interact/test/verification-mapping.test.mjs) exercise real Fabric and SDK query generation, fused versus independent KPIs, and split versus combined detail rows using synthetic observations only.

### Comparing logical outputs

Use `compareScenario` from `dax-interact/verification/comparison` with one coverage entry, the optional result of `assessMeaningfulness` for that probe, and both mapped results. Pass `{ status: "executionFailed" }` for a failed execution, never a fabricated empty table. The report separates `notCovered`, `notApplicable`, `invalidTestCase` and `executionFailed` from semantic verdicts. Unobserved assertions, missing evidence, a different scenario ID or incomplete mapping are `inconclusive`. Exclusion counts are reported by side; keep the physical accounting and exclusion reasons local.

```ts
import { compareScenario, type ComparisonPolicy } from "dax-interact/verification/comparison";
import type { MappedOutputs, ScenarioCoverage } from "dax-interact/verification";

const policy: ComparisonPolicy = {
  tolerance: { relTol: "1e-8" },
  outputs: {
    sales: {
      columns: [{ name: "Region", type: "text" }, { name: "Amount", type: "decimalNumber" }],
      keys: ["Region"],
      tolerances: { Amount: { absTol: "0.1" } },
    },
  },
};
function compare(coverage: ScenarioCoverage, reference: MappedOutputs, candidate: MappedOutputs) {
  const report = compareScenario({ coverage, reference, candidate }, policy);
  // JSON contains public IDs, counts and verdicts, not rows or probe values.
  // Inspect report.comparison.getCounterexample("sales") locally when comparison is present.
  return JSON.stringify(report);
}
```

For already complete results from the same covered case, use `compareLogicalOutputs(reference.outputs, candidate.outputs, policy)` directly. A `match` applies only to these observed outputs and policy, not other selections or live data. The comparator checks every named output and column, regardless of column order. The author's `columns` contract takes precedence over the approved reference schema. An unusable reference or missing type evidence, even on empty or all-BLANK columns, is `inconclusive`. A candidate mismatch is `different`; the report retains per-output verdicts even when another output is inconclusive. DAX, physical query counts and timings are not compared.

Rows are unordered multisets by default, including duplicates. Set `ordered: true` for positional comparison. Supply `keys` only for declared or proven unique identities. Keys are exact; duplicate reference keys invalidate the assumption, while new candidate duplicates are differences. Tolerant multiset matching is one-to-one, even when several rows fit the same window.

Use `null` for BLANK, not zero, `false` or `""`. Supply Whole Number as bigint, safe integer or exact integer text; use exact decimal text for fractional Fixed Decimal (up to four decimal places). Decimal Number accepts finite numbers or decimal text. Text and date/time representations compare as exact strings; booleans stay booleans. `numericCompatibility: ["Amount"]` explicitly permits numeric type changes for that column only. All numbers default to exact comparison. Suite tolerance applies to Decimal Number nonkeys; per-column tolerances replace it and can opt in other numeric nonkeys. Missing terms are zero: `abs(a-b) <= max(absTol, relTol * max(abs(a), abs(b)))`, evaluated in base ten without display rounding.

## Named query bindings

`InteractiveQuery` and `QueryConfig` accept the same `bindings` and optional `expectedOutputs` as an [exact project query](https://github.com/savoy9/dax-interact/blob/main/docs/reference.md#named-query-bindings). A binding names a use of prepared output, not an `@` parameter or routing rule. `componentIds` are optional associations, never inferred from binding IDs. No project or binding is required for filter-only use.

```ts
const query = defineInteractiveQuery({
  dax: `EVALUATE SUMMARIZECOLUMNS('Account'[Key], "Sales", [Net sales EUR], "Twice", 2 * [Net sales EUR])`,
  bindings: {
    amounts: { componentIds: ["summary"], groupingKeys: [{ name: "Key" }], highlightOutputs: [{ name: "Sales" }] },
    doubled: { groupingKeys: [{ ordinal: 0 }], highlightOutputs: [{ name: "Twice", missing: 0 }] },
  },
});
const prepared = await client.prepare(query);
const { groupingKeys, highlightOutputs } = query.bindings.doubled;
const result = await prepared.rewrite({ ...fromFabric(fields, state), highlightOutputs });
// Pass groupingKeys and highlightOutputs to normalizeHighlightResult after execution.
```

Preparation checks every binding. Use a zero-based integer ordinal from the prepared `analysis.outputColumns`. If the ordinal is unknown, omit it and supply a unique `name` instead of passing `ordinal: null`. Choose one binding explicitly per use; the SDK maps prepared key references through added columns when using `connectorMapping: "ordinal"`. For grouping keys, `name` or `ordinal` takes precedence over any `baseline` and `highlight` metadata. Use `{ baseline, highlight }` alone for an explicit connector mapping.

To pin the full ordered projection, review and save `analysis.outputColumns` as `expectedOutputs` only when `analysis.outputColumnsComplete` is `true`. A null ordinal is valid in incomplete analysis but not in a pinned snapshot. Compare the snapshot on subsequent preparations, not by regenerating it on each load. Inspect `analysis.diagnostics` for `DAXR2025_QUERY_BINDING`; incompatible plans refuse rewrites.

## Cross-highlight results

**Breaking change:** choose the outputs to recalculate on each active highlight, including an active empty Fabric set. `fromFabric` supplies predicates, not this choice. Clearing the highlight needs no selection.

```ts
const highlightOutputs = [{ name: "Sales" }, { name: "Units", missing: 0 }] as const;
const result = await prepared.rewrite({
  ...fromFabric(fields, state),
  highlightOutputs,
});
```

Use `prepared.analysis.outputColumns` names, not connector headers. Use `{ ordinal: 2 }` or `{ name: "Sales", ordinal: 2 }` to disambiguate duplicates by zero-based prepared position. Missing, empty, ambiguous, repeated, wildcard and unsupported selections are refused. `singleQuery` appends only the selected measures or recalculable expressions (including ratios). Read each `role: "highlight"` entry in `result.addedOutputColumns` for its generated `name`, final `ordinal` and original `baseline` identity. `dualQuery` and `highlightOnly` retain every original output. `auto` chooses the strategy; forcing unsafe pairing refuses rather than returning partial pairs.

Key-only and whole-table queries without a selectable calculation cannot highlight. Duplicate extension aliases are invalid DAX; ordinals do not make them valid. For incomplete shapes, use a unique published name, not a guessed position.

Use `normalizeHighlightResult` after a successful rewrite. Pass the same selection, the Prepared Query's analysis and the **applied** strategy, not the requested `auto`. Only `name` and `ordinal` go to the engine; `missing` and connector mappings are for normalization. The host executes the DAX and owns any cached baseline. Each table has `columns: [{ name, ...metadata }]` and positional `rows` with one cell per column.

```ts
import { normalizeHighlightResult } from "dax-interact";

// Inside the loader, after checking result.status !== "refused":
const { all, highlighted, matched, extraSubsetRows } = normalizeHighlightResult({
  analysis: prepared.analysis,
  highlightOutputs,
  appliedStrategy: result.appliedStrategy,
  addedOutputColumns: result.addedOutputColumns,
  table: (await connector.executeQuery({ query: result.dax })).table,
  highlightTable: result.highlightDax === undefined ? undefined
    : (await connector.executeQuery({ query: result.highlightDax })).table,
  cachedBaseline,     // { id, table } saved by the host
  expectedBaselineId, // independent ID for the baseline this load needs
});
return { all, highlighted }; // Interaction Manager target data; already aligned
```

`all` is the baseline without the actual `role: "highlight"` projections. `highlighted` has the same columns, metadata and row order. Only selected values change: unselected measures, authored `__hl_` columns and sort helpers retain their baseline values. Return the pair directly, without a second `createHighlightData` pass. TypeScript infers metadata from the baseline (`cachedBaseline.table` for `highlightOnly`, otherwise `table`).

For a fused result, first unpack the rows for one logical output, keeping the full column list. Use the actual `addedOutputColumns`: a `CROSSJOIN` can insert pairs between cards, and a `UNION` can reuse an alias across participating targets with different predicates. Pass `targetId` for pairs with `targetIds`.

Separate header/count rows from body rows even when both belong to `geo` and share the `Amount` column. Normalize the body with `targetId: "geo"` and `highlightOutputs: [{ name: "Amount" }]`. For the header, use `targetId: "geo", inactive: true` without `highlightOutputs` or `pairedPresence`. This also works for unaffected outputs in `dualQuery` and `highlightOnly`. Supply the usual tables, keys and cache identity. The SDK strips pairs, preserves the baseline count and returns `matched: null`; it never infers inactivity from a BLANK. For scoped pairs a target with no applicable pair is already inactive.

`matched` is `null` on a clear (`highlighted === all`). During an active highlight each baseline row has an entry: `true` for present, `false` for absent, `null` for unknown. **Only absent groups** use the selected output's `missing` replacement (`null` by default or `0`). Returned BLANKs and zeroes are preserved.

- `singleQuery`: the SDK matches each pair's `baseline` identity to the selection. Without independent `pairedPresence: boolean[]` in result order, **every** row has unknown membership (`null`) and keeps its paired values. Even a non-BLANK result such as `COALESCE([Sales], 0)` can come from an excluded group. Use a separate subset if you need membership and lack that evidence.
- `dualQuery`: pass the `highlightDax` result as `highlightTable`. `highlightOnly`: `table` itself is the subset; supply a cached baseline with a nonempty `id` matching `expectedBaselineId`. Scope that ID to the query, model/data version, permissions, parameters, filters, sort and page, excluding the highlight. Do not use the rewrite's cursor `stateHash` as a baseline identity.
- Separate results match the full grouping tuple by value and type (strings, safe integers, finite fractions, booleans and `null`). An active empty subset yields all `false`. Subset-only groups never extend the baseline; `extraSubsetRows` reports their zero-based subset indices.

**Keys and connector mappings**

- Unsafe integer grouping keys throw. For Int64 IDs outside JavaScript's safe integer range, have the connector return exact strings in both tables. Converting a rounded number to a string cannot recover the original ID.
- For keys identified as `Currency` by prepared outputs or rewrite-added grouping columns, both tables reject numbers whose four-decimal ticks exceed the safe integer range or collide with an adjacent tick. Return exact, consistently formatted strings in both tables for those keys. When a key's type is unknown or cannot be mapped, the connector is responsible for preserving precision.
- The SDK infers keys only when `analysis.groupingKeysComplete` is `true`. `outputColumnsComplete` alone proves column positions, not row identity. For example, `SELECTCOLUMNS` can drop a hidden ID even when each ranked result has just one row. Supply `groupingKeys` explicitly when identity is unproven. If the connector cannot return a stable identity, expose it in the query. Use `groupingKeys: []` only to assert a single-row KPI. Duplicate identities in either table throw.
- Inferred keys include authored grouping columns even when their role is `sortHelper`. Overrides must pair every proven `groupingKey` (including hidden IDs) and `rollupFlag` with its counterpart in the subset. Include original `sortHelper` outputs unless `isGroupingKey` is `false`.
- Pass `result.addedOutputColumns` even for separate queries. When `outputColumnsComplete` is `true`, both name and ordinal mapping require each table to contain exactly the prepared columns plus the reported additions. A width mismatch throws before matching rows, even with explicit keys.
- A `sortHelper` with a `table` in `addedOutputColumns` is a grouping column added by `SUMMARIZECOLUMNS`. The SDK includes it automatically for inferred keys and nonempty lists of prepared `{ name }` or `{ ordinal }` references. If any key uses a connector header, position or `{ baseline, highlight }` mapping, include the helper explicitly. For example, if the added helper's exact header is `Month Start`, use the string `"Month Start"` in a mixed list, not `{ name: "Month Start" }`. Its optional `dataType` comes from the backing model column when known. `Month Start` can distinguish subtotals when `Year Month` is BLANK. A `SELECTCOLUMNS` sort alias has no `table` or `dataType` and is not required as a key.
- The default matches unique headers such as `Sales`, `[Sales]` or `Item[ID]` for a qualified key. For reordered tables, use exact names or zero-based positions, e.g. `["Month", { baseline: 2, highlight: "ID" }]`. Ambiguous or missing proven keys throw; use ordinal mapping if a connector renames them but preserves order. On selected outputs, e.g. `{ ordinal: 2, baseline: 3, highlight: "Amount" }`, `highlight` addresses the paired alias or the separate subset value.
- For repeated headers on an order-preserving connector, set `connectorMapping: "ordinal"`. This requires complete analysis and the full rewritten width. The SDK translates prepared positions through **all** additions, including leading sort helpers, and uses final positions for pairs. Do not pre-shift `highlightOutputs`. Explicit connector mappings must agree with the final positions.

Calls without `analysis` retain the legacy `groupingKeys` and `measures` interface: unique headers, `paired` defaulting to a `__hl_` prefix inside connector brackets, and paired rows considered present unless `pairedPresence` says otherwise. Use the analysis-aware interface for selected outputs and unknown membership.

### Verify highlight strategies offline

Use `dax-interact/verification/highlights` for **one resolved interaction** and one prepared binding at a time. After unpacking scoped pairs, set `contract.targetId` to the logical target being compared. Supply observed tables with unique logical column names, Power BI semantic `type` descriptors and positional cells (`null` for BLANK). Keep grouping key representations consistent between each baseline and subset. Use the actual rewrite metadata and physical query counts, not the requested strategy.

```ts
import { compareHighlightOutputs } from "dax-interact/verification/highlights";

const contract = {
  analysis: prepared.analysis, groupingKeys, highlightOutputs, active: true, expectedBaselineId,
};
const reference = {
  appliedStrategy: paired.appliedStrategy, addedOutputColumns: paired.addedOutputColumns,
  table: pairedTable, pairedPresence, physicalQueryCount: 1,
};
const report = compareHighlightOutputs(contract, reference, {
  appliedStrategy: dual.appliedStrategy, addedOutputColumns: dual.addedOutputColumns,
  table: baseline, highlightTable: subset, physicalQueryCount: 2,
});
const replay = compareHighlightOutputs(contract, reference, {
  appliedStrategy: cached.appliedStrategy, addedOutputColumns: cached.addedOutputColumns,
  table: subset, cachedBaseline, physicalQueryCount: 1,
});
```

The `baseline` and `highlighted` outputs use the same exact grouping keys and logical comparison policy. The optional fourth argument accepts `columns`, `ordered`, `tolerance`, `tolerances` and `numericCompatibility`. The highlighted table retains unselected baseline values but uses the observed selected columns' types. `membership` compares independent presence evidence by key. Set `active: false` for a clear (no applied highlight mode), not for an empty active subset.

`active` describes the whole packet. To verify the unpacked `geo` header during a body highlight, use an `InactiveHighlightContract` with `active: true, inactive: true, targetId: "geo"`, the analysis and header keys, but no `highlightOutputs` or `pairedPresence`. This compares the baseline count across strategies without requiring membership evidence. Malformed observed `targetIds` yield `missingPairs`, not a match.

Missing paired presence or subset-only groups prevent a match. If a paired BLANK could instead be an absent group with a zero replacement, that difference is inconclusive. Independent baseline or selected-value differences still count. Malformed rows, incomplete pair descriptors and a missing or mismatched cache identity are inconclusive. A duplicate reference identity is inconclusive, while a new candidate duplicate is a difference. A refresh difference alone does not invalidate compatible evidence. Physical counts are reported separately. Keep `highlightEvidence(contract, observation)` and `report.getCounterexample("highlighted")` local: they expose values. Serializing the report omits the rows. No queries are run and no cache keys are generated.

## Suggest bindings at authoring time

Use `client.suggestBindings(query)` or `suggestBindings(query, client)` with a DAX string or query definition. For example, with a client whose schema includes `Item[Color]`:

```ts
const dax = "EVALUATE TREATAS(@Colors, 'Item'[Color])";
const { suggestions, diagnostics } = await client.suggestBindings(dax);
// Show the author the proposed binding, evidence, reason, spans and diagnostics.
const colors = suggestions.find(s => s.name === "Colors");
if (colors && authorApproved(colors)) {
  const query = { dax, parameters: { Colors: colors.binding } };
  await client.prepare(query);
}
```

`authorApproved` is your application's review step. Suggestions never register bindings or choose defaults, empty-selection behavior, replacement or scope. `filterValues` requires a direct single-column `TREATAS` constructor; `scalar` requires a direct comparison with a qualified column on either side. Spans refer to the original placeholders (one-based line/column, UTF-16 length). `schemaConfirmed` includes a known `column.dataType`; `syntaxOnly` omits it when the schema or type is unavailable. Missing or ambiguous columns and unsupported positions get no suggestion. Conflicting references or configuration yield diagnostics, never an override.

## Host verification and local replay (Node)

`dax-interact/verification/replay` calls your host runner, not a built-in connector.
For live A/B, opt in from an authorized development host with two plans built
from the same covered case. Use Rayfin's existing REST runner and authentication;
neither Daxwright nor a profiler is required. `execute` below is your adapter,
not a new SDK or REST API:

```ts
import { runVerification, compareEvidence, saveBaseline, loadBaseline } from "dax-interact/verification/replay";
import type { VerificationRun } from "dax-interact/verification/replay";

const runner: VerificationRun["runner"] = async (request, scope) => {
  // Reject engine errors even inside a successful HTTP response.
  const result = await execute(request.dax, scope);
  return { resultSets: result.tables, complete: result.complete, clientElapsedMs: result.clientElapsedMs };
};
// interaction: resolved JSON state including probes, or a stable content ID, not just a scenario name.
// scope: opaque model, effectiveIdentity and securityContext strings, plus optional dataVersion.
const common = { runner, interaction, scope };
const reference = await runVerification({ ...common, plan: referencePlan });
const candidate = await runVerification({ ...common, plan: candidatePlan });
console.log(compareEvidence(reference, candidate, { policy }).summary);

// Optional: only after independent approval, into a fresh private directory.
await saveBaseline(".dax-verification/closed-period", reference, { approval: "approved", policy });
const saved = await loadBaseline(".dax-verification/closed-period");
console.log(compareEvidence(saved, candidate).summary);
```

Return one complete `LogicalTable` per declared result set in order, with typed
columns even for empty results, positional cells and `null` for BLANK. Preserve
exact integers and currency at the REST boundary; don't pass lossy JSON numbers.
Throw on errors; set `complete: false` for truncation. Each runner call counts
as one physical query, including a failed attempt. Reported client elapsed is
the sum of supplied request times or `null` if unavailable, never server time.

Only persistence needs the optional `apache-arrow@^21.2.0` peer. Use
`approval: "synthetic"` for fabricated fixtures. Each directory contains a
versioned JSON manifest (scope, capture time, interaction, mappings, accounting,
completeness, policy and checksums) and one Arrow IPC file per normalized output.
Semantic types are field metadata; Whole Number uses Int64, Boolean uses Bool,
and exact decimal and temporal spellings use UTF-8. Whole Number and Fixed Decimal
must fit signed 64-bit storage (scaled by 10,000 for currency). Use a logical alias
for a column name beginning with U+FEFF; text cells preserve it. No DAX or physical rows are
required for replay. Keep the directory private; it contains sensitive values
and gets its own `.gitignore`. Share only `.summary`, never `getLocal()` results.

`compareEvidence` uses the supplied policy or the saved reference policy. Its
`summary.exclusions` reports row and column counts per side (`null` for unavailable
evidence); exclusion reasons and physical positions stay local. Different
physical plans are fine. Missing evidence, unsupported formats, changed scenario,
interaction or requested output names are inconclusive. To accept known scope
differences explicitly, pass e.g. `{ acknowledge: ["model"] }`; identity and
security context still have to match. `freshness` compares declared data versions
(`same`, `different` or `unknown`) independently of the verdict. Age and refresh
alone neither invalidate a match nor establish why data changed. Evaluate probe
assertions and coverage separately. The offline replay tests use synthetic host
responses only; they do not establish live parity.

## Dev and build checks

### Configured Vite imports

Configured `?interact` imports require **Vite 6 or newer** because the plugin uses Vite's `hotUpdate` hook. [Loading the SDK and WASM directly](#browser-worker-and-node-setup) requires neither Vite nor the plugin.

Use `plugins: [daxPlugin()]` in your Vite config, importing `daxPlugin` from `dax-interact/build`. It finds the nearest `dax-interact.config.json` starting at the Vite root. Like `dax-interact check`, it checks **all** selected queries, even those not imported. Project paths are relative to the config. Explicit `daxPlugin({ schema, strict, configs })` options win; paths in these options are relative to the Vite root. Each `configs` entry replaces the whole configuration for that file.

```ts
import query, { type Parameters } from "./queries/top.dax?interact";
import source from "./queries/top.dax?raw"; // still just text

const parameters: Parameters = { TopCount: 20 };
const result = await client.rewrite(query, { parameters });
```

The default export is an `InteractiveQuery` with the original `dax`, configured parameters, named bindings and expected outputs. The plugin runs a prepared rewrite with no interaction and includes `defaultDax` only for an `ok` result eligible for the SDK's fast path. Missing required values, degraded rewrites, named bindings and checked output contracts use normal preparation. Model snapshots are build inputs, not bundled schemas; supply the model to your runtime client as usual. Imports reject unsafe JavaScript integers and JSON numbers that overflow, underflow to zero or lose decimal precision on a JavaScript round trip.

Start Vite or run a build before type-checking and include `dax-interact.generated.d.ts` from the Vite root in your TypeScript project. This disposable file describes the imports and `Parameters`. For a known parameterless query, `Parameters` accepts `{}` but rejects supplied keys. Known model types take precedence over field hints. Date and datetime inputs accept ISO strings or numeric serials, even without a default. Inferred types include configured defaults, but a default alone does not narrow an untyped scalar. Duplicate basenames use the general SDK types. For basenames containing a literal `*`, the generator adds a general fallback for each extension spelling (such as `*.dax?interact` or `*.DAX?interact`) after the specific declarations. There are no generated result-row types.

On POSIX the Vite plugin can import `Upper*.DAX?interact` with an explicit matching include such as `**/*.DAX`. Patterns remain case-sensitive: the default `**/*.dax` does not select it. CLI directory discovery and `resolveProject` still inventory only lowercase `.dax` files on POSIX.

Optional parameters accept `null` to clear the input. A scalar with `onEmpty: "elide"` requires an explicit value even if it has a default. `filterValues` accepts included set predicates or value lists. A `filterSlot` or `filterTable` without bound fields needs a predicate for nonempty input. For all three filter bindings, single-column lists accept scalar cells and singleton rows. Multi-column rows must match the configured width, but predicates can reorder columns. `onEmpty: "error"` requires at least one row in a list or set, and `mode: "replace"` requires a nonempty configured default. Unused bindings remain in the query configuration but are not valid rewrite inputs.

When the only bound parameter is a `filterValues` input, the plugin also checks Core's empty rewrite. For example, `EVALUATE TREATAS(@Ids, 'T'[Id])` without a default requires nonempty `Ids`: Core cannot remove the entire result. The same `TREATAS` in a removable filter argument can stay optional. With multiple bound parameters, the plugin does not guess which one caused an elision refusal.

In development, edits to DAX, config or model snapshots refresh the imports. With `server.hmr: false` and file watching enabled, reload the page manually to see the changes. Because Vite skips `node_modules` by default, the plugin polls only selected inputs there, unless you disable watching or set custom `server.watch.ignored` rules. If removing a polled query or model makes the project invalid, imports report the error instead of serving stale results. Restoring the file triggers another check without a restart.

With file watching enabled, new queries matching project include patterns refresh imports and declarations. If an external include directory exists but is empty when Vite starts, adding the first matching query clears the CLI's no-match diagnostic automatically. If the directory itself was **missing at startup**, create it and add the query, then restart Vite or edit `dax-interact.config.json` to trigger a new scan.

#### Sibling queries in development

Client and SSR `?interact` imports follow the same Vite `server.fs` policy. It must allow both the selected path and its real target. By default, direct requests outside the workspace are restricted. Vite can allow files imported by app code, so a working relative import does not imply that a direct request will work.

For example, let `app/` be the Vite root and `queries/` its sibling, with `"include": ["queries/*.dax"]` in their parent's `dax-interact.config.json`. To import `../queries/count.dax?interact` from `app/entry.js`, explicitly allow the query directory, not the entire parent. Setting `server.fs.allow` replaces Vite's automatic workspace detection, so keep the workspace in the list:

```ts
// app/vite.config.ts
import { fileURLToPath } from "node:url";
import { defineConfig, searchForWorkspaceRoot } from "vite";
import { daxPlugin } from "dax-interact/build";

const root = fileURLToPath(new URL(".", import.meta.url));
const queries = fileURLToPath(new URL("../queries/", import.meta.url));

export default defineConfig({
  root,
  plugins: [daxPlugin()],
  server: { fs: { allow: [searchForWorkspaceRoot(root), queries] } },
});
```

Denied queries are still checked, but their dev declarations use general SDK types without literal settings. If a denied query fails validation, the overlay directs you to run `dax-interact check` locally. Allowed diagnostics retain their details and one-based columns, as in the CLI. Correct any errors shown in the Vite overlay to resume. Production builds fail on incompatible queries or strict warnings.

### Explicit file checks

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
