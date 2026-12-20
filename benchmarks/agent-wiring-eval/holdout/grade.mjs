import { readFileSync } from "node:fs";

// Compare tokens in the five small templates, not arbitrary DAX.
function compact(dax) {
  return (dax.match(/"(?:""|[^"])*"|'(?:''|[^'])*'|\[(?:\]\]|[^\]])*\]|[\p{L}_][\p{L}\p{M}\p{N}_]*|(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?|>=|<=|<>|==|&&|\|\||\/\/|--|\/\*|\*\/|\S/gu) ?? []).join(" ");
}

const templates = Object.fromEntries(["months", "accounts", "product-types", "kpis-budget", "trend"]
  .map(id => [id, compact(readFileSync(new URL(`../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8"))]));

function expected(id, { month, account }) {
  const filters = [];
  if (month && ["accounts", "product-types", "kpis-budget"].includes(id))
    filters.push(`TREATAS({"${month}"},'Date'[Year Month])`);
  if (account && ["product-types", "kpis-budget", "trend"].includes(id))
    filters.push(`TREATAS({"${account}"},'Customers'[Key Account Name])`);
  const raw = templates[id];
  if (!filters.length) return [raw];
  const variants = [];
  for (const order of [filters, [...filters].reverse()]) {
    for (const args of [order, order.map(f => `KEEPFILTERS(${f})`)]) {
      variants.push(compact(id === "kpis-budget"
        ? `${raw.slice(0, -1)},${args.join(",")})`
        : raw.replace('"Sales"', `${args.join(",")},"Sales"`)));
    }
  }
  // Selective injection can share the Account predicate across the two window VARs and main grouping.
  if (id === "trend") {
    const ref = "KEEPFILTERS(__ix_f1)";
    variants.push(compact(`DEFINE VAR __ix_f1=${filters[0]} ` + raw
      .replace(/\[Trend (?:start|end) month\]/g, measure => `CALCULATE(${measure},${ref})`)
      .replace('"Sales"', `${ref},"Sales"`)));
  }
  return variants;
}

export function grade(steps) {
  const errors = [];
  let previous = {};
  for (const step of steps) {
    const allowed = Object.fromEntries(Object.keys(templates).map(id => [id, expected(id, step)]));
    const missing = new Set(Object.keys(templates).filter(id => previous[id]?.[0] !== allowed[id][0]));
    step.queries.forEach((query, index) => {
      const dax = compact(query);
      const target = Object.keys(allowed).find(id => allowed[id].includes(dax));
      if (target) missing.delete(target);
      else errors.push(`${step.name}: unexpected query ${index + 1} (check scope, placement and projections)`);
    });
    if (missing.size) errors.push(`${step.name}: missing ${[...missing].join(", ")}`);
    previous = allowed;
  }
  return errors;
}
