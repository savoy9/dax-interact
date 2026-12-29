# SpaceParts Tier 2 verification

## Frozen application traces

Run the credential-free capture and reporting tests from the repository root
with Node 22+, without installing dependencies:

```sh
node --test benchmarks/agent-wiring-eval/verifier/grade.test.mjs
```

For the **end-to-end offline** check, build the harness SDK (see the
[build prerequisites](../README.md)) and run all verifier tests:

```powershell
Push-Location packages\dax-interact
npm ci
npm run build
Pop-Location
node --test benchmarks\agent-wiring-eval\verifier\*.test.mjs
```

`grade.mjs` is a trusted-harness module, **not** part of the trial app. Call it
after submission, once per trial. Use the existing scorecard's `task` and
`trials[i]`, not the agent's query history or a concatenation of captures.
Only `trial.steps` is consumed (T3: the tagged repair trace, never the baseline
or untouched phase). Keep development queries separate. Never return the
report, references or grader to an arm for a repair attempt.

```js
import { gradeTrial } from "./grade.mjs";
import { runVerification, compareEvidence, loadBaseline } from "dax-interact/verification/replay";

// Private harness inputs: a reviewed plan, local baseline directories,
// a matching execution scope, and a host runner. No credentials in the plan.
for (const [index, step] of plan.steps.entries()) {
  if (Object.keys(step.targets).length) step.reference = await loadBaseline(directories[index]);
}
const tier2 = await gradeTrial({
  task: scorecard.task, trial: scorecard.trials[i], plan, mode: "synthetic",
  replay: { mode: "synthetic", runVerification, compareEvidence, scope, runner: offlineRunner },
});
```

Use the **harness** build of the shared replay module, not the SDK revision
being measured. `grade.test.mjs` isolates the trace and reporting contracts
with a replay double. `replay.test.mjs` uses the real mapper, Arrow baseline
save/load, replay and typed comparator with synthetic host responses. It
checks T1 invoice dispatch, cached T1/T3 filters and T2 dual/paired traces, including swapped
values, BLANK versus zero, an intentional empty table, truncation and engine
errors. Temporary baselines are removed after each test. No DAX is executed
on Fabric; neither these tests nor the older smoke below establish live parity.

### Private plan and evidence

Freeze `{ task, steps, mappings }` independently of the candidate. Author and
validate the reference DAX separately, preferably over closed historical
periods. Keep it, the reviewed typed Arrow baselines and full captures **local,
outside the trial workspace and out of source control**. Do not derive expected
targets, values, eligibility or tolerances from either arm. The plan defines
the scope of the grade; use the full reviewed task sequence for the study.

- Each ordered step declares `name`, `page`, T3 `scenario` and `mode` when
  applicable, and the exact captured state fields (`month`, `systems`,
  `productTypes`, `account`, `type`, `drill`, `cursor` where present). Use
  cursor values or null, not an implementation-specific state hash. The
  reference scenario ID is `<task>:<zero-based index>`; its `interaction` is
  `{ name, page, scenario?, mode?, state }`, with only present state fields in
  `state`. Preserve empty strings, empty arrays and explicit nulls.
- `targets` declares required logical outputs, independent of dispatch strategy. For
  example, `{ trend: { baseline: "positive", highlight: "intentionalEmpty" } }`
  requires both `trend:baseline` and `trend:highlight`. A positive reference
  must contain rows; an intentional empty must have a typed empty table. At
  least one positive is required. Only the T4 packet has `targets: {}`: the
  visible refusal/degradation is checked again, with no execution or baseline.
  For T1 and T3 filter steps, list all expected targets even when the app can
  reuse an unchanged result. Reuse requires a matching prior step in the same
  page, scenario, mode and execution scope, with an equivalent Tier 1 query.
  Recheck the cached table against the current reference. Never replay a
  request the app did not make.
- `mappings[target][role]` is an array of shared output mappings for the
  single physical result set. For example, a synthetic baseline projection
  is `[{ output: "trend:baseline", columns: [{ from: "Sales" }] }]`. Map **all**
  physical columns and rows. The `paired` entry maps both named outputs,
  including the group columns and renamed `__hl_` measures; `highlight`
  maps only the selected series. For sparse subsets, declare grouping `keys`
  in the reference policy for the highlighted output and use the same logical
  column names and order as the baseline. The shared highlight normalizer
  aligns each mapped series to its own baseline before value comparison.
  This is not a membership claim: an absent group and a selected BLANK can
  display the same value. Paired steps report `membership: "inconclusive"`
  independently of numerical parity. BLANK is never zero.
