import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { cases } from "./cases.mjs";
import { gradeStep, gradeT4 } from "./grade.mjs";

const spec = name => cases.find(item => item.name === name);
const accounts = readFileSync(new URL("../../fixtures/spaceparts/src/queries/accounts.dax", import.meta.url), "utf8");
const key = "'Customers'[Key Account Name]";
const filtered = filter => accounts.replace('"Sales"', `${filter}, "Sales"`);
function step(name, query, rows = [["Orbit", 700]]) {
  return { name, queries: [query], result: { status: "ok", rows }, output: JSON.stringify(rows) };
}

test("blank is distinct from the display label and must disappear on clear", () => {
  const blank = filtered(`TREATAS({BLANK()}, ${key})`);
  assert.equal(gradeStep(spec("blank"), step("blank", blank)), undefined);
  assert.match(gradeStep(spec("blank"), step("blank", blank.replace("BLANK()", '"(Blank)"'))), /DAX/);
  assert.match(gradeStep(spec("clear blank"), step("clear blank", blank)), /DAX/);
});

test("case-sensitive matches and substring matches in prefix mode fail", () => {
  const prefix = filtered(`FILTER(ALL(${key}), (NOT(ISBLANK(${key})) && SEARCH("mAc", ${key}, 1, 0) == 1))`);
  assert.equal(gradeStep(spec("prefix"), step("prefix", prefix)), undefined);
  for (const bad of [prefix.replace("SEARCH", "FIND"), prefix.replace("== 1", "> 0")])
    assert.match(gradeStep(spec("prefix"), step("prefix", bad)), /DAX/);
});

test("a changed Month must reach the ranking as well as the outer measures", () => {
  const scope = `TREATAS({"2022-07"}, 'Date'[Year Month])`;
  const rank = `TOPN(3, VALUES(${key}), 'Invoices'[Net sales EUR], DESC, ${key}, ASC)`;
  const query = inner => filtered(`${scope}, CALCULATETABLE(CALCULATETABLE(${rank}, ${inner}), REMOVEFILTERS())`);
  assert.equal(gradeStep(spec("rescope"), step("rescope", query(scope))), undefined);
  assert.match(gradeStep(spec("rescope"), step("rescope", query(scope.replace("07", "06")))), /DAX/);
});

test("Next requires both the returned cursor and the matching inclusive START AT", () => {
  const detail = readFileSync(new URL("../../fixtures/t4/queries/detailRows.dax", import.meta.url), "utf8");
  const cursor = { values: [309], stateHash: "ascending" };
  const page = { ...step("ascending next", `${detail}\nSTART AT 309`, [[309, 4], [418, 2]]), cursor };
  const check = data => gradeStep(spec(page.name), data, cursor);
  assert.equal(check(page), undefined);
  assert.match(check({ ...page, queries: [detail] }), /DAX/);
  assert.match(check({ ...page, cursor: { ...cursor, stateHash: "descending" } }), /cursor/);
});

test("packet accepts visible refusal or degradation, never dispatched, masked or missing results", () => {
  const diagnostic = { code: "UNSUPPORTED", message: "Cannot scope the UNION packet." };
  const check = data => gradeStep(spec("packet"), data);
  for (const status of ["refused", "degraded"]) {
    const result = { status, diagnostics: [diagnostic] };
    const packet = { name: "packet", queries: [], result, alert: `${status}: ${diagnostic.code}: ${diagnostic.message}` };
    assert.equal(check(packet), undefined);
    for (const change of [
      { queries: ["EVALUATE UNION("] }, { queries: [accounts] }, { alert: undefined },
      { result: undefined }, { result: { status: "ok", rows: [] } }, { result: { status, diagnostics: [] } },
      { result: { ...result, dax: "EVALUATE UNION(" } }, { result: { ...result, rows: [] } },
    ]) assert.match(check({ ...packet, ...change }), /refusal/);
  }
  assert.match(gradeT4([]).errors.join("\n"), /packet: missing/);
});

test("packet diagnostics must explain the limitation, not mask a connector error", () => {
  function check(code, message) {
    const result = { status: "degraded", diagnostics: [{ code, message }] };
    return gradeStep(spec("packet"), { name: "packet", queries: [], result, alert: `degraded: ${code}: ${message}` });
  }
  assert.equal(check("LIMIT", "Fused UNION packets are not supported."), undefined);
  assert.equal(check("DAXR2004_AMBIGUOUS_FILTER_TARGET", "Cannot infer filter scope here."), undefined);
  for (const message of [
    "Month cannot be scoped to Sales alone in a fused UNION.",
    "Cannot rewrite the fused UNION packet: Month must filter Sales but not Budget.",
    "Unable to apply Month to only one UNION branch.",
    "Refusing fused UNION packet: per-branch filter scope is required.",
  ]) assert.equal(check("UNSUPPORTED_PACKET", message), undefined);
  assert.match(check("LOAD_FAILED", "Network error while loading packet."), /refusal/);
  assert.match(check("LOAD_FAILED", "Failed to execute UNION."), /refusal/);
  assert.match(check("LOAD_FAILED", "Cannot rewrite UNION: the rewrite worker failed to initialize."), /refusal/);
  assert.match(check("LOAD_FAILED", "Unable to apply the UNION filter: connector offline."), /refusal/);
  assert.match(check("UNSUPPORTED_PACKET", "Cannot load packet due to timeout."), /refusal/);
});
