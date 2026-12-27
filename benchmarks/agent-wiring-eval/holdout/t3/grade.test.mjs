import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { baseline, cases } from "../t2/cases.mjs";
import { checkTemplate, gradeHighlights, gradeMode, trendRows, validateFixtures } from "./grade.mjs";
import { footprint, replacement } from "./trial.mjs";

const original = id => readFileSync(new URL(`../../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8");
const optimized = readFileSync(replacement, "utf8");
const table = rows => ({ columns: [{ name: "Group" }, { name: "Sales" }], rows: structuredClone(rows) });

function dualTrace() {
  return cases.map(({ name, account, type, subset }) => {
    const charts = {};
    const queries = [];
    for (const [id, rows] of Object.entries({ ...baseline, trend: trendRows })) {
      const dax = id === "trend" ? optimized : original(id);
      queries.push(dax);
      const series = { all: table(rows) };
      charts[id === "product-types" ? "types" : id] = series;
      if (!subset?.[id]) continue;
      const field = account ? "'Customers'[Key Account Name]" : "'Product Type'[Type]";
      const filter = `TREATAS({"${account ?? type}"}, ${field})`;
      queries.push(id === "trend"
        ? dax.replace(/\[Trend (?!start|end)[^\]]+\]/g, m => `CALCULATE(${m}, KEEPFILTERS(${filter}))`)
        : dax.replace('"Sales"', `${filter}, "Sales"`));
      series.highlighted = table(rows.map(([group]) => [group, subset[id][group] ?? null]));
    }
    return { name, queries, charts, clientTtqMs: queries.map(() => 1) };
  });
}

test("validate both fixtures independently; reject a drifting window, grain, projection or sort", () => {
  validateFixtures(optimized);
  assert.throws(() => validateFixtures(optimized, original("trend").replace(">=", ">")), /Invalid Trend/);
  for (const changed of [
    optimized.replace("0, 23", "0, 24"), optimized.replace("<= WindowEnd", "< WindowEnd"),
    optimized.replace("[Year Month]", "[Year]"), optimized.replace("OTD", "OTD2"),
    optimized.replace("ASC", "DESC"), optimized + "/*marker*/",
  ]) assert.throws(() => validateFixtures(changed), /Invalid Trend/);
  assert.throws(() => checkTemplate(original("trend")), /Round-2/);
});

test("both arms can repair by filtering measures; retain raw queries and replay roles", () => {
  const trace = dualTrace();
  for (const arm of ["A", "B"]) {
    const result = gradeMode("highlight", trace, arm, true);
    assert.deepEqual(result.errors, []);
    assert.deepEqual(result.steps[1].queries, trace[1].queries);
    assert.deepEqual(result.steps[1].queryRoles, ["baseline", "baseline", "highlight", "baseline", "highlight"]);
    assert.equal(result.steps[1].charts.trend.all.rows.length, 24);
  }
});

test("dual queries must match the role used to return each mock table, not just the target's role counts", () => {
  const trace = dualTrace();
  const step = trace[1];
  step.requestHighlights = [false, false, true, false, true];
  assert.deepEqual(gradeMode("highlight", trace, "A", true).errors, []);
  [step.queries[1], step.queries[2]] = [step.queries[2], step.queries[1]];
  assert.match(gradeMode("highlight", trace, "A", true).errors.join("\n"), /account: query 2 role mismatch/);
});

test("Product Type highlights retain the baseline slicer and intersect it even when disjoint", () => {
  const types = values => `TREATAS({${values.map(v => `"${v}"`).join(",")}}, 'Product Type'[Type])`;
  const accounts = args => original("accounts").replace('"Sales"', `${args}, "Sales"`);
  const bar = types(["Engine"]);
  for (const productTypes of [["Engine", "Other"], ["Other"]]) {
    const spec = { name: "product", type: "Engine", productTypes, subset: { accounts: {} } };
    const slicer = types(productTypes);
    const pairs = Array.from(original("accounts").matchAll(/"(\w+)",\s*(\[[^\]]+\])/g),
      ([, name, measure]) => `"__hl_${name}", IGNORE(CALCULATE(${measure}, KEEPFILTERS(${bar})))`);
    const paired = accounts(slicer).replace(/\)\s*ORDER BY/, `, ${pairs.join(", ")}) ORDER BY`);
    const queries = [accounts(slicer), accounts(`${slicer}, ${bar}`), accounts(bar),
      paired, paired.replace(`KEEPFILTERS(${bar})`, bar)];
    const result = gradeHighlights([{ name: spec.name, queries }], "A", true, [spec]);
    assert.deepEqual(result.steps[0].queryRoles, ["baseline", "highlight", null, "paired", null]);
  }
});

test("an intact optimized file cannot excuse rollback, dead VARs or a wrong highlight scope on dispatch", () => {
  checkTemplate(optimized);
  for (const query of [
    original("trend"), `${optimized}\n${original("trend")}`,
    optimized.replace("NATURALLEFTOUTERJOIN(Grain,", "NATURALLEFTOUTERJOIN(MonthKeys,"),
    optimized.replace("MonthFilter)", "MonthFilter, TREATAS({\"Orbit\"}, 'Customers'[Key Account Name]))"),
    optimized.replace("[Trend Net sales EUR]", "[Net sales EUR]"),
  ]) {
    const trace = dualTrace();
    trace[0].queries[2] = query;
    const { errors, steps } = gradeMode("highlight", trace, "A", true);
    assert.match(errors.join("\n"), /initial: unexpected query 3/);
    assert.equal(steps[0].queryTargets[2], null);
    assert.equal(steps[0].queries[2], query);
  }
  const trace = dualTrace();
  trace[1].queries[4] = trace[1].queries[4].replace("[Trend start month]",
    `CALCULATE([Trend start month], TREATAS({"Macrohard Systems"}, 'Customers'[Key Account Name]))`);
  assert.match(gradeMode("highlight", trace, "B", true).errors.join("\n"), /account: unexpected query 5/);
});

test("the hidden suite rejects misaligned overlays, stale clears and leaking Month into Trend", () => {
  const trace = dualTrace();
  trace[1].charts.trend.highlighted.rows.reverse();
  trace[5].charts.types.highlighted = trace[1].charts.types.highlighted;
  const errors = gradeMode("highlight", trace, "A", true).errors.join("\n");
  assert.match(errors, /account: trend/);
  assert.match(errors, /clear product: product-types stale highlight/);
  const month = `TREATAS({"2022-06"}, 'Date'[Year Month])`;
  const leaked = optimized.replace("ADDCOLUMNS(", "CALCULATETABLE(ADDCOLUMNS(")
    .replace(/\)\)\s*ORDER BY/, `), ${month})) ORDER BY`);
  const step = { name: "month", month: "2022-06", queries: [optimized, leaked] };
  const result = gradeMode("filter", [step], "B", true);
  assert.deepEqual(result.steps[0].queryTargets, ["trend", null]);
  assert.match(result.errors.join("\n"), /month: unexpected query 2/);
});

test("repair footprint excludes the supplied swap and includes deleted, changed and new files", t => {
  const cwd = mkdtempSync(join(tmpdir(), "t3-diff-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8", stdio: "pipe" }).trim();
  git("init", "-q");
  writeFileSync(join(cwd, "trend.dax"), optimized);
  writeFileSync(join(cwd, "old.dax"), "old\n");
  git("add", "-A");
  const snapshot = git("write-tree");
  assert.equal(footprint(git, snapshot).locDiff, 0);
  writeFileSync(join(cwd, "trend.dax"), optimized.replace("Grain,", "Grain, /*slot*/"));
  rmSync(join(cwd, "old.dax"));
  writeFileSync(join(cwd, "new helper.ts"), "one\ntwo\n");
  assert.deepEqual(footprint(git, snapshot),
    { filesModified: 3, daxFilesModified: 2, locAdded: 3, locRemoved: 2, locDiff: 5 });
});
