import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { test } from "node:test";
import { compareEvidence, loadBaseline, runVerification, saveBaseline }
  from "../../packages/dax-interact/dist/verification-replay.js";
import { assign, baselineMs } from "./assignment.mjs";
import { gradeTrace } from "./holdout/grade.mjs";
import { gradeT4 } from "./holdout/t4/grade.mjs";
import { runMatrix } from "./matrix.mjs";
import { classify } from "./scorecard.mjs";
import { trial } from "./trial.mjs";

const config = { mode: "synthetic", models: ["stub-one", "stub-two"], tasks: ["T1", "T3"], trials: 3, k: 2 };
const usage = { turns: 2, toolCalls: 3, inputTokens: 20, outputTokens: 10, developmentQueries: 4, costUsd: 0.5 };
const step = { name: "private interaction", count: 1, queries: ["private query"], queryTargets: ["chart"] };
const read = (out, file) => readFileSync(join(out, file), "utf8");
const attempts = out => read(out, "attempts.jsonl").trim().split("\n").map(line => JSON.parse(line));

function directory(t) {
  const root = mkdtempSync(join(tmpdir(), "matrix-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return join(root, "out");
}

function launcher(onSend) {
  return () => {
    const child = new EventEmitter();
    child.stderr = new PassThrough();
    child.send = message => {
      child.emit("message", { usage });
      onSend(child, message);
    };
    child.kill = signal => child.emit("close", null, signal);
    return child;
  };
}

function services() {
  return {
    launch: launcher(child => child.emit("close", 0)),
    async runTrial({ arm, task, assign }) {
      const assignment = await assign("unused");
      if (assignment.incident) return { arm, invalid: true, assignment, errors: [] };
      return { arm, assignment, checks: {}, errors: [], pass: true, steps: [step],
        filesModified: 2, locAdded: 6, locRemoved: 3, locDelta: 3, daxFilesModified: 1, interaction: { locDiff: 7 },
        patch: "private patch", ...(task === "T3" && { untouched: { pass: false }, repair: { pass: true } }) };
    },
    planFor: ({ arm, task }) => ({ arm, task, private: "private plan" }),
    verify({ mode, trial, task, plan }) {
      assert.deepEqual(trial, { arm: plan.arm, steps: [step] });
      assert.equal(task, plan.task);
      return { mode, verdict: "match", pass: true,
        steps: [{ index: 0, requestCount: 1, executedCount: 1, requests: [{ clientTtqMs: 7, clientElapsedMs: 10 }] }] };
    },
  };
}

test("independent A/B cells, separate query sources, combined pass estimates and redacted reports", async t => {
  const out = directory(t);
  const stub = services();
  const inputs = [];
  stub.launch = launcher((child, input) => { inputs.push(input); child.emit("close", 0); });
  const run = stub.runTrial;
  stub.runTrial = async args => {
    const result = await run(args);
    if (inputs.length === 1) Object.assign(result, { pass: false, errors: ["private TS2345"] });
    return result;
  };
  const grade = stub.verify;
  stub.verify = args => inputs.length === 3
    ? { ...grade(args), verdict: "different", pass: false, errors: ["highlight alignment"] } : grade(args);
  const card = await runMatrix(config, stub, out);
  assert.equal(card.rows.length, 8);
  assert.equal(new Set(inputs.map(m => m.context)).size, 24);
  for (const input of inputs) {
    assert.equal(input.budgetMs, 45 * 60_000);
    assert.deepEqual(input.access, inputs[0].access);
    assert.equal(input.access.permission, "read");
    assert.deepEqual(input.tools.slice(0, 5), ["edit", "build", "typecheck", "test", "query"]);
    assert.doesNotMatch(JSON.stringify(input), /private|trial|attempt|plan|replay|token|turns/i);
  }
  const first = card.rows[0];
  assert.equal(first.successes, 1);
  assert.equal(first.passAt1, 1 / 3);
  assert.ok(Math.abs(first.passAtK - 2 / 3) < 1e-12);
  assert.equal(first.costPerSuccessUsd, 1.5);
  assert.equal(first.categories["typescript-api"], 1);
  assert.equal(first.categories["highlight-alignment"], 1);
  assert.equal(first.developmentQueries, 12);
  assert.equal(first.applicationRequests, 3);
  assert.equal(first.gradingRequests, 3);
  assert.equal(first.interactionLoc, 21);
  assert.equal(first.daxFilesModified, 3);
  assert.ok(card.rows.slice(1).every(row => row.passAt1 === 1));
  assert.ok(card.rows.filter(row => row.task === "T3").every(row => row.repaired === 3));
  const records = attempts(out);
  assert.equal(records[0].tier2.steps[0].requests[0].serverDurationMs, null);
  assert.deepEqual(records[0].findings[0].evidence, ["private TS2345"]);
  assert.equal(read(out, `review/${records[0].reviewId}.diff`), "private patch");
  assert.deepEqual(JSON.parse(read(out, "scorecard.json")), card);
  const md = read(out, "scorecard.md");
  assert.match(md, /synthetic smoke \(not live results\)/);
  assert.match(md, /stub-one \| T1 \| A \| 1 \/ 3 \| 0 \| 33.3% \| 66.7%/);
  assert.doesNotMatch(md + JSON.stringify(card), /private|TS2345/);
});

test("replace only independently confirmed outages; keep usage, evidence and both links", async t => {
  const out = directory(t);
  const stub = services();
  const calls = [];
  stub.launch = launcher((child, message) => {
    calls.push(message);
    if (calls.length === 1 || calls.length === 3) {
      child.emit("message", { status: "infrastructure", evidence: calls.length === 1 ? "outage" : "unknown" });
      child.emit("close", 75);
    } else child.emit("close", 0);
  });
  stub.confirmInfrastructure = ({ evidence }) => evidence === "outage";
  const card = await runMatrix({ ...config, models: ["test"], tasks: ["T1"] }, stub, out);
  assert.equal(calls.length, 7);
  const conditions = ({ context, deadline, ...rest }) => rest;
  assert.deepEqual(conditions(calls[0]), conditions(calls[1]));
  assert.notEqual(calls[0].context, calls[1].context);
  const [original, replacement, unknown] = attempts(out);
  assert.equal(original.incident.evidence, "outage");
  assert.equal(original.replacedBy, replacement.id);
  assert.equal(replacement.replaces, original.id);
  assert.equal(original.index, replacement.index);
  assert.deepEqual(original.tier1.assignment.usage, usage);
  assert.equal(unknown.replacedBy, undefined);
  assert.equal(card.rows[0].incidents, 1);
  assert.equal(card.rows[0].successes, 3);
  assert.equal(card.rows[0].turns, 8);
  assert.equal(card.rows[0].costPerSuccessUsd, 2 / 3);
  assert.equal(card.rows[1].unknown, 1);
});

test("an exhausted incident chain remains unscored and preserves all attempt costs", async t => {
  const out = directory(t);
  const stub = services();
  stub.launch = launcher(child => {
    child.emit("message", { status: "infrastructure", evidence: "confirmed outage" });
    child.emit("close", 75);
  });
  stub.confirmInfrastructure = () => true;
  const card = await runMatrix({ ...config, models: ["test"], tasks: ["T1"], retries: 1 }, stub, out);
  assert.equal(attempts(out).length, 12);
  for (const row of card.rows) {
    assert.equal(row.trials, 3);
    assert.equal(row.unknown, 3);
    assert.equal(row.failures, 0);
    assert.equal(row.passAt1, null);
    assert.equal(row.costUsd, 3);
    assert.equal(row.incidents, 6);
  }
});

test("agent clock exhaustion is a failure, not a retriable incident, even with an outage message", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const out = directory(t);
  const stub = services();
  stub.launch = launcher(child => {
    child.emit("message", { status: "infrastructure", evidence: "not an outage" });
    t.mock.timers.tick(baselineMs);
  });
  stub.confirmInfrastructure = () => assert.fail("no retry for a timeout");
  const run = stub.runTrial;
  stub.runTrial = async args => {
    const result = await run(args);
    assert.equal(result.assignment.timeout, true);
    return { ...result, pass: false, errors: [result.assignment.error], steps: [] };
  };
  const card = await runMatrix({ ...config, models: ["test"], tasks: ["T1"] }, stub, out);
  assert.equal(attempts(out).length, 6);
  for (const row of card.rows) {
    assert.equal(row.failures, 3);
    assert.equal(row.passAt1, 0);
    assert.equal(row.passAtK, 0);
    assert.equal(row.costPerSuccessUsd, null);
    assert.equal(row.inputTokens, 60);
    assert.equal(row.incidents, 0);
  }
});

test("never promote synthetic, incomplete, missing or invalid evidence to a live match", async t => {
  const out = directory(t);
  const stub = services();
  const verdicts = [
    { mode: "synthetic" }, { verdict: "invalidTest", pass: null },
    { steps: [] }, { verdict: "inconclusive", pass: null },
    { verdict: "executionFailure", pass: false, errors: ["DAX syntax error"] }, {},
  ];
  const grade = stub.verify;
  stub.verify = args => ({ ...grade(args), ...verdicts.shift() });
  const card = await runMatrix({ ...config, mode: "live", models: ["test"], tasks: ["T1"] }, stub, out);
  assert.deepEqual(attempts(out).map(a => a.pass), [null, null, null, null, false, true]);
  assert.equal(card.rows[0].scored, 1);
  assert.equal(card.rows[0].categories["dax-syntax"], 1);
  assert.equal(card.rows[0].passAtK, null);
  assert.equal(card.rows[1].unknown, 2);
});

test("reject invalid matrix inputs before launch and retain overlapping evidence", async () => {
  for (const overrides of [{ models: ["a", "a"] }, { trials: 2 }, { tasks: ["T5"] }, { k: 4 },
    { mode: "live", budgetMs: 500 }])
    await assert.rejects(runMatrix({ ...config, ...overrides }, {}, "unused"), /Expected/);
  await assert.rejects(runMatrix({ ...config, mode: "live" }, {
    ...services(), verify: undefined, replay: { mode: "live", scope: { model: "other" } },
  }, "unused"), /same SpaceParts/);
  const findings = classify({ errors: ["invalid dim-to-dim scope", "Vitest WASM asset loading", "unsupported UNION refusal"] });
  assert.deepEqual(findings.map(f => f.category), ["filter-scope", "wasm-bundling", "unsupported-refusal"]);
  const { errors } = gradeTrace([{ name: "initial", queries: ["not DAX"] }]);
  for (const message of ["highlight: initial: unexpected query 1", errors[0], `filter: ${errors[0]}`]) {
    assert.deepEqual(classify({ errors: [message], checks: {} }), [
      { category: "filter-scope", provisional: true, evidence: [message] },
    ]);
  }
  const named = classify({ errors: ["highlight: narrowed highlight: missing accounts"],
    steps: [{ name: "narrowed highlight" }], checks: {} });
  assert.equal(named[0].provisional, true);
  assert.ok(classify({ ...gradeT4([]), checks: {} }).every(f => f.provisional));
  const invalid = await assign("unused", "unused", { budgetMs: baselineMs }, launcher(child => {
    child.emit("message", { usage: { ...usage, turns: -1 } });
    child.emit("close", 0);
  }));
  assert.match(invalid.invalid, /Invalid cumulative/);
});

test("real IPC launcher starts fresh, sees only public conditions and meters cumulative usage", async t => {
  const root = directory(t);
  mkdirSync(root);
  const driver = join(root, "driver.mjs");
  const workspace = join(root, "assignment");
  mkdirSync(workspace);
  writeFileSync(driver, `
    import { writeFileSync } from "node:fs";
    process.once("message", message => {
      writeFileSync("received.json", JSON.stringify({ message, home: process.env.HOME, cwd: process.cwd() }));
      const usage = ${JSON.stringify(usage)};
      process.send({ usage: { ...usage, turns: 1 } });
      process.send({ usage });
      process.disconnect();
    });`);
  const result = await assign(driver, workspace, { model: "stub", budgetMs: baselineMs });
  assert.deepEqual(result.usage, usage, result.error);
  const { message, home, cwd } = JSON.parse(read(workspace, "received.json"));
  assert.equal(message.context, result.context);
  assert.equal(message.model, "stub");
  assert.equal(cwd, workspace);
  assert.notEqual(home, process.env.HOME);
  assert.equal(existsSync(home), false);
});

test("gradeTrial uses the frozen T3 repair and real Arrow replay, not development or earlier phases", async t => {
  const out = directory(t);
  const stub = services();
  delete stub.verify;
  const run = stub.runTrial;
  const spec = { name: "initial", page: "overview", scenario: "filter", mode: "filter" };
  stub.runTrial = async args => ({
    ...await run(args),
    baseline: { steps: [step] }, untouched: { pass: false, steps: [step] },
    steps: [{ ...spec, count: 1, queries: ["EVALUATE ROW(\"Sales\", 42)"],
      queryTargets: ["accounts"], queryRoles: ["baseline"], clientTtqMs: [5] }],
  });
  const scope = { model: "synthetic", effectiveIdentity: "offline", securityContext: "fixture" };
  const mapping = { output: "accounts:baseline", columns: [{ from: "Sales" }] };
  const table = value => ({ columns: [{ name: "Sales", type: "decimalNumber" }], rows: [[value]] });
  const golden = await runVerification({
    scope, interaction: { ...spec, state: {} },
    plan: { version: 1, scenarioId: "T3:0", requests: [
      { id: "reference", dax: "synthetic", resultSets: [{ id: "result", mappings: [mapping] }] },
    ] },
    runner: async () => ({ resultSets: [table("42")] }),
  });
  const baseline = directory(t);
  await saveBaseline(baseline, golden, { approval: "synthetic",
    policy: { outputs: { "accounts:baseline": { ordered: true } } } });
  const reference = await loadBaseline(baseline);
  stub.planFor = () => ({
    task: "T3", mappings: { accounts: { baseline: [mapping] } },
    steps: [{ ...spec, targets: { accounts: { baseline: "positive" } }, reference }],
  });
  const replayed = [];
  stub.replay = {
    mode: "synthetic", scope, runVerification, compareEvidence,
    async runner({ dax }) {
      replayed.push(dax);
      return { resultSets: [table(replayed.length === 1 ? "41" : "42")], clientElapsedMs: 12 };
    },
  };
  const card = await runMatrix({ ...config, models: ["fixture"], tasks: ["T3"] }, stub, out);
  assert.deepEqual(replayed, Array(6).fill('EVALUATE ROW("Sales", 42)'));
  assert.deepEqual(card.rows.map(row => row.successes), [2, 3]);
  assert.ok(card.rows.every(row => row.gradingRequests === 3));
  assert.equal(attempts(out)[0].tier2.verdict, "different");
  const [difference] = attempts(out)[0].evidence;
  assert.deepEqual(difference.requestIds, ["0:0"]);
  assert.equal(difference.output, "accounts:baseline");
  assert.equal(difference.reason, "rowMismatch");
  assert.deepEqual(difference.counterexample.candidate.row, ["41"]);
  assert.doesNotMatch(JSON.stringify(card) + JSON.stringify(attempts(out)[0].tier2), /counterexample|rowMismatch/);
  assert.deepEqual(attempts(out)[0].tier2.steps[0].requests[0], {
    target: "accounts", role: "baseline", clientTtqMs: 5, clientElapsedMs: 12, serverDurationMs: null,
  });

  const outages = directory(t);
  let calls = 0;
  stub.confirmInfrastructure = incident => {
    if (incident.evidence.includes("unavailable")) throw new Error("private confirmation failure");
    return incident.source === "replay" && incident.evidence.includes("503");
  };
  stub.replay.runner = async () => {
    if ([1, 3, 4].includes(++calls)) throw Object.assign(new Error("private transport failure"), {
      response: { data: { error: { code: "503" } } },
    });
    if (calls === 5) return { error: { code: "DAX", "pbi.error": {
      details: [{ detail: { value: "private DAX engine error" } }],
    } }, resultSets: [] };
    if (calls === 6) throw new Error("unconfirmed transport error");
    if (calls === 7) throw new Error("unavailable");
    return { resultSets: [table("42")] };
  };
  const recovered = await runMatrix({ ...config, models: ["fixture"], tasks: ["T3"] }, stub, outages);
  const results = attempts(outages);
  assert.equal(results.length, 6);
  assert.deepEqual(results.map(r => r.pass), [true, null, false, null, null, true]);
  assert.equal(results[0].tier2.incidents[0].replacedBy, 1);
  assert.equal(results[1].tier2.verdict, "inconclusive");
  assert.equal(results[2].tier2.verdict, "executionFailure");
  assert.equal(results[2].evidence[0].requestId, "0:0");
  assert.equal(results[2].evidence[0].source, "engine");
  assert.match(results[2].evidence[0].evidence, /code.*DAX.*value.*private DAX engine error/s);
  assert.match(results[3].evidence[0].evidence, /unconfirmed transport/);
  assert.match(results[4].evidence[0].confirmationError, /private confirmation/);
  assert.equal(calls, 8);
  assert.deepEqual(recovered.rows.map(r => r.incidents), [1, 2]);
  assert.deepEqual(recovered.rows.map(r => r.gradingRequests), [4, 4]);
  assert.doesNotMatch(JSON.stringify(recovered) + read(outages, "scorecard.md"), /503|private|unconfirmed transport/);
});

test("grading subprocesses time out without reopening the assignment", async () => {
  let assignments = 0;
  const result = await trial({
    arm: "A", task: "T1", checkTimeoutMs: 300,
    install(app) {
      for (const bin of ["typescript/bin/tsc", "vite/bin/vite.js", "vitest/vitest.mjs"]) {
        const file = join(app, "node_modules", bin);
        mkdirSync(join(file, ".."), { recursive: true });
        writeFileSync(file, bin.endsWith("vitest.mjs") ? `
          import { Worker } from "node:worker_threads";
          if (!process.argv.includes("--pool=threads")) throw new Error("expected in-process workers");
          new Worker("for (;;) {}", { eval: true });
        ` : "setInterval(() => {}, 1000);");
      }
    },
    assign() { assignments++; },
  });
  assert.equal(assignments, 1);
  assert.equal(result.pass, false);
  assert.equal(result.gradingTimeouts.length, 4);
  assert.ok(result.gradingTimeouts.every(t => t.timeoutMs === 300));
  assert.match(result.errors.join("\n"), /scenario: Grading timeout/);
  assert.ok(classify(result).every(f => f.provisional));
});

test("reject weakened public checks before running submitted code", async () => {
  const result = await trial({
    arm: "A", task: "T1",
    install(app) { mkdirSync(join(app, "node_modules")); },
    assign(workspace) {
      rmSync(join(workspace, "src/App.test.tsx"));
      writeFileSync(join(workspace, "tsconfig.json"), "{}");
      writeFileSync(join(workspace, "vitest.config.ts"), "export default {}");
    },
  });
  assert.deepEqual(result.checks, { driver: true, fixture: false });
  assert.equal(result.pass, false);
  assert.match(result.errors[0], /App\.test\.tsx/);
  assert.match(result.errors[0], /tsconfig\.json/);
  assert.match(result.errors[0], /vitest\.config\.ts/);
});

test("real task copies omit history and grader caches, include dependencies and freeze only submitted changes", async () => {
  const paths = [];
  for (const arm of ["A", "B"]) {
    const result = await trial({ arm, task: "T2", install(app) {
      mkdirSync(join(app, "node_modules/.vite"), { recursive: true });
      writeFileSync(join(app, "node_modules/.vite/holdout"), "private");
      writeFileSync(join(app, "node_modules/public"), "dependency");
    }, assign(workspace) {
      paths.push(workspace);
      assert.equal(existsSync(join(workspace, ".git")), false);
      assert.equal(existsSync(join(workspace, "src/fresh.ts")), false);
      assert.deepEqual(readdirSync(join(workspace, "node_modules")), ["public"]);
      assert.match(read(workspace, "quickstart.md"), arm === "B" ? /DaxClient/ : /insertInteractionFilters/);
      assert.match(read(workspace, "task.md"), /Highlights/);
      writeFileSync(join(workspace, "src/fresh.ts"), "first\nsecond\n");
      writeFileSync(join(workspace, "src/fresh.test.ts"), "test\n");
      writeFileSync(join(workspace, "capture.json"), "not a submission");
      writeFileSync(join(workspace, "src/cases.mjs"), `// ${"x".repeat(1024 * 1024)}\n`);
      writeFileSync(join(workspace, "src/capture.json"), "{}\n");
      mkdirSync(join(workspace, "src/node_modules"), { recursive: true });
      writeFileSync(join(workspace, "src/node_modules/override.js"), "not a dependency");
      rmSync(join(workspace, "src/queries/accounts.dax"));
      return { error: "Agent exhausted assignment clock", timeout: true };
    } });
    assert.equal(result.invalid, false, result.errors.join("\n"));
    assert.equal(result.filesModified, 5);
    assert.equal(result.daxFilesModified, 1);
    assert.equal(result.locAdded, 5);
    assert.equal(result.interaction.locAdded, 3);
    assert.ok(result.patch.length > 1024 * 1024);
    assert.match(result.patch, /src\/cases\.mjs/);
    assert.match(result.patch, /src\/capture\.json/);
    assert.match(result.patch, /fresh\.ts/);
    assert.doesNotMatch(result.patch, /not a submission|node_modules/);
  }
  assert.equal(new Set(paths).size, 2);
  assert.ok(paths.every(path => !existsSync(path)));
});
