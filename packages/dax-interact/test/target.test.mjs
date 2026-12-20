import test from "node:test";
import assert from "node:assert/strict";
import { setImmediate as settle } from "node:timers/promises";
import { createElement } from "react";
import { act, create } from "react-test-renderer";
import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { DaxClient } from "dax-interact";
import { registerFabricTarget } from "dax-interact/fabric";
import { useFabricTarget } from "dax-interact/react";
import { schema, set } from "./fixtures.mjs";

const query = `EVALUATE SUMMARIZECOLUMNS('Trend Date'[Month Start], "Sales", [Net sales EUR])`;
const fields = { product: { table: "Products", column: "Product Name", dataType: "string" } };

function managerFor(semanticModelId = "demo", highlight = false) {
  return new InteractionManager({
    semanticModelId, fields,
    components: { products: { kind: highlight ? "visual" : "slicer" }, trend: { canHighlight: highlight } },
    rules: [{ sourceId: "products", targetId: "trend", targetEffect: highlight ? "highlight" : "filter" }],
  });
}

function select(manager, value) {
  manager.replaceSourceSelection("products", [{ predicates: [set("product", value)] }]);
}

test("resolved product selections reuse a prepared plan, clear bypasses and teardown preserves shared handles", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const manager = managerFor();
  const states = [];
  const target = { manager, targetId: "trend", query, client, execute: async dax => dax };
  const stop = registerFabricTarget(target, state => states.push(state));
  await settle();
  assert.equal(states.at(-1).data, query);
  assert.equal(states.at(-1).rewrite.stateHash, undefined);

  await client.preload();
  select(manager, "Bike");
  await settle();
  assert.match(states.at(-1).data, /TREATAS\(\{ "Bike" \}, 'Products'\[Product Name\]/);
  select(manager, "Helmet");
  await settle();
  assert.match(states.at(-1).data, /"Helmet"/);
  assert.doesNotMatch(states.at(-1).data, /"Bike"/);
  assert.equal(states.at(-1).rewrite.metrics.prepareMs, 0);
  manager.clearSource("products");
  await settle();
  assert.equal(states.at(-1).data, query);
  assert.equal(states.at(-1).rewrite.stateHash, undefined);

  const { handle } = await client.prepare(query);
  const other = [];
  const stopOther = registerFabricTarget(target, state => other.push(state));
  stop();
  select(manager, "Shoes");
  await settle();
  assert.equal(states.length, 8);
  assert.match(other.at(-1).data, /"Shoes"/);
  stopOther();
  assert.equal((await client.rewrite(handle)).status, "ok");
  assert.equal(client.release(handle), true);
});

test("degraded results retain diagnostics; required bindings and highlights never reach the host", async t => {
  const client = new DaxClient();
  t.after(() => client.dispose());
  await client.preload();
  const manager = managerFor();
  const calls = [];
  const target = { manager, targetId: "trend", query, client, execute: async dax => calls.push(dax) };
  let latest;
  const observe = state => { latest = state; };
  select(manager, "Bike");
  const stop = registerFabricTarget(target, observe);
  await settle();
  assert.equal(latest.status, "ready");
  assert.equal(latest.rewrite.status, "degraded");
  assert.ok(latest.rewrite.diagnostics.some(d => d.code === "DAXR3001_SCHEMA_UNAVAILABLE"));
  stop();

  manager.clearSource("products");
  const required = { dax: 'EVALUATE ROW("N", @N)', defaultDax: query,
    parameters: { N: { kind: "scalar", onEmpty: "error" } } };
  const stopRequired = registerFabricTarget({ ...target, query: required }, observe);
  await settle();
  assert.equal(latest.status, "refused");
  assert.ok(latest.rewrite.diagnostics.some(d => d.severity === "error"));
  stopRequired();

  const highlights = managerFor("demo", true);
  select(highlights, "Bike");
  const stopHighlight = registerFabricTarget({ ...target, manager: highlights }, observe);
  await settle();
  assert.equal(latest.status, "error");
  assert.match(latest.error.message, /highlight/);
  assert.equal(calls.length, 1);
  stopHighlight();
});

