import { readFileSync } from "node:fs";

// Compare tokens in the fixture templates, not arbitrary DAX.
export function compact(dax) {
  return (dax.match(/"(?:""|[^"])*"|'(?:''|[^'])*'|\[(?:\]\]|[^\]])*\]|[\p{L}_][\p{L}\p{M}\p{N}_]*|(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?|>=|<=|<>|==|&&|\|\||\/\/|--|\/\*|\*\/|\S/gu) ?? []).join(" ");
}

const lists = ["months", "systems", "types"];
const overview = [...lists, "accounts", "product-types", "kpis-budget", "trend"];
const detail = ["invoice-lines", "invoice-kpis"];
const templates = Object.fromEntries([...overview, ...detail]
  .map(id => [id, compact(readFileSync(new URL(`../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8"))]));

// Inline the SDK's shared set variables, then compare whole argument lists independent
// of source order. Keep the surrounding DAX intact so misplaced predicates still fail.
const set = /TREATAS \( \{ (?:("[^"]*"(?: , "[^"]*")*) )?\} , '[^']+' \[[^\]]+\] \)/;
const definition = new RegExp(`^VAR (__ix_f\\d+) = (${set.source}) `);
const highlightDefinition = new RegExp(`^VAR (__ix_(?:f|hl)\\d+) = (${set.source}) `);
const argumentsList = new RegExp(`${set.source}(?: , ${set.source})*`, "g");

export function normalize(query, highlight = false) {
  if (typeof query !== "string") return null;
  let dax = compact(query);
  if (dax.startsWith("DEFINE ")) {
    dax = dax.slice("DEFINE ".length);
    const variables = new Map();
    while (dax.startsWith("VAR ")) {
      const match = (highlight ? highlightDefinition : definition).exec(dax);
      if (!match || variables.has(match[1])) return null;
      variables.set(match[1], match[2]);
      dax = dax.slice(match[0].length);
    }
    if (!variables.size) return null;
    for (const [name, expression] of variables) {
      const ref = `KEEPFILTERS ( ${name} )`;
      if (!dax.includes(ref)) return null;
      dax = dax.replaceAll(ref, expression);
    }
  }
  return dax.replace(new RegExp(`KEEPFILTERS \\( (${set.source}) \\)`, "g"), "$1")
    .replace(new RegExp(set.source, "g"), (term, values) =>
      values ? term.replace(values, values.split(" , ").sort().join(" , ")) : term)
    .replace(argumentsList, args => args.split(/ , (?=TREATAS )/).sort().join(" , "));
}

function expected(id, { month, systems, productTypes, account, type, drill }, trend) {
  const raw = templates[id];
  if (lists.includes(id)) return [raw];
  const filters = [];
  const forms = args => id === "trend" && trend ? trend(args) : render(id, raw, args);
  function add(field, values) {
    if (values?.length) filters.push(compact(`TREATAS({${[...values].sort().map(v => `"${v}"`).join(",")}},${field})`));
  }
  if (month && id !== "trend") add("'Date'[Year Month]", [month]);
  add("'Regions'[System]", systems);
  const key = drill?.field === "KeyAccount" ? drill.value : account;
  const product = drill?.field === "Type" ? drill.value : type;
  if (key && id !== "accounts") add("'Customers'[Key Account Name]", [key]);
  const field = "'Product Type'[Type]";
  const peer = product && id !== "product-types";
  const alternatives = [];
  if (peer && productTypes?.length) {
    // Only these two sources share a field. A disjoint intersection is still active.
    const value = productTypes.includes(product) ? `"${product}"` : "";
    alternatives.push(...forms([...filters, compact(`TREATAS({${value}},${field})`)]));
  }
  if (peer) add(field, [product]);
  add(field, productTypes);
  if (!filters.length && !(id === "trend" && trend)) return [raw];
  return [...forms(filters), ...alternatives];
}

function render(id, raw, filters) {
  const args = [...filters].sort().join(" , ");
  if (id === "kpis-budget" || id === "invoice-kpis")
    return [`${raw.slice(0, -1)}, ${args} )`];
  if (id === "invoice-lines") {
    const rows = raw.replace("CALCULATETABLE ( 'Invoices' )", `CALCULATETABLE ( 'Invoices' , ${args} )`);
    const outer = query => query.replace("SELECTCOLUMNS", "CALCULATETABLE ( SELECTCOLUMNS")
      .replace(" ORDER BY", ` , ${args} ) ORDER BY`);
    return [rows, outer(rows), outer(raw)];
  }
  const chart = raw.replace('"Sales"', `${args} , "Sales"`);
  return id === "trend" ? [chart, chart.replace(/\[Trend (?:start|end) month\]/g,
    measure => `CALCULATE ( ${measure} , ${args} )`)] : [chart];
}

export function grade(steps) {
  return gradeTrace(steps).errors;
}

export function unchangedTarget(id, before, after) {
  const next = expected(id, after);
  return expected(id, before).some(form => next.includes(form));
}

export function gradeTrace(steps, { trend } = {}) {
  const errors = [];
  let previous = {};
  const trace = steps.map(step => {
    const targets = step.drill ? detail : overview;
    const allowed = Object.fromEntries(targets.map(id => [id, expected(id, step, trend)]));
    // Separate slicer and bar predicates can change while their intersection stays the same.
    const missing = new Set(targets.filter(id => !previous[id]?.some(form => allowed[id].includes(form))));
    const seen = new Set();
    const queryTargets = step.queries.map((query, index) => {
      const dax = normalize(query);
      const target = targets.find(id => allowed[id].includes(dax));
      if (!target) errors.push(`${step.name}: unexpected query ${index + 1} (check scope, placement and projections)`);
      else if (seen.has(target)) errors.push(`${step.name}: duplicate ${target} request`);
      else {
        seen.add(target);
        missing.delete(target);
      }
      return target ?? null;
    });
    if (missing.size) errors.push(`${step.name}: missing ${[...missing].join(", ")}`);
    previous = allowed;
    return { ...step, page: step.drill ? "detail" : "overview", count: step.queries.length, queryTargets };
  });
  return { steps: trace, errors };
}
