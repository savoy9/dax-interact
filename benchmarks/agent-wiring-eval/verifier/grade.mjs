import { inspect, isDeepStrictEqual } from "node:util";
import { unchangedTarget } from "../holdout/grade.mjs";
import { gradeStep as checkAdvanced } from "../holdout/t4/grade.mjs";

const charts = ["accounts", "product-types", "trend"];
const overview = [...charts, "months", "systems", "types", "kpis-budget"];
const detail = ["invoice-lines", "invoice-kpis"];
const controls = ["positive", "intentionalEmpty"];
export const verdictPass = Object.freeze({
  match: true, different: false, executionFailure: false, invalidTest: null, inconclusive: null,
});
export const describeError = error => typeof error === "string" ? error : inspect(error, {
  customInspect: false, depth: null, maxArrayLength: null, maxStringLength: null,
});
const stateKeys = ["month", "systems", "productTypes", "account", "type", "drill"];
const duration = value => value == null || (Number.isFinite(value) && value >= 0);
const skipped = item => item.skipped !== undefined && item.skipped !== false;

// SpaceParts/measures/invoice-line-sales-eur.dax at the fixture's pinned revision.
const invoiceMeasure = `MEASURE 'Invoices'[Invoice line sales EUR] =
    IF(HASONEVALUE('Invoices'[Ingestion Row Id]),
        DIVIDE(SELECTEDVALUE('Invoices'[Net Invoice Value]), MAXX('Invoices', RELATED('Budget Rate'[Rate]))))`;

function replayDax(target, query) {
  if (target !== "invoice-lines") return query;
  // Tier 1 recognizes only the fixture and its shared-variable form. Never
  // introduce a second DEFINE block or overwrite a submitted measure.
  if (/^\s*DEFINE\s+VAR\b/i.test(query)) return query.replace(/DEFINE/i, `DEFINE\n${invoiceMeasure}\n`);
  if (/^\s*EVALUATE\b/i.test(query)) return `DEFINE\n${invoiceMeasure}\n${query}`;
  return null;
}

function interaction(step) {
  const { name, page, scenario, mode } = step;
  const state = Object.fromEntries(stateKeys.filter(key => step[key] !== undefined).map(key => [key, step[key]]));
  if (step.cursor !== undefined) state.cursor = Array.isArray(step.cursor) ? step.cursor : step.cursor?.values ?? step.cursor;
  return { name, page, ...(scenario !== undefined && { scenario }), ...(mode !== undefined && { mode }), state };
}

function expectedOutputs(task, spec) {
  if (!spec || typeof spec.name !== "string" || !spec.name.trim() || skipped(spec) ||
      !["overview", "detail"].includes(spec.page) || !spec.targets || typeof spec.targets !== "object" ||
      Array.isArray(spec.targets)) return null;
  if (task === "T3") {
    if (!["filter", "highlight", "switch"].includes(spec.scenario) ||
        !["filter", "highlight"].includes(spec.mode) ||
        (spec.scenario !== "switch" && spec.mode !== spec.scenario)) return null;
  } else if (spec.scenario !== undefined || spec.mode !== undefined) return null;

  const highlighting = task === "T2" || spec.mode === "highlight";
  const allowed = task === "T4" ? [spec.page === "detail" ? "detailRows" : "accounts"]
    : highlighting ? charts : spec.page === "detail" ? detail : overview;
  const outputs = [];
  for (const [target, series] of Object.entries(spec.targets)) {
    if (!allowed.includes(target) || !controls.includes(series?.baseline)) return null;
    for (const [role, control] of Object.entries(series)) {
      if (!controls.includes(control) || !(role === "baseline" || (role === "highlight" && highlighting)))
        return null;
      outputs.push({ name: `${target}:${role}`, control });
    }
  }
  if ((task === "T4" && spec.name === "packet") !== (outputs.length === 0)) return null;
  return outputs;
}

