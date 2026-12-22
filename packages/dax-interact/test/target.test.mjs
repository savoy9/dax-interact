import test from "node:test";
import assert from "node:assert/strict";
import { setImmediate as tick } from "node:timers/promises";
import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { DaxClient } from "dax-interact";
import { registerFabricTarget } from "dax-interact/target";
import { configJson, requestJson } from "../dist/json.js";
import { fields, request, schema, set } from "./fixtures.mjs";

const query = `EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], "Sales", [Net sales EUR])`;
function setup(t, highlight = false, options = { schema }) {
  const manager = new InteractionManager({
    semanticModelId: "demo", fields,
    components: { source: { kind: highlight ? "visual" : "slicer" }, trend: { canHighlight: highlight } },
    rules: [{ sourceId: "source", targetId: "trend", targetEffect: highlight ? "highlight" : "filter" }],
  });
  const client = new DaxClient(options);
  t.after(() => client.dispose());
  const states = [], calls = [];
  const register = overrides => {
    const stop = registerFabricTarget({ manager, client, fields, query, targetId: "trend",
      onState: state => states.push(state), execute: async dax => { calls.push(dax); return dax; }, ...overrides });
    t.after(stop);
    return stop;
  };
  const select = value => manager.replaceSourceSelection("source", [{ predicates: [set("type", value)] }]);
  return { manager, client, register, states, calls, select, clear: () => manager.clearSource("source") };
}

test("initial and clear bypass; each target releases only its own prepared query", async t => {
  const { client, register, calls, select, clear } = setup(t);
  const prepare = t.mock.method(client, "prepare");
  const stop = register();
  await tick();
  assert.deepEqual(calls, [query]);
  assert.equal(prepare.mock.callCount(), 0);
  select("Retail");
  const plan = await prepare.mock.calls[0].result;
  const release = t.mock.method(plan, "release");
  await tick();
  select("Wholesale");
  await tick();
  clear();
  await tick();
  assert.match(calls[1], /"Retail"/);
  assert.match(calls[2], /"Wholesale"/);
  assert.equal(calls[3], query);
  assert.equal(prepare.mock.callCount(), 1);
  select("Retail");
  register();
  await tick();
  assert.equal(prepare.mock.callCount(), 2);
  stop();
  stop();
  assert.equal(release.mock.callCount(), 1);
  const count = calls.length;
  select("Other");
  await tick();
  assert.equal(calls.length, count + 1);
  assert.match(calls.at(-1), /"Other"/);
});

test("degradation retains diagnostics; required bindings and highlights never fall back", async t => {
  const { client, register, states, calls, select, clear } = setup(t, false, {});
  await client.preload();
  select("Retail");
  const stop = register();
  await tick();
  assert.equal(states.at(-1).rewrite.status, "degraded");
  assert.ok(states.at(-1).rewrite.diagnostics.length);
  stop();
  clear();
  register({ query: { dax: 'EVALUATE ROW("N", @N)', defaultDax: query,
    parameters: { N: { kind: "scalar", onEmpty: "error" } } } });
  await tick();
  assert.equal(states.at(-1).status, "refused");
  assert.ok(states.at(-1).rewrite.diagnostics.length);
  assert.equal(calls.length, 1);
  const highlight = setup(t, true);
  highlight.select("Retail");
  highlight.register();
  await tick();
  assert.match(highlight.states.at(-1).error.message, /highlight/);
  assert.deepEqual(highlight.calls, []);
});

test("pending preparation coalesces selections, does not block clear and releases after teardown", async t => {
  const { client, select, clear, register, calls } = setup(t);
  const plan = await client.prepare(query);
  const rewrite = t.mock.method(plan, "rewrite");
  const gate = Promise.withResolvers();
  const prepare = t.mock.method(client, "prepare", () => gate.promise);
  select("Old");
  const stop = register();
  select("Older");
  clear();
  await tick();
  assert.deepEqual(calls, [query]);
  select("Latest");
  gate.resolve(plan);
  await tick();
  assert.equal(prepare.mock.callCount(), 1);
  assert.equal(rewrite.mock.callCount(), 1);
  assert.match(calls[1], /Latest/);
  stop();
  const pending = Promise.withResolvers();
  prepare.mock.mockImplementation(() => pending.promise);
  const release = t.mock.fn();
  register()();
  pending.resolve({ release, rewrite });
  await tick();
  assert.equal(release.mock.callCount(), 1);
  assert.equal(rewrite.mock.callCount(), 1);
});

