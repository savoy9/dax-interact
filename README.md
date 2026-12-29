# dax-interact

**Make hand-tuned DAX interactive, without chopping it up for filter placeholders.**

`dax-interact` applies slicers, cross-filters, highlights, sorting and paging to the DAX behind your Fabric / Rayfin visuals. You write an ordinary `EVALUATE`. It parses the query and, for each user interaction, returns a rewritten one for your connector to run.

## The problem

Interactive apps often add filters by splicing strings into a marker such as `/*__FILTER_ARGUMENTS__*/`. That works for a simple query. It gets fragile once you optimize one:

- A query with several `VAR`s may need the same filter in more than one place, and not in others.
- A bare `TREATAS` in the wrong spot can silently override a filter you wrote on purpose.
- Cross-highlighting, sorting and paging each need their own hand-written plumbing.
- Every time you tune the query, you have to re-check the markers.

`dax-interact` works on the syntax tree and, when you supply one, your model's metadata, so it can decide where each filter belongs.

## Install

With Node 22.3 or newer, install the SDK and CLI together. The npm package includes the WASM engine; consumers need neither Rust nor a native binary.

```sh
npm install dax-interact
npx dax-interact check query.dax
```

Until the [first npm release](docs/releasing.md), use `npm install ./dax-interact.tgz` with the tested release artifact instead, or [build from source](#build-from-source-powershell).

## Example

This trend query has no markers:

```dax
EVALUATE
VAR WindowStart = [Trend start month]
VAR WindowEnd = [Trend end month]
RETURN
SUMMARIZECOLUMNS(
    'Trend Date'[Year Month],
    'Trend Date'[Month Start],
    FILTER(
        ALL('Trend Date'),
        'Trend Date'[Month Start] >= WindowStart &&
        'Trend Date'[Month Start] <= WindowEnd
    ),
    "Sales", IGNORE([Trend Net sales EUR]),
    "Budget", IGNORE([Trend Budget EUR]),
    "ReturnsPct", IGNORE([Trend Returns & warranty %]),
    "OTD", IGNORE([Trend On-time delivery %])
)
ORDER BY 'Trend Date'[Month Start] ASC
```

A user picks a key account. The filter has to affect the two measures that set the date window as well as the main grouping:

```dax
DEFINE
VAR __ix_f1 = TREATAS({ "Macrohard Systems" }, 'Customers'[Key Account Name])
EVALUATE
VAR WindowStart = CALCULATE([Trend start month], KEEPFILTERS(__ix_f1))
VAR WindowEnd = CALCULATE([Trend end month], KEEPFILTERS(__ix_f1))
RETURN
SUMMARIZECOLUMNS(
    'Trend Date'[Year Month],
    'Trend Date'[Month Start],
    FILTER(
        ALL('Trend Date'),
        'Trend Date'[Month Start] >= WindowStart &&
        'Trend Date'[Month Start] <= WindowEnd
    ),
    KEEPFILTERS(__ix_f1), "Sales", IGNORE([Trend Net sales EUR]),
    "Budget", IGNORE([Trend Budget EUR]),
    "ReturnsPct", IGNORE([Trend Returns & warranty %]),
    "OTD", IGNORE([Trend On-time delivery %])
)
ORDER BY 'Trend Date'[Month Start] ASC
```

This output is from a run without a model schema, so the result status is `degraded` (syntax-only analysis). With a schema, placement also follows your model's relationships.

## What you get

- **Your query stays readable.** No markers. With no active interactions, you get the query back unchanged.
- **Model-aware placement.** Filters go where relationships say they apply, and intersect your authored filters by default. Comment hints or explicit `@Param` bindings override automatic placement.
- **More than slicers.** Sets, ranges, blanks, text search, date parts, Top N, cross-highlighting, dynamic sort and keyset paging use one request format.
- **It refuses rather than guesses.** An ambiguous rewrite returns a diagnostic with a source location and no DAX.
- **You can see why.** Opt into an explanation of each placement and highlight decision.
- **Catch problems before users do.** Lint queries from the CLI, CI or a Vite build.
- **Runs where your app runs.** One Rust engine ships as a native CLI and as WASM for browsers, workers and Node. An adapter accepts `@microsoft/fabric-interaction-manager` selections.

## Using it

```ts
import { DaxClient } from "dax-interact";

const client = new DaxClient({ schema });
const prepared = await client.prepare({ dax });
try {
  const result = await prepared.rewrite({
    filters: [
      { kind: "set", column: { table: "Customers", column: "Key Account Name" }, values: ["Macrohard Systems"] },
    ],
  });
  if (result.status === "refused") throw new Error(JSON.stringify(result.diagnostics));
  // Pass result.dax to your connector.
} finally {
  prepared.release();
  client.dispose();
}
```

Reuse the prepared query across interactions and dispose the client only on teardown. For one-shot calls use `client.rewrite(dax, request)`. To check a folder of queries:

```sh
npx dax-interact check queries --schema schema.json --strict
```

Run [`npx dax-interact init`](docs/reference.md#initialize-a-project) at the project root to discover local queries and model metadata without editing application code. Assign schemas and shared parameter bindings in the [project configuration](docs/reference.md#project-configuration), then run `npx dax-interact check` from anywhere in the project. Ordinary `.dax` files need no individual registration.

`--strict` fails on warnings. In the trend example, `ALL('Trend Date')` supplies rows for the date window. A selection on that same table still intersects the window, so the query passes with a schema. A percent-of-total denominator or `RANKX` population also passes when the numerator or current value still responds to interactions. For a `VAR`, placement must reach its initializer, not just the expression that reads it. For an explicit aggregate like `COUNTROWS('Regions')`, customer selections must be able to reach `Regions` in the model for a customer reset to be exempt.

By contrast, `CALCULATE([Sales], ALL('Customers'))` as a displayed value warns even for a deliberate total. A nested `SUMMARIZECOLUMNS` also warns if the interaction reaches only an outer `ROW` and cannot intersect the inner reset. `DAXR3010_FILTER_RESET` names the affected table or columns (or all tables for a global reset). Unrecognized uses and variables shared with a displayed total still warn. `filter-target` and `ignore-filters` control placement, not warning suppression.

The same rules apply to `ALLNOBLANKROW`, `ALLEXCEPT` (except the fields it preserves) and `ALLCROSSFILTERED` (including filters propagated through relationships). As a `CALCULATE` modifier, `ALLSELECTED` normally keeps external selections in a visual total. But `COUNTROWS(ALLSELECTED('Customers'[Key]))` can ignore cross-filters from other columns. Inside a row expression, `ALLSELECTED` restores the nearest iterator's selection for each column. `VALUES('Customers'[Key])` keeps selected keys only if it receives the interaction. An `ignore-filters` variable or `ALL('Customers'[Key])` can restore all keys. The linter warns when it cannot establish whether an iterator input preserves the selection. For an unrecognized function with a known table as its first argument, it checks later arguments for a possible wider selection without assuming the function hides an outer iterator.

Before deploying a model change, run [`npx dax-interact schema diff old.json new.json queries`](docs/reference.md#compare-model-schemas). It lists changed model objects and queries whose tier or diagnostics change, and exits 1 if a query newly fails `check` or loses support.

## What it is not

- **Not a query executor.** It returns DAX; you run it.
- **Not a security boundary.** Never let untrusted clients author DAX or supply model metadata.
- **Not a proof of equivalence.** Validate results against your own model before deploying. The test corpus uses data-free templates with representative, not production, metadata.

## Learn more

- [Rayfin agent skill](packages/dax-interact/skills/dax-interact/SKILL.md) and [filter and highlight examples](packages/dax-interact/skills/dax-interact/examples.md): included in the SDK tarball.
- [Interaction requests and rewrite behavior](docs/reference.md): predicates, bindings, highlighting, paging and diagnostics.
- [Diagnostic reference](docs/diagnostics.md): causes, examples and fixes. Run `npx dax-interact explain DAXR3010_FILTER_RESET` for one code.
- [TypeScript SDK and Node CLI](packages/dax-interact/README.md): browser setup, Fabric adapter, highlight results and build checks.
- [Changelog and compatibility policy](CHANGELOG.md) and [maintainer release steps](docs/releasing.md).
- [Glossary](GLOSSARY.md): the project's vocabulary.
- [Agent-wiring benchmark](benchmarks/agent-wiring-eval/README.md): compares marker splicing with AST rewriting in small Vite apps.

## Build from source (PowerShell)

With Rust stable:

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked -p dax-interact-cli
$f = 'crates\dax-interact-core\tests\fixtures'
$cli = (Resolve-Path '.\target\release\dax-interact.exe').Path
& $cli check $f --schema "$f\schema.json" --json
& $cli rewrite "$f\invoice-lines.dax" --request "$f\sort.json" --schema "$f\schema.json" --json
& $cli bench "$f\04-round-2.dax" --request "$f\request.json" --schema "$f\schema.json" --iterations 1000
```

For the SDK, use Node 22.3+ and match the wasm-bindgen CLI to `Cargo.lock`. Continue in the same shell so SDK tests can compare against the native executable. Browser tests require Google Chrome.

```powershell
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
$env:DAX_INTERACT_CLI = $cli
Set-Location packages\dax-interact
npm ci
npm run build
npm run typecheck
npm test
npm run bench
```

`npm run bench` measures local cold preload and first-block and steady prepared rewrite p95 across the six SpaceParts templates. It also measures warm preparation p95 for a projected summary and a join (50 warm-ups, 300 fresh plans each, releasing between calls). Run it on your target hardware.

The engine is built on [dax-core v0.4.0](https://github.com/savoy9/DaxParse-RS/tree/v0.4.0). Keep `Cargo.lock` committed and build with `--locked`.

## License

[MIT](LICENSE)