- T1 and T4 default omitted roles to `baseline`. T2 requires dual requests
  in A and paired requests in B for highlighted recipients. T3 accepts either
  strategy per recipient. Missing, skipped, duplicated, extra or out-of-order
  interactions and inconsistent parallel arrays block replay. Physical requests
  retain connector order. Only `invoice-lines` gains the session-scoped
  [invoice measure](https://github.com/savoy9/AlexsPublicPowerBIStuff/blob/d1fd8f6429701818ecff305f8031a6c69427dba7/Rayfin%20Performance/SpaceParts/measures/invoice-line-sales-eur.dax),
  within the existing `DEFINE` if present. The capture is unchanged.

The host supplies `scope` (model, effective identity, security context and
optional data version) and `runner(request, scope)`. Return the declared typed
`resultSets` in order, `clientElapsedMs` when available and `serverDurationMs`
only if observed directly. For a confirmed engine error, even in a successful
HTTP response, return `{ error, resultSets: [] }`. Throw for unavailable
execution (e.g. transport errors); signal truncation with `complete: false`.
The optional `recordEvidence` callback on `gradeTrial` receives private
request-linked errors and local comparison witnesses, never part of the
shareable report. The shared verifier checks
compatibility and applies the baseline's comparison policy. Freshness is
advisory. For an authorized live run only, use `live` for both modes, the
published SpaceParts model and `approved` baselines. Synthetic mode requires
`synthetic` baselines. No live model access, paid trial or publication is
part of the offline procedure.

`gradeTrial` returns `{ mode, verdict, pass, steps, reason? }`. `match` is true;
`different` and `executionFailure` are false; `invalidTest` (bad plan, setup
or control) and `inconclusive` (missing/incompatible evidence) are null. A
study success requires Tier 1 and **live** Tier 2. The shareable steps contain
only their index, verdict (`noRequest` for the packet), freshness, application
`requestCount`, replay `executedCount`, optional `reusedCount` and ordered request metrics (target,
role, `clientTtqMs`, `clientElapsedMs`, `serverDurationMs`). Missing times
stay null, including TTQ on older T4 captures. Do not append host errors,
DAX, values, interaction state or local evidence to a shared report.

## Standalone offline result parity smoke

From the repository root with Node 22+, no install or credentials:

```sh
node benchmarks/agent-wiring-eval/verifier/verify.mjs
node --test benchmarks/agent-wiring-eval/verifier/verify.test.mjs
```

The first command checks `synthetic.json` against `manifest.json`. To substitute
both inputs, append the manifest path then the artifact path. Success prints a
JSON scorecard to stdout. The first failure prints JSON to stderr and exits 1.
For a negative control, swap only the two product-type `Sales` values in a copy
of the artifact. Counts and totals still match, but the comparison must fail.

These are invented, normalized SpaceParts examples, not Fabric results or
performance measurements. The existing holdout captures query text, not these
tables. This command neither executes DAX nor consumes raw trial captures,
aligns highlights, or grades the full interaction suite.

- The trusted manifest pins `artifactId` and lists unique case IDs (arm,
  interaction and target). Each needs exactly one unskipped record. Extra
  records fail. Each named `requiredChecks` entry must be literal `true` in
  `checks`, even for an `intentionalEmpty` subset. Both sides of that subset
  must be empty; every `positive` must have rows and at least one is required.
- Rows contain exactly the declared keys and measures. Keys are JSON scalars
  compared without coercion; normalize dates to ISO strings before comparison.
  Use strings for identifiers outside JavaScript's safe integer range.
  Each measure specifies an absolute tolerance in its own units (0 for exact).
  Only `null` means blank; it is neither zero nor an absent column or group.
  `ordered` checks positions; otherwise rows match one-to-one including
  duplicates. Use small synthetic tables, not large extracts.
- Each record describes one target interaction. `appliedStrategy` is an
  observed label, not inferred from `requestCount`. `clientTtqMs` measures
  client time to query; absent or null `serverDurationMs` stays null, not
  zero or client time. These observations are reported, not performance gates.
