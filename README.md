# dax-interact

`DaxInteract.Core` rewrites a single DAX `EVALUATE` for interactive Fabric / Rayfin visuals. It does not execute queries. `dax-interact` runs the same analyzer and rewriter from the command line.

## Quick start (PowerShell, .NET 9 SDK)

```powershell
dotnet build -c Release
dotnet test -c Release
$f = 'tests\DaxInteract.Tests\Fixtures'
$cli = 'src\DaxInteract.Cli\bin\Release\net9.0\dax-interact.exe'
& $cli check $f --schema "$f\schema.json" --json
& $cli rewrite "$f\invoice-lines.dax" --request "$f\sort.json" --schema "$f\schema.json" --json
& $cli bench "$f\04-round-2.dax" --request "$f\request.json" --schema "$f\schema.json" --iterations 1000
```

`check` accepts a file or recursive directory. `--strict` fails on warnings as well as incompatibility. All commands accept `--schema file.json`; `--config file.json` requires a single query file. Exit codes: 0 success, 1 incompatible/strict warning/refusal, 2 usage or input error. `bench` reports cold preparation and wall-clock warm p50/p95/mean in milliseconds after 50 warm-ups, including generated-query syntax validation but excluding file I/O, JSON and server execution.

The local feed in `NuGet.Config` contains the unmodified MIT-licensed [Semanticus.Dax 0.15.0 release](https://github.com/tenfingerseddy/dax-parser/releases/tag/v0.15.0) by Kane Snyder and its SHA256SUMS; other packages resolve from your configured NuGet sources (`nuget.org` by default). Core targets net8.0 with AOT and trim analyzers. Publishing the net9.0 CLI with `dotnet publish src\DaxInteract.Cli -c Release -r win-x64 -p:PublishAot=true` requires the Visual Studio C++ desktop workload.

## Browser WASM and TypeScript

See the [ESM package guide](packages/dax-interact/README.md) for Vite packaging, manual deployment, Fabric integration, schema hydration and build checks. Build the solution in Release first to include CLI parity in the Node tests. The Vite browser test uses locally installed Google Chrome. The .NET 9 WebAssembly SDK restores the browser runtime from NuGet; the managed assemblies are fully trimmed, without native relinking or AOT. No global `wasm-tools` installation is needed.

The [SpaceParts agent-wiring benchmark](benchmarks/agent-wiring-eval/README.md) exercises marker splicing and AST rewriting in isolated Vite apps without Fabric credentials.

```powershell
Set-Location packages\dax-interact
npm install
npm run typecheck
npm run build
npm test
npm run bench
```

On Windows with Node 22.24.0 and SDK 9.0.321, a local-file cold `preload()` took 139.0 ms, excluding network transfer and first query preparation. The runtime and managed assets totaled 5,337,092 bytes raw, 2,079,386 gzip and 1,705,720 Brotli (compressed per file). After 200 warm-ups on a separate query, each fixture ran a first block of 100 prepared cross-filter calls, then six blocks of 100 with rotating fixture order. Wall-clock p95s include JS/JSON interop and output validation:

| SpaceParts fixture | First block p95 (ms) | Steady p95 (ms) |
| --- | ---: | ---: |
| 02-pbi-style | 4.927 | 2.093 |
| 03-round-1 | 2.478 | 1.351 |
| 04-round-2 | 2.418 | 1.347 |
| invoice-kpis | 1.165 | 0.728 |
| invoice-lines | 2.425 | 1.562 |
| nonvisual-grain | 2.107 | 1.675 |

The steady-state 2 ms target was missed on `02-pbi-style`. These are measurements, not guarantees; run the benchmark on your target hardware.

## Integration

```csharp
var registry = new PreparedQueryRegistry(maxEntries: 256); // Default; oldest registration evicted first.
var prepared = registry.PrepareQuery(dax, config, schema);
var result = registry.RewritePrepared(prepared.Handle, interaction);
// Reuse this handle for subsequent interactions; never execute a refused result.
registry.Release(prepared.Handle);
```

Use `DaxInteract.Core` and `JsonSerializer.Deserialize(json, DaxJsonContext.Default.InteractionRequest)`. Supply config at preparation, not on each handle reuse. Treat prepared metadata and configuration as immutable. `DaxRewriter.Rewrite(dax, request, schema)` accepts embedded `config` for one-shot calls. `ModelSchema.FromInfoViews` takes four JSON arrays of row objects (tables, columns, relationships, measures), optionally wrapped in `table`/`rows`. Bracketed field names are accepted. Supply the model's `caseSensitive` flag explicitly; default is false. Without schema, analysis is syntax-only and successful rewrites report `degraded`.

Use `interaction with { Explain = true }` to collect placement, binding, reset and highlight decisions for one rewrite. Share only `result.Explanation` (`Decisions` or the human-readable `Summary`), not the surrounding result, which can contain DAX and identifiers. See the [SDK example and decision fields](packages/dax-interact/README.md#browser-setup). Tracing is off by default.

### Request example

```json
{
  "filters": [
    {"kind":"set","column":{"table":"Account","column":"Account Type"},"values":["Key Account"]},
    {"kind":"range","column":{"table":"Invoices","column":"Net Invoice Value"},"lower":100,"includeLower":false}
  ],
  "highlights": [
    {"kind":"text","column":{"table":"Products","column":"Product Name"},"operator":"startsWith","value":"A"}
  ],
  "highlightMode":"auto",
  "baselineCached":false
}
```

- A field is `{"table":"T","column":"C"}`. `set` supports `operator` `in` (default), `notIn` or `tupleSet` (`columns` and row arrays in `values`); `groupOnKeys` supplies replacement fields for key-valued input. Empty sets clear selections. `range` accepts `lower`/`upper`, `includeLower`/`includeUpper` (default true); date columns use ISO `yyyy-MM-dd` or `yyyy-MM-ddTHH:mm:ss`. `blank` uses `isBlank`/`isNotBlank`; `text` uses `equals`/`contains`/`startsWith`, `value` and optional `caseSensitive`; `datePart` takes `part` (year, quarter, month, day, weekday, hour, minute, second) and numeric `value`.
- `topN` uses positive `count`, `direction` (`asc`/`desc`), same-table `rankingFields`, a **trusted DAX expression** in `orderBy` (e.g. `[Net sales EUR]`) and optional scoped `incomingFilters`. Ranking clears ambient filters before applying the incoming selection, including restrictions on the candidate keys. Never let untrusted clients author DAX or provide arbitrary model metadata. This library is not an authorization boundary.
- `mode` defaults to `keepFilters`. `nonVisual` targets `SUMMARIZECOLUMNS` grouping, not measure values. `replace` requires an explicit binding with a default. `-- @dax-interact: filter-target` or `-- @dax-interact: ignore-filters` immediately before a table expression or VAR overrides automatic placement. Prefer a bound slot for ambiguous unions.
- A result `FILTER` that checks `NOT ISBLANK([alias])` over a single-key `CALCULATETABLE(SUMMARIZECOLUMNS(...), ...)` can receive filters before aggregation. For `SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY()), "Day", 'T'[D])`, interactions on `'T'[D]` intersect the enumerated keys directly, so `ALL` cannot clear them. Ambiguous inputs and interactions on a different enumeration column are refused.
- For automatic placement in `GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))`, `G` must resolve to one `SUMMARIZECOLUMNS` variable. Filters apply inside that summary before `G` is materialized, so filtering a finer key such as `'T'[K]` can change `N` even though the output omits `K`. Ambiguous inputs are refused. An explicit `filter-target` on `GROUPBY` instead applies filter context around that expression; it does not refilter a previously materialized variable.
- `singleQuery` requires schema and adds `__hl_` projections using the same parameter substitutions and elisions as the baseline. It uses `IGNORE` in `SUMMARIZECOLUMNS` so highlights cannot keep otherwise blank rows. Precomputed measures and inherited measure columns (including those passed through by `ADDCOLUMNS` or joins) prevent pairing; fixed `TREATAS` and `FILTER(ALL(...), ...)` variables used only as filters do not. `highlightOnly` returns the subset in `dax`; `dualQuery` also returns `highlightDax` alongside the baseline. `auto` prefers paired measures for ranked or uncached queries, otherwise a cached-baseline subset; unsupported pairing falls back with a warning.
- `orderBy` takes keys with `alias` or `column` and optional `direction`. Include a unique tie-breaker. Aligned secondary keys are retained on ranked queries. For uncapped queries pass the returned `stateHash` with ordered values as `startAt: {"values":[100,42],"stateHash":"..."}`. A changed query (including either half of a dual query) drops the cursor. `START AT` is inclusive. Matching cursors on capped queries are refused (`DAXR2032_CAPPED_CURSOR`): an outer cursor cannot advance an inner `TOPN` window, so `topNPaging` is false. Backing sort columns can add output columns.

For `EVALUATE CALCULATETABLE(ROW("Sales", [Net sales EUR]), TREATAS(@Types, 'Account'[Account Type]))`:

```json
{"parameters":{"Types":{"kind":"filterValues","column":{"table":"Account","column":"Account Type"},"default":["Key Account"],"onEmpty":"useDefault"}}}
```

`filterValues` fills a `TREATAS` constructor. `filterTable` accepts one predicate, `filterSlot` consumes matching or remaining predicates as filter arguments, and `scalar` takes one literal. Use request `parameters` for direct values or `parameter` on a predicate to route it by name. Filter defaults are typed value arrays or predicate objects, not DAX snippets. `onEmpty` is `useDefault`, `elide` or `error`; absent defaults normally elide filter arguments. Scalar and unsafe elisions refuse. Authored `TREATAS` retains its authored context semantics; use an explicit `KEEPFILTERS` wrapper for intersection there.

`check --json` reports tiers, capability flags, variable classification and source diagnostics. `rewrite --json` returns `ok`, `degraded` or `refused` with timings and strategy. Refusals omit DAX. Syntax checks do not establish model-level equivalence; validate results against your own model before deployment. The test corpus uses six data-free SpaceParts templates with legacy insertion comments removed and representative, not production, metadata.

### Suggest bindings at authoring time

`QueryAnalyzer.SuggestBindings(dax, config, schema)` returns `Suggestions` and `Diagnostics` without changing the query or configuration. Each suggestion includes the parameter `Name` (without `@`), a proposed `Binding`, `Evidence`, all placeholder `Spans` and a `Reason`. Only a direct `TREATAS(@Types, 'Account'[Account Type])` or a comparison between a qualified column and a placeholder (either order) is eligible. Repeated uses must agree on kind and field. Existing bindings are checked, not replaced.

For authored bindings, the type check treats `number`, `int64`, `double`, `decimal` and `currency` as one family, and `date`, `datetime` and `Date/Time` as another. Suggestions retain the model's specific type.

`schemaConfirmed` requires a unique model column with a known type. With no schema or an unknown type, `syntaxOnly` omits the type. Missing or ambiguous columns and unsupported uses yield diagnostics instead of proposals. Review the evidence and explicitly copy approved bindings into `QueryConfig.Parameters` before preparation. Choose any default, empty-selection behavior and filter policy yourself. [TypeScript example](packages/dax-interact/README.md#suggest-bindings-at-authoring-time).
