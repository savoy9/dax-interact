import test from "node:test";
import assert from "node:assert/strict";
import { compileDaxFilters, resolveInteractionConfiguration } from "@microsoft/fabric-interaction-manager";
import { DaxClient, fromFabric } from "dax-interact";
import { createQueryPlans, expandVerificationPlan, mapQueryResults, validateQueryPlan } from "dax-interact/verification";
import { createFabricVerification } from "dax-interact/verification/fabric";
import { fields, schema, set } from "./fixtures.mjs";

const plan = (...requests) => ({ version: 1, scenarioId: "select:slicer", requests });
const request = (id, dax, mappings) => ({ id, dax, resultSets: [{ id: "main", mappings }] });
const result = (requestId, columns, rows, resultSet = "main") => ({ requestId, resultSet, table: { columns, rows } });
const amount = { name: "Value", type: "fixedDecimal" };
const kpi = { name: "KPI", type: "text" };
const metrics = { Sales: "[Net sales EUR]", Margin: "[Margin]" };
const value = output => ({ output, columns: [{ from: "Value", as: "Amount" }] });
const union = 'UNION(ROW("KPI", "Sales", "Value", [Net sales EUR]), ROW("KPI", "Margin", "Value", [Margin]))';
const fused = dax => request("kpis", dax, Object.keys(metrics).map(output => ({
  ...value(output), where: { column: "KPI", equals: output },
})));
const declared = plan(fused(`EVALUATE CALCULATETABLE(${union}, TREATAS({ "Retail" }, 'Account'[Account Type]))`));
const rows = [["Sales", "90071992547409.0001"], ["Margin", null]];

test("plans snapshot state before either generator can mutate the resolver's selections", async () => {
  const state = { region: "West" };
  const generate = ({ region }) => [fused(region)];
  const pending = createQueryPlans({ id: "select:slicer" }, () => state, { reference: generate, candidate: generate });
  state.region = "East";
  const { reference, candidate } = await pending;
  assert.equal(reference.requests[0].dax, "West");
  assert.deepEqual(candidate, reference);
});

test("the same resolved case drives a host factory and real dax-interact rewrites without executing DAX", async t => {
  const config = resolveInteractionConfiguration({
    semanticModelId: "demo", fields,
    components: { slicer: { kind: "slicer", selectableFields: ["type"] }, kpis: { selectableFields: [] } },
  });
  const scenario = createFabricVerification(config);
  const { getCase } = expandVerificationPlan(scenario.plan, {
    sources: { slicer: { first: { predicates: [set("type", "Retail")] } } },
  });
  const testCase = getCase(declared.scenarioId);
  const client = new DaxClient({ schema: { ...schema, measures: [...schema.measures, { table: "Invoices", name: "Margin" }] } });
  t.after(() => client.dispose());
  function hostFactory(state) {
    const filters = compileDaxFilters(config, state).getFilters("baseline");
    return filters.length ? `EVALUATE CALCULATETABLE(${union}, ${filters.join(", ")})` : `EVALUATE ${union}`;
  }
  let resolutions = 0;
  const resolve = c => { resolutions++; return scenario.resolve(c); };
  const { reference, candidate } = await createQueryPlans(testCase, resolve, {
    reference: state => [fused(hostFactory(state.kpis))],
    candidate: async state => {
      const queries = [];
      for (const [name, measure] of Object.entries(metrics)) {
        const rewrite = await client.rewrite(`EVALUATE ROW("Value", ${measure})`, fromFabric(fields, state.kpis));
        assert.equal(rewrite.status, "ok");
        queries.push(request(name, rewrite.dax, [value(name)]));
      }
      return queries;
    },
  });
  assert.equal(resolutions, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(reference)), declared);
  assert.equal(candidate.requests.length, 2);
  for (const query of candidate.requests) assert.match(query.dax, /KEEPFILTERS.*Retail/);
  const replay = await createQueryPlans(testCase, resolve, {
    reference: JSON.parse(JSON.stringify(declared)), candidate: state => [fused(hostFactory(state.kpis))],
  });
  assert.deepEqual(replay.reference, replay.candidate);
  const combined = mapQueryResults(reference, [result("kpis", [kpi, amount], rows)]);
  const independent = mapQueryResults(candidate, [
    result("Margin", [amount], [[null]]), result("Sales", [amount], [["90071992547409.0001"]]),
  ]);
  assert.equal(combined.complete && independent.complete, true);
  assert.deepEqual(combined.outputs, independent.outputs);
  assert.deepEqual(combined.outputs.Margin, { columns: [{ name: "Amount", type: "fixedDecimal" }], rows: [[null]] });
  assert.deepEqual(combined.outputs.Sales.rows, [["90071992547409.0001"]]);
  assert.deepEqual(combined.accounting, [{ requestId: "kpis", resultSet: "main", kind: "discriminator", column: 0 }]);
});

