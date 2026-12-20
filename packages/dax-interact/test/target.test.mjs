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
