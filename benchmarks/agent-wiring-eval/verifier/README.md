# Offline result parity smoke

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
