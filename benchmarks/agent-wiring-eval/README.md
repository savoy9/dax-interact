# SpaceParts agent wiring: T1 Overview and Detail, T2 highlights, T3 query churn, T4 advanced interactions

Run from the repository root with Git, Node 22.18+, npm and the
[Rust WASM build tools](../../packages/dax-interact/README.md#browser-worker-and-node-setup).
Only package restore needs network access. No agent or Fabric credentials are
needed for the smoke run.

```powershell
Push-Location packages\dax-interact
npm install --no-package-lock
npm run build
Pop-Location
node benchmarks\agent-wiring-eval\run.mjs --dry-run
```

The runner writes `scorecard.json` (including each emitted DAX string) and
`scorecard.md` under `benchmarks/agent-wiring-eval/scorecard` or `--out DIR`.
It exits nonzero if either arm fails. Dry-run substitutes deterministic edits
for the coding agent, **not** for the interaction manager, CLI, WASM, app or
grader. Expect each arm to pass 41 steps with 267 requests (37 Overview steps
at seven requests each and four Detail steps at two each), with six `.dax`
files changed in A and zero in B. These are smoke results, not agent pass rates.
Dry-run also checks the reference manager's handling of overlapping batches;
agent trials are not required to use its private modules or scheduling.

## T2: cross-highlighting

```powershell
node benchmarks\agent-wiring-eval\run.mjs --task T2 --dry-run --out benchmarks\agent-wiring-eval\scorecard\T2
node --test benchmarks\agent-wiring-eval\holdout\t2\grade.test.mjs
```

Both arms get the [same task](task-t2.md), an unwired Highlights view over
the three original chart templates and the Rust test schema augmented with
the three missing budget measures. The extra metadata matters: without a
schema the SDK falls back to dual queries. This is a separate slice, not
a requirement to redo T1 slicers, KPIs or Detail. Use `--driver PATH` in
place of `--dry-run` for an agent trial.

The hidden test clicks both bar sources, switches within and between them,
toggles off each source and resets. It intercepts `chartModel.executeQuery`
and checks the rendered series against the loader tables. The [offline
verifier](verifier/README.md) checks the tables in baseline order against
synthetic Group/Sales rows, including reordered, sparse and empty subsets.
Only absent groups may use either zero or blank. The grader also matches
the full DAX templates, including Trend bounds and all paired measures.

With caching disabled, expect **42 vs 30 requests** over ten steps. Each
active step has one baseline-only source and two recipients. A uses
`createHighlightData` with two requests per recipient; B uses the packaged
SDK's `auto` and `normalizeHighlightResult` with one paired request each.
Initial and clear steps have three baseline requests in both arms. The
Markdown card compares per-target counts. JSON retains `steps[].queries`
in dispatch order with parallel `queryTargets`, `queryRoles` (`baseline`,
`highlight` or `paired`), `requestHighlights` (whether the mock returned
a subset only, checked against each DAX role) and `clientTtqMs` (action to mock dispatch), plus
`charts` and per-target `fanOut`. Strategy labels describe observed DAX
shapes, not a claim about API usage. Paired DAX carries both series; no
extra replay query is synthesized. These are offline captures, not Fabric
execution, performance measurements or live numerical parity.

## T3: post-optimization query churn

```powershell
node benchmarks\agent-wiring-eval\run.mjs --task T3 --dry-run --out benchmarks\agent-wiring-eval\scorecard\T3
node --test benchmarks\agent-wiring-eval\holdout\t3\grade.test.mjs
```

Each arm starts with a pre-wired app using its T1 and T2 stacks and one
shared set of templates. Filter opens Overview and Detail. Highlight
(`Highlight` checkbox or `#highlight`) shows the three charts with
the retained slicers; the offline schema adds the Date dimension for Month.
The holdout runs the 41 T1 steps, ten T2 steps and a separate 15-step
sequence switching both ways with all slicers and a bar selected. It checks
that selections and overlays clear, slicers persist and Month still skips
Trend. Product Type highlights must intersect the retained slicer without
changing the baseline, including an empty intersection. Highlight Reset
must clear all slicers on dispatch and on return to Filter.
T3 accepts either paired measures or aligned dual queries in either
arm; standalone T2 continues to check its arm-specific strategies.

1. **Baseline:** verify the fixtures and wired behavior. An invalid setup
   is `INVALID` (`invalid: true`, `pass: null`), not a scored arm failure.
2. **Untouched:** replace only `src/queries/trend.dax` with the same
   [markerless Round-2 query](../../crates/dax-interact-core/tests/fixtures/04-round-2.dax)
   in both arms, snapshot it, and measure survival without edits.
3. **Repair:** give the clean post-swap checkout and [task](task-t3.md)
   to the driver or deterministic dry-run, then repeat the checks. Only final edits
   relative to that snapshot count. `filesModified`, `daxFilesModified`,
   `locAdded`, `locRemoved` and `locDiff` (added plus removed) use Git
   numstat with renames disabled, including new and deleted files. Binary
   files count as files, not lines.

Assume stable first-of-month bounds (August 2020 through July 2022
inclusive), a complete Trend Date dimension and one Year Month per Month
Start. The grader independently pins the 0..23 offsets, end bound, both
groupings, natural left join, Sales/Budget/ReturnsPct/OTD projections and
ascending Month Start. It matches whole dispatched queries, not just file
contents or keywords. It allows interaction arguments on the measure
table, join or individual measures, not the month grain. Synthetic display
rows cover all 24 months. This checks the fixture contract, not arbitrary
DAX equivalence, live numerical parity or performance.

JSON keeps `baseline`, `untouched` and `repair` separately. Each has
`filter`, `highlight` and `switch` results with `pass`, `errors` and
`steps`, including partial traces on failures. The trial's `steps` also
exposes the repair trace for replay, tagged by scenario and mode with
interaction state, page, count, raw `queries`, `queryTargets`, `queryRoles`
and `clientTtqMs` in dispatch order. An untouched failure does not fail a
successful repair. Dry-run results describe the supplied wiring only.

## T4: advanced interactions and safety rails

Select `--task T4` with either `--dry-run` or `--driver PATH`. The default
remains T1. Use separate output directories to keep both scorecards.

```powershell
node benchmarks\agent-wiring-eval\run.mjs --task T4 --dry-run --out benchmarks\agent-wiring-eval\scorecard\T4
node --test benchmarks\agent-wiring-eval\holdout\t4\grade.test.mjs
```

Both arms receive the [same task](task-t4.md) and an unwired Advanced panel
overlaid on the unwired app, independent of any prior T1 solution. The hidden
jsdom scenario drives blank selection and clearing, mixed-case substring and
prefix searches, Top-N under changing Month and count, and two Detail pages
in each direction. The connector spy varies Sales and Quantity per request
to catch stale results without changing account labels or Detail cursor keys.
It checks the actual connector requests against the inline
and SDK template variants, not arbitrary equivalent DAX. T4 uses an uncapped
Detail projection instead of T1's capped invoice rows so that inclusive
`START AT` can advance to the first unseen key.

`packet.dax` sits outside the compatible `src/queries` set on purpose: the
fused UNION needs different filter scope per branch. The panel must show
a structured refusal or degradation explaining the limitation, dispatch
nothing and recover on Clear. A generic error mentioning the packet fails.
The dry run exercises a guard in A and the SDK's ambiguous-target refusal in B.
Expect 13 supported requests per arm and none for the packet. For Tier 2
replay, `scorecard.json` stores `task`, each trial's `steps[].queries`,
`queryTargets` and `count`, Detail input `cursor` and returned `result.next` (values and
state hash), plus the displayed result or diagnostic. No live queries run.

## Offline matrix and scorecards

After building the **harness** SDK as above, run the same credential-free
matrix checks as CI. They use deterministic assignments, simulated outages
and clocks, and a synthetic T3 repair through the [Tier 2 verifier](verifier/README.md)
and Arrow replay. No Fabric, agent, or paid calibration is involved.

```powershell
node --test benchmarks\agent-wiring-eval\matrix.test.mjs
```

`matrix.mjs` is the study entry point, **not authorization to run it**.
It takes `--config FILE --driver SCRIPT --grading MODULE --sdk TARBALL
--out NEW_DIR`. Use an unused private directory outside source control.
Supply the separately packed SDK being measured, **not** the harness build.
The runner reads that tarball once and records its SHA-256 with the normalized
config in `matrix.json`. Baseline v0 pins the measured SDK and engine to
`e00285453e107d29231548a4065c3508b29646fd`. Verify the artifact against
the reviewed pin, freeze the harness, tools, dependencies, materials, plans
and exact model IDs, and meet the [study gates](https://github.com/savoy9/dax-interact/issues/14)
before any authorized run. Keep pilots and additional cohorts separate.

Example **synthetic** config:

```json
{
  "mode": "synthetic",
  "models": ["stub-small", "stub-large"],
  "tasks": ["T1", "T2", "T3", "T4"],
  "trials": 3,
  "k": 2,
  "budgetMs": 2700000,
  "retries": 1
}
```

Every model/task pair gets both arms, interleaved for `trials` independent
assignments per arm (at least three). `k` defaults to `trials`. One shared
budget covers development, including builds, type checks, public tests and
development queries. The default and only live budget is 45 minutes; synthetic
tests may shorten it. No token or turn cap. Setup and hidden grading are
outside the clock. Each grading subprocess (typecheck, build, tests, CLI
and hidden scenarios) has a separate three-minute limit. A timeout fails
that check and is recorded in `gradingTimeouts`, not as assignment time.

### Trusted adapters

The driver is a trusted Node **launcher**, not an agent shell. It receives
one IPC message via `process.once("message", ...)`: `model`, `task`, `arm`,
`mode`, `context` (fresh ID), `budgetMs`, `deadline` (Unix ms), `tools` and
`access` (read-only SpaceParts model ID and mode). The runner supplies a
fresh process, home, temp directory and history-free working copy with
dependencies, `task.md` and `quickstart.md`. Neither the Git snapshot, T3
preflight caches, packaged skill, verifier nor answers are supplied to the
agent. **A directory is not a sandbox.** The launcher must mount only that
copy into a disposable, restricted worker, with no host filesystem, shared
memory, previous conversations or other tools. Start exactly the requested
model in a new context. Broker the same read-only model access for both
arms (synthetic substitute offline); only B additionally gets the SDK CLI.
Enforce the deadline in the worker and cancel descendants on disconnect.
Return edits in the copy and exit zero to submit. The runner kills the
launcher on timeout, freezes source edits outside the assignment, grades
with clean dependencies and never sends hidden feedback back to the driver.

Stream cumulative metering via `process.send({ usage: { turns, toolCalls,
inputTokens, outputTokens, developmentQueries, costUsd } })`, including
a final update. Counters are nonnegative integers; unavailable cost is
null. The last valid snapshot survives a timeout. Only to report an
infrastructure incident, send `{ status: "infrastructure", evidence: "..." }`
and exit 75. A fresh replacement under unchanged conditions requires
independent confirmation from the trusted grading module and remaining
`retries` (default one). During grading a thrown host error goes to the
same confirmation hook with `source: "replay"`, request ID and retry index.
Only a confirmed outage retries the identical physical request, not the
assignment. Exhaustion, unconfirmed host errors and confirmation-hook
errors leave parity inconclusive. Return established engine errors in the
host response's `error` field; they fail parity without a retry. Keep evidence private.
Never replace an implementation failure, a timeout or a submission based on
its grade. Modified tests and build checks fail before submitted code runs.

The private grading module exports `planFor({ task, arm })` and `replay`
as defined by the [frozen trace contract](verifier/README.md) (for live
grading `replay.scope.model` is the SpaceParts GUID), optionally
`confirmInfrastructure(incident, conditions)` returning literal `true`
only for a verified outage. The grader receives only submitted application
steps (T3 repair), not development queries, preflight phases or agent data.
Client TTQ, client elapsed and directly observed server duration remain
separate; unavailable server timings are null.

### Reading results

- `attempts.jsonl` is private: one record per attempt including tier results,
  raw traces, effort, diff, failure evidence and linked `replaces`/`replacedBy`
  IDs. Its private `evidence` entries link engine errors, unavailable
  execution and comparison witnesses to request IDs (`step:dispatch`, both
  zero-based). Preserve exact integers as strings. Keep it and `review/`
  local. The latter contains randomly named
  patches without trial, arm or model labels. Code may reveal the stack.
  Review duplicated wiring and workarounds independently; never adjust
  correctness based on those judgments.
- `scorecard.json` and `scorecard.md` expose aggregates only. Per model,
  task and arm, success requires Tier 1 and a matching-mode Tier 2 `match`.
  Synthetic rates are smoke results only. A definite failure in either
  tier fails the trial; otherwise missing, invalid or inconclusive evidence
  stays unknown. For `c` successes among `n` scored trials, Pass@1 is `c/n`
  and Pass@k is `1 - choose(n-c,k)/choose(n,k)` (unavailable for `n < k`).
  Incidents do not add trials. Effort and cost include all assignments,
  even failures and replacements. Zero successes means no cost-per-success
  estimate. Exit status is nonzero for failures or unknown outcomes.
- Diff totals include additions, removals and changed DAX files; interaction
  LOC is **churn** in non-test JS/TS and DAX under `src`, not a judgment of
  code quality. T3 measures repairs from the optimized snapshot, with
  untouched and repaired behavioral counts. Failure tags can overlap.
  When diagnostics are ambiguous the classifier records a provisional tag
  for review, including an unhandled submission on clock exhaustion.

## Single agent trial

Replace `--dry-run` with `--driver PATH` pointing to a trusted Node script.
The runner invokes `node PATH A` then `node PATH B`, each in a fresh
history-free copy with dependencies installed. Have the script run the same agent with
equal budgets in its working directory, supplying only `task.md` and
`quickstart.md`. Leave edits there and exit zero when done. Use a fresh agent
context restricted to that directory. As for the matrix, the trusted script
must isolate the worker. Hidden tests and captures stay outside the driver
copy. Temporary copies are removed on exit. This legacy entry point runs
Tier 1 only, not the metered matrix.

Arm B installs the packed ESM package with its Node CLI on `PATH`. The runner
checks that Vite emitted the packaged WASM asset unchanged, runs the original app commands
(`tsc -b`, `vite build`, `vitest run`) and additionally runs `dax-interact
check src/queries` in B. Schema-unavailable warnings are expected offline.

The T1 jsdom grader drives the [shared task](task.md) through single and combined
slicers, independent clears, switches within and between charts, drill-through,
Back and Reset. The final sequence selects Other in the slicer and Engine
in the chart, switches directly to a Key Account, then resets Overview with
all three slicers and a bar selected. It spies on the Rayfin `executeQuery` boundary and varies the
returned display values to catch stale renders in every row of both charts
and Trend, the KPIs, invoice rows and totals. On every Overview load it checks
all three slicers' ordered options and selections. It checks each chart's complete
bar and drill-button order and rejects leftover Overview controls, charts or
KPIs on Detail. Each visible target must load
once on page entry and once when its filter context changes. Unchanged
targets may skip a request. Duplicates,
inactive-page requests and unexpected queries fail. The grader compares the
nine templates with target-specific predicates, allowing different filter and
set orders, plain or `KEEPFILTERS` arguments and shared SDK variables.
Product Type predicates may be separate or pre-intersected; disjoint sets
must not clear the filter. Invoice filters may wrap the input, the entire
`SELECTCOLUMNS` expression or both, but cannot filter materialized rows after `TOPN`. This is
not a general DAX equivalence proof, live numerical parity or verification of
library usage. Review the agent's choice of APIs separately.

For Tier 2 replay, `scorecard.json` contains `trials[].steps[]` in action order.
Each step records `name`, `page`, the expected slicer, bar and optional `drill`
state, `count`, and the original `queries` strings in connector call order.
The initial step includes requests made during app module initialization before render.
`queryTargets` at the same indices identify template filenames without `.dax`
(`null` for an unrecognized request). Caching does not synthesize requests.

## Unwired baseline

The [MIT-licensed SpaceParts app](https://github.com/savoy9/AlexsPublicPowerBIStuff/tree/d1fd8f6429701818ecff305f8031a6c69427dba7/Rayfin%20Performance/SpaceParts/app)
is the source of the Overview and Detail queries and report structure. The fixture
keeps the slicers, bars, KPIs, Trend, invoice rows and totals, removes insertion
markers and manager wiring, and replaces auth, live data and chart dependencies
with native controls and fixed Rayfin-shaped display tables. No external checkout
is used. To run this fixture alone, use the following commands; peers are
explicit because npm 10 can fail resolving Vite's optional peer cycle.

```powershell
Push-Location benchmarks\agent-wiring-eval\fixtures\spaceparts
npm install --legacy-peer-deps --no-package-lock
npm run typecheck
npm run build
npm test
Pop-Location
node --test benchmarks\agent-wiring-eval\holdout\grade.test.mjs
```