function capture(task, arm, step, spec, outputs, index, previous) {
  if (!step || skipped(step) || !isDeepStrictEqual(interaction(step), interaction(spec))) return null;
  const { queries, queryTargets, queryRoles, clientTtqMs, requestHighlights } = step;
  if (!Array.isArray(queries) || step.count !== queries.length || !Array.isArray(queryTargets) ||
      ((task === "T2" || task === "T3") && !Array.isArray(queryRoles))) return null;
  for (const values of [queryTargets, queryRoles, clientTtqMs, requestHighlights]) {
    if (values !== undefined && (!Array.isArray(values) || values.length !== step.count)) return null;
  }

  const remaining = new Set(outputs.map(output => output.name));
  const requests = [];
  for (const [i, query] of queries.entries()) {
    const target = queryTargets[i];
    const role = queryRoles === undefined ? "baseline" : queryRoles[i];
    if (typeof target !== "string" || typeof query !== "string" || !query.trim() ||
        !["baseline", "highlight", "paired"].includes(role) || !duration(clientTtqMs?.[i]) ||
        (requestHighlights && requestHighlights[i] !== (role === "highlight"))) return null;
    const paired = role === "paired";
    if (task === "T2" && spec.targets[target]?.highlight && paired !== (arm === "B")) return null;
    // One paired dispatch accounts for both series, not two synthetic requests.
    for (const series of paired ? ["baseline", "highlight"] : [role]) {
      if (!remaining.delete(`${target}:${series}`)) return null;
    }
    const dax = replayDax(target, query);
    if (!dax) return null;
    requests.push({ id: `${index}:${i}`, target, role, dax, clientTtqMs: clientTtqMs?.[i] ?? null });
  }
  if (remaining.size) {
    if (!(task === "T1" || spec.mode === "filter") || !previous || previous.page !== spec.page ||
        previous.scenario !== spec.scenario || previous.mode !== spec.mode) return null;
    for (const name of remaining) {
      const [target] = name.split(":");
      if (!previous.targets[target] || !unchangedTarget(target, previous, spec)) return null;
    }
  }
  if (!outputs.length && checkAdvanced(spec, step)) return null;
  return { task, index, interaction: interaction(step), requests, outputs, reused: [...remaining] };
}

function reportStep({ index, requests }) {
  return {
    index, requestCount: requests.length, executedCount: 0, freshness: "unknown",
    ...(requests.some(r => r.role === "paired") && { membership: "inconclusive" }),
    requests: requests.map(({ target, role, clientTtqMs }) =>
      ({ target, role, clientTtqMs, clientElapsedMs: null, serverDurationMs: null })),
  };
}

function physicalPlan(input, mappings) {
  const requests = [];
  for (const { id, target, role, dax } of input.requests) {
    const selected = mappings?.[target]?.[role];
    const names = role === "paired" ? ["baseline", "highlight"] : [role];
    const expected = new Set(names.map(series => `${target}:${series}`));
    if (!Array.isArray(selected) || selected.length !== names.length ||
        !selected.every(mapping => expected.delete(mapping?.output) && Array.isArray(mapping.columns) &&
          mapping.columns.length > 0)) return null;
    requests.push({ id, dax, resultSets: [{ id: "result", mappings: selected }] });
  }
  return { version: 1, scenarioId: `${input.task}:${input.index}`, requests };
}

function complete(local, outputs) {
  return local?.status === "captured" && local.complete === true && local.outputs &&
    Object.keys(local.outputs).length === outputs.length &&
    outputs.every(({ name }) => Array.isArray(local.outputs[name]?.rows));
}

