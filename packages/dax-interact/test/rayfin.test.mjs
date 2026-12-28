import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { DaxClient } from "dax-interact";

// Resolve the examples beside the SDK under test, in the checkout or the packed sample app.
const skill = new URL("../skills/dax-interact/", import.meta.resolve("dax-interact"));
const { chartBinding, createManager, loadChart, watchGrid } = await import(new URL("targets.mjs", skill));
const dax = readFileSync(new URL("sales.dax", skill), "utf8");
const schema = {
  tables: [{ name: "Orders" }],
  columns: ["Region", "Channel", "Product"].map(name => ({ table: "Orders", name, dataType: "string" })),
  measures: [{ table: "Orders", name: "Net sales" }], relationships: [],
};
const pick = (fieldId, value) => [{ predicates: [{ type: "set", fieldId, values: [{ kind: "value", value }] }] }];

test("Rayfin examples keep the grid filtered and align the chart's selected subset until clear", async t => {
  const client = new DaxClient({ schema });
  const manager = createManager();
  const prepared = await client.prepare({ dax, bindings: { salesChart: chartBinding } });
  const calls = [];
  const connector = {
    async executeQuery({ query }) {
      calls.push(query);
      const rows = query.includes('"Web"') ? [["B", 0]] : [["A", 5], ["B", 10]];
      return { table: { columns: [{ name: "Orders[Product]" }, { name: "[Sales]" }], rows } };
    },
  };
  manager.replaceSourceSelection("regions", pick("region", "West"));
  manager.replaceSourceSelection("channels", pick("channel", "Web"));
  const grid = Promise.withResolvers();
  const stop = watchGrid(manager, client, { dax }, connector, state => {
    if (state.status !== "loading") grid.resolve(state);
  });
  t.after(() => { stop(); prepared.release(); client.dispose(); });
  assert.equal((await grid.promise).status, "success");
  const { data } = await loadChart(manager, prepared, connector, chartBinding);
  assert.equal(calls.length, 3);
  for (const query of calls) assert.match(query, /"West"/);
  assert.doesNotMatch(calls[0], /"Web"/);
  assert.doesNotMatch(calls[1], /"Web"/);
  assert.match(calls[2], /"Web"/);
  assert.deepEqual(data.all.rows, [["A", 5], ["B", 10]]);
  assert.deepEqual(data.highlighted.rows, [["A", null], ["B", 0]]);
  manager.clearSource("channels");
  const cleared = await loadChart(manager, prepared, connector, chartBinding);
  assert.equal(calls.length, 4);
  assert.match(calls[3], /"West"/);
  assert.equal(cleared.data.highlighted, cleared.data.all);
});

test("Rayfin chart blocks both connector calls on missing schema or an invalid selection", async t => {
  for (const [status, options, binding] of [
    ["degraded", {}, chartBinding],
    ["refused", { schema }, { ...chartBinding, highlightOutputs: [{ name: "Unknown" }] }],
  ]) {
    const client = new DaxClient(options);
    const manager = createManager();
    const prepared = await client.prepare({ dax });
    t.after(() => { prepared.release(); client.dispose(); });
    manager.replaceSourceSelection("channels", pick("channel", "Web"));
    const { rewrite, data } = await loadChart(manager, prepared, { executeQuery: assert.fail }, binding);
    assert.equal(rewrite.status, status);
    assert.ok(rewrite.diagnostics.length);
    assert.equal(data, undefined);
  }
});
