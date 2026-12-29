import assert from "node:assert/strict";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { compareEvidence, loadBaseline, runVerification, saveBaseline }
  from "../../../packages/dax-interact/dist/verification-replay.js";
import { gradeTrace } from "../holdout/grade.mjs";
import { gradeTrial } from "./grade.mjs";

const scope = { model: "synthetic", effectiveIdentity: "offline", securityContext: "fixture", dataVersion: "old" };
const replay = { mode: "synthetic", scope: { ...scope, dataVersion: "new" }, runVerification, compareEvidence };
const group = { name: "Group", type: "text" };
const sales = { name: "Sales", type: "decimalNumber" };
const table = rows => ({ columns: [group, sales], rows });

async function golden(t, scenarioId, interaction, tables, policy) {
  const root = await mkdtemp(join(tmpdir(), "spaceparts-synthetic-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const directory = join(root, "baseline");
  const resultSets = Object.entries(tables).map(([output, { columns }]) => ({
    id: output, mappings: [{ output, columns: columns.map(({ name }) => ({ from: name })) }],
  }));
  const reference = await runVerification({
    scope, interaction, plan: { version: 1, scenarioId, requests: [{ id: "reference", dax: "synthetic", resultSets }] },
    runner: async () => ({ resultSets: Object.values(tables) }),
  });
  await saveBaseline(directory, reference, { approval: "synthetic", policy });
  return loadBaseline(directory);
}

test("dual and paired traces use one independent Arrow reference and its keyed decimal policy", async t => {
  const step = { name: "select", page: "overview", account: "private selection" };
  const reference = await golden(t, "T2:0", { name: step.name, page: step.page, state: { account: step.account } }, {
    "trend:baseline": table([["one", "0.3"], ["two", "5"]]),
    "trend:highlight": table([["two", "2"]]),
  }, { outputs: {
    "trend:baseline": { keys: ["Group"], tolerances: { Sales: { absTol: "0.1" } } },
    "trend:highlight": { keys: ["Group"] },
  } });
  const columns = [{ from: "Group" }, { from: "Sales" }];
  const baseline = { output: "trend:baseline", columns };
  const highlight = { output: "trend:highlight", columns };
  const paired = [baseline, { output: highlight.output, columns: [columns[0], { from: "__hl_Sales", as: "Sales" }] }];
  const plan = { task: "T2", steps: [{ ...step, reference, targets: {
    trend: { baseline: "positive", highlight: "positive" },
  } }], mappings: { trend: { baseline: [baseline], highlight: [highlight], paired } } };
  const empty = await golden(t, "T2:0", reference.getLocal().interaction, {
    "trend:baseline": table([["one", "0.3"], ["two", "5"]]), "trend:highlight": table([]),
  }, reference.getLocal().policy);
  for (const arm of ["A", "B"]) {
    const roles = arm === "A" ? ["baseline", "highlight"] : ["paired"];
    const trial = { arm, steps: [{ ...step, count: roles.length, queryRoles: roles, queryTargets: roles.map(() => "trend"),
      queries: roles.map(role => `EVALUATE ROW("synthetic", "${role}")`), clientTtqMs: roles.map(() => 1) }] };
    for (const [selected, expected] of [[[null, "2"], "match"], [["2", null], "different"], [[0, "2"], "different"],
      [[null, null], "different"]]) {
      const physical = {
        baseline: table([["two", "5"], ["one", "0.4"]]),
        highlight: table(selected[0] === null ? [["two", selected[1]]] : [["one", selected[0]], ["two", selected[1]]]),
        paired: { columns: [group, sales, { ...sales, name: "__hl_Sales" }],
          rows: [["two", "5", selected[1]], ["one", "0.4", selected[0]]] },
      };
      const responses = new Map(roles.map(role => [`EVALUATE ROW("synthetic", "${role}")`, physical[role]]));
      const runner = async ({ dax }) => ({ resultSets: [responses.get(dax)], clientElapsedMs: 3 });
      const report = await gradeTrial({ task: "T2", mode: "synthetic", trial, plan, replay: { ...replay, runner } });
      assert.equal(report.verdict, expected);
      assert.equal(report.steps[0].executedCount, roles.length);
      if (arm === "B") assert.equal(report.steps[0].membership, "inconclusive");
      assert.equal(report.steps[0].freshness, "different");
      assert.doesNotMatch(JSON.stringify(report), /private|EVALUATE|__hl_|0\.4/);
      if (selected.every(value => value === null)) {
        physical.highlight.rows = [];
        const emptyPlan = { ...plan, steps: [{ ...plan.steps[0], reference: empty,
          targets: { trend: { baseline: "positive", highlight: "intentionalEmpty" } } }] };
        const cleared = await gradeTrial({ task: "T2", mode: "synthetic", trial, plan: emptyPlan, replay: { ...replay, runner } });
        assert.equal(cleared.verdict, "match");
        if (arm === "B") assert.equal(cleared.steps[0].membership, "inconclusive");
      }
    }
    if (arm === "A") {
      for (const [extra, sales, identity, verdict] of [
        [["two", "2"], "5", "offline", "different"],
        [["two", "2"], "5", "other", "inconclusive"],
        [["unknown", null], "5", "offline", "inconclusive"],
        [["unknown", null], "99", "offline", "different"],
      ]) {
        const runner = async ({ id }) => ({ resultSets: [id === "0:0" ? table([["one", "0.3"], ["two", sales]])
          : table([["two", "2"], extra])] });
        const report = await gradeTrial({ task: "T2", mode: "synthetic", trial, plan, replay: {
          ...replay, runner, scope: { ...replay.scope, effectiveIdentity: identity },
        } });
        assert.equal(report.verdict, verdict);
      }
    }
  }
});

test("one T1 or T3 plan accepts fresh and unchanged cached targets, never missing or stale evidence", async t => {
  const ids = ["months", "accounts", "product-types", "kpis-budget", "trend", "systems", "types"];
  const queries = await Promise.all(ids.map(id =>
    readFile(new URL(`../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8")));
  const filter = `TREATAS({ "2022-06" }, 'Date'[Year Month])`;
  const changed = [1, 2, 3].map(i => i === 3 ? queries[i].replace(/\)\s*$/, `, ${filter})`)
    : queries[i].replace('"Sales"', `${filter}, "Sales"`));
  const initial = { name: "initial", month: "", queries };
  const update = { name: "month", month: "2022-06", queries: changed };
  const targets = Object.fromEntries(ids.map(id => [id, { baseline: "positive" }]));
  const mappings = Object.fromEntries(ids.map(id => [id, {
    baseline: [{ output: `${id}:baseline`, columns: [{ from: "Group" }, { from: "Sales" }] }],
  }]));
  for (const task of ["T1", "T3"]) {
    const phase = task === "T3" ? { scenario: "filter", mode: "filter" } : {};
    const outputs = Object.fromEntries(ids.map(id => [`${id}:baseline`, table([["g", "12"]])]));
    const plan = { task, mappings, steps: [] };
    for (const [i, { name, month }] of [initial, update].entries()) {
      const interaction = { name, page: "overview", ...phase, state: { month } };
      const reference = await golden(t, `${task}:${i}`, interaction, outputs);
      plan.steps.push({ name, month, page: "overview", ...phase, targets, reference });
    }
    const calls = [];
    const runner = async request => {
      calls.push(request.id);
      return { resultSets: [table([["g", "12"]])] };
    };
    const input = { task, mode: "synthetic", plan, replay: { ...replay, runner } };
    for (const uncached of [false, true]) {
      const updated = uncached ? [...changed, queries[0], ...queries.slice(4)] : changed;
      const { steps, errors } = gradeTrace([initial, { ...update, queries: updated }]);
      assert.deepEqual(errors, []);
      if (task === "T3") for (const step of steps) Object.assign(step, phase, { queryRoles: step.queries.map(() => "baseline") });
      const trial = { arm: "A", steps };
      calls.length = 0;
      const report = await gradeTrial({ ...input, trial });
      assert.equal(report.verdict, "match");
      assert.equal(report.steps[1].reusedCount ?? 0, uncached ? 0 : 4);
      assert.equal(calls.length, uncached ? 14 : 10);
      if (uncached) continue;
      for (const index of [0, 1]) {
        const missing = structuredClone(trial);
        const step = missing.steps[index];
        step.queries.shift();
        step.queryTargets.shift();
        step.queryRoles?.shift();
        step.count--;
        calls.length = 0;
        assert.equal((await gradeTrial({ ...input, trial: missing })).reason, "invalidCapture");
        assert.equal(calls.length, 0);
      }
      const stale = await golden(t, `${task}:1`, plan.steps[1].reference.getLocal().interaction, {
        ...outputs, "trend:baseline": table([["g", "99"]]),
      });
      const stalePlan = { ...plan, steps: [plan.steps[0], { ...plan.steps[1], reference: stale }] };
      assert.equal((await gradeTrial({ ...input, trial, plan: stalePlan })).verdict, "different");
      const incomplete = await gradeTrial({ ...input, trial, replay: { ...replay,
        runner: request => request.id === "0:0" ? { resultSets: [], complete: false } : runner(request),
      } });
      assert.equal(incomplete.verdict, "inconclusive");
      assert.equal(incomplete.steps[1].verdict, "inconclusive");
      const refreshed = await gradeTrial({ ...input, trial, replay: { ...replay, runner,
        runVerification: options => runVerification({ ...options, scope: {
          ...options.scope, dataVersion: options.plan.scenarioId,
        } }),
      } });
      assert.equal(refreshed.steps[1].verdict, "inconclusive");
      const repeat = { ...plan.steps[1], name: "repeat" };
      repeat.reference = await golden(t, `${task}:2`, { ...repeat.reference.getLocal().interaction, name: repeat.name }, outputs);
      const cached = { ...steps[1], name: repeat.name, queries: [], count: 0, queryTargets: [], queryRoles: [] };
      calls.length = 0;
      const repeated = await gradeTrial({ ...input, plan: { ...plan, steps: [...plan.steps, repeat] },
        trial: { ...trial, steps: [...steps, cached] }, replay: { ...replay, runner, scope: {
          model: scope.model, effectiveIdentity: scope.effectiveIdentity, securityContext: scope.securityContext,
        } } });
      assert.equal(repeated.verdict, "match");
      assert.equal(repeated.steps[2].reusedCount, 7);
      assert.equal(repeated.steps[2].executedCount, 0);
      assert.equal(calls.length, 10);
    }
  }
});

test("Tier 1 invoice captures distinguish typed emptiness, incomplete results and failed execution", async t => {
  const state = { drill: { field: "KeyAccount", value: "Orbit" } };
  const interaction = { name: "drill", page: "detail", state };
  const reference = await golden(t, "T1:0", interaction, {
    "invoice-lines:baseline": table([]), "invoice-kpis:baseline": table([["total", null]]),
  });
  const targets = { "invoice-lines": { baseline: "intentionalEmpty" }, "invoice-kpis": { baseline: "positive" } };
  const mappings = Object.fromEntries(Object.keys(targets).map(target => [target, {
    baseline: [{ output: `${target}:baseline`, columns: [{ from: "Group" }, { from: "Sales" }] }],
  }]));
  const plan = { task: "T1", steps: [{ name: "drill", page: "detail", ...state, targets, reference }], mappings };
  const fixture = id => readFile(new URL(`../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8");
  const predicate = `TREATAS({"Orbit"}, 'Customers'[Key Account Name])`;
  const queries = [
    (await fixture("invoice-lines")).replace("'Invoices')", `'Invoices', ${predicate})`),
    (await fixture("invoice-kpis")).trimEnd().slice(0, -1) + `, ${predicate})`,
  ];
  const { steps, errors } = gradeTrace([{ name: "drill", ...state, queries, clientTtqMs: [0, 1] }]);
  assert.deepEqual(errors, []);
  for (const [first, verdict, count] of [
    [{ resultSets: [table([])] }, "match", 2],
    [{ resultSets: [table([["unexpected", null]])] }, "different", 2],
    [{ resultSets: [table([])], complete: false }, "inconclusive", 1],
    [{ resultSets: [{ columns: [group, { name: "Sales" }], rows: [] }] }, "inconclusive", 2],
    [{ resultSets: [], error: "private DAX failure" }, "executionFailure", 1],
  ]) {
    const seen = [];
    const runner = async ({ dax }) => {
      seen.push(dax);
      return seen.length === 1 ? first : { resultSets: [table([["total", null]])], serverDurationMs: 0 };
    };
    const report = await gradeTrial({ task: "T1", mode: "synthetic", trial: { arm: "A", steps },
      plan, replay: { ...replay, runner } });
    assert.match(seen[0], /^DEFINE\s+MEASURE 'Invoices'\[Invoice line sales EUR\]/);
    assert.equal(report.verdict, verdict);
    assert.equal(report.steps[0].requestCount, 2);
    assert.equal(report.steps[0].executedCount, count);
    assert.equal(report.steps[0].requests[1].serverDurationMs, count === 2 ? 0 : null);
    assert.doesNotMatch(JSON.stringify(report), /Orbit|private|EVALUATE/);
  }
});