test("throwing and rejecting state observers cannot interrupt a target refresh", async t => {
  const log = t.mock.method(console, "error", () => {});
  const client = new DaxClient();
  t.after(() => client.dispose());
  const calls = [], states = [];
  const target = { manager: managerFor(), targetId: "trend", query, client, execute: async dax => calls.push(dax) };
  t.after(registerFabricTarget(target, state => {
    states.push(state.status);
    if (state.status === "ready") return Promise.reject(new Error("async observer"));
    throw new Error("observer");
  }));
  await settle();
  assert.deepEqual(calls, [query]);
  assert.deepEqual(states, ["loading", "ready"]);
  assert.equal(log.mock.callCount(), 2);
});

for (const wait of ["startup", "hydration"]) {
  test(`only the latest selection rewrites after ${wait}; clear and host execution never block it`, async t => {
    const gate = Promise.withResolvers(), host = Promise.withResolvers();
    const metrics = [], calls = [];
    const client = new DaxClient({
      onMetrics: m => metrics.push(m),
      executeQuery: async () => { await gate.promise; throw new Error("schema unavailable"); },
    });
    t.after(() => client.dispose());
    if (wait === "hydration") await client.preload();
    else {
      const preload = client.preload.bind(client);
      t.mock.method(client, "preload", async () => { await gate.promise; await preload(); });
    }
    const pending = wait === "hydration" ? client.hydrateInBackground() : client.preload();
    const manager = managerFor();
    select(manager, "Bike");
    t.after(registerFabricTarget({ manager, targetId: "trend", query, client, execute(dax) {
      calls.push(dax);
      return host.promise;
    } }, () => {}));
    await settle();
    manager.clearSource("products");
    await settle();
    assert.deepEqual(calls, [query]);
    select(manager, "Helmet");
    await settle();
    select(manager, "Shoes");
    gate.resolve();
    await pending;
    await settle();
    assert.equal(calls.length, 2);
    assert.match(calls[1], /"Shoes"/);
    assert.equal(metrics.length, 2, "one bypass and one prepared rewrite");
    host.resolve();
  });
}

test("rapid changes skip stale rewrites and suppress late host results and errors, including after remount", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  await client.preload();
  const manager = managerFor();
  const calls = [], results = [];
  const target = { manager, targetId: "trend", query, client, execute(dax) {
    const pending = Promise.withResolvers();
    calls.push({ dax, ...pending });
    return pending.promise;
  } };
  const observe = state => { if (state.status !== "loading") results.push(state); };
  const stop = registerFabricTarget(target, observe);
  await settle();
  select(manager, "Bike");
  select(manager, "Helmet");
  await settle();
  assert.equal(calls.length, 2);
  assert.match(calls[1].dax, /"Helmet"/);
  manager.clearSource("products");
  await settle();
  calls[2].resolve("current");
  calls[1].reject(new Error("stale"));
  calls[0].resolve("stale");
  await settle();
  assert.deepEqual(results.map(s => s.data), ["current"]);
  select(manager, "Bike");
  await settle();
  stop();
  const remounted = registerFabricTarget(target, observe);
  await settle();
  const failure = new Error("host failed");
  calls[3].resolve("unmounted");
  calls[4].reject(failure);
  await settle();
  assert.equal(results.length, 2);
  assert.equal(results[1].status, "error");
  assert.equal(results[1].error, failure);
  remounted();
});

test("React keeps one registration for inline queries and calls the latest inline executor", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  await client.preload();
  const manager = managerFor(), calls = [];
  const subscribe = t.mock.method(manager, "subscribeTarget");
  function Trend({ label }) {
    assert.ok(subscribe.mock.callCount() < 5, "repeated registration loop");
    const state = useFabricTarget({ manager, targetId: "trend", client, query: { dax: query },
      execute: async dax => { calls.push(label); return dax; } });
    return state.status;
  }
  let root;
  await act(async () => { root = create(createElement(Trend, { label: "first" })); });
  await act(async () => root.update(createElement(Trend, { label: "second" })));
  await act(async () => select(manager, "Bike"));
  assert.equal(root.toJSON(), "ready");
  assert.equal(subscribe.mock.callCount(), 1);
  assert.deepEqual(calls, ["first", "second"]);
  await act(async () => root.unmount());
});

