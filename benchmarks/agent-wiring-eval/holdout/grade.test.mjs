import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { grade } from "./grade.mjs";

const query = id => readFileSync(new URL(`../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8");
const initial = {
  name: "initial", month: "", account: "",
  queries: ["months", "accounts", "product-types", "kpis-budget", "trend"].map(query),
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
      ["months", "accounts", "product-types", "kpis-budget", "trend"][index] === id ? broken(dax) : dax);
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