test("stale dispatch, late successes and host errors cannot overwrite a clear or remount", async t => {
  const { client, select, clear, register, states } = setup(t);
  await client.preload();
  const pending = [];
  const execute = dax => {
    const task = Promise.withResolvers();
    pending.push({ ...task, dax });
    return task.promise;
  };
  const stop = register({ execute });
  select("First");
  await tick();
  select("Skipped");
  select("Second");
  await tick();
  clear();
  await tick();
  assert.equal(pending.length, 3);
  assert.match(pending[0].dax, /First/);
  assert.match(pending[1].dax, /Second/);
  assert.equal(pending[2].dax, query);
  pending[2].resolve("clear");
  pending[1].reject(new Error("late"));
  pending[0].resolve("old");
  await tick();
  assert.deepEqual(states.filter(s => s.status !== "loading").map(s => s.data), ["clear"]);
  select("Again");
  await tick();
  stop();
  register({ execute });
  await tick();
  pending[4].reject(new Error("current"));
  pending[3].resolve("unmounted");
  await tick();
  assert.equal(states.at(-1).error.message, "current");
});

test("observer throws and rejected promises do not block execution", async t => {
  const { register, calls } = setup(t);
  const log = t.mock.method(console, "error", () => {});
  register({ onState(state) {
    if (state.status === "loading") throw new Error("loading");
    return Promise.reject(new Error("completion"));
  } });
  await tick();
  assert.deepEqual(calls, [query]);
  assert.deepEqual(log.mock.calls.map(c => c.arguments[1].message), ["loading", "completion"]);
});

test("non-array collections refuse instead of clearing filters or splitting strings", async t => {
  const { client } = setup(t);
  const plan = await client.prepare(query);
  const text = { kind: "text", column: fields.type, operator: "equals", terms: ["Bike"], match: "any" };
  for (const request of [
    { filters: text }, { highlights: text }, { filters: [{ ...text, terms: "Bike" }] },
    { filters: [{ ...text, groupOnKeys: {} }] },
    { filters: [{ kind: "anyOf", columns: [fields.type], alternatives: [text] }] },
    { filters: [{ kind: "datePart", column: fields.month, part: "year", values: "2026" }] },
    { filters: [{ kind: "topN", rankingFields: [fields.type], count: 1, incomingFilters: text }] },
  ]) {
    const result = await plan.rewrite(request);
    assert.equal(result.status, "refused");
    assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
    assert.equal(result.dax, undefined);
  }
  assert.equal((await plan.rewrite({ filters: [] })).dax, query);
});

test("direct rewrite rejects malformed collections but empty arrays and valid defaults stay cold", async t => {
  const { client } = setup(t);
  const preload = t.mock.method(client, "preload");
  for (const request of [{}, { filters: [], highlights: [], orderBy: [] }, { filters: null, highlights: null, orderBy: null }]) {
    assert.equal((await client.rewrite(query, request)).dax, query);
  }
  for (const binding of [
    { kind: "scalar", default: 0 },
    { kind: "filterValues", column: fields.type, default: ["Bike"] },
    { kind: "filterTable", columns: [fields.type], default: ["Bike"] },
    { kind: "filterSlot", default: { kind: "set", column: fields.type, values: ["Bike"] } },
  ]) {
    const result = await client.rewrite({ dax: "EVALUATE @Slot", defaultDax: query,
      parameters: { Slot: { ...binding, onEmpty: "useDefault" } } });
    assert.equal(result.dax, query);
  }
  assert.equal(preload.mock.callCount(), 0);
  for (const key of ["filters", "highlights", "orderBy"]) {
    for (const value of [{}, { length: 0 }, "", "Bike"]) {
      const result = await client.rewrite(query, { [key]: value });
      assert.equal(result.status, "refused");
      assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
      assert.equal(result.dax, undefined);
    }
  }
});

