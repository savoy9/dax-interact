# Glossary — `dax-interact`

Single bounded context for `savoy9/dax-interact`: a standalone, model-aware DAX AST query rewriter, composer, and dev-time linter built on `Semanticus.Dax` (C# core `DaxInteract.Core`, NativeAOT CLI `DaxInteract.Cli`, Browser WASM bridge `DaxInteract.Wasm`, and TypeScript wrapper `dax-interact`).

Use these terms consistently across issues, PRs, diagnostics, code, and tests. Avoid drifting to informal synonyms.

## Core concepts

### Canonical Interaction IR (`InteractionRequest`)
The normalized, language-neutral JSON contract describing filters, highlights, parameters, sorting, and pagination passed between the TypeScript SDK, CLI, WASM bridge, and `DaxInteract.Core`. It is a lossless superset of `@microsoft/fabric-interaction-manager` (`SemanticSelection` / `ResolvedTargetInteractions`).
- *Avoid*: "filter bag", "slicer payload".

### Model Schema (`ModelSchema`)
Compact semantic model metadata describing tables, columns (including `SortByColumn` and data types), active/bi-directional relationships, measures, and model collation / `caseSensitive` behavior. Hydrated from `INFO.VIEW.TABLES()`, `INFO.VIEW.COLUMNS()`, `INFO.VIEW.RELATIONSHIPS()`, and `INFO.VIEW.MEASURES()` or loaded from a cached JSON snapshot. When absent, the engine falls back to **syntax-only mode** and reports `degraded` rewrites.

### Prepared Query (`PreparedQueryRegistry` / Handle)
A parsed `Semanticus.Dax` lossless AST paired with its cached structural analysis plan and immutable binding configuration, referenced by an opaque handle returned by `prepareQuery` and reused by `rewritePrepared` (and released via `release`). Enables sub-2 ms warm Time-to-Query without reparsing base DAX on each interaction.

### Time-to-Query (TTQ)
End-to-end latency from a user interaction to producing the rewritten DAX string (excluding semantic model query execution). Measured across WASM boot/preload, schema wait, query preparation, and warm rewrite phases.

### Parameter Binding (`@Param` / Tier 1 Composition)
An explicit `@Identifier` placeholder authored in DAX and mapped via query configuration to a typed binding kind:
- `filterValues`: value list or tuple table constructor for `TREATAS(@Param, ...)`.
- `filterTable`: compiled DAX filter table expression for one predicate.
- `filterSlot`: explicit multi-argument slot receiving matched or remaining filter arguments.
- `scalar`: single typed literal value.

Configured with `default` values (typed data, never raw DAX snippets) and `onEmpty` behavior (`useDefault`, `elide`, or `error`) to prevent empty `TREATAS({}, ...)` calls from blanking visuals.

### Selective AST Injection (Tier 2 Composition)
Automatic, relationship-aware placement of incoming filters not consumed by an explicit `@Param` binding. Uses the directed relationship graph from `ModelSchema` so measure/fact-evaluating expressions receive applicable filters while unrelated pure dimension-grain `VAR`s remain untouched. Supports `-- @dax-interact: filter-target` and `-- @dax-interact: ignore-filters` comment hints as explicit overrides.

### Predicate
A typed filter or highlight condition in the Canonical Interaction IR:
- `set`: included (`in`), excluded (`notIn`), or multi-column exact tuples (`tupleSet`), with optional `groupOnKeys` substitution.
- `range`: lower/upper inclusive or exclusive bounds on numeric, date/datetime, or text columns.
- `blank`: `isBlank` or `isNotBlank`.
- `text`: `equals`, `contains`, or `startsWith` with explicit `caseSensitive` flag.
- `datePart`: calendar part (`year`, `quarter`, `month`, `day`, `weekday`, `hour`, `minute`, `second`) and numeric value.
- `topN`: top/bottom N ranking filter with `count`, `direction`, same-table `rankingFields`, a trusted DAX `orderBy` expression, and scoped `incomingFilters`.

### Filter Application Mode
Controls how a predicate combines with authored query filters:
- `keepFilters` *(default)*: strict intersection (`KEEPFILTERS(...)` or `SUMMARIZECOLUMNS` filter arguments) so hardcoded filters are never silently overwritten.
- `nonVisual`: wraps filters in `NONVISUAL(...)` for `SUMMARIZECOLUMNS` grouping so empty axis rows stay visible while measures are filtered.
- `replace`: permitted only via an explicit `@Param` binding with a default; never implicit.

### Cross-Highlight Mode
Strategy for synthesizing cross-highlight DAX from the same interaction request:
- `singleQuery`: requires schema; emits paired `__hl_` measure projections in one query (using `IGNORE` in `SUMMARIZECOLUMNS` so highlights do not retain otherwise blank rows).
- `highlightOnly`: emits only the highlight subset query in `dax`, assuming the caller already holds a cached baseline.
- `dualQuery`: emits both baseline (`dax`) and highlight (`highlightDax`) queries.
- `auto`: selects `singleQuery` when eligible on ranked or uncached queries, `highlightOnly` when baseline is cached on unranked queries, or falls back with warning diagnostics.

### Dynamic Sort & Keyset Cursor (`orderBy`, `startAt`, `stateHash`)
Server-side sorting and pagination coordinated across the AST:
- Rewrites outer `ORDER BY` (automatically applying `SortByColumn` backing columns from `ModelSchema`) and keeps inner `TOPN` ordering aligned on capped queries.
- Supports inclusive `START AT` keyset cursors guarded by a query `stateHash`; changing filters or sort invalidates the cursor, and matching cursors on capped `TOPN` queries are refused (`topNPaging: false`).

### Rewrite Status (`ok` | `degraded` | `refused`)
The 3-state outcome envelope returned by every rewrite:
- `ok`: all requested semantics applied cleanly.
- `degraded`: rewrite succeeded using a caller-permitted fallback (e.g., syntax-only mode without schema, or `auto` highlight fallback), accompanied by warning diagnostics.
- `refused`: hard failure that omits DAX and returns structured `DAXR*` diagnostics with source spans and fix hints. Never execute a refused result.

### Compatibility Tier & Dev-Time Linter (`check` / `analyzeQuery`)
Static analysis of authored DAX templates classifying each query as `Canonical`, `Hybrid`, `Parameterized`, or `Incompatible`, along with per-capability flags (`crossFilter`, `singleQueryHighlight`, `dynamicSort`, `topNPaging`) and contract diagnostics (`DAXR*` codes).

### VertiPaq SE Pushdown vs. FE Scan
Performance invariant guiding DAX codegen: prefer filter forms pushable to the Analysis Services VertiPaq Storage Engine (SE) — such as `TREATAS` and direct equality on case-insensitive models — over Formula Engine (FE) row scans such as `EXACT(UPPER(...))`, while hoisting shared predicates into deterministic `DEFINE VAR __ix_*` bindings for byte-identical cacheable output.

### Non-Goals / Boundaries
- **Not a query executor**: `dax-interact` parses, analyzes, and rewrites DAX text; callers execute queries through their own connector.
- **Not an authorization boundary**: callers must never accept untrusted DAX snippets or arbitrary model metadata from untrusted clients.
