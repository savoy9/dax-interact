# Reference

Interaction requests and rewrite behavior. See the [README](../README.md) for an introduction and build steps.

## CLI

`check` accepts a file, a recursive directory or, in a configured project, no path. `--strict` fails on warnings as well as incompatibility. `check`, `rewrite` and `bench` accept `--schema file.json`; `--config file.json` requires a single query file. Exit codes: 0 success, 1 incompatible/strict warning/refusal, 2 usage or input error. `bench` reports cold preparation and wall-clock warm p50/p95/mean in milliseconds after 50 warm-ups, including generated-query syntax validation but excluding file I/O, JSON and server execution. The Node CLI's `bench` includes JSON bridge and decoding costs, unlike the native CLI.

### Offline page coverage

**Node CLI only**, with `@microsoft/fabric-interaction-manager` v1.5 installed:

```sh
npx dax-interact coverage page.json
npx dax-interact coverage page.json --json
```

This checks rewriting and model relationships, **not execution or numerical
results**. Export the app's existing `InteractionConfiguration` or
`manager.configuration` as `configuration`. The verification adapter uses
isolated managers to resolve active filter/highlight effects, including defaults
and overrides. There is no second route list, frontend parser or routing snapshot.
For example, with `queries/regions.dax` returning `Customers[Region]` and a
project binding `amounts` on `queries/totals.dax`:

```json
{
  "configuration": {
    "semanticModelId": "sales",
    "fields": {
      "region": { "table": "Customers", "column": "Region", "dataType": "string" }
    },
    "components": {
      "regions": { "selectableFields": ["region"] },
      "chart": { "selectableFields": [] },
      "grid": { "kind": "grid", "selectableFields": [] }
    },
    "rules": [{ "sourceId": "regions", "targetId": "grid", "targetEffect": "filter" }]
  },
  "registry": {
    "chart": [{ "queryId": "queries/totals.dax", "bindingId": "amounts" }]
  },
  "probes": { "regions": { "add": [{ "kind": "blank", "fields": ["region"] }] } },
  "requireSingleQuery": ["amounts"],
  "expected": [
    { "id": "regions:grid:filter:::set:region", "status": "unchecked", "code": "target.unresolved" }
  ]
}
```