test("empty catch-all defaults bypass initial and clear, but still accept active filters", async t => {
  const { client, register, calls, states, select, clear } = setup(t);
  const prepare = t.mock.method(client, "prepare");
  const bypass = t.mock.method(client, "rewrite");
  const template = {
    dax: 'EVALUATE CALCULATETABLE(ROW("N",1), @Rest)', defaultDax: 'EVALUATE ROW("N",1)',
    parameters: { Rest: { kind: "filterSlot", default: [] } },
  };
  const stop = register({ query: template });
  await tick();
  assert.deepEqual(calls, [template.defaultDax]);
  assert.equal(prepare.mock.callCount(), 0);
  select("Retail");
  await prepare.mock.calls[0].result;
  await tick();
  assert.match(calls[1], /"Retail"/);
  clear();
  await tick();
  assert.equal(calls[2], template.defaultDax);
  assert.equal(bypass.mock.callCount(), 2);
  stop();
  const rest = template.parameters.Rest;
  rest.onEmpty = "elide";
  assert.equal((await client.rewrite(template)).dax, template.defaultDax);
  rest.onEmpty = "useDefault";
  register({ query: template });
  await tick();
  assert.equal(states.at(-1).status, "refused");
  assert.equal(calls.length, 3);
});

test("wrong binding default shapes cannot bypass through the client or host", async t => {
  const { client, register, calls, states } = setup(t);
  await client.preload();
  for (const binding of [
    { kind: "filterSlot", default: "Bike" },
    { kind: "filterTable", default: 1 },
    { kind: "filterSlot", default: ["Bike"] },
    { kind: "filterTable", columns: [], default: ["Bike"] },
    { kind: "filterValues", column: fields.type, default: { kind: "set", values: ["Bike"] } },
    { kind: "scalar", default: ["Bike"] },
    { kind: "scalar", default: { kind: "set", column: fields.type, values: ["Bike"] } },
  ]) {
    const template = { dax: 'EVALUATE CALCULATETABLE(ROW("N", 1), @Slot)', defaultDax: 'EVALUATE ROW("N", 1)',
      parameters: { Slot: { ...binding, onEmpty: "useDefault" } } };
    const stop = register({ query: template });
    await tick();
    assert.deepEqual(calls, []);
    assert.equal(states.at(-1).status, "refused");
    const result = await client.rewrite(template);
    assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
    assert.equal(result.dax, undefined);
    stop();
  }
});

test("filterValues needs bound fields even with empty or omitted defaults", async t => {
  const { client, register, calls, states } = setup(t);
  await client.preload();
  for (const binding of [
    { kind: "filterValues", columns: [], default: [] }, { kind: "filterValues" },
    { kind: "filterValues", column: {} }, { kind: "filterValues", column: { table: "Account" } },
    { kind: "filterValues", columns: [{}] }, { kind: "filterValues", columns: [fields.type, { table: " ", column: "Key" }] },
    { kind: "filterValues", column: { table: "Account", column: 1 } },
  ]) {
    const stop = register({ query: { dax: "EVALUATE TREATAS(@Types, 'Account'[Account Type])",
      defaultDax: query, parameters: { Types: binding } } });
    await tick();
    assert.deepEqual(calls, []);
    assert.equal(states.at(-1).status, "refused");
    stop();
  }
});

