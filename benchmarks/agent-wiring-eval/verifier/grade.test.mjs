import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { gradeTrace } from "../holdout/grade.mjs";
import { cases } from "../holdout/t2/cases.mjs";
import { gradeTrial } from "./grade.mjs";

const template = target => readFileSync(new URL(`../fixtures/spaceparts/src/queries/${target}.dax`, import.meta.url), "utf8");
const positive = { baseline: "positive" };

// Exercise the shared API boundary, not a second comparator. Only the private
// plan supplies expectations; the fake host never reads a submitted trace.
function synthetic({ task, plan, trial }) {
  const calls = [];
  plan.mappings = {};
  for (const [index, spec] of plan.steps.entries()) {
    const { name, page, targets, scenario, mode, ...state } = spec;
    const interaction = { name, page, ...(scenario && { scenario, mode }), state };
    const outputs = {};
    for (const [target, series] of Object.entries(targets)) {
      const mappings = plan.mappings[target] ??= {};
      for (const [role, control] of Object.entries(series)) {
        const output = `${target}:${role}`;
        mappings[role] = [{ output, columns: [{ from: "Sales" }] }];
        outputs[output] = { rows: control === "positive" ? [[42]] : [] };
      }
      if (series.highlight) mappings.paired = [...mappings.baseline,
        { output: `${target}:highlight`, columns: [{ from: "__hl_Sales", as: "Sales" }] }];
    }
    const local = { status: "captured", complete: true, approval: "synthetic", scenarioId: `${task}:${index}`,
      interaction, outputs };
    spec.reference = { getLocal: () => local };
  }
  const replay = {
    mode: "synthetic", scope: { model: "fixture", effectiveIdentity: "local", securityContext: "test" },
    runner: async () => ({ resultSets: [], clientElapsedMs: 12 }),
    async runVerification({ plan, interaction, scope, runner }) {
      calls.push({ ...plan, interaction });
      const outputs = {};
      for (const request of plan.requests) {
        await runner(request, scope);
        for (const { output } of request.resultSets[0].mappings) {
          const empty = interaction.name === "switch product" && output === "trend:highlight";
          outputs[output] = { rows: empty ? [] : [[42]] };
        }
      }
      const local = { status: "captured", complete: true, outputs, requests: plan.requests };
      return { getLocal: () => local };
    },
    compareEvidence(reference, candidate) {
      return { summary: { status: "match", freshness: "different",
        candidate: { physicalQueryCount: candidate.getLocal().requests.length } },
      localDetails: { error: "secret engine message", rows: [["Orbit"]] } };
    },
  };
  return { task, mode: "synthetic", trial, plan, replay, calls };
}

function detail(arm = "A") {
  const drill = { field: "KeyAccount", value: "Orbit" };
  const state = { name: "drill account", drill, month: "", systems: [], productTypes: [], account: "", type: "" };
  const filter = `TREATAS({"Orbit"}, 'Customers'[Key Account Name])`;
  const rows = template("invoice-lines").replace("'Invoices')", `'Invoices', ${arm === "A" ? filter : "KEEPFILTERS(__ix_f1)"})`);
  const totals = template("invoice-kpis").trimEnd().slice(0, -1) + `, ${filter})`;
  const queries = [totals, arm === "A" ? rows : `DEFINE VAR __ix_f1 = ${filter}\n${rows}`];
  const { steps, errors } = gradeTrace([{ ...state, queries, clientTtqMs: [0, 4] }]);
  assert.deepEqual(errors, []);
  const spec = { ...state, page: "detail", targets: { "invoice-lines": positive, "invoice-kpis": positive } };
  return synthetic({ task: "T1", trial: { arm, steps }, plan: { task: "T1", steps: [spec] } });
}

