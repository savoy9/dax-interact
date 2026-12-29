import { counters } from "./assignment.mjs";
import { cases as advanced } from "./holdout/t4/cases.mjs";

const taxonomy = {
  "dax-syntax": /syntax|splice|unexpected (?:token|comma)|parse error|invalid comma/i,
  "filter-scope": /scope|\bVAR\b|dim(?:ension)?[- ]to[- ]dim|relationship/i,
  "highlight-alignment": /highlight|baseline group|misalign|paired|subset|overlay/i,
  "wasm-bundling": /wasm|jsdom|import\.meta|failed to resolve import|asset loading/i,
  "typescript-api": /typecheck|\bTS\d{4}\b|TypeError|not a function|API misuse/i,
  "unsupported-refusal": /unsupported|refus|degrad|ambiguous|packet|UNION/i,
};

export function classify(tier1, tier2) {
  const evidence = [...tier1.errors];
  if (tier2?.pass === false) evidence.push(tier2.verdict, ...(tier2.errors ?? []));
  const labels = [...(tier1.steps ?? []), ...advanced].map(s => s.name);
  labels.push(...Object.keys(tier1.checks ?? {}));
  const diagnostic = text => {
    const message = text.replace(/^(?:filter|highlight|switch): /, "");
    const label = labels.find(name => message.startsWith(`${name}: `));
    return label ? message.slice(label.length + 2) : message;
  };
  const findings = [];
  for (const [category, pattern] of Object.entries(taxonomy)) {
    const matches = evidence.filter(text => !/unexpected query \d+|grading timeout/i.test(text) && pattern.test(diagnostic(text)));
    if (matches.length) findings.push({ category, evidence: matches });
  }
  if (findings.length) return findings;
  // An unexplained mismatch is not proof of a specific cause. Flag the inference for review.
  let category = "typescript-api";
  if (tier1.assignment?.timeout) category = "unsupported-refusal";
  else if (tier1.checks.build === false) category = "wasm-bundling";
  else if (evidence.some(text => /unexpected (?:query|DAX)/i.test(text))) category = "filter-scope";
  else if (tier2?.verdict === "executionFailure") category = "dax-syntax";
  else if (tier2?.verdict === "different") {
    const overlay = tier2.steps.some(s => s.verdict === "different" && s.requests.some(r => r.role !== "baseline"));
    category = overlay ? "highlight-alignment" : "filter-scope";
  }
  return [{ category, provisional: true, evidence }];
}

// Probability of at least one success drawing k of n distinct attempts without replacement.
function passAt(n, successes, k) {
  if (k > n) return null;
  if (k === 1) return successes / n;
  if (n - successes < k) return 1;
  let miss = 1;
  for (let i = 0; i < k; i++) miss *= (n - successes - i) / (n - i);
  return 1 - miss;
}

function total(rows, get) {
  const values = rows.map(get);
  return values.every(Number.isFinite) ? values.reduce((sum, value) => sum + value, 0) : null;
}