test("list and set defaults use the effective tuple width before host dispatch", async t => {
  const { client, register, calls, states } = setup(t);
  const columns = [fields.type, fields.key];
  const grouped = { kind: "set", column: fields.type, groupOnKeys: columns };
  const template = (value, bound = columns) => ({
    dax: 'EVALUATE CALCULATETABLE(ROW("N",1), @Slot)', defaultDax: 'EVALUATE ROW("N",1)',
    parameters: { Slot: { kind: "filterSlot", columns: bound, onEmpty: "useDefault", default: value } },
  });
  const preload = t.mock.method(client, "preload");
  for (const valid of [template([["Bike", 7]]), template({ ...grouped, values: [["Bike", 7]] }),
    template({ kind: "set", columns: [fields.key, fields.type], values: [[7, "Bike"]] }),
    template([["Bike"]], [fields.type]), template(["Bike"], [fields.type])]) {
    assert.equal((await client.rewrite(valid)).dax, valid.defaultDax);
  }
  assert.equal(preload.mock.callCount(), 0);
  await client.preload();
  for (const invalid of [template([["Bike"]]), template(["Bike"]), template([["Bike", 7], ["Short"]]),
    template({ ...grouped, values: ["Bike"] }), template({ kind: "set", columns, values: [["Bike"]] }),
    template([["Bike", 7]], [fields.type])]) {
    const stop = register({ query: invalid });
    await tick();
    assert.deepEqual(calls, []);
    assert.equal(states.at(-1).status, "refused");
    assert.equal((await client.rewrite(invalid)).status, "refused");
    stop();
  }
});

test("nested default sets use their own widths and empty sets are absent", async t => {
  const { manager, client, register, calls, states, clear } = setup(t);
  const columns = [fields.type, fields.key];
  const template = (value, bound = columns, onEmpty = "elide") => ({
    dax: 'EVALUATE CALCULATETABLE(ROW("N",1), @Slot)', defaultDax: 'EVALUATE ROW("N",1)',
    parameters: { Slot: { kind: "filterSlot", columns: bound, onEmpty, default: value } },
  });
  const empty = { kind: "set", column: fields.type, values: [] };
  const prepare = t.mock.method(client, "prepare");
  const stop = register({ query: template(empty) });
  await tick();
  assert.deepEqual(calls, ['EVALUATE ROW("N",1)']);
  assert.equal(prepare.mock.callCount(), 0);
  manager.replaceSourceSelection("source", [{ predicates: [set("type", "Retail"), set("key", 7)] }]);
  await prepare.mock.calls[0].result;
  await tick();
  assert.match(calls[1], /"Retail"/);
  clear();
  await tick();
  assert.equal(calls[2], calls[0]);
  stop();
  const short = { kind: "set", columns, values: [["Bike"]] };
  const top = { kind: "topN", rankingFields: [fields.key], count: 2, orderBy: "[Net sales EUR]", incomingFilters: [short] };
  for (const invalid of [
    template(empty, columns, "useDefault"),
    template(top, [fields.key], "useDefault"),
    template({ kind: "anyOf", columns, alternatives: [[short]] }, columns, "useDefault"),
    template({ kind: "text", column: fields.type, operator: "equals", value: "Bike" }, columns, "useDefault"),
    template({ ...top, incomingFilters: [{ kind: "set", column: {}, values: ["Bike"] }] }, [fields.key], "useDefault"),
  ]) {
    const unregister = register({ query: invalid });
    await tick();
    assert.equal(calls.length, 3);
    assert.equal(states.at(-1).status, "refused");
    unregister();
  }
  const valid = template({ ...top, incomingFilters: [{ ...short, values: [["Bike", 7]] }] }, [fields.key], "useDefault");
  assert.match((await client.rewrite(valid)).dax, /TOPN.*"Bike"/s);
});

test("optional null collections and a null filter default behave like omitted members", async t => {
  const { client } = setup(t);
  const template = { dax: 'EVALUATE CALCULATETABLE(ROW("N",1), @Slot)',
    parameters: { Slot: { kind: "filterSlot", columns: null, default: null } } };
  const analysis = await client.analyzeQuery(template);
  assert.notEqual(analysis.tier, "Incompatible");
  const plan = await client.prepare(template);
  const cleared = await plan.rewrite({ filters: null, highlights: null, orderBy: null });
  assert.equal(cleared.dax, (await plan.rewrite()).dax);
  assert.equal(cleared.status, "ok");
  const top = { kind: "topN", rankingFields: [fields.key], count: 2, orderBy: "[Net sales EUR]" };
  const expected = await plan.rewrite({ filters: [top] });
  assert.match(expected.dax, /TOPN/);
  assert.equal((await plan.rewrite({ filters: [{ ...top, groupOnKeys: null, incomingFilters: null }] })).dax, expected.dax);
});