test("unmapped data is visible, and only explicit, reasoned exclusions cover the third KPI and helper column", () => {
  const table = result("kpis", [kpi, amount, { name: "Sort" }], [
    ["Margin", "0.0000", 2], ["Unexpected", "1.0000", 3],
  ]);
  const id = { requestId: "kpis", resultSet: "main" };
  const incomplete = mapQueryResults(declared, [table]);
  assert.equal(incomplete.complete, false);
  assert.deepEqual(incomplete.outputs.Sales, { columns: [{ name: "Amount", type: "fixedDecimal" }], rows: [] });
  assert.deepEqual(incomplete.accounting, [
    { ...id, kind: "discriminator", column: 0 }, { ...id, kind: "unmappedColumn", column: 2 },
    { ...id, kind: "unmappedRow", row: 1 },
  ]);
  const reviewed = structuredClone(declared);
  const main = reviewed.requests[0].resultSets[0];
  main.excludeRows = [{ where: { column: 0, equals: "Unexpected" }, reason: "Retired KPI" }];
  main.excludeColumns = [{ column: "Sort", reason: "Presentation only" }];
  const mapped = mapQueryResults(reviewed, [table]);
  assert.equal(mapped.complete, true);
  assert.deepEqual(mapped.accounting.slice(1), [
    { ...id, kind: "excludedColumn", column: 2, reason: "Presentation only" },
    { ...id, kind: "excludedRow", row: 1, reason: "Retired KPI" },
  ]);
  main.excludeRows[0].where.equals = "Margin";
  assert.throws(() => mapQueryResults(reviewed, [table]), /Conflicting exclusion/);
  main.excludeRows[0].reason = " ";
  assert.throws(() => validateQueryPlan(reviewed), /exclusion reason/);
});

test("split requests concatenate in plan order, including duplicate rows, exact keys and empty partitions", () => {
  const key = { name: "Key", type: "wholeNumber" };
  const first = [9007199254740993n, null], second = [9007199254740994n, "1.2345"];
  const detail = { output: "detail", columns: [{ from: "Key" }, { from: "Value" }] };
  const west = 'ROW("Key", 9007199254740993, "Value", BLANK())';
  const east = 'ROW("Key", 9007199254740994, "Value", 1.2345)';
  const split = plan(request("west", `EVALUATE UNION(${west}, ${west})`, [detail]),
    request("east", `EVALUATE ${east}`, [detail]));
  const combined = plan(request("all", `EVALUATE UNION(${west}, ${west}, ${east})`, [detail]));
  const parts = [result("east", [amount, key], [[second[1], second[0]]]), result("west", [key, amount], [first, first])];
  const expected = mapQueryResults(combined, [result("all", [key, amount], [first, first, second])]);
  assert.deepEqual(mapQueryResults(split, parts), expected);
  assert.deepEqual(expected.outputs.detail.rows, [first, first, second]);
  parts[0] = result("east", [amount, key], []);
  assert.deepEqual(mapQueryResults(split, parts).outputs.detail.rows, [first, first]);
  parts[0] = result("east", [{ ...amount, type: "decimalNumber" }, key], []);
  assert.throws(() => mapQueryResults(split, parts), /Incompatible partition/);
});

test("result identities and positions disambiguate repeated headers; a row may feed multiple outputs", () => {
  const batch = request("batch", 'EVALUATE ROW("A", 1, "B", 2) EVALUATE ROW("Value", 3)', [
    { output: "baseline", columns: [{ from: 0, as: "Amount" }] },
    { output: "selected", columns: [{ from: 1, as: "Amount" }] },
  ]);
  batch.resultSets.push({ id: "other", mappings: [value("other")] });
  const results = [result("batch", [{ name: "Value" }], [[3]], "other"), result("batch", [amount, amount], [["1", "2"]])];
  const mapped = mapQueryResults(plan(batch), results);
  assert.deepEqual(mapped.outputs.baseline.rows, [["1"]]);
  assert.deepEqual(mapped.outputs.selected.rows, [["2"]]);
  assert.deepEqual(mapped.outputs.other.columns, [{ name: "Amount" }]);
  assert.throws(() => mapQueryResults(plan(batch), results.slice(1)), /Missing physical/);
  assert.throws(() => mapQueryResults(plan(batch), [...results, results[0]]), /Duplicate physical/);
  assert.throws(() => mapQueryResults(plan(batch), [...results, result("extra", [], [])]), /Unexpected physical/);
  batch.resultSets[0].mappings[0].columns[0].from = "Value";
  assert.throws(() => mapQueryResults(plan(batch), results), /ambiguous physical column/);
});

test("reject mismatched scenarios, callbacks, transformations, invalid rows and overlapping partitions", async () => {
  await assert.rejects(createQueryPlans({ id: "baseline", steps: [], assertions: [] }, () => ({}),
    { reference: declared, candidate: declared }), /scenario/);
  const invalid = structuredClone(declared);
  const { mappings } = invalid.requests[0].resultSets[0];
  const results = [result("kpis", [kpi, amount], rows)];
  for (const change of [{ aggregate: "sum" }, { transform: () => 0 }, { columns: [{ from: 1, expression: "0" }] },
    { where: () => true }, { where: { column: 0, equals: NaN } }]) {
    mappings[0] = { ...declared.requests[0].resultSets[0].mappings[0], ...change };
    assert.throws(() => mapQueryResults(invalid, results), /Unsupported|Expected/);
  }
  mappings[0] = mappings[1];
  assert.throws(() => mapQueryResults(invalid, results), /Overlapping partitions/);
  for (const row of [["Sales"], ["Sales", undefined], ["Sales", Infinity], ["Sales", ,]]) {
    assert.throws(() => mapQueryResults(declared, [result("kpis", [kpi, amount], [row])]), /cells/);
  }
});
