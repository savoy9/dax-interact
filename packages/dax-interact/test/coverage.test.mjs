import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { DaxClient } from "dax-interact";
import { checkPageCoverage } from "dax-interact/coverage";
import { fields, schema, set } from "./fixtures.mjs";

const visual = { selectableFields: [] };
const bars = { selectableFields: ["type"] };
const slicer = { ...bars, kind: "slicer" };
const config = (components, rules = []) => ({ semanticModelId: "demo", fields, components, rules });
const table = "EVALUATE VALUES(Invoices[Region Key])";
const total = 'EVALUATE ROW("Amount", [Net sales EUR])';
const subset = `EVALUATE SELECTCOLUMNS(SUMMARIZECOLUMNS('Account'[Account Type], "Sales", [Net sales EUR]),
  "Name", 'Account'[Account Type], "Amount", [Sales] * 2)`;
const binding = { groupingKeys: [], highlightOutputs: [{ name: "Amount" }] };
const accept = ({ id, status, code }) => ({ id, status, code });

test("v1.5 resolved effects check every named use, not matching component IDs or inactive routes", async () => {
  const host = new InteractionManager(config({ bars, chart: visual, grid: visual, ignored: visual }, [
    { sourceId: "bars", targetId: "grid", targetEffect: "filter" },
    { sourceId: "bars", targetId: "ignored", targetEffect: "none" },
  ]));
  host.replaceSourceSelection("bars", [{ predicates: [set("type", "private value")] }]);
  const before = host.getTargetState("chart");
  const configuration = host.configuration;
  const inputs = { queries: {
    first: { schema, query: { dax: total, bindings: { revenue: { ...binding, componentIds: ["chart", "grid"] } } } },
    second: { schema, query: { dax: subset, bindings: { amounts: { ...binding, groupingKeys: [{ ordinal: 0 }] } } } },
    "chart.dax": { schema, query: "invalid" },
  } };
  const page = { configuration, registry: { chart: [{ queryId: "second", bindingId: "amounts" }] } };
  const result = await checkPageCoverage(page, inputs);
  assert.equal(result.failed, false);
  assert.deepEqual(result.rows.map(r => [r.targetId, r.effect, r.bindingId, r.status, r.strategy.highlightMode]), [
    ["chart", "highlight", "revenue", "ok", "singleQuery"],
    ["chart", "highlight", "amounts", "fallback", "dualQuery"],
    ["grid", "filter", "revenue", "ok", undefined],
  ]);
  assert.match(result.rows[1].reason, /Not all selected outputs can be paired/);
  assert.equal(result.rows[1].code, "DAXR3012_HIGHLIGHT_FALLBACK");
  assert.equal(host.getTargetState("chart"), before);
  assert.doesNotMatch(JSON.stringify(result), /private value|EVALUATE/);
  const strict = await checkPageCoverage({ ...page, requireSingleQuery: ["amounts"] }, inputs);
  assert.deepEqual(strict.rows.filter(r => r.failed).map(r => r.bindingId), ["amounts"]);
  assert.equal(strict.failed, true);
  await assert.rejects(checkPageCoverage({ ...page, requireSingleQuery: ["amount"] }, inputs), /Unknown.*amount/);
});

test("SDK registrations win over inferred matches without loading, subscribing or hydrating", async t => {
  const configuration = config({ slicer, orders: visual, other: visual });
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const registration = { client, targetId: "orders", query: table, fields, execute: assert.fail,
    manager: { getTargetState: assert.fail, subscribeTarget: assert.fail } };
  const page = { configuration, registry: { other: [{ queryId: "shared" }] } };
  const report = await checkPageCoverage(page, { registrations: { shared: registration },
    queries: { "orders.dax": { schema, query: "invalid" } } });
  assert.equal(report.failed, false);
  assert.deepEqual(report.rows.map(r => [r.queryId, r.association]), [["shared", "registered"], ["shared", "explicit"]]);
  assert.match(report.rows[0].reason, /reaches a table/);
});

