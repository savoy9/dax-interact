import { readFileSync } from "node:fs";
import { compact, gradeTrace, normalize } from "../grade.mjs";
import { baseline, cases, resetHighlights, retainedHighlights } from "../t2/cases.mjs";
import { gradeT2 } from "../t2/grade.mjs";

const original = Object.fromEntries(["accounts", "product-types", "trend"].map(id => [id,
  readFileSync(new URL(`../../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8")]));

// Work backwards from July 2022, independently of the DAX's start + offset calculation.
export const trendRows = Array.from({ length: 24 }, (_, i) => [
  new Date(Date.UTC(2022, 6 - (23 - i), 1)).toISOString().slice(0, 7), 700 + i * 10,
]);

// Independent of both the supplied replacement and the rewriter. Month Start is
// unique, complete and contiguous; both bounds are stable firsts of the month.
const bounds = `EVALUATE VAR WindowStart = [Trend start month] VAR WindowEnd = [Trend end month]`;
const axis = `VAR Months = SELECTCOLUMNS(GENERATESERIES(0,23), "Key", EDATE(WindowStart,[Value]))
  VAR MonthFilter = TREATAS(FILTER(Months,[Key] <= WindowEnd),'Trend Date'[Month Start])
  VAR Grain = SUMMARIZECOLUMNS('Trend Date'[Year Month],'Trend Date'[Month Start],MonthFilter)
  VAR MonthKeys = SUMMARIZECOLUMNS('Trend Date'[Month Start],MonthFilter)`;
const measures = `"Sales", [Trend Net sales EUR], "Budget", [Trend Budget EUR],
  "ReturnsPct", [Trend Returns & warranty %], "OTD", [Trend On-time delivery %]`;
const order = `ORDER BY 'Trend Date'[Month Start] ASC`;
const round2 = `${bounds} ${axis} RETURN NATURALLEFTOUTERJOIN(Grain, ADDCOLUMNS(MonthKeys, ${measures})) ${order}`;
const round1 = `${bounds} RETURN SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Trend Date'[Month Start],
  FILTER(ALL('Trend Date'), 'Trend Date'[Month Start] >= WindowStart && 'Trend Date'[Month Start] <= WindowEnd),
  ${measures.replace(/\[[^\]]+\]/g, measure => `IGNORE(${measure})`)}) ${order}`;

export function validateFixtures(replacement, baseline = original.trend) {
  if (compact(baseline) !== compact(round1) || compact(replacement) !== compact(round2))
    throw new Error("Invalid Trend fixture: expected the original and markerless 24-month Round-2 contracts.");
}

export function checkTemplate(template) {
  const dax = compact(template.replace(/\/\*[\s\S]*?\*\/|(?:--|\/\/)[^\r\n]*/g, " "));
  if (!dax.includes(compact(axis)) || !dax.includes("NATURALLEFTOUTERJOIN ( Grain ,") ||
      !dax.includes("ADDCOLUMNS ( MonthKeys ,") || !dax.endsWith(compact(order)))
    throw new Error("The shared Trend template no longer contains the Round-2 axis and join.");
}

function paired(dax, predicate, optimized) {
  const pairs = Array.from(dax.matchAll(/"(\w+)",\s*(?:IGNORE\()?(\[[^\]]+\])/g), ([, name, measure]) => {
    const value = `CALCULATE(${measure}, ${predicate})`;
    return `"__hl_${name}", ${optimized ? value : `IGNORE(${value})`}`;
  });
  const end = optimized ? /\)\)\s*ORDER BY/ : /\)\s*ORDER BY/;
  return dax.replace(end, suffix => `, ${pairs.join(", ")}${suffix}`);
}

// Keep pure dimension VARs intact. A bar highlight must never change the bounds,
// even when filters for other sources are applied to the bound measures.
function chartForms(id, optimized, filters, { highlight, pair } = {}) {
  const joined = optimized && id === "trend";
  const raw = joined ? round2 : original[id];
  const dax = pair ? paired(raw, pair, joined) : raw;
  const args = [...filters, ...(highlight ? [highlight] : [])].join(", ");
  const forms = [];
  if (joined) {
    forms.push(dax.replace("ADDCOLUMNS(", "CALCULATETABLE(ADDCOLUMNS(")
      .replace(`)) ${order}`, `)${args ? `, ${args}` : ""})) ${order}`));
    if (args && !pair) {
      forms.push(dax.replace(measures, measures.replace(/\[[^\]]+\]/g, m => `CALCULATE(${m}, ${args})`)));
      forms.push(dax.replace("RETURN ", "RETURN CALCULATETABLE(").replace(order, `, ${args}) ${order}`));
    }
  } else if (args) forms.push(dax.replace('"Sales"', `${args}, "Sales"`));
  if (!args) forms.push(dax);
  if (id === "trend" && filters.length) {
    forms.push(...forms.map(form => form.replace(/\[Trend (?:start|end) month\]/g,
      m => `CALCULATE(${m}, ${filters.join(", ")})`)));
  }
  return forms.map(form => normalize(form));
}

function highlightForms(spec, id, optimized) {
  const filters = [];
  if (spec.month && id !== "trend") filters.push(`TREATAS({"${spec.month}"}, 'Date'[Year Month])`);
  if (spec.systems) filters.push(`TREATAS({"${spec.systems.join('","')}"}, 'Regions'[System])`);
  if (spec.productTypes) filters.push(`TREATAS({"${spec.productTypes.join('","')}"}, 'Product Type'[Type])`);
  const forms = new Map(chartForms(id, optimized, filters).map(dax => [dax, "baseline"]));
  if (spec.subset?.[id]) {
    const field = spec.account ? "'Customers'[Key Account Name]" : "'Product Type'[Type]";
    const bar = `TREATAS({"${spec.account ?? spec.type}"}, ${field})`;
    for (const dax of chartForms(id, optimized, filters, { highlight: bar })) forms.set(dax, "highlight");
    for (const dax of chartForms(id, optimized, filters, { pair: bar })) forms.set(dax, "paired");
  }
  return forms;
}

export function gradeHighlights(trace, arm, optimized, scenarios) {
  return gradeT2(trace, arm, {
    scenarios, tables: { ...baseline, trend: trendRows }, flexibleStrategy: true,
    normalize(dax, spec) {
      // An inner CALCULATE without KEEPFILTERS replaces the outer same-column slicer.
      // Check before normalization strips wrappers and expands shared variables.
      if (spec?.type && spec.productTypes &&
          /"__hl_\w+" , (?:IGNORE \( )?CALCULATE \( \[[^\]]+\] , TREATAS /.test(compact(dax))) return null;
      return normalize(dax, true);
    },
    queryForms: (spec, id) => highlightForms(spec, id, optimized),
  });
}

export function gradeMode(mode, steps, arm, optimized) {
  const filter = trace => gradeTrace(trace, { trend: filters => chartForms("trend", optimized, filters) });
  const highlight = (trace, scenarios) => gradeHighlights(trace, arm, optimized, scenarios);
  const tag = (result, mode) => ({
    errors: result.errors,
    steps: result.steps.map(step => ({ ...step, mode, queryRoles: step.queryRoles ??
      step.queryTargets.map(id => id ? "baseline" : null) })),
  });
  if (mode === "highlight") return tag(highlight(steps, cases), mode);
  if (mode === "filter") {
    const result = tag(filter(steps), mode);
    if (steps.length !== 41) result.errors.push("Incomplete T1 trace.");
    return result;
  }
  const remaining = steps.slice();
  const take = count => remaining.splice(0, count);
  const parts = [
    tag(filter(take(5)), "filter"),
    tag(highlight(take(retainedHighlights.length), retainedHighlights), "highlight"),
    tag(filter(take(2)), "filter"),
    tag(highlight(take(resetHighlights.length), resetHighlights), "highlight"),
    tag(filter(remaining), "filter"),
  ];
  const errors = parts.flatMap(part => part.errors);
  if (remaining.length !== 1) errors.push("Incomplete mode transitions.");
  return { steps: parts.flatMap(part => part.steps), errors };
}
