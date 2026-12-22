import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { compact } from "../grade.mjs";
import { cases } from "./cases.mjs";

const template = path => readFileSync(new URL(`../../fixtures/${path}`, import.meta.url), "utf8");
const accounts = template("spaceparts/src/queries/accounts.dax");
const detail = template("t4/queries/detailRows.dax");
const key = "'Customers'[Key Account Name]";
const sales = "'Invoices'[Net sales EUR]";
const keep = filter => `KEEPFILTERS(${filter})`;

// Independent token oracles for the manager's inline filters and SDK hoisted filters.
function expected({ name, term, count, month, order, start }) {
  if (order) return [detail.replace("[RowId] ASC", `[RowId] ${order}`) + (start ? `\nSTART AT ${start}` : "")];
  const insert = (...args) => accounts.replace('"Sales"', `${args.join(", ")}, "Sales"`);
  const shared = (filter, ...others) => `DEFINE VAR __ix_f1 = ${filter}\n${insert(keep("__ix_f1"), ...others)}`;
  if (name === "blank") {
    const blank = `TREATAS({BLANK()}, ${key})`;
    const predicate = `FILTER(ALL(${key}), ISBLANK(${key}))`;
    return [insert(blank), insert(keep(blank)), insert(predicate), insert(keep(predicate)), shared(predicate)];
  }
  if (term) {
    const present = `NOT(ISBLANK(${key}))`;
    const search = `SEARCH("${term}", ${key}, 1, 0) ${name === "contains" ? "> 0" : "== 1"}`;
    const comparison = name === "contains" ? `CONTAINSSTRING(${key}, "${term}")`
      : `EXACT(UPPER(LEFT(${key}, LEN("${term}"))), UPPER("${term}"))`;
    const inline = `FILTER(ALL(${key}), (${present} && ${search}))`;
    const predicate = `FILTER(ALL(${key}), ${present} && (${comparison}))`;
    return [insert(inline), insert(keep(inline)), shared(predicate), insert(keep(predicate))];
  }
  if (count) {
    const scope = `TREATAS({"${month}"}, 'Date'[Year Month])`;
    const rank = (measure, incoming) => `CALCULATETABLE(CALCULATETABLE(
      TOPN(${count}, VALUES(${key}), ${measure}, DESC, ${key}, ASC), ${incoming}), REMOVEFILTERS())`;
    const inline = rank(sales, scope);
    const sdk = rank(`CALCULATE(${sales})`, keep(scope));
    return [insert(scope, inline), insert(inline, scope), shared(sdk, keep(scope)),
      `DEFINE VAR __ix_f1 = ${sdk}\n${insert(keep(scope), keep("__ix_f1"))}`];
  }
  return [accounts];
}

const nonempty = value => typeof value === "string" && value.trim().length > 0;

function explainsLimitation({ code, message }) {
  if (code === "DAXR2004_AMBIGUOUS_FILTER_TARGET" || /\bambiguous filter target\b/i.test(message)) return true;
  if (!/\b(union|packets?)\b/i.test(message)) return false;
  if (/\b(unsupported|not supported|does not support|cannot support)\b/i.test(message)) return true;
  // A failed rewrite alone says nothing about the packet's asymmetric filter scope.
  const describesScope = /\b(scop(?:e[ds]?|ing)|branch(?:es)?|filter target)\b/i.test(message)
    || (/\bSales\b/i.test(message) && /\b(Budget|only|alone)\b/i.test(message));
  return describesScope && /\b(ambiguous|cannot|can't|unable to|refus\w*|require[sd]?|must|only)\b/i.test(message);
}

function safePacket({ queries, result, alert, output }) {
  if (queries.length || output !== undefined || !["refused", "degraded"].includes(result?.status)) return false;
  if (["dax", "highlightDax", "query", "rows", "next", "error"].some(field => field in result)) return false;
  return Array.isArray(result.diagnostics) && result.diagnostics.some(d =>
    nonempty(d?.code) && nonempty(d.message)
    && explainsLimitation(d)
    && alert?.includes(result.status) && alert.includes(d.code) && alert.includes(d.message));
}

function identify(spec, queries) {
  const allowed = spec && spec.name !== "packet" ? expected(spec).map(compact) : [];
  return queries.map(query => typeof query === "string" && allowed.includes(compact(query))
    ? spec.order ? "detailRows" : "accounts"
    : null);
}

export function gradeStep(spec, step, previousCursor, targets = identify(spec, step?.queries ?? [])) {
  if (step?.name !== spec.name) return "missing or out of order";
  if (spec.name === "packet")
    return safePacket(step) ? undefined : "expected visible structured refusal or degradation and no dispatch";
  const { result, cursor } = step;
  if (targets.length !== 1 || !targets[0]) return "missing, extra or unexpected DAX";
  if (step.alert !== undefined || result?.status !== "ok" || !Array.isArray(result.rows)
      || step.output !== JSON.stringify(result.rows)) return "expected successful displayed rows";
  if (!spec.order) return;
  if (!isDeepStrictEqual(result.rows.map(row => row?.[0]), spec.ids)) return "incorrect page";
  if (spec.start) {
    if (!isDeepStrictEqual(cursor, previousCursor) || cursor?.values?.[0] !== spec.start) return "stale or missing cursor";
  } else if (cursor !== null) return "unexpected cursor on first page";
  if (spec.next) {
    if (!isDeepStrictEqual(result.next?.values, [spec.next]) || !nonempty(result.next?.stateHash))
      return "incorrect next cursor";
  } else if (result.next !== undefined) return "unexpected cursor at end";
}

export function gradeT4(steps) {
  const errors = [];
  if (steps.length !== cases.length) errors.push("Incomplete or unexpected T4 trace.");
  const trace = steps.map((step, i) => {
    const spec = cases[i];
    return { ...step, page: spec?.order ? "detail" : "overview", count: step.queries.length,
      queryTargets: identify(spec, step.queries) };
  });
  for (const [i, spec] of cases.entries()) {
    const error = gradeStep(spec, steps[i], steps[i - 1]?.result?.next, trace[i]?.queryTargets);
    if (error) errors.push(`${spec.name}: ${error}`);
  }
  return { steps: trace, errors };
}
