import { createHash, randomUUID } from "node:crypto";
import { appendFileSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { assign, baselineMs } from "./assignment.mjs";
import { classify, markdown, scorecard } from "./scorecard.mjs";
import { trial } from "./trial.mjs";
import { describeError, gradeTrial, verdictPass } from "./verifier/grade.mjs";

const spaceParts = "8e3d3929-b839-4eb2-98c6-fc95ea43e720";

function validate({ models, tasks, trials, mode, k = trials, budgetMs = baselineMs, retries = 1 }) {
  const unique = (items, valid) => Array.isArray(items) && items.length && items.every(valid)
    && new Set(items).size === items.length;
  if (!unique(models, id => typeof id === "string" && /^[\w][\w./:-]*$/.test(id)))
    throw new Error("Expected distinct pinned model IDs.");
  if (!unique(tasks, task => ["T1", "T2", "T3", "T4"].includes(task)))
    throw new Error("Expected distinct T1–T4 tasks.");
  if (!Number.isSafeInteger(trials) || trials < 3 || !Number.isSafeInteger(k) || k < 2 || k > trials)
    throw new Error("Expected trials >= 3 and 2 <= k <= trials.");
  if (!Number.isSafeInteger(retries) || retries < 0) throw new Error("Expected a nonnegative retry limit.");
  if (!["synthetic", "live"].includes(mode) || !Number.isSafeInteger(budgetMs) || budgetMs <= 0
      || budgetMs > baselineMs || (mode === "live" && budgetMs !== baselineMs))
    throw new Error("Expected synthetic or live mode; Baseline v0 requires 45 minutes.");
  return { models, tasks, trials, mode, k, budgetMs, retries };
}

async function grade(conditions, { arm, steps }, { verify = gradeTrial, planFor, replay, confirmInfrastructure },
  retries, recordEvidence) {
  const { task, mode } = conditions;
  if (!steps.length) return { mode, verdict: "inconclusive", pass: null, steps: [] };
  const incidents = [];
  try {
    const plan = await planFor({ task, arm });
    // Retry only the failed physical request, never reopen an assignment after grading.
    const runner = async (request, scope) => {
      for (let retry = 0; ; retry++) {
        try {
          return await replay.runner(structuredClone(request), scope);
        } catch (error) {
          const incident = { source: "replay", requestId: request.id, retry, evidence: describeError(error) };
          let confirmed;
          try {
            confirmed = await confirmInfrastructure?.(structuredClone(incident), structuredClone(conditions));
          } catch (confirmationError) {
            incident.confirmationError = describeError(confirmationError);
          }
          if (confirmed !== true) {
            recordEvidence({ ...incident, confirmed: false });
            return { complete: false, resultSets: [] };
          }
          incidents.push(incident);
          if (retry >= retries) return { complete: false, resultSets: [] };
          incident.replacedBy = retry + 1;
        }
      }
    };
    const result = await verify({ task, trial: structuredClone({ arm, steps }), mode, plan, recordEvidence,
      replay: replay?.runner ? { ...replay, runner } : replay });
    if (result.mode !== mode || !Object.hasOwn(verdictPass, result.verdict) || result.pass !== verdictPass[result.verdict])
      throw new Error("Mismatched Tier 2 mode or verdict.");
    if (result.pass && (result.steps.length !== steps.length || result.steps.some((step, index) =>
      step.index !== index || step.requestCount !== steps[index].count || step.requests.length !== step.requestCount
      || step.executedCount !== step.requestCount)))
      throw new Error("Incomplete Tier 2 replay coverage.");
    return { ...result, incidents, steps: result.steps.map(step => ({ ...step, requests: step.requests.map(request =>
      ({ ...request, serverDurationMs: request.serverDurationMs ?? null })) })) };
  } catch (error) {
    return { mode, verdict: "inconclusive", pass: null, incidents, errors: [error.message], steps: [] };
  }
}

async function attempt(conditions, services, retries) {
  const { task, arm, mode } = conditions;
  const run = services.runTrial ?? trial;
  const tier1 = await run({ task, arm, measuredSdk: services.measuredSdk,
    assign: workspace => assign(services.driver, workspace, conditions, services.launch) });
  const record = { tier1, pass: null, findings: [] };
  const incident = tier1.assignment?.incident;
  if (incident) {
    try {
      if (await services.confirmInfrastructure?.(structuredClone(incident), structuredClone(conditions)) === true)
        record.incident = incident;
      else tier1.errors.push("Unconfirmed driver incident; no replacement.");
    } catch (error) {
      tier1.errors.push(`Could not confirm incident: ${error.message}`);
    }
    return record;
  }
  if (tier1.invalid) return record;
  const tier2 = await grade(conditions, tier1, services, retries, entry => (record.evidence ??= []).push(entry));
  record.tier2 = tier2;
  record.applicationRequests = tier1.steps.reduce((sum, step) => sum + step.count, 0);
  record.gradingRequests = tier2.steps.reduce((sum, step) => sum + step.executedCount, 0)
    + (tier2.incidents?.filter(i => i.replacedBy).length ?? 0);
  record.pass = tier1.pass === false || tier2.pass === false ? false
    : tier1.pass === true && tier2.pass === true ? true : null;
  if (record.pass === false) record.findings = classify(tier1, tier2);
  return record;
}

export async function runMatrix(input, services, output) {
  const config = validate(input);
  const { models, tasks, trials, mode, budgetMs, retries } = config;
  if (!services.runTrial && !services.measuredSdk?.length)
    throw new Error("Supply a separately packed measurement SDK.");
  if (!services.launch && !statSync(services.driver).isFile()) throw new Error("Expected a trusted driver script.");
  if (typeof services.planFor !== "function" || (!services.verify && services.replay?.mode !== mode))
    throw new Error("Expected a trusted plan and matching replay mode.");
  if (!services.verify && mode === "live" && services.replay.scope?.model !== spaceParts)
    throw new Error("Live grading must use the same SpaceParts model as development.");
  const sdkSha256 = services.measuredSdk ? createHash("sha256").update(services.measuredSdk).digest("hex") : null;
  const attempts = [];
  mkdirSync(output, { mode: 0o700 });
  writeFileSync(join(output, "matrix.json"), JSON.stringify({ ...config, sdkSha256 }, null, 2) + "\n");
  const review = join(output, "review");
  mkdirSync(review);
  const access = { modelId: spaceParts, permission: "read", mode };
  for (const model of models) for (const task of tasks) for (let index = 1; index <= trials; index++) {
    for (const arm of ["A", "B"]) {
      const tools = ["edit", "build", "typecheck", "test", "query"];
      if (arm === "B") tools.push("dax-interact check");
      const conditions = { model, task, arm, mode, budgetMs, access, tools };
      let replaces;
      let id = randomUUID();
      for (let retry = 0; ; retry++) {
        const result = await attempt(conditions, services, retries);
        const record = { ...result, model, task, arm, index, id, replaces };
        if (result.incident && retry < retries) record.replacedBy = randomUUID();
        if (result.tier1.patch != null) {
          record.reviewId = randomUUID();
          writeFileSync(join(review, `${record.reviewId}.diff`), result.tier1.patch);
        }
        appendFileSync(join(output, "attempts.jsonl"), JSON.stringify(record, (_, value) =>
          typeof value === "bigint" ? String(value) : value) + "\n");
        attempts.push(record);
        if (!record.replacedBy) break;
        replaces = id;
        id = record.replacedBy;
      }
    }
  }
  const card = scorecard(config, attempts);
  writeFileSync(join(output, "scorecard.json"), JSON.stringify(card, null, 2) + "\n");
  writeFileSync(join(output, "scorecard.md"), markdown(card));
  return card;
}

if (import.meta.main) {
  const { values } = parseArgs({ options: {
    config: { type: "string" }, driver: { type: "string" }, grading: { type: "string" },
    sdk: { type: "string" }, out: { type: "string" },
  } });
  if (!values.config || !values.driver || !values.grading || !values.sdk || !values.out)
    throw new Error("Expected --config FILE --driver SCRIPT --grading MODULE --sdk TARBALL --out NEW_DIR.");
  const config = JSON.parse(readFileSync(values.config, "utf8"));
  const { planFor, replay, confirmInfrastructure } = await import(pathToFileURL(resolve(values.grading)));
  const card = await runMatrix(config, {
    driver: resolve(values.driver), measuredSdk: readFileSync(values.sdk), planFor, replay, confirmInfrastructure,
  }, resolve(values.out));
  console.log(markdown(card));
  if (card.rows.some(row => row.unknown || row.failures)) process.exitCode = 1;
}
