import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { grade, gradeTrace } from "./grade.mjs";

const query = id => readFileSync(new URL(`../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8");
const overview = ["months", "accounts", "product-types", "kpis-budget", "trend", "systems", "types"];
const initial = {
  name: "initial", month: "", account: "",
  queries: overview.map(query),
};
const filter = `TREATAS({ "2022-06" }, 'Date'[Year Month])`;
const withMonth = id => query(id).replace('"Sales"', `${filter}, "Sales"`);
const month = {
  name: "month", month: "2022-06", account: "",
  queries: [withMonth("accounts"), withMonth("product-types"),
    query("kpis-budget").replace(/\)\s*$/, `, ${filter})`)],
};

test("unchanged targets may be cached, but a stale or absent affected target fails", () => {
  assert.deepEqual(grade([initial, month]), []);
  const stale = { ...month, queries: [...month.queries.slice(1), query("accounts")] };
  assert.match(grade([initial, stale]).join("\n"), /missing accounts/);
});

test("a single extra request filtering Trend by Month fails even alongside valid requests", () => {
  const leaked = { ...month, queries: [...month.queries, withMonth("trend")] };
  assert.match(grade([initial, leaked]).join("\n"), /month: unexpected query 4/);
});

test("the right value on the wrong field or behind a broken splice does not count", () => {
  for (const broken of [filter.replace("[Year Month]", "[Month Start]"), `${filter},`]) {
    const queries = month.queries.map(dax => dax.replace(filter, broken));
    assert.match(grade([initial, { ...month, queries }]).join("\n"), /missing accounts, product-types, kpis-budget/);
  }
});

test("formatting whitespace is allowed without erasing DAX token boundaries", () => {
  const formatted = { ...initial, queries: initial.queries.map(dax => dax.replace(/\s+/g, " ")) };
  assert.deepEqual(grade([formatted]), []);

  for (const [id, broken] of [
    ["accounts", dax => dax.replace(/EVALUATE\s+SUMMARIZECOLUMNS/, "EVALUATESUMMARIZECOLUMNS")],
    ["accounts", dax => dax.replace(/ORDER\s+BY/, "ORDERBY")],
    ["accounts", dax => dax.replace("[Net sales EUR]", "[Netsales EUR]")],
    ["trend", dax => dax.replace(/VAR\s+WindowStart/, "VARWindowStart")],
    ["trend", dax => dax.replace(">=", "> =")],
  ]) {
    const queries = initial.queries.map((dax, index) =>
      overview[index] === id ? broken(dax) : dax);
    assert.match(grade([{ ...initial, queries }]).join("\n"), new RegExp(`missing ${id}`));
  }
});

test("malformed filtered requests cannot match expected queries", () => {
  const queries = month.queries.map(dax => dax.replace(/EVALUATE\s+/, "EVALUATE"));
  assert.match(grade([initial, { ...month, queries }]).join("\n"), /missing accounts, product-types, kpis-budget/);
});

test("the shared Trend variable remains an accepted filtered query", () => {
  const accountFilter = `TREATAS({"Macrohard Systems"}, 'Customers'[Key Account Name])`;
  const ref = "KEEPFILTERS(__ix_f1)";
  const trend = `DEFINE VAR __ix_f1 = ${accountFilter}\n` + query("trend")
    .replace(/\[Trend (?:start|end) month\]/g, measure => `CALCULATE(${measure}, ${ref})`)
    .replace('"Sales"', `${ref}, "Sales"`);
  const account = {
    name: "account", month: "", account: "Macrohard Systems",
    queries: [
      query("product-types").replace('"Sales"', `${accountFilter}, "Sales"`),
      query("kpis-budget").replace(/\)\s*$/, `, ${accountFilter})`),
      trend,
    ],
  };
  assert.deepEqual(grade([initial, account]), []);
});

test("duplicate requests fail even when all targets are present", () => {
  const duplicate = { ...initial, queries: [...initial.queries, query("trend")] };
  assert.match(grade([duplicate]).join("\n"), /duplicate trend/);
});

test("replay trace preserves raw DAX and request order, including invalid attempts", () => {
  const queries = [month.queries[2], withMonth("trend"), ...month.queries.slice(0, 2)];
  const { steps, errors } = gradeTrace([initial, { ...month, queries }]);
  assert.match(errors.join("\n"), /unexpected query 2/);
  assert.deepEqual(steps[1], { ...month, page: "overview", count: 4, queries,
    queryTargets: ["kpis-budget", null, "accounts", "product-types"] });
});

const systemSet = `TREATAS({"West","East"},'Regions'[System])`;
const typesSet = `TREATAS({"Engine","Other"},'Product Type'[Type])`;
const engine = `TREATAS({"Engine"},'Product Type'[Type])`;
const accountSet = `TREATAS({"Orbit"},'Customers'[Key Account Name])`;
const kpi = (id, args) => query(id).replace(/\)\s*$/, `, ${args})`);
const chart = (id, args) => query(id).replace('"Sales"', `${args}, "Sales"`);

test("slicers reach both charts; a Product Type bar additionally filters only peers, KPIs and Trend", () => {
  const slicers = `${systemSet}, ${typesSet}`;
  const all = `${engine}, ${slicers}`;
  const selected = {
    name: "type bar", systems: ["East", "West"], productTypes: ["Engine", "Other"], type: "Engine",
    queries: [chart("accounts", all), chart("product-types", slicers), kpi("kpis-budget", all), chart("trend", all)],
  };
  assert.deepEqual(grade([initial, selected]), []);
  for (const wrong of [chart("accounts", slicers), chart("product-types", all),
    kpi("kpis-budget", all.replace('"West",', "")), chart("trend", slicers)]) {
    assert.match(grade([initial, { ...selected, queries: [...selected.queries, wrong] }]).join("\n"), /unexpected/);
  }
});

test("a pre-intersected Product Type bar applies only to peers and keeps other fields", () => {
  const args = `${systemSet}, ${engine}`;
  const step = {
    name: "intersect", systems: ["East", "West"], productTypes: ["Engine", "Other"], type: "Engine",
    queries: [chart("accounts", args), chart("product-types", `${systemSet}, ${typesSet}`),
      kpi("kpis-budget", args), chart("trend", args)],
  };
  assert.deepEqual(grade([initial, step]), []);
  for (const wrong of [chart("accounts", engine), chart("product-types", args), chart("trend", `${args}, ${engine}`)]) {
    assert.match(grade([initial, { ...step, queries: [...step.queries, wrong] }]).join("\n"), /unexpected/);
  }
});

test("only targets whose effective Product Type intersection changes must reload", () => {
  const selected = {
    name: "Engine only", productTypes: ["Engine"], type: "Engine",
    queries: [chart("accounts", engine), chart("product-types", engine), kpi("kpis-budget", engine), chart("trend", engine)],
  };
  const expanded = {
    name: "expand", productTypes: ["Engine", "Other"], type: "Engine",
    queries: [chart("product-types", typesSet)],
  };
  const { errors, steps } = gradeTrace([initial, selected, expanded]);
  assert.deepEqual(errors, []);
  assert.deepEqual(steps[2], { ...expanded, page: "overview", count: 1, queryTargets: ["product-types"] });
  assert.deepEqual(grade([initial, selected, { ...expanded, queries: [] }]), ["expand: missing product-types"]);

  const disjoint = {
    name: "disjoint", productTypes: ["Other"], type: "Engine",
    queries: [chart("product-types", `TREATAS({"Other"},'Product Type'[Type])`)],
  };
  assert.deepEqual(grade([initial, selected, expanded, disjoint]), ["disjoint: missing accounts, kpis-budget, trend"]);
});

test("disjoint bar and slicer stay active until switching to Account, then Overview Reset clears all", () => {
  const other = `TREATAS({"Other"},'Product Type'[Type])`;
  const empty = `TREATAS({},'Product Type'[Type])`;
  const slicers = `${filter}, ${systemSet}, ${other}`;
  const conflict = {
    name: "conflict", month: "2022-06", systems: ["East", "West"], productTypes: ["Other"], type: "Engine",
    queries: [chart("accounts", `${slicers}, ${engine}`), chart("product-types", slicers),
      kpi("kpis-budget", `${filter}, ${systemSet}, ${empty}`), chart("trend", `${systemSet}, ${empty}`)],
  };
  const switched = {
    ...conflict, name: "switch", type: "", account: "Orbit",
    queries: [chart("accounts", slicers), chart("product-types", `${slicers}, ${accountSet}`),
      kpi("kpis-budget", `${slicers}, ${accountSet}`), chart("trend", `${systemSet}, ${other}, ${accountSet}`)],
  };
  assert.deepEqual(grade([initial, conflict, switched, initial]), []);
  for (const args of [systemSet, `${systemSet}, ${other}`, `${systemSet}, ${engine}`]) {
    const queries = [...conflict.queries.slice(0, -1), chart("trend", args)];
    assert.match(grade([initial, { ...conflict, queries }]).join("\n"), /missing trend/);
  }
  const retained = { ...switched, queries: [conflict.queries[0], ...switched.queries.slice(1)] };
  assert.match(grade([initial, conflict, retained]).join("\n"), /switch: missing accounts/);
  assert.match(grade([initial, conflict, switched, { ...initial, queries: switched.queries }]).join("\n"),
    /initial: missing accounts/);
});

test("outer CALCULATETABLE reaches the invoice input; a post-cap FILTER does not", () => {
  const args = `${accountSet}, ${engine}`;
  const outer = query("invoice-lines").replace("SELECTCOLUMNS", "CALCULATETABLE(SELECTCOLUMNS")
    .replace("ORDER BY", `, ${args}) ORDER BY`);
  const step = {
    name: "outer", account: "Orbit", productTypes: ["Engine", "Other"], drill: { field: "Type", value: "Engine" },
    queries: [outer, kpi("invoice-kpis", args)],
  };
  assert.deepEqual(grade([step]), []);
  const postCap = query("invoice-lines").replace("TOPN(", "FILTER(TOPN(")
    .replace('"BillingDocument"', `RELATED('Product Type'[Type]) = "Engine"), "BillingDocument"`);
  for (const rows of [postCap, outer.replace(args, engine), outer.replace("500", "501")]) {
    assert.match(grade([{ ...step, queries: [rows, step.queries[1]] }]).join("\n"), /missing invoice-lines/);
  }
});

test("Detail requires both queries with drill, slicers and opposite bar before the row cap", () => {
  const args = `${filter}, ${systemSet}, ${typesSet}, ${engine}, ${accountSet}`;
  const rows = query("invoice-lines").replace("'Invoices')", `'Invoices', ${args})`);
  const totals = kpi("invoice-kpis", args);
  const detail = {
    name: "drill", month: "2022-06", systems: ["East", "West"], productTypes: ["Engine", "Other"],
    account: "Orbit", drill: { field: "Type", value: "Engine" }, queries: [rows, totals],
  };
  assert.deepEqual(grade([initial, detail, initial]), []);
  for (const queries of [[rows], [totals], [rows, totals, query("months")],
    [rows, totals.replace(`${engine}, `, "")], [rows.replace(`, ${accountSet}`, ""), totals],
    [rows.replace(`, ${args}`, "").replace("TOPN(", `TOPN(${args},`), totals]]) {
    assert.notDeepEqual(grade([{ ...detail, queries }]), []);
  }
  assert.match(grade([detail, { ...initial, queries: [] }]).join("\n"), /missing months/);
});

test("SDK shared variables apply to both invoice scopes and cannot conceal a stale drill", () => {
  const ref = "KEEPFILTERS(__ix_f1)";
  const rows = `DEFINE VAR __ix_f1 = ${accountSet}\n` + query("invoice-lines")
    .replace("SELECTCOLUMNS(", "CALCULATETABLE(SELECTCOLUMNS(")
    .replace("'Invoices')", `'Invoices', ${ref})`)
    .replace("ORDER BY", `, ${ref}) ORDER BY`);
  const drill = {
    name: "switch account", account: "Macrohard Systems", drill: { field: "KeyAccount", value: "Orbit" },
    queries: [rows, kpi("invoice-kpis", accountSet)],
  };
  assert.deepEqual(grade([drill]), []);
  const outerOnly = rows.replace(`, ${ref}`, "");
  assert.deepEqual(grade([{ ...drill, queries: [outerOnly, drill.queries[1]] }]), []);
  for (const broken of [rows.replace("Orbit", "Macrohard Systems"), rows.replaceAll(`, ${ref}`, ""),
    rows.replace(ref, engine),
    rows.replace("__ix_f1", "__ix_f2")]) {
    assert.match(grade([{ ...drill, queries: [broken, drill.queries[1]] }]).join("\n"), /missing invoice-lines/);
  }
});
