import { readFileSync } from "node:fs";
import { compact } from "../grade.mjs";
import { verify } from "../../verifier/verify.mjs";
import { baseline, cases } from "./cases.mjs";

const targets = Object.keys(baseline);
const templates = Object.fromEntries(targets.map(id => [id,
  readFileSync(new URL(`../../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8")]));

// Match whole templates, including every paired projection and the unfiltered Trend bounds.
function forms(spec, id) {
  const dax = templates[id];
  const allowed = new Map([[compact(dax), "baseline"]]);
  if (!spec.subset?.[id]) return allowed;
  const field = spec.account ? "'Customers'[Key Account Name]" : "'Product Type'[Type]";
  const filter = `TREATAS({"${spec.account ?? spec.type}"}, ${field})`;
  const definition = `DEFINE VAR __ix_hl1 = ${filter}\n`;
  for (const [prefix, arg] of [["", filter], ["", `KEEPFILTERS(${filter})`], [definition, "KEEPFILTERS(__ix_hl1)"]])
    allowed.set(compact(prefix + dax.replace('"Sales"', `${arg}, "Sales"`)), "highlight");
  const pairs = Array.from(dax.matchAll(/"(\w+)",\s*(?:IGNORE\()?(\[[^\]]+\])/g),
    ([, name, measure]) => `"__hl_${name}", IGNORE(CALCULATE(${measure}, KEEPFILTERS(__ix_hl1)))`);
  allowed.set(compact(definition + dax.replace(/\)\s*ORDER BY/, `, ${pairs.join(", ")}) ORDER BY`)), "paired");
  return allowed;
}

function compare(arm, spec, id, step, indices, appliedStrategy, rows) {
  const series = step.charts?.[id === "product-types" ? "types" : id];
  const subset = spec.subset?.[id];
  if (!subset && series?.highlighted !== undefined) throw new Error("stale highlight");
  const artifactId = `${arm}:${spec.name}:${id}`;
  const manifest = { artifactId, cases: [] };
  const artifact = { artifactId, records: [] };
  for (const key of subset ? ["all", "highlighted"] : ["all"]) {
    const table = series?.[key];
    const expected = rows.map(([group, value]) =>
      ({ group, sales: key === "all" ? value : subset[group] ?? null }));
    manifest.cases.push({ id: key, keys: ["group"], measures: { sales: 0 }, ordered: true,
      control: "positive", requiredChecks: ["shape"], rows: expected });
    const shape = Array.isArray(table?.columns) && table.columns.length === 2 && table.columns[0]?.name === "Group"
      && table.columns[1]?.name === "Sales" && Array.isArray(table.rows)
      && table.rows.every(row => Array.isArray(row) && row.length === 2);
    artifact.records.push({ id: key, skipped: false, checks: { shape }, appliedStrategy,
      requestCount: indices.length, clientTtqMs: step.clientTtqMs?.[indices[0]],
      rows: shape ? table.rows.map(([group, sales], i) =>
        ({ group, sales: sales === 0 && expected[i]?.sales === null ? null : sales })) : [] });
  }
  verify(manifest, artifact);
}

export function gradeT2(steps, arm, { scenarios = cases, tables = baseline, queryForms = forms, normalize = compact,
  flexibleStrategy = false } = {}) {
  const errors = [];
  if (steps.length !== scenarios.length) errors.push("Incomplete or unexpected T2 trace.");
  const trace = steps.map((step, i) => {
    const spec = scenarios[i];
    if (!spec || spec.name !== step.name) errors.push(`T2 step ${i + 1}: missing or out of order`);
    const lookup = new Map();
    for (const id of targets) {
      for (const [dax, role] of queryForms(spec ?? {}, id)) lookup.set(dax, { id, role });
    }
    const matches = step.queries.map((query, n) => {
      const match = typeof query === "string" && lookup.get(normalize(query, spec));
      if (!match) errors.push(`${step.name}: unexpected query ${n + 1}`);
      else if (step.requestHighlights && step.requestHighlights[n] !== (match.role === "highlight"))
        errors.push(`${step.name}: query ${n + 1} role mismatch: DAX is ${match.role}`);
      return match;
    });
    const fanOut = {};
    for (const id of targets) {
      const indices = matches.flatMap((match, n) => match?.id === id ? [n] : []);
      const roles = indices.map(n => matches[n].role).sort().join("+");
      const appliedStrategy = { baseline: "baseline", "baseline+highlight": "dualQuery", paired: "singleQuery" }[roles];
      fanOut[id] = { requestCount: indices.length, appliedStrategy: appliedStrategy ?? null };
      if (!spec) continue;
      const expected = !spec.subset?.[id] ? ["baseline"] : flexibleStrategy ? ["dualQuery", "singleQuery"]
        : [arm === "A" ? "dualQuery" : "singleQuery"];
      if (!expected.includes(appliedStrategy))
        errors.push(`${step.name}: ${id} expected ${expected.join(" or ")}, got ${roles || "no requests"}`);
      if (!appliedStrategy) continue;
      try {
        compare(arm, spec, id, step, indices, appliedStrategy, tables[id]);
      } catch (error) {
        errors.push(`${step.name}: ${id} ${error.message}`);
      }
    }
    return { ...step, page: "overview", account: spec?.account, type: spec?.type, count: step.queries.length,
      queryTargets: matches.map(m => m?.id ?? null), queryRoles: matches.map(m => m?.role ?? null), fanOut };
  });
  return { steps: trace, errors };
}