test("unverified defaults cannot dispatch defaultDax on initial load or clear", async t => {
  const { client, register, calls, states, select, clear } = setup(t);
  await client.preload();
  const column = fields.type;
  const wrong = { kind: "set", column: fields.key, values: [7] };
  const text = { kind: "text", column, operator: "equals", terms: [], match: "any" };
  for (const value of [wrong, { kind: "range", column }, text, Object.assign([], { kind: "text" }),
    { kind: "anyOf", columns: [column], alternatives: [[wrong]] },
    { kind: "anyOf", columns: [column], alternatives: [[{ ...wrong, column, values: ["Bike"], parameter: "Other" }]] },
  ]) {
    const before = calls.length;
    const stop = register({ query: { dax: 'EVALUATE CALCULATETABLE(ROW("N",1), @Slot)', defaultDax: query,
      parameters: { Slot: { kind: "filterSlot", column, onEmpty: "useDefault", default: value } } } });
    await tick();
    assert.equal(states.at(-1).status, "refused", JSON.stringify(value));
    assert.equal(calls.length, before);
    select("Retail");
    await tick();
    const selected = calls.length;
    clear();
    await tick();
    assert.equal(states.at(-1).status, "refused");
    assert.equal(calls.length, selected);
    assert.ok(!calls.includes(query));
    stop();
  }
});

test("invalid nested defaults cannot execute defaultDax", async t => {
  const { client, register, calls, states } = setup(t);
  await client.preload();
  for (const invalid of [
    { kind: "set", column: fields.type },
    { kind: "text", column: fields.type, operator: "equals", terms: "Bike", match: "any" },
    { kind: "anyOf", columns: {}, alternatives: [] },
  ]) {
    const stop = register({ query: { dax: "EVALUATE CALCULATETABLE(ROW(\"N\", 1), @Slot)", defaultDax: query,
      parameters: { Slot: { kind: "filterSlot", onEmpty: "useDefault", default: invalid } } } });
    await tick();
    assert.equal(states.at(-1).status, "refused");
    assert.equal(states.at(-1).rewrite.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
    assert.deepEqual(calls, []);
    stop();
  }
});

test("a custom iterator cannot remove indexed filters from a prepared rewrite", async t => {
  class Hidden extends Array { *[Symbol.iterator]() {} }
  const { client } = setup(t);
  const plan = await client.prepare(query);
  const result = await plan.rewrite({ filters: Hidden.of(request.filters[0]) });
  assert.match(result.dax, /"Key Account"/);
});

test("inherited toJSON cannot hide tuple defaults, columns or nested predicates", () => {
  class Hidden extends Array { toJSON() { return []; } }
  const columns = Hidden.of(fields.type, fields.key);
  const tuples = Hidden.of(Hidden.of("Bike", 7));
  const text = { kind: "text", column: fields.type, operator: "equals", terms: Hidden.of("Bike"), match: "any" };
  const predicate = { kind: "anyOf", columns, alternatives: Hidden.of(Hidden.of(text)) };
  const config = JSON.parse(configJson({ parameters: {
    Values: { kind: "filterValues", columns, default: tuples },
    Slot: { kind: "filterSlot", default: predicate },
  } }));
  assert.equal(config.parameters.Values.columns.length, 2);
  assert.deepEqual(config.parameters.Values.default, [["Bike", 7]]);
  assert.deepEqual(config.parameters.Slot.default.alternatives[0][0].terms, ["Bike"]);
  assert.deepEqual(JSON.parse(requestJson({ filters: Hidden.of(predicate) })).filters[0], config.parameters.Slot.default);
});