test("SDK registrations can reuse the same named template without duplicating its component associations", async t => {
  const configuration = config({ bars, left: visual, right: visual });
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const query = { dax: total, bindings: { amount: { ...binding, componentIds: ["left", "right"] } } };
  const registrations = {
    a: { query, targetId: "left", client, bindingId: "amount" },
    b: { query, targetId: "right", client, bindingId: "amount" },
  };
  const report = await checkPageCoverage({ configuration }, { registrations });
  assert.deepEqual(report.rows.map(r => [r.targetId, r.queryId, r.association, r.status]),
    [["left", "a", "registered", "ok"], ["right", "b", "registered", "ok"]]);
  await assert.rejects(checkPageCoverage({ configuration }, { registrations: { a: { ...registrations.a, bindingId: "" } } }),
    /nonempty coverage ID/);
  registrations.b.query = { ...query, dax: subset };
  await assert.rejects(checkPageCoverage({ configuration }, { registrations }), /Duplicate binding/);
});

test("grouped defaults include identity and preserve all Fabric scalar types; shapes extend or replace per source", async () => {
  const configuration = {
    ...config({ pick: { kind: "slicer", selectableFields: ["type", "month", "date", "flag"] }, orders: visual }),
    fields: { ...fields, type: { ...fields.type, groupOnKeys: ["key"] },
      date: { table: "Invoices", column: "Billing Date", dataType: "date" },
      flag: { table: "Invoices", column: "OTD Indicator", dataType: "boolean" } },
  };
  const inputs = { queries: { "orders.dax": { schema, query: table } } };
  const add = [{ kind: "blank", fields: ["type"] }, { kind: "range", fields: ["month"] },
    { kind: "tuple", fields: ["type", "month"] }];
  const check = replaceDefaults => checkPageCoverage({ configuration, probes: { pick: { add, replaceDefaults } } }, inputs);
  const extended = await check(false);
  assert.deepEqual(extended.rows.map(r => r.probe), [
    ...["date", "flag", "key", "month", "type"].map(f => ({ kind: "set", fields: [f] })), ...add,
  ]);
  assert.equal(extended.failed, false, JSON.stringify(extended.rows.filter(r => r.failed)));
  assert.deepEqual((await check(true)).rows.map(r => r.probe), add);
  await assert.rejects(checkPageCoverage({ configuration, probes: { pick: { replaceDefaults: true, add: [] } } }), /probe/);
  await assert.rejects(checkPageCoverage({ configuration, probes: { pick: { add: [{ kind: "range", fields: ["type"] }] } } }),
    /Invalid range/);
});

test("source output identity uses direct lineage, including hidden grouped keys; missing model fields are visible", async () => {
  const configuration = { ...config({ slicer, trend: visual }), fields: { ...fields, type: { ...fields.type, groupOnKeys: ["key"] } } };
  const check = (query, model = schema) => checkPageCoverage({ configuration }, { queries: {
    "slicer.dax": { schema, query }, "trend.dax": { schema: model, query: table },
  } });
  const aliased = `EVALUATE SELECTCOLUMNS('Account', "Label", 'Account'[Account Type], "Identity", 'Account'[Key])`;
  assert.equal((await check(aliased)).failed, false);
  const wrong = await check(`EVALUATE SELECTCOLUMNS('Account', "Account Type", 'Account'[Account Type] & "", "Key", 'Account'[Key] + 1)`);
  assert.equal(wrong.failed, true);
  assert.deepEqual(wrong.sources[0].missing, ["key", "type"]);
  assert.equal(wrong.sources[0].code, "source.missingField");
  const absent = await check(aliased, { ...schema, columns: schema.columns.filter(c => c.name !== "Account Type") });
  assert.equal(absent.rows.find(r => r.probe.fields[0] === "type").code, "schema.missingField");
  assert.equal(absent.failed, true);
});