// Both physical strategies have already been mapped to two logical tables.
// Align sparse rows against each side's own baseline, never against the answer key.
async function alignSeries(input, baseline, local) {
  let incomplete = false;
  for (const { name } of input.outputs) {
    if (!name.endsWith(":highlight")) continue;
    const keys = baseline.policy?.outputs?.[name]?.keys;
    if (!keys?.length) continue;
    const { highlightEvidence } = await import("../../../packages/dax-interact/dist/verification-highlights.js");
    const base = name.replace(/:highlight$/, ":baseline");
    const columns = baseline.outputs[base].columns;
    const outputColumns = columns.map(({ name }, ordinal) => ({
      name, ordinal, role: keys.includes(name) ? "groupingKey" : "measure",
    }));
    const contract = {
      active: true, analysis: { outputColumns, outputColumnsComplete: true, groupingKeysComplete: true },
      groupingKeys: keys.map(name => ({ name })),
      highlightOutputs: outputColumns.filter(c => c.role === "measure").map(({ name }) => ({ name })),
    };
    for (const side of [baseline, local]) {
      const selected = side.outputs[name].columns;
      if (selected.length !== columns.length || selected.some((c, i) => c.name !== columns[i].name))
        return side === baseline ? "invalidTest" : "inconclusive";
      const aligned = highlightEvidence(contract, {
        table: side.outputs[base], highlightTable: side.outputs[name],
        appliedStrategy: { highlightMode: "dualQuery" },
        physicalQueryCount: side.mappings.filter(request => request.resultSets.some(set =>
          set.mappings.some(m => m.output === base || m.output === name))).length,
      });
      if (aligned.issue) {
        if (side === baseline) return "invalidTest";
        if (aligned.issue !== "duplicateIdentity") return "inconclusive";
        // Keep duplicate candidate keys for the typed comparison after scope validation.
        incomplete = true;
        continue;
      }
      if (aligned.extraSubsetRows.length) {
        if (side === baseline) return "invalidTest";
        incomplete = true;
      }
      side.outputs[name] = aligned.highlighted;
    }
  }
  return incomplete ? "incomplete" : "aligned";
}

async function gradeStep(mode, input, plan, replay, report, cache, recordEvidence) {
  if (!input.outputs.length) return "noRequest";
  if (replay?.mode !== mode || typeof replay.runVerification !== "function" ||
      typeof replay.compareEvidence !== "function" || typeof replay.runner !== "function") return "inconclusive";
  const reference = plan.steps[input.index].reference;
  const baseline = structuredClone(reference?.getLocal?.());
  if (!complete(baseline, input.outputs) || baseline.approval !== (mode === "live" ? "approved" : "synthetic"))
    return "inconclusive";
  if (input.outputs.some(({ name, control }) => (control === "positive") !== (baseline.outputs[name].rows.length > 0)))
    return "invalidTest";

  const physical = physicalPlan(input, plan.mappings);
  if (!physical) return "invalidTest";
  if (baseline.scenarioId !== physical.scenarioId || !isDeepStrictEqual(baseline.interaction, input.interaction))
    return "inconclusive";

  // Keep observations in dispatch order even if the host completes out of order.
  let validTimings = true;
  const runner = async (request, scope) => {
    const i = report.executedCount;
    if (!input.requests[i] || input.requests[i].id !== request.id || input.requests[i].dax !== request.dax)
      throw new Error("Unexpected SpaceParts replay dispatch.");
    report.executedCount++;
    let response;
    try {
      response = await replay.runner(request, scope);
    } catch (error) {
      recordEvidence?.({ source: "replay", requestId: request.id, evidence: describeError(error) });
      return { complete: false, resultSets: [] };
    }
    const { clientElapsedMs, serverDurationMs } = response ?? {};
    if (!duration(clientElapsedMs) || !duration(serverDurationMs)) validTimings = false;
    else Object.assign(report.requests[i], {
      clientElapsedMs: clientElapsedMs ?? null, serverDurationMs: serverDurationMs ?? null,
    });
    return response;
  };
  const candidate = input.requests.length ? await replay.runVerification({
    plan: physical, interaction: input.interaction, scope: replay.scope, runner,
  }) : { metrics: { physicalQueryCount: 0, clientElapsedMs: null }, getLocal: () => ({
    status: "captured", complete: true, scope: { dataVersion: undefined, ...replay.scope }, scenarioId: physical.scenarioId,
    interaction: input.interaction, outputs: {}, mappings: [], accounting: [],
  }) };
  const captured = candidate.getLocal();
  if (captured.status === "executionFailed") {
    recordEvidence?.({ source: "engine", requestId: input.requests[report.executedCount - 1]?.id,
      evidence: describeError(captured.error) });
    return "executionFailure";
  }
  const dispatched = input.outputs.filter(output => !input.reused.includes(output.name));
  if (!validTimings || report.executedCount !== input.requests.length || !complete(captured, dispatched))
    return "inconclusive";
  const local = structuredClone(captured);
  for (const name of input.reused) {
    const prior = cache.get(name);
    if (!prior || !isDeepStrictEqual(prior.scope, local.scope) ||
        !unchangedTarget(name.split(":")[0], prior.spec, plan.steps[input.index])) return "inconclusive";
    local.outputs[name] = prior.table;
    local.mappings.push(prior.mapping);
  }
  if (input.reused.length) report.reusedCount = input.reused.length;
  const alignment = await alignSeries(input, baseline, local);
  if (alignment === "invalidTest" || alignment === "inconclusive") return alignment;
  const comparison = replay.compareEvidence({ ...reference, getLocal: () => baseline },
    { ...candidate, getLocal: () => local });
  const { summary } = comparison;
  if (["same", "different"].includes(summary.freshness)) report.freshness = summary.freshness;
  if (summary.status === "executionFailed") return "executionFailure";
  if (summary.candidate?.physicalQueryCount !== input.requests.length) return "inconclusive";
  if (summary.status === "different" && recordEvidence) {
    const details = comparison.getLocal?.().comparison;
    for (const [output, finding] of Object.entries(details?.outputs ?? {})) {
      if (finding.status !== "different") continue;
      const requestIds = local.mappings.filter(r => r.resultSets.some(s => s.mappings.some(m => m.output === output)))
        .map(r => r.id);
      recordEvidence({ source: "comparison", index: input.index, requestIds, output, reason: finding.reason,
        counterexample: details.getCounterexample(output) });
    }
  }
  if (alignment === "incomplete" && summary.status === "match") return "inconclusive";
  if (summary.status === "match" && (input.task === "T1" || input.interaction.mode === "filter")) {
    for (const { name } of dispatched) {
      const mapping = local.mappings?.find(request => request.resultSets.some(set =>
        set.mappings.some(m => m.output === name)));
      if (mapping) cache.set(name, { spec: plan.steps[input.index], scope: local.scope, table: local.outputs[name], mapping });
    }
  }
  return ["match", "different"].includes(summary.status) ? summary.status : "inconclusive";
}