Only `configuration` is required. From the working directory, use the nearest
[project](#project-configuration), including its query selection, parameters,
model assignments and [named bindings](#named-query-bindings). Without a project
the CLI searches `queries/` and `src/queries/` recursively, or just `--queries DIR`.
`--schema FILE` supplies or overrides the model snapshot. Query IDs use `/`
relative to the project root (working directory without a project).

The [SDK checker](../packages/dax-interact/README.md#offline-page-coverage) uses
target registrations, named `componentIds` and `registry` entries before trying
an exact, case-sensitive `<componentId>.dax` filename. A unique file with zero
or one binding can be **inferred** for this check only. Multiple matches are
never guessed. List every use in `registry` for nonstandard layouts: one
component can use several queries and one query can serve multiple components.
Omit `bindingId` for filter-only use. Highlights require explicitly selected
outputs from a named binding. No selection is inferred from column names.
Registrations identify query uses offline. They do not test a runtime loader:
`registerFabricTarget` supports filters only, even when the checker can
rewrite a highlight for the same query.

By default each selectable column gets a synthetic typed `set`, including
required `groupOnKeys`. `probes[sourceId].add` extends these; set
`replaceDefaults: true` alongside a nonempty `add` to replace them. Use one
field ID for `set`, `blank` or `range` (number/date/datetime), or two or more
distinct IDs for `tuple`. No data is sampled. The `sources` report checks known
source queries for direct model-column lineage, including aliased columns and
identity keys. Derived labels do not count. A known source query fails if
its named binding or model snapshot is missing. Unmatched fields are
`source.unverified` if projection positions or lineage are unknown, not
`source.missingField`. Both fail the check. A standalone control without a
query has no output to check. Multiple matching source files or bindings
fail with `source.ambiguous` until you specify the use in `registry`.
Source fields not checked by a probe row
(because of overrides or an unresolved binding) are still checked against
available target schemas; gaps appear in `sources`.

`rows` gives the effect, probe, association, binding, outcome, diagnostic code,
placement reason and actual strategy when rewritten. Each table in the
converted selection needs an active path to a known query input. For a
highlight, this check applies separately to **each selected output**. A
missing path is `unreachable`. An unresolved target, missing snapshot or
insufficient input evidence after a successful rewrite (for example, an
input that depends on a query-defined measure) is `unchecked`, never `ok`.

An explicit filter parameter such as `filterSlot` establishes placement when
it consumes the probe without injection. A default applied to a different
parameter does not. This checks the author's chosen placement, not whether
the calculation responds to the filter.

**A structural pass does not prove that values change.** A model measure
identifies its home table, not the contents of its formula. References in
filter resets, unused cells of a table expression or shadowed iterator aliases
can provide structural evidence without contributing to the result. Use live
verification against the model to check numerical responsiveness.

Exit 1 for missing source outputs, new `refused`, `unreachable` or `unchecked`
rows, or a `fallback` to dual queries on a binding in `requireSingleQuery`.
Other successful fallbacks are warnings. `requireSingleQuery` must list known
binding IDs. A strict fallback cannot be waived by `expected`. A row can be
both `accepted: true` for its structural exception and `failed: true` for a
dual-query strategy on a strict binding. To accept a
known `refused`, `unreachable` or `unchecked` row, copy **only** its `id`,
`status` and `code` from `--json` into `expected`. Matches stay visible
with `accepted: true`; a different probe, binding, outcome or code is not covered.
Unused expectations are ignored, including when a route changes to `none`.
Exit 0 when no failures remain, 2 for usage or invalid input.

### Initialize a project

Run `dax-interact init` (or `npx dax-interact init` with the installed npm package) **from the intended project root**. Both CLIs create `dax-interact.config.json` in the current directory, not an ancestor. An existing file is an error unless you use `init --force`, which replaces it entirely, without merging. Neither command edits DAX or application code, installs skills, contacts a model or runs queries.

Initialization lists `.dax` files and `model.sqlite` catalogs recursively in stable, project-relative order. It skips links and directories named `.git`, `node_modules`, `dist` or `target`. The starter selects `**/*.dax` and excludes those directories. The scan looks for local Model Schema snapshots named `schema.json`, `*-schema.json`, `*.schema.json` or any JSON file under a `models` directory. On Windows, matching ignores case but preserves the original paths.

Both CLIs require UTF-8 snapshots for `init`, with at most one leading byte-order mark. Convert UTF-16 or UTF-32 files to UTF-8 first. Invalid candidates are reported and skipped. File access errors stop initialization. Valid snapshots become named models keyed by their relative paths, so two snapshots with the same filename stay distinct.

The shared project resolver validates the starter before writing. Exit 0 means the file was written, **not** that the queries passed analysis. Missing inputs are listed, not invented. With no queries, add a `.dax` file before `check` can match the include. Usage and file errors exit 2.

1. If you only have a Rayfin catalog, confirm case sensitivity and [import a snapshot](#import-a-model-schema) separately. `init` reports the catalog path without opening it.
2. Checks are syntax-only until you set `"schema": "schema.json"` for a shared model or explicitly assign named models, for example `"queries": { "sales/**/*.dax": { "model": "models/sales.json" } }`. Even a single snapshot is not assigned automatically. Add other snapshot paths manually.
3. Run `dax-interact check`, add any required [parameter bindings](#project-configuration) and rerun. Choose highlight outputs explicitly when wiring the visual; `init` does not infer intent from the query.

### Project configuration

Both CLIs search upward from the working directory for the nearest `dax-interact.config.json`. They never merge parent files. Project paths are relative to that file, not to the shell. For example:

```json
{
  "$schema": "./node_modules/dax-interact/dax-interact.config.schema.json",
  "version": 1,
  "include": ["src/queries/**/*.dax"],
  "exclude": ["src/queries/archive/**"],
  "schema": "models/sales.json",
  "models": { "stock": { "schema": "models/inventory.json" } },
  "strict": true,
  "queries": {
    "src/queries/inventory/*.dax": { "model": "stock" },
    "src/queries/inventory/top.dax": {
      "parameters": { "TopCount": { "kind": "scalar", "default": 10 } }
    }
  }
}
```

`dax-interact check --json` checks all selected queries and reports absolute paths. `check src/queries/inventory` restricts analysis to that folder, but validates declarations against the full project. `check file.dax` checks that file even outside the include set or inside an excluded folder, without requiring unrelated declarations to match. Without a project, supply a file or directory as before. `rewrite` and `bench` do not discover projects.

Use `/` in project-relative patterns. `*` and `?` match within a path segment, `[abc]` matches a character, and `**` spans zero or more directories. Matching is case-insensitive on Windows. `include` defaults to `["**/*.dax"]`; `exclude` subtracts files. A bulk check fails with exit 2 on an unmatched include, a `queries` entry with no selected files, or an empty selection. Exclusions need not match. Unknown keys, duplicate keys, unknown model names, conflicting settings and missing input files also fail with exit 2. See the [JSON Schema](../packages/dax-interact/dax-interact.config.schema.json).

Settings apply in order: project defaults (`schema`, `strict`, `parameters`), matching `queries` globs, exact file entries, then explicit options. Each named model selects **one** schema instead of the default; no model is inferred from DAX and no execution routing is performed. Omit the schema for syntax-only analysis. Ordinary queries need no entry. Parameter maps combine by case-insensitive name, replacing the entire typed binding for an overridden name. Same-priority declarations may agree or set different fields, but cannot disagree on a model, strictness or binding.

`--schema` overrides all selected schemas, `--strict` forces strictness on, and `--config` replaces the entire query configuration (`parameters`, `bindings`, `targets`, `expectedOutputs`) for one explicit file. CLI paths are relative to the working directory. In Node build tools, `await resolveProject(root, { strict, schema })` from `dax-interact/build` discovers upward from the supplied root (for example, a Vite root). Both overrides are optional; an explicit schema path is relative to `root`. Each result has an absolute `path`, optional absolute `schema`, `strict` and optional `config` (query configuration JSON text, preserving large numeric defaults). Resolution does not run analysis or load the schemas.

With [configured Vite imports](../packages/dax-interact/README.md#configured-vite-imports), `daxPlugin()` starts the same project search at the Vite root. `?interact` loads a selected file as an `InteractiveQuery`; `?raw` still loads text. `daxPlugin(files, options)` remains an explicit check-only list.

### Interaction targets

Use `targets` in query configuration (or on an exact project query path) to identify authored table expressions. This is separate from output `bindings`. The host decides which interactions apply, including self-exclusion, and unpacks the single result table. Without targets, keep sending query-wide filters as before.

For example, a packet projects `"Panel", "countries"` on its title/count and body, and `"Panel", "categories"` on two other branches. The host wants Year on every evaluation and Canada only on categories. Only the latter needs a mapping:

```json
{
  "config": {
    "targets": {
      "categoryChart": [{ "discriminators": { "Panel": "categories" } }]
    }
  },
  "filters": [{ "kind": "set", "column": { "table": "Dates", "column": "Year" }, "values": [2025] }],
  "targets": {
    "categoryChart": {
      "filters": [{ "kind": "set", "column": { "table": "Geo", "column": "Country" }, "values": ["Canada"] }]
    }
  }
}
```

At preparation, each target ID maps to a nonempty list of selectors. Each selector must match. A branch belongs to the target if **any** selector matches; **all** fields within `discriminators` must match authored literals (e.g. `{"Panel":"categories","Part":1}`). A direct alias such as `"Panel", [Tag]` can forward a literal from the input, including a wrapped `ROW`. Column and VAR names follow DAX name matching; target IDs and string values are exact. Use JSON `null` for `BLANK()`. Numeric literals match by exact decimal value, so `1`, `1.0` and `10E-1` match. No branch indexes, special column names, calculated selector expressions or inspection of returned values.

Alternatively, `{"tableVar":"SalesCards"}` selects a uniquely named table VAR supplying rows, including an operand-local VAR. A VAR supplying an entire `CROSSJOIN` selects all its cards. A reference inside a scalar does not select that scalar's consumer, but shared evaluations still have to accept the same filters. A selector cannot make an unsupported evaluation safe.

Pass configuration once to `prepare`, then send only request `targets`. Omit a target or clear its predicates to keep just global and authored context. Target filters intersect; replacement and parameter bindings remain query-wide. Different targets cannot own the same expression. Distinct consumers can share a materialized evaluation until a request needs incompatible filters there: supply the same filters or author independent table VARs. Unknown targets and unsafe placements refuse the entire rewrite without DAX.

For `SELECTCOLUMNS(CROSSJOIN(SalesCards, OtherCards), ...)`, a `tableVar` selector for `SalesCards` filters just that card when its evaluation is independent. A literal discriminator on the projection instead selects the whole branch. Do not assign the branch and a nested card to different targets. Use a separate query for a nested card highlight.

An empty `CROSSJOIN` operand removes the entire row, including any independent calculations in the enclosing projection. For independent filtering, use `ROW` or wrap all expressions of an ungrouped `SUMMARIZECOLUMNS` in `IGNORE`. A placement hint alone does not guarantee a row. If a selected operand could suppress other outputs, filter the whole projection instead.

`highlights` and `highlightOutputs` belong together within a target; `highlightMode` and `baselineCached` are packet-wide. For example, add `"countries": [{"discriminators":{"Panel":"countries","Part":1}}]` to the configuration and send `"countries": {"highlights":[{"kind":"set","column":{"table":"Product","column":"Color"},"values":["Red"]}],"highlightOutputs":[{"name":"Value"}]}` alongside the category filter above. Year still applies everywhere. The country values get Red contributions without changing the country ranking; categories still show Canada. Send either global or target-specific highlights, not both.

Each generated highlight column identifies its prepared `baseline`, actual alias and final ordinal. Its `targetIds` list identifies the participating targets; absence denotes a global pair. One column can carry different contributions on different branches. Unpack the result into logical outputs before [normalizing](../packages/dax-interact/README.md#cross-highlight-results): keep all columns, select the applicable body rows by the authored discriminators and pass `targetId` for scoped pairs. For an unaffected header sharing the body target, pass `inactive: true` instead of selecting the body amount. Do not infer participation or membership from `BLANK()` padding.

Select a calculation on the target itself. A measure in another `UNION` branch does not make a grouping key at the same position highlightable. For separate results, project a stable row identity and supply explicit `groupingKeys` if the query does not prove them. A lane label alone cannot distinguish multiple countries.

### Named query bindings

Use `bindings` on an exact `queries` path to describe uses of the [prepared outputs](#prepared-output-columns), not `@` parameters. For example, `detail.dax` might project `ID` and `Type` from `Account`, a `Sales` measure and a calculated `Ratio` using `SELECTCOLUMNS`. `total.dax` returns a single row. Neither file needs annotations.

Omit `bindings` when no uses are configured. An explicit `bindings: {}` still requires preparation on clear, just as it does when supplied directly to the SDK.

For `bindings` and `expectedOutputs`, escape literal metacharacters as `[[]`, `[]]`, `[*]` or `[?]`. For example, `reports/[[]Sales].dax` names the file `reports/[Sales].dax`; the unescaped `[Sales]` matches a single character instead. Escaped patterns retain glob priority for `model`, `strict` and `parameters`.

```json
{
  "schema": "models/sales.json",
  "queries": {
    "detail.dax": {
      "bindings": {
        "amounts": {
          "componentIds": ["summary", "details"],
          "groupingKeys": [{ "name": "ID" }],
          "highlightOutputs": [{ "name": "Sales", "missing": 0 }]
        },
        "rates": {
          "groupingKeys": [{ "ordinal": 0 }, { "name": "Type" }],
          "highlightOutputs": [{ "name": "Ratio", "ordinal": 3, "missing": null }]
        }
      }
    },
    "total.dax": {
      "bindings": {
        "grandTotal": {
          "componentIds": ["summary"],
          "groupingKeys": [],
          "highlightOutputs": [{ "name": "Total" }]
        }
      }
    }
  }
}
```

Binding IDs are case-sensitive and unique within a project. Optional `componentIds` record associations only: `summary` uses two queries, and `amounts` serves two components. Matching IDs never imply an association. Only [offline page coverage](#offline-page-coverage) can infer a use from a unique query filename. Interaction Manager owns routing. Filter-only queries need no binding.

Use explicit prepared references, not connector headers, strings or `all` shorthand. Names match case-insensitively; use a zero-based ordinal to disambiguate, and supply both to check both. Include all known grouping keys (even sort helpers marked `isGroupingKey`) and rollup flags. Direct columns can supply additional identity; `[]` asserts a single row. The host must still check uniqueness in actual results. Select at least one distinct recalculable measure or expression. `missing` is `null` (default) or `0` for absent groups only. A binding never implicitly activates or selects highlights.

If a proposed key has role `unknown`, analysis could not classify it. Supply the model schema or project a column with a known role. An ordinal disambiguates a name but cannot establish a key's role.

**Pin a projection (optional).** Run `dax-interact check detail.dax --json` with the intended schema. When `analysis.outputColumnsComplete` is true, copy the first result's `analysis.outputColumns` array into `queries["detail.dax"].expectedOutputs`, alongside `bindings`. This exact snapshot also works without bindings. It guards order, names, qualifiers, roles, known types and lineage, including a different source measure behind an unchanged alias. It cannot detect changes that leave the metadata identical. `check` reports `DAXR2025_QUERY_BINDING` for drift, incomplete projections with expectations, or incompatible bindings, and never rewrites the contract. Review intentional changes before replacing the array.

### Explain a diagnostic

Both CLIs accept the full code from `check` or its short ID. No query file, model connection or schema is needed.

```sh
dax-interact explain DAXR1002_UNKNOWN_REFERENCE
dax-interact explain DAXR1002 --json
```

Text diagnostics point to the command. With `check --json`, pass `analysis.diagnostics[].code` to `explain` for the same [catalog entry](diagnostics.md). Unknown codes exit 2. This is separate from `explain: true` on a rewrite request, which traces decisions for that query.

`DAXR1002_UNKNOWN_REFERENCE` suggests a spelling in `fixHint` only for one close schema match. Both names must have at least three characters and differ by one insertion, deletion, substitution or adjacent transposition. A valid table qualifier restricts the search; a misspelled qualifier requires an exact member match. Suggestions never change the query.

`DAXR3040_RAYFIN_FILTER_MARKER` locates each `/*__FILTER_ARGUMENTS__*/` comment in the DAX, not marker text inside strings or other comments. It is informational even under `--strict`. Other warnings, such as a missing schema, still fail strict checks. No files are rewritten or application call sites inspected.

To regenerate the [diagnostic reference](diagnostics.md) after editing the [catalog](../crates/dax-interact-cli/src/diagnostics.json), run `cargo test --locked -p dax-interact-cli --test diagnostics` with `UPDATE_DIAGNOSTICS=1`. Without that variable the tests check the generated page, diagnostic coverage and examples without writing files.

### Import a model schema

`schema import` reads local files only. **Confirm the model's case sensitivity** with its owner or collation settings. Neither input records it. Replace `false` below with `true` for a case-sensitive model. The comparison suggested in the missing-flag error has not been verified on a case-sensitive model; don't rely on it alone.

**Rayfin catalog (Node CLI only).** From the Rayfin project root, use the dataset ID, not the connector alias, in the path. This requires `node:sqlite` with read-only support (use Node 22.13+). Only complete `catalog_status.format_version = 3` catalogs from `@microsoft/fabric-app-semantic-model-tools` (verified with 1.4.0) are supported.

```sh
npx dax-interact schema import --catalog ".schema/models/DATASET_ID/model.sqlite" --case-sensitive false --output schema.json
```

The importer does not check freshness. To build or refresh a stale or incomplete cache, run `npx fabric-app-semantic-model-tools query-schema --alias sales --refresh` in the configured app, substituting your alias. This **external** command contacts the model and may retain an older catalog on failure. Check its result before importing again.

**Four JSON files (Node or native CLI).** Use complete, unfiltered results from the same model and permissions. For example, with the app's Rayfin CLI, save the payloads, not stdout previews:

```sh
npx rayfin connector invoke sales executeQuery --input '{"query":"EVALUATE INFO.VIEW.TABLES()"}' --output-file tables.json --json
npx rayfin connector invoke sales executeQuery --input '{"query":"EVALUATE INFO.VIEW.COLUMNS()"}' --output-file columns.json --json
npx rayfin connector invoke sales executeQuery --input '{"query":"EVALUATE INFO.VIEW.RELATIONSHIPS()"}' --output-file relationships.json --json
npx rayfin connector invoke sales executeQuery --input '{"query":"EVALUATE INFO.VIEW.MEASURES()"}' --output-file measures.json --json
dax-interact schema import --tables tables.json --columns columns.json --relationships relationships.json --measures measures.json --case-sensitive false --output schema.json
dax-interact check queries --schema schema.json --strict
```

Files are UTF-8 JSON. Rayfin's `table.columns` (`{name}`) and matching positional `table.rows`, object arrays, and object rows wrapped in `table` or `rows` are accepted. Bracketed fields work. Keep `Name`, `IsHidden` and `CalculationGroupPrecedence` (nullable) on tables; `Table`, `Name`, `DataType`, `IsHidden`, `IsKey` and `SortByColumn` (nullable) on columns; `Table` and `Name` on measures; and both endpoint tables, columns and cardinalities, `CrossFilteringBehavior` and `IsActive` on relationships. Measures and relationships may be empty. Keep raw results and the SQLite cache private; review the exported names before committing a snapshot.

Output is sorted, indented JSON on stdout unless `--output FILE` is supplied. Use `--output` to replace a file atomically; shell redirection can truncate it before the command runs. Missing fields, broken references, error or truncation markers, and inconsistent row counts fail with exit 2 and no schema. An unmarked, internally consistent subset cannot be distinguished from a complete result.

### Compare model schemas

Use `schema diff` in the native or Node CLI to check the same queries against two local snapshots. Pass one file or a directory of `.dax` files (searched recursively). As with `check`, `--config` applies to a single file only.

```sh
dax-interact schema diff old.json new.json queries
dax-interact schema diff old.json new.json query.dax --config config.json --strict --json
```

The report lists added, removed and modified tables, columns, measures and relationships, plus changes to `caseSensitive` and `collation`. Array order does not matter. Names identify tables, table/name pairs identify members, and both endpoints identify relationships. A rename normally appears as a removal and an addition.

Only queries whose tier or diagnostics change appear, in path order. `BREAK` means a query newly fails `check` or drops to a weaker tier (strongest first: `Canonical`, `Hybrid`, `Parameterized`, `Incompatible`). `--strict` counts warnings as failures on both sides. `CHANGE` covers other differences, including fixes and changed errors on an already incompatible query. Exit **1** if any query breaks, **0** otherwise, or **2** for usage or input errors. A clean diff does not prove that query results are unchanged.

`--json` writes `{objects, queries, breaking}` to stdout. Each object change has `kind`, `change` (`added`, `removed`, `modified`), `old` and `new` metadata, with `null` for an absent object. Each query has `path`, `breaking`, and `old` and `new` results containing `tier` and the full `check` diagnostics. The top-level `breaking` flag is true if any query breaks.

## Integration

Supply bindings at preparation, not on prepared rewrites. For one-shot calls use `client.rewrite(dax, request)` with optional `request.config`. The Rust core's `build_schema_from_info_views` takes four JSON strings of row arrays (tables, columns, relationships, measures), optionally wrapped in `table`/`rows`. Bracketed field names are accepted. Supply the model's `caseSensitive` flag explicitly; the SDK defaults to false. Without schema, analysis is syntax-only and successful engine rewrites report `degraded`.

Set `explain: true` on a request to collect placement, binding, reset and highlight decisions for one rewrite. Share only `result.explanation` (`decisions` or the human-readable `summary`), not the surrounding result, which can contain DAX and identifiers. See the [SDK example and decision fields](../packages/dax-interact/README.md#browser-worker-and-node-setup). Tracing is off by default.

For development only, [`DaxClient`'s `onInspect` subscriber](../packages/dax-interact/README.md#inspect-rewrites-during-development) receives each completed rewrite with available planner decisions, full DAX, model names and selected values. It does not change the caller's `explain` setting. Use `onMetrics` for timings alone.

### Prepared output columns

`analyze_query` / `analyze_value`, WASM and SDK `analyzeQuery`, `prepared.analysis` and both CLIs' `check --json` share one analysis contract. `outputColumns` is an ordered array, not a name map. Keep duplicate names. `ordinal` is zero-based, `name` is the unescaped output label, and `table` is present for a qualified output, not for an explicit alias. These are **output identity**, not instructions about what to filter or highlight.

For `EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], "Sales", [Net sales EUR], "Twice", 2 * [Net sales EUR])`, the [synthetic connector recording](../packages/dax-interact/test/output-result.json) illustrates one naming convention:

| ordinal | name | connector header | role | lineage |
| --- | --- | --- | --- | --- |
| 0 | Year Month | `Trend Date[Year Month]` | `groupingKey` | direct column `Trend Date[Year Month]` |
| 1 | Sales | `[Sales]` | `measure` | direct measure `Invoices[Net sales EUR]` |
| 2 | Twice | `[Twice]` | `expression` | derived from `Invoices[Net sales EUR]` |

Check actual headers and positions against your connector. Do not strip brackets or assume all connectors qualify names alike. For example, `SELECTCOLUMNS('Account', "Customer", 'Account'[Key])` produces an unqualified `Customer` with `role: "column"` and `lineage: {kind: "direct", source: {kind: "column", table: "Account", name: "Key"}}`. Only a direct **column** source identifies a candidate model field. `derived.dependencies` lists explicit model references in first-use order, not filter targets or the internals of measures. Constants have no dependencies. `dataType` is optional and comes from known schema types (including optional measure `dataType` or INFO.VIEW `DataType`).

`SUMMARIZE` and `SUMMARIZECOLUMNS` report grouping keys (including keys inside `ROLLUP` and `ROLLUPGROUP`), subtotal flags (`rollupFlag` for `ISSUBTOTAL` and `ROLLUPADDISSUBTOTAL`) and named expressions. Grouping keys and flags are not highlight targets. A projected backing column for another projected field's `sortByColumn` is a `sortHelper`. `ROW`, `SELECTCOLUMNS`, `ADDCOLUMNS`, table variables and shape-preserving wrappers such as `TOPN` retain proven references. `outputColumnsComplete` means the full **shape** is known, not that every lineage is known. Ambiguous names, missing schema or unsupported expressions can yield `lineage: {kind: "unknown"}`; a role can also be `unknown`. `UNION` can keep first-input names without promising lineage. Joins and unknown inherited table widths can give incomplete lists and `null` ordinals. Require an explicit mapping when facts are missing; active highlights must resolve against the known outputs.

`groupingKeysComplete: true` means the published grouping keys and rollup flags identify the full prepared grouping. This is separate from `outputColumnsComplete`: `SELECTCOLUMNS` can project a complete list of columns but omit an identifying key. When the proof is absent, supply explicit keys for highlight normalization (`[]` only for a single-row KPI). A `sortHelper` in `outputColumns` with `isGroupingKey: true` remains part of both inferred and explicit keys. Reclassifying it for sorting neither establishes nor invalidates the grouping proof. In `addedOutputColumns`, a `sortHelper` with a `table` extends the grouping. Normalization adds it to inferred keys and nonempty lists of prepared references. Connector overrides, including mixed lists, must supply it explicitly. A sort alias without a `table` only extends the projection.

A variation such as `'Invoices'[Billing Date].[Date]` groups by the variation, not the base column. Filters on `'Invoices'[Billing Date]` preserve the suffix. The Model Schema does not describe the variation's output name, so the grouping makes `outputColumnsComplete` false and does not establish that the base column is available for sorting.

Preparation caches the analysis. Successful rewrites report only additions as `addedOutputColumns` (omitted when unchanged). Insert these identities at their **final** ordinals in ascending order: a backing grouping column can come first, whereas a generated sort alias or an existing `singleQuery` highlight pair is appended. For example, sorting the summary above by Year Month adds `{"name":"Month Start","table":"Trend Date","role":"sortHelper","ordinal":0,"dataType":"DateTime"}`. In the SDK and both CLIs' `rewrite --json`, a grouping sort helper includes the optional `dataType` only when its backing model column and type are known. Projection-only aliases omit it. In `dualQuery` the same additions apply to both outputs. No lineage pass runs on the rewritten DAX.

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
  "highlightOutputs":[{"name":"Twice"}],
  "highlightMode":"auto",
  "baselineCached":false
}
```

- A field is `{"table":"T","column":"C"}`. `set` supports `operator` `in` (default), `notIn` or `tupleSet` (`columns` and row arrays in `values`); `groupOnKeys` supplies replacement fields for key-valued input. Empty sets clear selections. `range` accepts `lower`/`upper`, `includeLower`/`includeUpper` (default true); date columns use ISO `yyyy-MM-dd` or `yyyy-MM-ddTHH:mm:ss`. `blank` uses `isBlank`/`isNotBlank`; `text` uses `equals`/`contains`/`startsWith`, `value` and optional `caseSensitive`; `datePart` takes `part` (year, quarter, month, day, weekday, hour, minute, second) and numeric `value`.
- `topN` uses positive `count`, `direction` (`asc`/`desc`), same-table `rankingFields`, a **trusted DAX expression** in `orderBy` (e.g. `[Net sales EUR]`) and optional scoped `incomingFilters`. Ranking clears ambient filters before applying the incoming selection, including restrictions on the candidate keys. Never let untrusted clients author DAX or provide arbitrary model metadata. This library is not an authorization boundary.
- `mode` defaults to `keepFilters`. `nonVisual` targets `SUMMARIZECOLUMNS` grouping, not measure values. `replace` requires an explicit binding with a default. `-- @dax-interact: filter-target` or `-- @dax-interact: ignore-filters` immediately before a table expression or VAR overrides automatic placement. Prefer a bound slot for ambiguous unions.
- A `FILTER` table input can be inline or bound to a `VAR`. For example, `ADDCOLUMNS(Grain, "N", COUNTROWS(Grain))` uses the same materialized `Grain` twice. Automatic placement follows the lexical declaration and filters each applicable site once. A later `CALCULATE` or `CALCULATETABLE` does not reevaluate an earlier `VAR`.
- For cards that share a filter context, `CROSSJOIN` can combine `ROW`, ungrouped `SUMMARIZECOLUMNS` and `CALCULATETABLE` returning `ROW`, directly or through table `VAR`s. The same selection reaches each evaluation, not a wrapper around the finished packet. In `CALCULATETABLE(VAR n = INT([Sales]) RETURN ROW("N", n), PeriodRows)`, nested calculations inherit the filtered context; earlier dependencies are filtered at their definitions. Output labels and order stay as authored. A grouped or unresolved operand needs explicit placement, not an inferred card target.
- An incoming selection cannot affect a sibling filter expression such as `TREATAS({SELECTEDVALUE('DimDate'[YearMonth])}, 'DimDate'[YearMonth])`. Automatic card placement refuses this case rather than returning stale values. Use a static period or bind the selection at the source. Explicit `ignore-filters` and `filter-target` hints on an operand or its `VAR` still override inference.
- With `VAR PeriodRows = TREATAS({"2013-12"}, 'DimDate'[YearMonth])`, `keepFilters` for November intersects December on both sides: the selection is empty, not a switch to November. Clearing the selection leaves December in force. To switch periods instead, author `TREATAS(@Period, 'DimDate'[YearMonth])`, bind `Period` as `{"kind":"filterValues","column":{"table":"DimDate","column":"YearMonth"},"default":["2013-12"],"onEmpty":"useDefault"}` and send a `set` predicate with `mode: "replace"` on that column. Both cards use the new period; clearing restores the default.
- When `CALCULATETABLE` evaluates a context-dependent scalar, matching `keepFilters` slicers and cross-filters go **outside** explicit resets. In `CALCULATETABLE(VAR n = [Sales] RETURN ROW("N", n), REMOVEFILTERS('Account'))`, `n` sees the same cleared Account context as `ROW("N", [Sales])` under that reset. With a Model Schema, a table reset includes lookup tables along active many-to-one paths; a column reset matches only that column.
- This placement covers inline and local `TOPN` counts, authored and dynamically generated ranks, scalar projections in either operand of a natural join, `GENERATE` or `GENERATEALL`, and calculations supplying or consuming a bound `FILTER`. Constants and references to existing input aliases do not trigger it. Unrelated selections, direct `SUMMARIZECOLUMNS` grouping (including column renames), `nonVisual` filters and highlight projections keep their usual targets.
- A reset affecting only part of a tuple keeps the full selection outside the calculation and intersects the remaining fields together inside it. Nested calculations receive only the fields not cleared by their own or enclosing resets. A retained `TOPN` tie breaker keeps the reset scope of its inputs; a replaced rank no longer determines placement.
- A global filter on a top-level `UNION` applies to **all** relevant branches. In [countries + categories](https://github.com/savoy9/AlexsPublicPowerBIStuff/blob/5aed888a0551fd473b4846f44a4ca3444a771635/Rayfin%20Performance/Query%20Reduction/03-search-2-four-fused-comparisons/03-sparse-countries-categories.dax), both titles and both grouped summaries receive the filter before `TOPN`. Each header counts the same ranked table its body projects. A shared evaluation is filtered once; literal metadata rows and the authored output order are retained. No slot name implies routing or self-exclusion. `keepFilters` intersects authored periods, so a disjoint month can intentionally empty the bodies. Use a bound parameter to switch periods instead.
- Automatic placement follows `SELECTCOLUMNS` projections (including forwarded aliases), summary and row evaluations, and supported ranked and show-all inputs. `UNION` aligns columns by position and retains the first branch's names. A header and body can use different labels or markers: the count must reference the body's table and the summaries must have compatible filters. An untraceable consumer, such as a header counting a different table or a measure capturing a materialized query table, is diagnosed at the use, not handled by wrapping the `UNION`. Syntax-only analysis assumes measure identity. Use [interaction targets](#interaction-targets) to add filters to selected branches. Include both a header and its body when the header counts the body's ranked table. Ranked packets do not support `nonVisual` or dynamic sorting.
- With a schema, a direct measure can be paired at its summary and forwarded through `TOPN` and `SELECTCOLUMNS`. Ranking uses the baseline value. Nonparticipants, including headers sharing a numeric slot with body amounts, get `BLANK()` in the added column. A separate query can select a [single-scope header](https://github.com/savoy9/AlexsPublicPowerBIStuff/blob/5aed888a0551fd473b4846f44a4ca3444a771635/Rayfin%20Performance/Query%20Reduction/01-sharing-01-wide/month/02-sparse-countries.dax), but not a ranked body value: reranking the subset could lose a displayed winner's nonzero contribution, even with a cached baseline.
- In a grouped `UNION` branch, `IGNORE([Revenue])` can still be nonblank when the only unignored expression, such as `[Orders]`, becomes blank for the selection. A separate query would then omit that group. Pair Revenue instead. Selecting Orders alone or using an all-`IGNORE` summary does not have this risk.
- Direct renames can forward a pair through successive `SELECTCOLUMNS` calls. A pair cannot cross `ADDMISSINGITEMS`: it can restore a suppressed key without restoring its selected contribution. Nor can a pair widen a table used by a width-sensitive consumer such as `TREATAS`. Use separate execution if safe, or give the consumer its own projection. A card excluded by `ignore-filters` cannot be selected for highlighting.
- A `CROSSJOIN` of supported cards can pair direct measures at the operand that computes them. Pairs follow that operand's authored columns, not necessarily the last column of the result. Nested scalar programs are not copied. Separate execution is refused when a highlighted operand could suppress the entire card row.
- `GENERATE` and `GENERATEALL` receive slicers and cross-filters before iteration. Both inline arguments, including local `VAR` definitions and `TOPN` rankings, inherit that filter context without turning the outer row into an extra filter. Earlier `VAR` inputs are filtered at their definitions. Put placement hints on the iterator, not inside its arguments. When the inner expression produces no rows, `GENERATE` drops the outer row and `GENERATEALL` retains it. Neither operator provides a safe paired `singleQuery` highlight projection.
- Separate highlights leave a bound `FILTER` predicate defining the baseline rows unchanged, including computed columns it reads. If applying a highlight to an iterator could change the candidates or ranking of an inline `TOPN`, the rewrite refuses with `DAXR2004_AMBIGUOUS_FILTER_TARGET`. A `filter-target` hint controls placement, not whether changing the winner is safe. Compute the baseline keys in a separate `VAR` with explicit filters and `ignore-filters`, then calculate the selected values in the iterator. The hint excludes ordinary automatic filters too. Without it, ordinary filtering can still change the winners.
- A result `FILTER` that checks `NOT ISBLANK([alias])` over `CALCULATETABLE(SUMMARIZECOLUMNS(...), ...)` can receive filters before aggregation. Distinct keys from one table can group a single `SUM('T'[X])` or `CALCULATE([Measure], 'T'[Flag] = "a")` with a literal equality on a non-key column. Outer bounds and literal `IN` lists stay in place. For these extended forms, automatic placement targets the summary once. On `CALCULATETABLE`, `ignore-filters` excludes the subtree and `filter-target` targets the wrapper instead. A different table or a column overridden by the calculation is refused even with explicit targeting. Use `dualQuery` for highlights. Without schema, measure identity is assumed, not verified.
- A projected date window can combine comparisons with `&&` and use a literal, `DATE` with literal arguments or `TODAY()`, directly or through a scalar VAR, with a constant day offset. When a projection feeds `ADDCOLUMNS`, only the keys are narrowed, leaving rolling lookbacks intact. The projection and its bound table inputs must each have a single use. References in query-defined measures count even when the measure precedes the `VAR` in `DEFINE`. Ambiguous aliases and model-dependent bounds are refused.
- For `SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY()), "Day", 'T'[D])`, interactions on `'T'[D]` intersect the enumerated keys directly, so `ALL` cannot clear them. Ambiguous inputs and interactions on a different enumeration column are refused.
- This also applies when a bound enumeration projects the same key under multiple names. For a grouping window such as `SUMMARIZE(FILTER(ALL('T'), 'T'[D] >= StartDay), 'T'[Month])`, bound or inline in `GENERATE` or `GENERATEALL`, selections on the table restrict the enumerated rows before grouping, without removing the authored window.
- For automatic placement in `GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))`, `G` must resolve to one `SUMMARIZECOLUMNS` variable. A `CALCULATETABLE` around a same-table `SUM` summary with one simple authored filter is also supported if the wrapped variable and each alias have a single use. References in query-defined measures count regardless of declaration order. Filters apply inside that summary before `G` is materialized, so filtering a finer key such as `'T'[K]` can change `N` even though the output omits `K`. Ambiguous inputs are refused and paired highlighting remains unavailable. An explicit `filter-target` on `GROUPBY` instead applies filter context around that expression; it does not refilter a previously materialized variable.
- **Breaking change:** every active highlight requires nonempty `highlightOutputs`, even for separate queries. Use prepared output names (not connector headers) or zero-based ordinals. Names match case-insensitively. For duplicates use `{"ordinal":2}` or `{"name":"Twice","ordinal":2}`; when supplied, both must match. Unknown, ambiguous, repeated and non-recalculable outputs (such as grouping keys and constants) are refused. There is no wildcard or implicit selection. A clear (`highlights: []`) needs no selection and produces no pairs or highlight mode.
- `singleQuery` requires schema and appends only the selected measures or recalculable expressions, in request order. It recalculates the entire expression (including a ratio such as `DIVIDE([Sales], [Units])`) with the same parameter substitutions and elisions as the baseline. `IGNORE` in `SUMMARIZECOLUMNS` keeps blank suppression unchanged. For the example above, `addedOutputColumns` contains `{"role":"highlight","name":"__hl_Twice","ordinal":3,"baseline":{"name":"Twice","ordinal":2}}`. Use the returned alias, not a guessed prefix. `baseline.ordinal` refers to the prepared output, before sort additions; unknown positions are `null`.
- A key-only or whole-table query without a calculated output cannot highlight. Ordinals distinguish repeated labels such as two qualified keys, not invalid duplicate extension aliases. For incomplete joins, `GENERATE` and `GROUPBY`, select a unique published calculation by name. Calculations that depend on materialized input aliases, conflict with inherited names or risk changing row context (for example `COUNTROWS` in `ADDCOLUMNS`) require a separate query.
- `capabilities.singleQueryHighlight` means **at least one** output can be paired, not that every selection is safe. A precomputed value cannot be recalculated at the projection. Inside `ADDCOLUMNS` or `SELECTCOLUMNS`, a `CALCULATE` with filter arguments requires a separate query: pairing would turn the current row into a filter before evaluating those arguments. If any selected output cannot be paired, forced `singleQuery` refuses with `DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT`. `auto` (default) prefers pairs for multi-branch, ranked or uncached queries and `highlightOnly` for an ordinary unranked cached baseline. Unsafe pairing falls back with a warning only if separate execution is safe; otherwise the whole rewrite refuses without DAX. `highlightOnly` returns the subset in `dax`; `dualQuery` returns `highlightDax` alongside the baseline. Both retain the full projection, including unselected outputs. Follow `appliedStrategy.highlightMode`.
- `orderBy` takes keys with `alias` or `column` and optional `direction`. Include a unique tie-breaker. Aligned secondary keys are retained on ranked queries. For uncapped queries pass the returned `stateHash` with ordered values as `startAt: {"values":[100,42],"stateHash":"..."}`. A changed query (including either half of a dual query) drops the cursor. `START AT` is inclusive. Matching cursors on capped queries are refused (`DAXR2032_CAPPED_CURSOR`): an outer cursor cannot advance an inner `TOPN` window, so `topNPaging` is false. Backing sort columns can add output columns.

For `EVALUATE CALCULATETABLE(ROW("Sales", [Net sales EUR]), TREATAS(@Types, 'Account'[Account Type]))`:

```json
{"parameters":{"Types":{"kind":"filterValues","column":{"table":"Account","column":"Account Type"},"default":["Key Account"],"onEmpty":"useDefault"}}}
```

`filterValues` fills a `TREATAS` constructor. `filterTable` accepts one predicate, `filterSlot` consumes matching or remaining predicates as filter arguments, and `scalar` takes one literal. Use request `parameters` for direct values or `parameter` on a predicate to route it by name. Filter defaults are typed value arrays or predicate objects, not DAX snippets. `onEmpty` is `useDefault`, `elide` or `error`; absent defaults normally elide filter arguments. Scalar and unsafe elisions refuse. Authored `TREATAS` retains its authored context semantics; use an explicit `KEEPFILTERS` wrapper for intersection there.

`check --json` reports tiers, capability flags, variable classification and source diagnostics. `rewrite --json` returns `ok`, `degraded` or `refused` with timings and strategy. Refusals omit DAX. Syntax checks do not establish model-level equivalence; validate results against your own model before deployment. The test corpus uses six data-free SpaceParts templates with legacy insertion comments removed and representative, not production, metadata.

### Reproduce the Rayfin filtering audit

Use the [pinned Query Reduction directory](https://github.com/savoy9/AlexsPublicPowerBIStuff/tree/5aed888a0551fd473b4846f44a4ca3444a771635/Rayfin%20Performance/Query%20Reduction), not the whole Rayfin tree:

```text
cargo run --release --locked -p dax-interact-core --example rayfin_audit -- "PATH TO Query Reduction"
```

The example requires 199 files, including repeated templates. It reuses the historical audit's inferred AdventureWorks schema, not live metadata. Each prepared query must pass non-strict `check` and return `ok` for **both** independent set filters: December 2013 on `DimDate[YearMonth]` and United States on `DimSalesTerritory[SalesTerritoryCountry]`. An optional second argument is a JSON object mapping slash-separated paths relative to that directory to query configurations. Only unsuccessful automatic cases are retried; each file counts once. Nonzero totals go to stdout and unsuccessful paths to stderr. The separate `auto` highlight probe records the first executable single-output selection in projection order (including degraded fallback), not equivalence or support for every selection.

| Rust build | Automatic check / slicer / cross-filter passes | Configured passes | Filtering refusals / other failures | Highlight single / dual / refused / no outputs |
|---|---:|---:|---:|---:|
| `8bd21c0` | 113 / 113 / 113 | 0 | 86 / 0 | 88 / 25 / 83 / 3 |
| UNION traversal alone on `8bd21c0` | 192 / 192 / 192 | 0 | 7 / 0 | 88 / 25 / 83 / 3 |
| UNION traversal with cards and the merged context fixes (base `a2ae6cf`) | 199 / 199 / 199 | 0 | 0 / 0 | 88 / 30 / 81 / 0 |
| With fused highlighting (base `2032501`) | 199 / 199 / 199 | 0 | 0 / 0 | 196 / 3 / 0 / 0 |

The seven cases requiring card support are two standalone comparison rows, three wide card joins and two mixed packets. The integrated run needed no query configuration. The three dual selections are the two comparison rows and `__count` in the refresh cell stream. In that stream the probe skips unsafe value selections across `ADDMISSINGITEMS` before reaching the count.

These counts measure rewriting, not live execution. For the original sparse countries and countries/categories packets, Canada, December and clear rewrites matched explicit title and pre-rank placements. The available live model lacked the corpus month and category fields. An [adapted two-visual control](../crates/dax-interact-core/tests/fixtures/fused.dax.txt) used 2011, country and color instead. Its ordered labels, sales, titles and counts matched independent per-key calculations for clear, Canada (outside the unfiltered top two) and a disjoint year. The disjoint result retained both empty headers and the static metadata row.

A separate [targeted control](../crates/dax-interact-core/tests/fixtures/target-routing.dax.txt) substituted `DimProduct[Color]` for the category column and applied 2011 globally. Adding United Kingdom only to the categories panel changed its top two colors without changing the countries panel or metadata. Ordered keys, sales, title and count matched a reference that filtered color totals before ranking. Canada, a country with no matches and a cleared target also matched independent results. These checks do not establish live parity for the full corpus.

For the fused highlight control, the adapted packet used a query-local `Total Sales = SUM('FactInternetSales'[SalesAmount])`, global 2011, Canada on colors, and Red highlights on countries. Increasing the country limit to three exposed a membership change: Red alone promoted Canada over the United Kingdom. The paired rewrite retained Australia, United States and United Kingdom in baseline order, including UK sales of 513886.2704 and a Red contribution of 395624.2156. Independent grouped sums matched the three baseline and contribution values and both Canada color totals. Both headers and metadata retained their original values with blank pair cells. A separate two-card `CROSSJOIN` matched independent all-period and 2011 sales and Red totals at the reported pair positions. These are bounded live controls, not executions of all 199 templates.

### Slicer option queries

Use [client.buildSlicerQuery(options, request)](../packages/dax-interact/README.md#slicer-option-queries) for a schema-checked distinct option list. The Rust equivalent is `build_slicer_query(options_json, Some(schema_json))` with the chosen `filters` inside the options object. Select the cascading filters per slicer and optionally name a `nonEmptyMeasure` for fact-backed options. Pass the last row in `cursorFields` order with the returned `stateHash` as `after` for exclusive forward paging inside the cap.

### Suggest bindings at authoring time

`await client.suggestBindings(query)` returns `suggestions` and `diagnostics` without changing the query or configuration. Each suggestion includes the parameter `name` (without `@`), a proposed `binding`, `evidence`, all placeholder `spans` and a `reason`. Only a direct `TREATAS(@Types, 'Account'[Account Type])` or a comparison between a qualified column and a placeholder (either order) is eligible. Repeated uses must agree on kind and field. Existing bindings are checked, not replaced.

For authored bindings, the type check treats `number`, `int64`, `double`, `decimal` and `currency` as one family, and `date`, `datetime` and `Date/Time` as another. Suggestions retain the model's specific type.

`schemaConfirmed` requires a unique model column with a known type. With no schema or an unknown type, `syntaxOnly` omits the type. Missing or ambiguous columns and unsupported uses yield diagnostics instead of proposals. Review the evidence and explicitly copy approved bindings into the query's `parameters` before preparation. Choose any default, empty-selection behavior and filter policy yourself. [TypeScript example](../packages/dax-interact/README.md#suggest-bindings-at-authoring-time).