test("replacing probe shapes cannot hide missing source fields or a broken source binding", async () => {
  const configuration = config({ slicer: { ...slicer, selectableFields: ["type", "key"] }, trend: visual });
  const page = { configuration, probes: { slicer: { replaceDefaults: true, add: [{ kind: "blank", fields: ["type"] }] } } };
  const queries = { "slicer.dax": { schema, query: "EVALUATE VALUES(Account[Account Type])" },
    "trend.dax": { schema, query: table } };
  const report = await checkPageCoverage(page, { queries });
  assert.deepEqual(report.sources[0].missing, ["key"]);
  assert.equal(report.failed, true);
  const registry = { slicer: [{ queryId: "slicer.dax", bindingId: "nonexistent" }] };
  const broken = await checkPageCoverage({ configuration: config({ slicer, trend: visual }), registry }, { queries });
  assert.equal(broken.sources[0].code, "binding.unresolved");
  assert.equal(broken.failed, true);
  const incomplete = { ...schema, columns: schema.columns.filter(c => c.table !== "Account" || c.name !== "Key") };
  const standalone = await checkPageCoverage(page, { queries: { "trend.dax": { schema: incomplete, query: table } } });
  assert.equal(standalone.rows[0].status, "ok");
  assert.equal(standalone.sources[0].code, "schema.missingField");
  assert.match(standalone.sources[0].reason, /trend\.dax.*key/);
  assert.equal(standalone.failed, true);
  const invalid = { ...page, registry: { trend: [{ queryId: "trend.dax", bindingId: "gone" }] } };
  const inputs = { queries: { "trend.dax": { schema: incomplete, query: table } } };
  const expected = (await checkPageCoverage(invalid, inputs)).rows.map(accept);
  const accepted = await checkPageCoverage({ ...invalid, expected }, inputs);
  assert.equal(accepted.rows[0].accepted, true);
  assert.equal(accepted.sources[0].code, "schema.missingField");
  assert.equal(accepted.failed, true);
  const missingType = { ...schema, columns: schema.columns.filter(c => c.name !== "Account Type") };
  const probed = await checkPageCoverage({ ...invalid, expected }, { queries: { "trend.dax": { schema: missingType, query: table } } });
  assert.equal(probed.sources[0].code, "schema.missingField");
  assert.equal(probed.failed, true);
});

test("incomplete or unknown source projections are unverified, not evidence of a missing column", async () => {
  const configuration = config({ slicer, trend: visual });
  const check = async (query, model) => (await checkPageCoverage({ configuration }, { queries: {
    "slicer.dax": { query, schema: model }, "trend.dax": { query: table, schema },
  } })).sources[0];
  for (const dax of ["EVALUATE 'Account'", `EVALUATE ADDCOLUMNS('Account', "N", 1)`, `EVALUATE ROW("N", COUNTROWS('Account'))`]) {
    const source = await check(dax, schema);
    assert.equal(source.code, "source.unverified");
    assert.deepEqual(source.missing, []);
    assert.equal(source.failed, true);
  }
  assert.equal((await check("EVALUATE VALUES('Account'[Account Type])")).code, "schema.unavailable");
});

test("only a consumed probe bypasses relationship checks, not a default applied alongside injection", async () => {
  const configuration = config({ slicer, card: visual });
  const dax = `EVALUATE ROW("N", CALCULATE(SUM('Budget Rate'[Rate]), @P))`;
  const check = async P => (await checkPageCoverage({ configuration }, { queries: {
    "card.dax": { schema, query: { dax, parameters: { P } } },
  } })).rows[0];
  const unrelated = await check({ kind: "filterSlot", column: { table: "Budget Rate", column: "Rate" }, default: [2] });
  assert.equal(unrelated.status, "unreachable");
  assert.equal(unrelated.strategy.injectedSites, 1);
  const bound = await check({ kind: "filterSlot", column: fields.type });
  assert.equal(bound.status, "ok");
  assert.equal(bound.strategy.injectedSites, 0);
});

test("COUNTROWS highlights use only the selected table dependency when column lineage is unknown", async () => {
  const configuration = config({ bars, chart: visual });
  const dax = `EVALUATE ROW("N", COUNTROWS('Budget Rate'), "M", COUNTROWS('Invoices'), "Other", CALCULATE(1))`;
  const select = name => ({ ...binding, highlightOutputs: [{ name }], componentIds: ["chart"] });
  const bindings = { budget: select("N"), invoices: select("M"), unknown: select("Other") };
  const queries = { card: { schema, query: { dax, bindings } } };
  const result = await checkPageCoverage({ configuration }, { queries });
  assert.deepEqual(result.rows.map(r => [r.bindingId, r.status]),
    [["budget", "unreachable"], ["invoices", "ok"], ["unknown", "unchecked"]]);
  assert.equal(result.rows[2].code, "filter.unknown");
  assert.equal(result.rows[2].failed, true);
});

test("every selected highlight output needs its own relationship evidence", async () => {
  const configuration = config({ bars, chart: visual });
  const dax = `EVALUATE ROW("Sales", [Net sales EUR], "Rate", SUM('Budget Rate'[Rate]), "Other", CALCULATE(1))`;
  const check = async name => {
    const query = { dax, bindings: { pair: { groupingKeys: [], highlightOutputs: [{ name: "Sales" }, { name }] } } };
    return (await checkPageCoverage({ configuration }, { queries: { "chart.dax": { schema, query } } })).rows[0];
  };
  assert.equal((await check("Rate")).status, "unreachable");
  assert.equal((await check("Other")).status, "unchecked");
});