test("replay only submitted dispatches; supply the invoice measure once without altering captures", async () => {
  for (const arm of ["A", "B"]) {
    const input = detail(arm);
    input.trial.developmentQueries = ["secret exploratory DAX"];
    const frozen = structuredClone(input.trial);
    const seen = input.calls;
    input.replay.runner = async ({ id }, scope) => {
      assert.equal(scope, input.replay.scope);
      return { resultSets: [], clientElapsedMs: 12, serverDurationMs: id === "0:0" ? 0 : undefined };
    };
    const report = await gradeTrial(input);
    assert.deepEqual(input.trial, frozen);
    assert.equal(seen.length, 1);
    assert.deepEqual(seen[0].interaction.state.drill, frozen.steps[0].drill);
    const [totals, rows] = seen[0].requests;
    assert.equal(totals.dax, frozen.steps[0].queries[0]);
    assert.equal(rows.dax.match(/\bDEFINE\b/gi).length, 1);
    assert.match(rows.dax, /^DEFINE\s+MEASURE 'Invoices'\[Invoice line sales EUR\] =\s+IF\(HASONEVALUE/);
    assert.match(rows.dax, /DIVIDE\(SELECTEDVALUE\('Invoices'\[Net Invoice Value\]\), MAXX\('Invoices', RELATED\('Budget Rate'\[Rate\]\)\)\)/);
    assert.ok(rows.dax.endsWith(frozen.steps[0].queries[1].replace(/^DEFINE /, "")));
    assert.equal(report.pass, true);
    assert.equal(report.mode, "synthetic");
    assert.deepEqual(report.steps, [{
      index: 0, requestCount: 2, executedCount: 2, verdict: "match", freshness: "different", requests: [
        { target: "invoice-kpis", role: "baseline", clientTtqMs: 0, clientElapsedMs: 12, serverDurationMs: 0 },
        { target: "invoice-lines", role: "baseline", clientTtqMs: 4, clientElapsedMs: 12, serverDurationMs: null },
      ],
    }]);
    assert.doesNotMatch(JSON.stringify(report), /Orbit|secret|EVALUATE|drill account|referenceRows/);
  }
});

function highlight(arm) {
  const plan = { task: "T2", steps: [] };
  const trial = { arm, steps: [] };
  for (const { name, account, type, subset } of cases) {
    const state = { name, ...(account && { account }), ...(type && { type }), page: "overview" };
    const targets = {};
    const queryTargets = [];
    const queryRoles = [];
    for (const id of ["accounts", "product-types", "trend"]) {
      const selected = subset?.[id];
      targets[id] = selected ? { ...positive, highlight: Object.keys(selected).length ? "positive" : "intentionalEmpty" } : positive;
      const roles = !selected ? ["baseline"] : arm === "A" ? ["baseline", "highlight"] : ["paired"];
      for (const role of roles) {
        queryTargets.push(id);
        queryRoles.push(role);
      }
    }
    plan.steps.push({ ...state, targets });
    trial.steps.push({ ...state, count: queryRoles.length, queryTargets, queryRoles,
      requestHighlights: queryRoles.map(role => role === "highlight"),
      queries: queryRoles.map((role, i) => `EVALUATE ROW("request", ${i}) // ${role}`),
      clientTtqMs: queryRoles.map((_, i) => i) });
  }
  return { task: "T2", plan, trial };
}

test("T2 accounts for the same logical outputs, including empty subsets, in 42 dual vs 30 paired requests", async () => {
  const outputs = [];
  for (const arm of ["A", "B"]) {
    const input = synthetic(highlight(arm));
    const report = await gradeTrial(input);
    const logical = input.calls.map((step, i) => {
      assert.deepEqual(step.requests.map(r => r.dax), input.trial.steps[i].queries);
      return step.requests.flatMap(request => request.resultSets[0].mappings.map(m => m.output));
    });
    assert.equal(report.verdict, "match");
    assert.equal(report.steps.reduce((sum, step) => sum + step.requestCount, 0), arm === "A" ? 42 : 30);
    assert.ok(logical[4].includes("trend:highlight"));
    outputs.push(logical);
  }
  assert.deepEqual(outputs[0], outputs[1]);
});

test("T3 grades only the final tagged trace, allowing either highlight strategy for either arm", async () => {
  for (const arm of ["A", "B"]) {
    const { plan, trial } = highlight(arm);
    trial.arm = arm === "A" ? "B" : "A";
    plan.task = "T3";
    trial.baseline = trial.untouched = { steps: [{ queries: ["not a repair"] }] };
    for (const items of [trial.steps, plan.steps]) {
      for (const step of items) Object.assign(step, { scenario: "highlight", mode: "highlight" });
      items.push({ ...items[0], scenario: "switch" });
    }
    const input = synthetic({ task: "T3", trial, plan });
    const report = await gradeTrial(input);
    assert.equal(report.steps.length, 11);
    assert.equal(report.verdict, "match");
    trial.steps.at(-1).scenario = "highlight";
    assert.equal((await gradeTrial(input)).verdict, "inconclusive");
  }
});

test("T4 packet is a checked no-request interaction, not an empty query result or a skipped case", async () => {
  const packet = { name: "packet", page: "overview", count: 0, queries: [], queryTargets: [],
    result: { status: "refused", diagnostics: [{ code: "LIMIT", message: "Unsupported UNION packet." }] },
    alert: "refused LIMIT Unsupported UNION packet." };
  const next = { name: "ascending next", page: "detail", cursor: { values: [309], stateHash: "private" },
    queries: ["EVALUATE ROW(\"id\", 309)"], count: 1, queryTargets: ["detailRows"] };
  const trial = { arm: "B", steps: [next, packet] };
  const plan = { task: "T4", steps: [
    { name: next.name, page: "detail", cursor: [309], targets: { detailRows: positive } },
    { name: "packet", page: "overview", targets: {} },
  ] };
  const input = synthetic({ task: "T4", trial, plan });
  const report = await gradeTrial(input);
  assert.equal(report.pass, true);
  assert.equal(input.calls.length, 1);
  assert.deepEqual(input.calls[0].interaction.state.cursor, [309]);
  assert.equal(report.steps[0].requests[0].clientTtqMs, null);
  assert.deepEqual(report.steps[1], { index: 1, requestCount: 0, executedCount: 0, requests: [],
    verdict: "noRequest", freshness: "unknown" });
  packet.alert = undefined;
  assert.equal((await gradeTrial(input)).verdict, "inconclusive");
  packet.alert = "refused LIMIT Unsupported UNION packet.";
  packet.result.status = "ok";
  assert.equal((await gradeTrial(input)).verdict, "inconclusive");
  packet.result.status = "refused";
  Object.assign(packet, { queries: ["EVALUATE ROW(\"leak\", 1)"], count: 1, queryTargets: ["accounts"] });
  assert.equal((await gradeTrial(input)).verdict, "inconclusive");
});

test("reject incomplete, reordered, mismatched and duplicate traces before the first dispatch", async () => {
  for (const change of [
    steps => steps.pop(), steps => steps.push(steps[0]), steps => steps.reverse(),
    steps => steps[3] = steps[2], steps => steps.at(-1).skipped = true,
    steps => steps[1].account = "wrong", steps => steps[1].count--,
    steps => steps[1].queries[0] = "", steps => steps[1].queryTargets[1] = null,
    steps => steps[1].queryTargets[0] = "trend", steps => steps[1].queryRoles[2] = "baseline",
    steps => delete steps[1].queryRoles, steps => steps[1].requestHighlights[2] = false,
    steps => steps[1].clientTtqMs.pop(), steps => steps[1].clientTtqMs[2] = -1,
    steps => {
      const step = steps[1];
      for (const key of ["queries", "queryTargets", "queryRoles", "requestHighlights", "clientTtqMs"]) step[key].pop();
      step.count--;
    },
  ]) {
    const input = synthetic(highlight("A"));
    change(input.trial.steps);
    const report = await gradeTrial(input);
    assert.equal(input.calls.length, 0);
    assert.equal(report.verdict, "inconclusive", String(change));
    assert.equal(report.pass, null);
  }
});

test("an empty positive or populated intentional empty invalidates the reference, not the submission", async () => {
  const input = synthetic(highlight("B"));
  input.plan.steps[4].reference.getLocal().outputs["trend:highlight"].rows.push([0]);
  assert.equal((await gradeTrial(input)).verdict, "invalidTest");
  const empty = detail();
  empty.plan.steps[0].reference.getLocal().outputs["invoice-lines:baseline"].rows = [];
  assert.equal((await gradeTrial(empty)).verdict, "invalidTest");
  assert.equal(empty.calls.length, 0);
});

test("distinguish observed differences, incomplete evidence and engine errors without reporting local details", async () => {
  for (const [status, verdict, pass] of [
    ["different", "different", false], ["inconclusive", "inconclusive", null], ["unknown", "inconclusive", null],
  ]) {
    const input = detail();
    input.replay.compareEvidence = () => ({ summary: { status, candidate: { physicalQueryCount: 2 } } });
    const report = await gradeTrial(input);
    assert.equal(report.verdict, verdict);
    assert.equal(report.pass, pass);
    assert.equal(report.steps[0].freshness, "unknown");
  }
  for (const [verdict, change] of [
    ["executionFailure", e => Object.assign(e, { status: "executionFailed", error: "secret engine error" })],
    ["inconclusive", e => e.complete = "true"],
    ["inconclusive", e => delete e.outputs["invoice-lines:baseline"]],
    ["inconclusive", e => e.outputs.extra = { rows: [] }],
    ["inconclusive", e => e.requests.pop()],
  ]) {
    const input = detail();
    const run = input.replay.runVerification;
    input.replay.runVerification = async options => {
      const candidate = await run(options);
      change(candidate.getLocal());
      return candidate;
    };
    const report = await gradeTrial(input);
    assert.equal(report.verdict, verdict);
    assert.equal(report.pass, verdict === "executionFailure" ? false : null);
    assert.doesNotMatch(JSON.stringify(report), /secret/);
  }
});

test("require actual dispatches, valid timing evidence and compatible approved scenarios", async () => {
  for (const change of [
    input => delete input.replay.runner,
    input => input.replay.runner = async () => ({ serverDurationMs: -1 }),
    input => input.replay.runner = async () => ({ clientElapsedMs: Infinity }),
    input => input.replay.runVerification = async () => input.plan.steps[0].reference,
    input => input.plan.steps[0].reference.getLocal().scenarioId = "other",
    input => input.plan.steps[0].reference.getLocal().interaction.name = "other",
    input => input.plan.steps[0].reference.getLocal().complete = false,
  ]) {
    const input = detail();
    change(input);
    assert.equal((await gradeTrial(input)).verdict, "inconclusive", String(change));
  }
});

test("a missing adapter, synthetic replay or unapproved baseline cannot establish live parity", async () => {
  const input = { ...detail(), mode: "live" };
  for (const replay of [undefined, input.replay, { ...input.replay, mode: "live" }]) {
    const report = await gradeTrial({ ...input, replay });
    assert.equal(report.pass, null);
    assert.equal(report.verdict, "inconclusive");
  }
  assert.equal(input.calls.length, 0);
  await assert.rejects(gradeTrial({ ...input, mode: undefined }), /explicit Tier 2 mode/);
});

test("a bad private plan invalidates the test rather than failing the submission", async () => {
  for (const change of [
    plan => plan.steps.push(plan.steps[0]), plan => plan.steps.length = 0, plan => plan.task = "T2",
    plan => plan.steps[0].targets = { "invoice-lines": { baseline: "intentionalEmpty" } },
    plan => plan.steps[0].targets = { accounts: positive }, plan => plan.steps[0].targets = {},
    plan => plan.mappings["invoice-lines"].baseline[0].output = "wrong",
  ]) {
    const input = detail();
    change(input.plan);
    const report = await gradeTrial(input);
    assert.equal(report.verdict, "invalidTest");
    assert.equal(report.pass, null);
  }
});