function summarize(attempts, k) {
  const { model, task, arm } = attempts[0];
  const trials = attempts.filter(a => !a.replacedBy);
  const scored = trials.filter(a => a.pass != null).length;
  const successes = trials.filter(a => a.pass === true).length;
  const incidents = attempts.filter(a => a.incident).length
    + total(attempts, a => a.tier2?.incidents?.length ?? 0);
  const assignments = attempts.map(a => a.tier1.assignment).filter(Boolean);
  const costUsd = total(assignments, a => a.usage?.costUsd);
  const effort = Object.fromEntries(counters.map(key => [key, total(assignments, a => a.usage?.[key])]));
  const submissions = trials.filter(a => a.tier1.patch != null);
  const footprint = Object.fromEntries(["filesModified", "locAdded", "locRemoved", "locDelta", "daxFilesModified"]
    .map(key => [key, total(submissions, a => a.tier1[key])]));
  const categories = Object.fromEntries(Object.keys(taxonomy).map(category =>
    [category, trials.filter(a => a.findings.some(f => f.category === category)).length]));
  const parity = Object.fromEntries(["match", "different", "executionFailure", "invalidTest", "inconclusive"]
    .map(verdict => [verdict, trials.filter(a => a.tier2?.verdict === verdict).length]));
  return {
    model, task, arm, trials: trials.length, scored, successes, failures: scored - successes,
    unknown: trials.length - scored, incidents, passAt1: passAt(scored, successes, 1), passAtK: passAt(scored, successes, k),
    parity, timeouts: trials.filter(a => a.tier1.assignment?.timeout).length,
    costUsd, costPerSuccessUsd: successes && costUsd != null ? costUsd / successes : null,
    ...effort, wallMs: total(assignments, a => a.wallMs), submissions: submissions.length, ...footprint,
    interactionLoc: total(submissions, a => a.tier1.interaction?.locDiff),
    applicationRequests: total(submissions, a => a.applicationRequests),
    gradingRequests: total(submissions, a => a.gradingRequests),
    ...(task === "T3" && {
      untouchedPassed: submissions.filter(a => a.tier1.untouched?.pass).length,
      repaired: submissions.filter(a => a.tier1.untouched?.pass === false && a.tier1.repair?.pass).length,
    }),
    categories,
  };
}

export function scorecard({ mode, budgetMs, k }, attempts) {
  const groups = Map.groupBy(attempts, a => JSON.stringify([a.model, a.task, a.arm]));
  return { mode, budgetMs, k, rows: Array.from(groups.values(), group => summarize(group, k)) };
}

export function markdown({ mode, budgetMs, k, rows }) {
  const pct = rate => rate == null ? "-" : `${(100 * rate).toFixed(1)}%`;
  const table = (header, cells) => [
    `| Model | Task | Arm | ${header} |`,
    `| ${Array(header.split("|").length + 3).fill("---").join(" | ")} |`,
    ...rows.map(row => `| ${[row.model, row.task, row.arm, ...cells(row)].map(x => x ?? "-").join(" | ")} |`),
  ];
  return [
    `# SpaceParts — ${mode === "live" ? "live parity" : "synthetic smoke (not live results)"}`, "",
    `${budgetMs / 60_000} minutes per assignment. Rates use scored trials only; unknowns are excluded.`, "",
    ...table(`Successes / scored | Unknown | Pass@1 | Pass@${k} | Incidents | Timeouts | USD | USD / success`,
      r => [`${r.successes} / ${r.scored}`, r.unknown, pct(r.passAt1), pct(r.passAtK), r.incidents, r.timeouts,
        r.costUsd?.toFixed(2), r.costPerSuccessUsd?.toFixed(2)]),
    "", "## Tier 2 evidence", "",
    ...table("Match | Different | Execution failure | Invalid test | Inconclusive", r => Object.values(r.parity)),
    "", "## Effort totals (including incidents)", "",
    ...table("Turns | Tools | Input tokens | Output tokens | Wall ms | Dev queries | App requests | Grading requests",
      r => [r.turns, r.toolCalls, r.inputTokens, r.outputTokens, r.wallMs, r.developmentQueries,
        r.applicationRequests, r.gradingRequests]),
    "", "## Submission totals (T3 relative to the post-swap snapshot)", "",
    ...table("Submissions | Files | LOC + | LOC - | Interaction LOC | DAX files | T3 untouched passes | T3 repairs",
      r => [r.submissions, r.filesModified, r.locAdded, r.locRemoved, r.interactionLoc, r.daxFilesModified,
        r.untouchedPassed, r.repaired]),
    "", "## Failure tags (can overlap; review provisional diagnoses locally)", "",
    ...table(Object.keys(taxonomy).join(" | "), r => Object.values(r.categories)), "",
  ].join("\n");
}