test("a reachable tuple field cannot mask a disconnected source table", async () => {
  const configuration = config({ pick: { kind: "slicer", selectableFields: ["type", "rate"] }, card: visual });
  configuration.fields = { ...fields, rate: { table: "Budget Rate", column: "Rate", dataType: "number" } };
  const queries = { "card.dax": { schema, query: `EVALUATE ROW("Rate", SUM('Budget Rate'[Rate]))` } };
  const probes = { pick: { replaceDefaults: true, add: [{ kind: "tuple", fields: ["type", "rate"] }] } };
  const report = await checkPageCoverage({ configuration, probes }, { queries });
  assert.equal(report.rows[0].status, "unreachable");
  assert.equal(report.failed, true);
});

test("filter and highlight checks use prepared evaluation evidence without assuming local measure lineage", async () => {
  const configuration = config({ bars, chart: visual, grid: visual },
    [{ sourceId: "bars", targetId: "grid", targetEffect: "filter" }]);
  const check = async dax => {
    const query = { dax, bindings: { amount: { ...binding, componentIds: ["chart", "grid"] } } };
    return (await checkPageCoverage({ configuration }, { queries: { shared: { schema, query } } })).rows.map(r => r.status);
  };
  assert.deepEqual(await check(`EVALUATE ROW("Amount", COUNTROWS('Budget Rate') + [Net sales EUR])`), ["ok", "ok"]);
  assert.deepEqual(await check(`EVALUATE ROW("Amount", VAR unused = COUNTROWS('Account') RETURN COUNTROWS('Budget Rate'))`),
    ["unreachable", "unreachable"]);
  assert.deepEqual(await check(`DEFINE MEASURE 'Account'[M] = COUNTROWS('Account')
    EVALUATE ROW("Amount", COUNTROWS('Budget Rate') + [M])`), ["unchecked", "unchecked"]);
  assert.deepEqual(await check(`DEFINE MEASURE 'Account'[Rate] = 1
    EVALUATE ROW("Amount", SUM('Budget Rate'[Rate]))`), ["unreachable", "unreachable"]);
});

test("highlight dependencies follow referenced variables and resolve unqualified measures", async () => {
  const configuration = config({ bars, chart: visual });
  const check = async expression => {
    const query = { dax: `EVALUATE ROW("Amount", ${expression})`, bindings: { revenue: binding } };
    return (await checkPageCoverage({ configuration }, { queries: { "chart.dax": { schema, query } } })).rows[0].status;
  };
  const disconnected = "COUNTROWS('Budget Rate')";
  const variable = "VAR N = COUNTROWS('Invoices') RETURN";
  assert.equal(await check(`${variable} ${disconnected}`), "unreachable");
  assert.equal(await check(`${variable} ${disconnected} + N`), "ok");
  assert.equal(await check(`${disconnected} + [Net sales EUR]`), "ok");
  assert.equal(await check(`${disconnected} + 'Invoices'[Net sales EUR]`), "ok");
});

test("highlight inputs respect alias uses and the declaration scope of table variables", async () => {
  const configuration = config({ bars, chart: visual });
  const check = async dax => {
    const query = { dax, bindings: { revenue: binding } };
    return (await checkPageCoverage({ configuration }, { queries: { "chart.dax": { schema, query } } })).rows[0].status;
  };
  const projected = `EVALUATE SELECTCOLUMNS(ROW("X", [Net sales EUR]), "Amount", VAR N = [X] RETURN COUNTROWS('Budget Rate')`;
  assert.equal(await check(`${projected})`), "unreachable");
  assert.equal(await check(`${projected} + N)`), "fallback");
  const iterated = `EVALUATE VAR T = ROW("X", [Net sales EUR]) RETURN ROW("Amount", COUNTROWS('Budget Rate') + SUMX(T, [X]))`;
  assert.equal(await check(iterated), "fallback");
  assert.equal(await check(iterated.replace("[Net sales EUR]", "'Invoices'[Net sales EUR]")), "fallback");
});