export async function gradeTrial({ task, trial, plan, mode, replay, recordEvidence }) {
  if (!["synthetic", "live"].includes(mode)) throw new TypeError("Expected an explicit Tier 2 mode.");
  const steps = [];
  const result = (verdict, reason) => ({
    mode, verdict, pass: verdictPass[verdict],
    steps, ...(reason && { reason }),
  });
  if (!["T1", "T2", "T3", "T4"].includes(task) || plan?.task !== task ||
      !Array.isArray(plan.steps) || !plan.steps.length || trial?.invalid)
    return result("invalidTest", "invalidPlanOrSetup");
  const seen = new Set();
  const expected = [];
  for (const spec of plan.steps) {
    const outputs = expectedOutputs(task, spec);
    if (!outputs) return result("invalidTest", "invalidExpectation");
    const key = JSON.stringify([spec.scenario, spec.mode, spec.name]);
    if (seen.has(key)) return result("invalidTest", "duplicateInteraction");
    seen.add(key);
    expected.push(outputs);
  }
  if (!expected.some(outputs => outputs.some(output => output.control === "positive")))
    return result("invalidTest", "missingPositiveControl");
  if (!["A", "B"].includes(trial?.arm) || skipped(trial) || !Array.isArray(trial.steps) ||
      trial.steps.length !== expected.length) return result("inconclusive", "incompleteTrace");

  // Preflight the entire submission before sending even its first query.
  const inputs = expected.map((outputs, i) =>
    capture(task, trial.arm, trial.steps[i], plan.steps[i], outputs, i, plan.steps[i - 1]));
  if (inputs.includes(null)) return result("inconclusive", "invalidCapture");
  const cache = new Map();
  for (const input of inputs) {
    for (const key of cache.keys()) if (!input.reused.includes(key)) cache.delete(key);
    const report = reportStep(input);
    report.verdict = await gradeStep(mode, input, plan, replay, report, cache, recordEvidence);
    if (report.verdict !== "match") cache.clear();
    steps.push(report);
  }
  for (const verdict of ["invalidTest", "executionFailure", "different", "inconclusive"]) {
    if (steps.some(step => step.verdict === verdict)) return result(verdict);
  }
  return result("match");
}