test("React reloads changed templates and binding columns even with custom toJSON", async t => {
  const client = new DaxClient({ schema }), manager = managerFor();
  t.after(() => client.dispose());
  await client.preload();
  const calls = [];
  function Trend({ template, field }) {
    const query = {
      dax: template, toJSON: () => "unchanged",
      parameters: { Filter: { kind: "filterTable", metadata: 1n, column: { ...field, toJSON: () => "unchanged" },
        default: ["Bike"], onEmpty: "useDefault" } },
    };
    return useFabricTarget({ manager, targetId: "trend", client, query, execute: async dax => calls.push(dax) }).status;
  }
  const template = `EVALUATE SUMMARIZECOLUMNS(@Filter, "Sales", [Net sales EUR])`;
  const changed = template.replace('"Sales"', '"Revenue"');
  let root;
  await act(async () => { root = create(createElement(Trend, { template, field: fields.product })); });
  assert.match(calls[0], /'Products'\[Product Name\]/);
  await act(async () => root.update(createElement(Trend, { template: changed, field: fields.product })));
  assert.match(calls[1], /"Revenue"/);
  const field = { table: "Account", column: "Account Type", dataType: "string" };
  await act(async () => root.update(createElement(Trend, { template: changed, field })));
  assert.match(calls[2], /'Account'\[Account Type\]/);
  await act(async () => root.unmount());
});

test("React ignores circular and bigint query metadata without reloading", async t => {
  const client = new DaxClient(), manager = managerFor(), calls = [];
  t.after(() => client.dispose());
  function Trend({ metadata }) {
    return useFabricTarget({ manager, targetId: "trend", client, query: { dax: query, metadata },
      execute: async dax => calls.push(dax) }).status;
  }
  const circular = {};
  circular.self = circular;
  let root;
  await act(async () => { root = create(createElement(Trend, { metadata: circular })); });
  await act(async () => root.update(createElement(Trend, { metadata: 1n })));
  assert.equal(root.toJSON(), "ready");
  assert.deepEqual(calls, [query]);
  await act(async () => root.unmount());
});

test("React sees empty defaults even when array toJSON hides the change", async t => {
  const client = new DaxClient({ schema }), manager = managerFor(), calls = [];
  t.after(() => client.dispose());
  await client.preload();
  function Trend({ values }) {
    const template = {
      dax: `EVALUATE SUMMARIZECOLUMNS(TREATAS(@Values, 'Products'[Product Name]), "Sales", [Net sales EUR])`,
      defaultDax: query,
      parameters: { Values: { kind: "filterValues", column: fields.product, onEmpty: "useDefault",
        default: Object.assign(values, { toJSON: () => [] }) } },
    };
    return useFabricTarget({ manager, targetId: "trend", client, query: template, execute: async dax => calls.push(dax) }).status;
  }
  let root;
  await act(async () => { root = create(createElement(Trend, { values: ["Bike"] })); });
  assert.equal(root.toJSON(), "ready");
  await act(async () => root.update(createElement(Trend, { values: [] })));
  assert.equal(root.toJSON(), "refused");
  assert.deepEqual(calls, [query]);
  await act(async () => root.unmount());
});

test("React lets the client refuse invalid ranking defaults instead of throwing during render", async t => {
  const client = new DaxClient({ schema }), manager = managerFor();
  t.after(() => client.dispose());
  await client.preload();
  const rank = { kind: "topN", count: 0, rankingFields: [fields.product], orderBy: "[Net sales EUR]" };
  function Trend({ value }) {
    const query = { dax: `EVALUATE SUMMARIZECOLUMNS(@Filter, "Sales", [Net sales EUR])`,
      parameters: { Filter: { kind: "filterTable", column: fields.product, default: value, onEmpty: "useDefault" } } };
    return useFabricTarget({ manager, targetId: "trend", client, query, execute: async dax => dax }).status;
  }
  let root;
  await act(async () => { root = create(createElement(Trend, { value: rank })); });
  assert.equal(root.toJSON(), "refused");
  await act(async () => root.update(createElement(Trend, { value: { ...rank, count: 1, rankingFields: undefined } })));
  assert.equal(root.toJSON(), "refused");
  await act(async () => root.update(createElement(Trend, { value: ["Bike"] })));
  assert.equal(root.toJSON(), "ready");
  await act(async () => root.unmount());
});