test("relationship evidence distinguishes disconnected placement from refusal and checks selected highlight lineage", async () => {
  const configuration = config({ bars, chart: visual, grid: visual, card: visual, broken: visual }, [
    ...["grid", "card", "broken"].map(targetId => ({ sourceId: "bars", targetId, targetEffect: "filter" })),
  ]);
  const queries = {
    "chart.dax": { schema, query: {
      dax: `EVALUATE ROW("Sales", [Net sales EUR], "Rate", SUM('Budget Rate'[Rate]))`,
      bindings: {
        rates: { ...binding, componentIds: ["chart"], highlightOutputs: [{ ordinal: 1 }] },
        sales: { ...binding, componentIds: ["chart"], highlightOutputs: [{ name: "Sales" }] },
      },
    } },
    "card.dax": { schema, query: `EVALUATE ROW("N", SUM('Budget Rate'[Rate]))` },
    "grid.dax": { schema: { ...schema, relationships: schema.relationships.map(r =>
      r.toTable === "Account" ? { ...r, isActive: false } : r) }, query: table },
    "broken.dax": { schema, query: "EVALUATE !!!" },
  };
  const result = await checkPageCoverage({ configuration }, { queries });
  assert.deepEqual(result.rows.map(r => [r.targetId, r.status]), [
    ["broken", "refused"], ["card", "unreachable"], ["chart", "unreachable"], ["chart", "ok"], ["grid", "unreachable"],
  ]);
  assert.equal(result.rows[0].code, "DAXR1000_PARSE");
  assert.equal(result.rows[1].strategy.injectedSites, 1);
  assert.equal(result.rows[2].strategy.highlightMode, "singleQuery");
  assert.deepEqual(result.rows.filter(r => r.targetId === "chart").map(r => r.bindingId), ["rates", "sales"]);
  assert.ok(result.rows[4].diagnostics.some(d => d.code === "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
  const expected = result.rows.filter(r => r.failed).map(accept);
  const known = await checkPageCoverage({ configuration, expected }, { queries });
  assert.ok(known.rows.every(r => r.accepted === (r.status !== "ok")));
  assert.equal(known.failed, false);
  queries["card.dax"].query = 'EVALUATE ROW("Constant", 1)';
  const changed = await checkPageCoverage({ configuration, expected }, { queries });
  assert.deepEqual(changed.rows.filter(r => r.failed).map(r => r.targetId), ["card"]);
});

test("ambiguous names, unknown explicit uses and absent schemas stay unchecked", async () => {
  const configuration = config({ slicer, orders: visual, chart: visual, detail: visual, grid: visual });
  const page = { configuration, registry: { grid: [{ queryId: "missing" }] } };
  const queries = { "a/orders.dax": { schema, query: table }, "b/orders.dax": { schema, query: table },
    "chart.dax": { schema, query: { dax: total, bindings: { a: binding, b: binding } } },
    "detail.dax": { query: table }, "grid.dax": { schema, query: table } };
  const { rows, failed } = await checkPageCoverage(page, { queries });
  assert.ok(failed && rows.length === 4 && rows.every(r => r.status === "unchecked"));
  assert.equal(rows.find(r => r.targetId === "grid").queryId, "missing");
  assert.equal(rows.find(r => r.targetId === "detail").code, "schema.unavailable");
});

test("ambiguous source files or bindings need an explicit use, unlike a standalone control", async () => {
  const configuration = config({ slicer, orders: visual });
  const source = { query: "EVALUATE VALUES(Account[Account Type])", schema };
  const check = (extra, registry) => checkPageCoverage({ configuration, registry },
    { queries: { "orders.dax": { schema, query: table }, ...extra } });
  assert.equal((await check({})).failed, false);
  const files = { "a/slicer.dax": source, "b/slicer.dax": source };
  const multiple = await check(files);
  assert.equal(multiple.sources[0].code, "source.ambiguous");
  assert.equal(multiple.failed, true);
  assert.equal((await check(files, { slicer: [{ queryId: "a/slicer.dax" }] })).failed, false);
  const bindings = { a: binding, b: binding };
  assert.equal((await check({ "slicer.dax": { schema, query: { dax: total, bindings } } })).sources[0].code, "source.ambiguous");
});

function project(t) {
  const cwd = mkdtempSync(join(tmpdir(), "page coverage "));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  mkdirSync(join(cwd, "queries"));
  function write(name, value) {
    writeFileSync(join(cwd, name), typeof value === "string" ? value : JSON.stringify(value));
  }
  write("schema.json", schema);
  function run(page, status, ...args) {
    write("page.json", page);
    const cli = fileURLToPath(new URL("../dist/cli.js", import.meta.url));
    const result = spawnSync(process.execPath, [cli, "coverage", "page.json", ...args], { cwd, encoding: "utf8" });
    assert.equal(result.status, status, result.stderr || result.stdout);
    if (status === 2) return result.stderr;
    assert.equal(result.stderr, "");
    return args.includes("--json") ? JSON.parse(result.stdout) : result.stdout;
  }
  return { cwd, write, run };
}

test("CLI: a rename loses inferred coverage, exceptions are exact and none does not compare snapshots", t => {
  const { cwd, write, run } = project(t);
  const configuration = config({ slicer, orders: visual });
  write("queries/orders.dax", table);
  const options = ["--schema", "schema.json"];
  const human = run({ configuration }, 0, ...options);
  assert.match(human, /No queries run/);
  assert.match(human, /orders filter queries\/orders.dax .*inferred.*ok/);
  assert.match(human, /reaches a table/);
  const json = [...options, "--json"];
  assert.equal(run({ configuration }, 0, ...json).rows[0].association, "inferred");
  renameSync(join(cwd, "queries", "orders.dax"), join(cwd, "queries", "Orders-renamed.dax"));
  const lost = run({ configuration }, 1, ...json);
  assert.equal(lost.rows[0].status, "unchecked");
  const expected = lost.rows.map(accept);
  assert.match(run({ configuration, expected }, 0, ...options), /unchecked accepted/);
  const probes = { slicer: { add: [{ kind: "blank", fields: ["type"] }] } };
  const more = run({ configuration, expected, probes }, 1, ...json);
  assert.deepEqual(more.rows.map(r => r.accepted), [true, false]);
  configuration.rules.push({ sourceId: "slicer", targetId: "orders", targetEffect: "none" });
  assert.deepEqual(run({ configuration, expected }, 0, ...json).rows, []);
  assert.match(run({ configuration, expected: [{}] }, 2, ...json), /expected result/);
  assert.match(run({ configuration, requireSingleQueries: ["example"] }, 2, ...json), /Unknown page option/);
});

test("CLI: project binding precedence, selected outputs, human strategy and per-binding fallback policy", t => {
  const { write, run } = project(t);
  const configuration = config({ bars, chart: visual });
  write("queries/chart.dax", "invalid");
  write("queries/detail.dax", subset);
  write("dax-interact.config.json", { schema: "schema.json", queries: {
    "queries/detail.dax": { bindings: { revenue: { ...binding, groupingKeys: [{ ordinal: 0 }], componentIds: ["chart"] } } },
  } });
  const human = run({ configuration }, 0);
  assert.match(human, /revenue \(explicit\) fallback warning DAXR3012/);
  assert.match(human, /strategy: dualQuery/);
  assert.match(human, /Not all selected outputs can be paired/);
  const strict = run({ configuration, requireSingleQuery: ["revenue"] }, 1, "--json");
  assert.equal(strict.rows[0].strategy.highlightMode, "dualQuery");
  assert.equal(strict.rows[0].status, "fallback");
  assert.equal(strict.rows[0].failed, true);
});

test("CLI: accepting missing structural coverage does not waive a strict dual-query failure", t => {
  const { write, run } = project(t);
  const configuration = config({ bars, chart: visual });
  write("queries/chart.dax", subset.slice(0, -1) + `, "Rate", SUM('Budget Rate'[Rate]))`);
  const pair = { groupingKeys: [{ ordinal: 0 }], highlightOutputs: [{ name: "Amount" }, { name: "Rate" }] };
  write("dax-interact.config.json", { schema: "schema.json", queries: {
    "queries/chart.dax": { bindings: { pair } },
  } });
  const expected = run({ configuration }, 1, "--json").rows.map(accept);
  assert.equal(expected[0].status, "unreachable");
  const accepted = run({ configuration, expected }, 0, "--json").rows[0];
  assert.equal(accepted.strategy.highlightMode, "dualQuery");
  const page = { configuration, expected, requireSingleQuery: ["pair"] };
  const strict = run(page, 1, "--json").rows[0];
  assert.equal(strict.accepted, true);
  assert.equal(strict.failed, true);
  assert.match(run(page, 1), /unreachable accepted.*FAIL/);
});