test("React stops bypassing malformed defaults when the binding becomes required", async t => {
  const client = new DaxClient({ schema }), manager = managerFor(), calls = [];
  t.after(() => client.dispose());
  await client.preload();
  function Trend({ onEmpty }) {
    const template = { dax: "EVALUATE @Filter", defaultDax: query, parameters: {
      Filter: { kind: "filterTable", onEmpty, default: { kind: "topN", count: 1, orderBy: "[Net sales EUR]" } },
    } };
    return useFabricTarget({ manager, targetId: "trend", client, query: template, execute: async dax => calls.push(dax) }).status;
  }
  let root;
  await act(async () => { root = create(createElement(Trend, { onEmpty: "useDefault" })); });
  assert.equal(root.toJSON(), "ready");
  await act(async () => root.update(createElement(Trend, { onEmpty: "error" })));
  assert.equal(root.toJSON(), "refused");
  await act(async () => select(manager, "Bike"));
  await act(async () => manager.clearSource("products"));
  assert.equal(root.toJSON(), "refused");
  assert.deepEqual(calls, [query]);
  await act(async () => root.unmount());
});

test("React does not reuse a blank binding when its replacement is non-finite", async t => {
  const manager = managerFor(), client = new DaxClient({ schema });
  t.after(() => client.dispose());
  await client.preload();
  const rewrite = t.mock.method(client, "rewrite");
  const calls = [];
  function Trend({ value }) {
    const query = {
      dax: `EVALUATE SUMMARIZECOLUMNS(TREATAS(@Values, 'Products'[Product Name]), "Sales", [Net sales EUR])`,
      parameters: { Values: { kind: "filterValues", column: fields.product, default: [value], onEmpty: "useDefault" } },
    };
    return useFabricTarget({ manager, targetId: "trend", client, query, execute: async dax => calls.push(dax) }).status;
  }
  let root;
  await act(async () => { root = create(createElement(Trend, { value: null })); });
  assert.equal(root.toJSON(), "ready");
  await act(async () => root.update(createElement(Trend, { value: NaN })));
  assert.equal(root.toJSON(), "refused");
  for (const value of [Infinity, -Infinity]) {
    await act(async () => root.update(createElement(Trend, { value })));
    assert.equal(root.toJSON(), "refused");
  }
  assert.equal(rewrite.mock.callCount(), 4);
  assert.equal(calls.length, 1);
  await act(async () => root.unmount());
});

test("React replaces the registration on template and model changes and unsubscribes on unmount", async t => {
  const client = new DaxClient({ schema }), nextClient = new DaxClient();
  t.after(() => { client.dispose(); nextClient.dispose(); });
  await Promise.all([client.preload(), nextClient.preload()]);
  const manager = managerFor(), nextManager = managerFor("other");
  select(manager, "Bike");
  select(nextManager, "Helmet");
  const calls = [];
  const target = { manager, targetId: "trend", query, client, execute: async dax => calls.push(dax) };
  function Trend(props) {
    const state = useFabricTarget(props);
    return state.status === "ready" ? state.rewrite.status : state.status;
  }
  let root;
  await act(async () => { root = create(createElement(Trend, target)); });
  assert.equal(root.toJSON(), "ok");
  const changed = { ...target, query: query.replace('"Sales"', '"Revenue"') };
  await act(async () => root.update(createElement(Trend, changed)));
  assert.match(calls[1], /"Revenue"/);
  await act(async () => root.update(createElement(Trend, { ...changed, manager: nextManager, client: nextClient })));
  assert.match(calls[2], /"Helmet"/);
  assert.equal(root.toJSON(), "degraded");
  await act(async () => manager.clearAll());
  await act(async () => root.unmount());
  nextManager.clearAll();
  await settle();
  assert.equal(calls.length, 3);
});
