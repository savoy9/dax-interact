import test from "node:test";
import assert from "node:assert/strict";
import { DaxClient, SchemaInvalidatedError, SharedSchemaProvider } from "dax-interact";

const dax = "EVALUATE SUMMARIZECOLUMNS('T'[D])";
const column = { table: "T", column: "D" };
const request = { filters: [{ kind: "set", column, values: ["2026-01-01"] }] };
const dateLiteral = /dt"2026-01-01T00:00:00"/;

function connector(type, positional = false) {
  const calls = [];
  const source = {
    calls, type, gate: undefined, error: undefined,
    async executeQuery(query) {
      calls.push(query);
      const rows = query.includes("TABLES") ? [{ Name: "T" }]
        : query.includes("COLUMNS") ? [{ Table: "T", Name: "D", DataType: source.type }] : [];
      await source.gate;
      if (source.error) throw source.error;
      if (!positional) return { table: rows };
      const columns = Object.keys(rows[0] ?? {}).map(name => ({ name: `[${name}]` }));
      return { table: { columns, rows: rows.map(row => Object.values(row)) } };
    },
  };
  return source;
}

function visual(t, provider, scope, source, options = {}) {
  const client = new DaxClient({ sharedSchema: { provider, scope }, executeQuery: source.executeQuery, ...options });
  t.after(() => client.dispose());
  return client;
}

test("only engine use loads metadata, coalescing concurrent clients and reusing a warm snapshot", async t => {
  const provider = new SharedSchemaProvider();
  const source = connector("Date", true), other = connector("Text");
  const first = visual(t, provider, "A", source);
  const peer = visual(t, provider, "A", other);
  const unopened = visual(t, provider, "B", other);
  unopened.preload = () => assert.fail("bypass must not boot");
  await first.preload();
  assert.equal((await unopened.rewrite(dax)).dax, dax);
  assert.equal(first.exportSchemaJson(), null);
  assert.equal(source.calls.length, 0);
  const [plan, analysis, result] = await Promise.all([
    first.prepare(dax), peer.analyzeQuery(dax), peer.rewrite(dax, request), first.hydrateInBackground(),
  ]);
  assert.equal(analysis.outputColumns[0].dataType, "Date");
  assert.notStrictEqual(plan.analysis, analysis);
  assert.match(result.dax, dateLiteral);
  first.dispose();
  assert.equal(plan.release(), false);
  const warm = visual(t, provider, "A", other);
  await warm.hydrateInBackground();
  assert.match((await warm.rewrite(dax, request)).dax, dateLiteral);
  assert.equal(warm.exportSchemaJson(), peer.exportSchemaJson());
  assert.equal(unopened.exportSchemaJson(), null);
  assert.deepEqual(source.calls, ["TABLES", "COLUMNS", "RELATIONSHIPS", "MEASURES"].map(v => `EVALUATE INFO.VIEW.${v}()`));
  assert.equal(other.calls.length, 0);
});

test("local and shared hydration preserve abort errors with only basic AbortSignal support", async t => {
  for (const [target, key] of [[AbortSignal, "any"], [AbortSignal.prototype, "throwIfAborted"],
    [AbortSignal.prototype, "reason"]]) {
    const descriptor = Object.getOwnPropertyDescriptor(target, key);
    t.after(() => Object.defineProperty(target, key, descriptor));
    delete target[key];
  }
  const source = connector("Date"), errors = [], provider = new SharedSchemaProvider();
  const local = new DaxClient({ executeQuery: source.executeQuery });
  t.after(() => local.dispose());
  const shared = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e) });
  await local.hydrateInBackground();
  for (const client of [local, shared]) {
    assert.match((await client.rewrite(dax, request)).dax, dateLiteral);
  }
  assert.equal(source.calls.length, 8);
  source.gate = new Promise(() => {});
  const refreshing = shared.refreshSchema();
  await Promise.resolve();
  provider.clear();
  await refreshing;
  const timed = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e), timeoutMs: 1 });
  await timed.hydrateInBackground();
  assert.equal(errors.length, 2);
  assert.ok(errors[0] instanceof SchemaInvalidatedError);
  assert.match(errors[1].message, /timed out/);
});

test("a missing connector cannot fail a configured peer but can join its load or read its snapshot", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date"), errors = [], peerErrors = [];
  const reader = visual(t, provider, "A", {}, { onSchemaError: e => errors.push(e) });
  const peer = visual(t, provider, "A", source, { onSchemaError: e => peerErrors.push(e) });
  const [, configured, joined] = await Promise.all([
    reader.hydrateInBackground(), peer.rewrite(dax, request), reader.rewrite(dax, request),
  ]);
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /requires executeQuery/);
  assert.deepEqual(peerErrors, []);
  assert.match(configured.dax, dateLiteral);
  assert.match(joined.dax, dateLiteral);
  assert.match((await reader.rewrite(dax, request)).dax, dateLiteral);
  assert.equal(source.calls.length, 4);
  assert.equal(errors.length, 1);
});

test("opaque scopes isolate model, permission, version and provider changes, even if options are mutated", async t => {
  const provider = new SharedSchemaProvider();
  const source = connector("Date"), other = connector("Text");
  const sharedSchema = { provider, scope: "A-viewer-v1" };
  const options = { sharedSchema, executeQuery: source.executeQuery };
  const first = new DaxClient(options);
  t.after(() => first.dispose());
  sharedSchema.scope = "A-editor-v1";
  options.executeQuery = other.executeQuery;
  const peers = ["B-viewer-v1", "A-editor-v1", "A-viewer-v2"].map(scope => visual(t, provider, scope, other));
  peers.push(visual(t, new SharedSchemaProvider(), "A-viewer-v1", other));
  const [base, ...changed] = await Promise.all([first, ...peers].map(client => client.rewrite(dax, request)));
  assert.match(base.dax, dateLiteral);
  for (const result of changed) assert.doesNotMatch(result.dax, dateLiteral);
  assert.equal(source.calls.length, 4);
  assert.equal(other.calls.length, 16);
  assert.throws(() => new DaxClient({ sharedSchema: { provider, scope: " " } }), /scope/);
  for (const invalid of [{ scope: "A" }, { scope: "A", provider: {} }]) {
    assert.throws(() => new DaxClient({ sharedSchema: invalid }), /provider must be a SharedSchemaProvider/);
  }
  assert.throws(() => DaxClient.fromCachedSchema(first.exportSchemaJson(), { sharedSchema }), /either/);
  assert.throws(() => new SharedSchemaProvider(0), /positive/);
});

test("refresh serves the last good schema, updates peer handles but not captured analysis, and retries failures", async t => {
  const provider = new SharedSchemaProvider();
  const source = connector("Text"), errors = [];
  const first = visual(t, provider, "A", source, { onSchemaError: error => errors.push(error) });
  const peer = visual(t, provider, "A", source);
  const unrelated = visual(t, provider, "B", source);
  const plan = await peer.prepare(dax), unaffected = await unrelated.prepare(dax);
  const captured = structuredClone(plan.analysis);
  assert.equal(captured.outputColumns[0].dataType, "string");
  source.error = new Error("unavailable");
  await first.refreshSchema();
  assert.deepEqual(errors, [source.error]);
  assert.equal((await plan.rewrite(request)).status, "ok");
  source.error = undefined;
  source.type = "Date";
  const gate = Promise.withResolvers();
  source.gate = gate.promise;
  const refreshing = Promise.all([first.refreshSchema(), peer.refreshSchema()]);
  assert.doesNotMatch((await plan.rewrite(request)).dax, dateLiteral);
  gate.resolve();
  await refreshing;
  assert.match((await plan.rewrite(request)).dax, dateLiteral);
  assert.deepEqual(plan.analysis, captured);
  assert.equal((await peer.analyzeQuery(dax)).outputColumns[0].dataType, "Date");
  assert.doesNotMatch((await unaffected.rewrite(request)).dax, dateLiteral);
  assert.equal(source.calls.length, 16);
  provider.invalidate("A");
  assert.equal(peer.exportSchemaJson(), null);
  source.type = "Text";
  assert.doesNotMatch((await plan.rewrite(request)).dax, dateLiteral);
  assert.equal(source.calls.length, 20);
  assert.equal(plan.release(), true);
  await assert.rejects(plan.rewrite(request), /released/);
});

test("incomplete or inconsistent refreshes cannot replace the last good schema", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date", true), errors = [];
  const reader = visual(t, provider, "A", source);
  const plan = await reader.prepare(dax);
  const before = reader.exportSchemaJson();
  let columns;
  const refreshing = visual(t, provider, "A", {
    async executeQuery(query) {
      return query.includes("COLUMNS") ? columns : source.executeQuery(query);
    },
  }, { onSchemaError: error => errors.push(error) });
  const truncated = await source.executeQuery("EVALUATE INFO.VIEW.COLUMNS()");
  truncated.table.rows[0].pop();
  const field = { Table: "T", Name: "D", DataType: "Text" };
  for (columns of [
    truncated, { table: [] }, { table: [{ Table: "T", Name: "D" }] },
    { table: [{ ...field, DataType: 42 }] }, { table: [field, { ...field, Name: "d" }] },
    { table: [{ ...field, SortByColumn: "Missing" }] }, { table: [{ ...field, SortByColumn: "d" }] },
    { table: [field], truncated: true },
  ]) {
    await refreshing.refreshSchema();
    assert.equal(reader.exportSchemaJson(), before, JSON.stringify(columns));
    assert.match((await plan.rewrite(request)).dax, dateLiteral);
    assert.equal(errors.length, 1);
    assert.match(errors.pop().message, /INFO.VIEW/);
  }
  columns = { table: [{ ...field, SortByColumn: null }] };
  await refreshing.refreshSchema();
  assert.doesNotMatch((await plan.rewrite(request)).dax, dateLiteral);
  assert.deepEqual(errors, []);
});

test("shared loads and local refresh reject missing types without changing best-effort local hydration", async t => {
  const source = connector(undefined), provider = new SharedSchemaProvider(), errors = [];
  const options = { onSchemaError: error => errors.push(error) };
  const shared = visual(t, provider, "A", source, options);
  const local = new DaxClient({ executeQuery: source.executeQuery, ...options });
  t.after(() => local.dispose());
  await local.hydrateInBackground();
  assert.equal(JSON.parse(local.exportSchemaJson()).columns[0].name, "D");
  assert.deepEqual(errors, []);
  await shared.hydrateInBackground();
  assert.equal(provider.size, 0);
  assert.match(errors.pop().message, /datatype/i);
  source.type = "Date";
  await shared.hydrateInBackground();
  await local.refreshSchema();
  assert.equal(local.exportSchemaJson(), shared.exportSchemaJson());
  source.type = null;
  await local.refreshSchema();
  assert.match(errors.pop().message, /datatype/i);
  assert.match((await local.rewrite(dax, request)).dax, dateLiteral);
});

test("a local refresh upgrades an in-flight best-effort load before publication", async t => {
  const source = connector(undefined), errors = [], gate = Promise.withResolvers();
  const local = new DaxClient({ executeQuery: source.executeQuery, onSchemaError: e => errors.push(e) });
  t.after(() => local.dispose());
  source.gate = gate.promise;
  const background = local.hydrateInBackground();
  await Promise.resolve();
  assert.equal(source.calls.length, 4);
  const refresh = local.refreshSchema();
  gate.resolve();
  await Promise.all([background, refresh, local.refreshSchema()]);
  assert.equal(source.calls.length, 4);
  assert.equal(local.exportSchemaJson(), null);
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /datatype/i);
});

test("connector success status and omitted flags are valid, but null flags and HTTP failures are not", async t => {
  const errors = [], table = { Name: "T" }, field = { Table: "T", Name: "D", DataType: "Date" };
  const relationship = { FromTable: "T", FromColumn: "D", ToTable: "T", ToColumn: "D" };
  const columns = Object.keys(relationship).map(name => ({ name: `[${name}]` }));
  let status = 200;
  const client = visual(t, new SharedSchemaProvider(), "A", {
    async executeQuery(query) {
      return { status, table: query.includes("RELATIONSHIPS") ? { columns, rows: [relationship] }
        : query.includes("TABLES") ? [table] : query.includes("COLUMNS") ? [field] : [] };
    },
  }, { onSchemaError: e => errors.push(e) });
  await client.hydrateInBackground();
  const before = client.exportSchemaJson();
  assert.equal(JSON.parse(before).relationships[0].isActive, true);
  columns.push({ name: "[IsActive]" });
  await client.refreshSchema();
  assert.match(errors.pop().message, /missing advertised field 'isactive'/i);
  assert.equal(client.exportSchemaJson(), before);
  columns.pop();
  for (const [row, keys] of [
    [table, ["IsHidden", "IsCalculationGroup"]], [field, ["IsHidden", "IsKey"]],
    [relationship, ["IsActive", "FromCardinality", "ToCardinality", "CrossFilteringBehavior", "CrossFilterBehavior"]],
  ]) {
    for (const key of keys) {
      row[key] = null;
      await client.refreshSchema();
      assert.match(errors.pop().message, new RegExp(key, "i"));
      assert.equal(client.exportSchemaJson(), before);
      delete row[key];
    }
  }
  relationship.IsActive = false;
  status = 503;
  await client.refreshSchema();
  assert.match(errors.pop().message, /incomplete.*executeQuery/i);
  assert.equal(client.exportSchemaJson(), before);
});

test("non-shared cached hydration stays a no-op until explicit refresh", async t => {
  const source = connector("Date");
  const cached = DaxClient.fromCachedSchema(JSON.stringify({
    caseSensitive: true, collation: "Latin1_General_CS_AS",
    tables: [{ name: "T" }], columns: [{ table: "T", name: "D", dataType: "string" }], measures: [], relationships: [],
  }), { executeQuery: source.executeQuery });
  t.after(() => cached.dispose());
  const plan = await cached.prepare(dax);
  await cached.hydrateInBackground();
  assert.equal(source.calls.length, 0);
  assert.doesNotMatch((await plan.rewrite(request)).dax, dateLiteral);
  await cached.refreshSchema();
  assert.match((await plan.rewrite(request)).dax, dateLiteral);
  const refreshed = JSON.parse(cached.exportSchemaJson());
  assert.equal(refreshed.caseSensitive, true);
  assert.equal(refreshed.collation, "Latin1_General_CS_AS");
  await cached.hydrateInBackground();
  assert.equal(source.calls.length, 4);
  const overridden = new DaxClient({ schema: refreshed, executeQuery: source.executeQuery,
    caseSensitive: false, collation: "Latin1_General_CI_AS" });
  t.after(() => overridden.dispose());
  await overridden.refreshSchema();
  const updated = JSON.parse(overridden.exportSchemaJson());
  assert.equal(updated.caseSensitive, false);
  assert.equal(updated.collation, "Latin1_General_CI_AS");
});

test("timeout degrades once per waiting client and permits immediate retry from the observer", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date");
  source.gate = new Promise(() => {});
  const errors = [], peerErrors = [];
  let retry;
  const first = visual(t, provider, "A", source, { timeoutMs: 15, onSchemaError(error) {
    errors.push(error);
    source.gate = undefined;
    retry = first.hydrateInBackground();
  } });
  const peer = visual(t, provider, "A", source, { onSchemaError: e => peerErrors.push(e) });
  await peer.preload();
  const [, result] = await Promise.all([first.hydrateInBackground(), peer.rewrite(dax, request), peer.hydrateInBackground()]);
  assert.equal(result.status, "degraded");
  assert.ok(result.diagnostics.some(d => d.code === "DAXR3001_SCHEMA_UNAVAILABLE"));
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /timed out/);
  assert.deepEqual(peerErrors, errors);
  await retry;
  assert.match((await peer.rewrite(dax, request)).dax, dateLiteral);
  assert.equal(source.calls.length, 8);
});

test("invalidation notifies explicit and engine waiters promptly, even if a replacement fails", async t => {
  const provider = new SharedSchemaProvider(), old = connector("Text"), fresh = connector("Date");
  const gate = Promise.withResolvers();
  old.gate = gate.promise;
  const errors = [], peerErrors = [], replacementErrors = [];
  const first = visual(t, provider, "A", old, { onSchemaError: e => errors.push(e) });
  const peer = visual(t, provider, "A", old, { onSchemaError: e => peerErrors.push(e) });
  const replacement = visual(t, provider, "A", fresh, { onSchemaError: e => replacementErrors.push(e) });
  await peer.preload();
  const waiting = Promise.all([first.hydrateInBackground(), peer.rewrite(dax, request), peer.hydrateInBackground()]);
  await Promise.resolve();
  assert.equal(old.calls.length, 4);
  provider.invalidate("A");
  fresh.error = new Error("replacement failed");
  const loading = replacement.hydrateInBackground();
  const [, result] = await waiting;
  assert.equal(result.status, "degraded");
  assert.equal(errors.length, 1);
  assert.ok(errors[0] instanceof SchemaInvalidatedError);
  assert.deepEqual(peerErrors, errors);
  await loading;
  assert.deepEqual(replacementErrors, [fresh.error]);
  assert.equal(provider.size, 0);
  fresh.error = undefined;
  await replacement.hydrateInBackground();
  gate.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.match((await peer.rewrite(dax, request)).dax, dateLiteral);
  assert.equal(old.calls.length, 4);
  assert.equal(fresh.calls.length, 8);
});

test("clearing a session from the failure observer does not report the same wait twice", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Text"), errors = [], peerErrors = [];
  source.error = new Error("403");
  const earlyErrors = [];
  const early = visual(t, provider, "A", source, { onSchemaError: e => earlyErrors.push(e) });
  const client = visual(t, provider, "A", source, { onSchemaError(error) {
    errors.push(error);
    provider.clear();
  } });
  const peer = visual(t, provider, "A", source, { onSchemaError: e => peerErrors.push(e) });
  const [first, , result] = await Promise.all([early.rewrite(dax, request),
    client.hydrateInBackground(), client.rewrite(dax, request),
    peer.hydrateInBackground(), peer.rewrite(dax, request)]);
  assert.equal(first.status, "degraded");
  assert.equal(result.status, "degraded");
  assert.deepEqual(earlyErrors, [source.error]);
  assert.deepEqual(errors, [source.error]);
  assert.equal(peerErrors.length, 1);
  assert.equal(peerErrors[0], source.error);
  assert.equal(source.calls.length, 4);
});

test("a peer clearing during failure cancels a retry without silencing its error", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Text"), errors = [];
  source.error = new Error("offline");
  let retry;
  const first = visual(t, provider, "A", source, { onSchemaError(error) {
    errors.push(error);
    if (error === source.error) retry = first.hydrateInBackground();
  } });
  const peer = visual(t, provider, "A", source, { onSchemaError: () => provider.clear() });
  await Promise.all([first.rewrite(dax, request), peer.hydrateInBackground()]);
  await retry;
  assert.equal(errors.length, 2);
  assert.equal(errors[0], source.error);
  assert.ok(errors[1] instanceof SchemaInvalidatedError);
  assert.equal(source.calls.length, 4);
});

test("a queued clear cannot notify a failed reader twice", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Text"), errors = [];
  source.error = new Error("offline");
  const first = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e) });
  const peer = visual(t, provider, "A", source, { onSchemaError: () => queueMicrotask(() => provider.clear()) });
  await Promise.all([first.rewrite(dax, request), peer.hydrateInBackground()]);
  assert.deepEqual(errors, [source.error]);
});

test("failed scopes cool down implicit reads only; explicit retries, expiry and invalidation bypass the pause", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date");
  const clock = t.mock.method(performance, "now", () => 1000);
  const wall = t.mock.method(Date, "now", () => 60_000);
  const first = visual(t, provider, "A", source);
  const peer = visual(t, provider, "A", source);
  const other = visual(t, provider, "B", source);
  source.error = new Error("offline");
  const plan = await first.prepare(dax);
  const prepare = t.mock.method(first.bridge, "prepareQuery");
  const degraded = await plan.rewrite(request);
  assert.equal(degraded.status, "degraded");
  assert.equal(prepare.mock.callCount(), 0);
  assert.equal((await peer.rewrite(dax, request)).status, "degraded");
  assert.equal(source.calls.length, 4);
  await other.analyzeQuery(dax);
  assert.equal(source.calls.length, 8);
  await first.hydrateInBackground();
  assert.equal(source.calls.length, 12);
  source.error = undefined;
  await peer.refreshSchema();
  assert.match((await plan.rewrite(request)).dax, dateLiteral);
  assert.equal(prepare.mock.callCount(), 1);
  assert.equal(source.calls.length, 16);
  wall.mock.mockImplementation(() => 30_000);
  clock.mock.mockImplementation(() => 31000);
  assert.match((await other.rewrite(dax, request)).dax, dateLiteral);
  assert.equal(source.calls.length, 20);
  provider.clear();
  source.error = new Error("offline again");
  await peer.analyzeQuery(dax);
  provider.invalidate("A");
  source.error = undefined;
  assert.match((await plan.rewrite(request)).dax, dateLiteral);
  assert.equal(source.calls.length, 28);
});

test("reentrant hydration joins the flight and clear during dispatch stops the remaining views", async t => {
  const provider = new SharedSchemaProvider(), calls = [], errors = [];
  let joined;
  const client = visual(t, provider, "A", {
    async executeQuery(query) {
      calls.push(query);
      joined = client.hydrateInBackground();
      provider.clear();
      return { table: [] };
    },
  }, { onSchemaError: e => errors.push(e) });
  const pending = client.hydrateInBackground();
  await pending;
  assert.equal(joined, pending);
  assert.deepEqual(calls, ["EVALUATE INFO.VIEW.TABLES()"]);
  assert.equal(errors.length, 1);
  assert.ok(errors[0] instanceof SchemaInvalidatedError);
  assert.equal(provider.size, 0);
});

test("disposing the initiator and releasing a waiting handle do not cancel a peer's metadata", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date"), errors = [];
  const first = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e) });
  const peer = visual(t, provider, "A", source);
  const plan = await peer.prepare(dax);
  provider.clear();
  const gate = Promise.withResolvers();
  source.gate = gate.promise;
  const disposed = first.rewrite(dax, request);
  const released = plan.rewrite(request);
  const active = peer.rewrite(dax, request);
  await Promise.resolve();
  first.dispose();
  plan.release();
  await assert.rejects(disposed, /disposed/);
  gate.resolve();
  await assert.rejects(released, /released/);
  assert.match((await active).dax, dateLiteral);
  assert.equal(first.exportSchemaJson(), null);
  assert.deepEqual(errors, []);
  assert.equal(source.calls.length, 8);
});

test("one-entry LRU lets concurrent readers finish without retaining or resurrecting evicted snapshots", async t => {
  const provider = new SharedSchemaProvider(1), text = connector("Text"), date = connector("Date");
  const errors = [];
  const first = visual(t, provider, "A", text, { onSchemaError: e => errors.push(e) });
  const second = visual(t, provider, "B", date, { onSchemaError: e => errors.push(e) });
  const [a, b] = await Promise.all([first.rewrite(dax, request), second.rewrite(dax, request)]);
  assert.doesNotMatch(a.dax, dateLiteral);
  assert.match(b.dax, dateLiteral);
  assert.equal(provider.size, 1);
  assert.equal(first.exportSchemaJson(), null);
  await second.hydrateInBackground();
  assert.equal(date.calls.length, 4);
  await first.hydrateInBackground();
  assert.equal(text.calls.length, 8);
  assert.equal(second.exportSchemaJson(), null);
  assert.deepEqual(errors, []);
});

test("a warm reader paused at boot survives LRU eviction but not explicit invalidation", async t => {
  for (const invalidate of [false, true]) {
    const provider = new SharedSchemaProvider(1), date = connector("Date"), text = connector("Text");
    const errors = [];
    const first = visual(t, provider, "A", date, { onSchemaError: e => errors.push(e) });
    const next = visual(t, provider, "B", text);
    await first.hydrateInBackground();
    const gate = Promise.withResolvers();
    const preload = first.preload.bind(first);
    first.preload = async () => { await gate.promise; await preload(); };
    const reading = first.rewrite(dax, request);
    await next.hydrateInBackground();
    if (invalidate) provider.invalidate("A");
    gate.resolve();
    const result = await reading;
    if (invalidate) {
      assert.equal(result.status, "degraded");
      assert.equal(errors.length, 1);
      assert.ok(errors[0] instanceof SchemaInvalidatedError);
    } else {
      assert.match(result.dax, dateLiteral);
      assert.deepEqual(errors, []);
    }
    assert.equal(first.exportSchemaJson(), null);
    assert.equal(provider.size, 1);
    await next.hydrateInBackground();
    assert.equal(text.calls.length, 4);
    assert.equal(date.calls.length, 4);
  }
});

test("warm invalidation notifies before a stalled boot fails, but not after an operation finishes", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date"), errors = [];
  const client = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e) });
  await client.hydrateInBackground();
  const boot = Promise.withResolvers();
  client.preload = () => boot.promise;
  const reading = client.analyzeQuery(dax);
  provider.clear();
  assert.equal(errors.length, 1);
  assert.ok(errors[0] instanceof SchemaInvalidatedError);
  boot.reject(new Error("boot failed"));
  await assert.rejects(reading, /boot failed/);
  const peer = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e) });
  await peer.analyzeQuery(dax);
  provider.clear();
  assert.equal(errors.length, 1);
});

test("a warm read and concurrent refresh report one invalidation per client", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date"), errors = [];
  const client = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e) });
  await client.hydrateInBackground();
  const boot = Promise.withResolvers();
  client.preload = () => boot.promise;
  const reading = client.prepare(dax);
  const refresh = client.refreshSchema();
  await Promise.resolve();
  provider.invalidate("A");
  await refresh;
  boot.reject(new Error("boot failed"));
  await assert.rejects(reading, /boot failed/);
  assert.equal(errors.length, 1);
  assert.ok(errors[0] instanceof SchemaInvalidatedError);
});

test("a peer clearing on hydration completion reaches a reader still waiting for boot", async t => {
  const provider = new SharedSchemaProvider(), source = connector("Date"), errors = [];
  const peer = visual(t, provider, "A", source);
  const reader = visual(t, provider, "A", source, { onSchemaError: e => errors.push(e) });
  const boot = Promise.withResolvers();
  reader.preload = () => boot.promise;
  const clearing = peer.hydrateInBackground().then(() => provider.clear());
  const reading = reader.prepare(dax);
  await clearing;
  boot.reject(new Error("boot failed"));
  await assert.rejects(reading, /boot failed/);
  assert.equal(errors.length, 1);
  assert.ok(errors[0] instanceof SchemaInvalidatedError);
  assert.equal(source.calls.length, 4);
});

test("disposal rejects direct preload callers even when engine startup never settles", async () => {
  const client = new DaxClient();
  client.loading = new Promise(() => {});
  const waiting = [client.preload(), client.preload()];
  client.dispose();
  await Promise.race([Promise.all(waiting.map(load => assert.rejects(load, /disposed/))),
    new Promise((_, reject) => setImmediate(() => reject(new Error("preload still pending"))))]);
});

test("disposal interrupts stalled boot and releases the evicted snapshot", async t => {
  const provider = new SharedSchemaProvider(1), source = connector("Date");
  const client = visual(t, provider, "A", source);
  await client.hydrateInBackground();
  client.preload = () => new Promise(() => {});
  const reading = client.prepare(dax);
  await visual(t, provider, "B", source).hydrateInBackground();
  client.dispose();
  await Promise.race([assert.rejects(reading, /disposed/), new Promise((_, reject) =>
    setImmediate(() => reject(new Error("still waiting for boot"))))]);
  await visual(t, provider, "A", source).hydrateInBackground();
  assert.equal(source.calls.length, 12);
});

test("an evicted refresh cannot displace the newer snapshot", async t => {
  const provider = new SharedSchemaProvider(1), source = connector("Text");
  const first = visual(t, provider, "A", source);
  const next = visual(t, provider, "B", connector("Date"));
  await first.hydrateInBackground();
  const gate = Promise.withResolvers();
  source.gate = gate.promise;
  const refreshing = first.refreshSchema();
  await next.hydrateInBackground();
  gate.resolve();
  await refreshing;
  assert.equal(first.exportSchemaJson(), null);
  assert.ok(next.exportSchemaJson());
  assert.match((await next.rewrite(dax, request)).dax, dateLiteral);
});

test("a failed refresh still cools down implicit reads after snapshot eviction", async t => {
  const provider = new SharedSchemaProvider(1), source = connector("Date");
  const first = visual(t, provider, "A", source);
  const next = visual(t, provider, "B", connector("Text"));
  await first.hydrateInBackground();
  source.error = new Error("offline");
  await first.refreshSchema();
  assert.match((await first.rewrite(dax, request)).dax, dateLiteral);
  await next.hydrateInBackground();
  assert.equal(first.exportSchemaJson(), null);
  assert.equal((await first.rewrite(dax, request)).status, "degraded");
  assert.equal(source.calls.length, 8);
  source.error = undefined;
  await first.hydrateInBackground();
  assert.match((await first.rewrite(dax, request)).dax, dateLiteral);
  assert.equal(source.calls.length, 12);
});

test("a new acquisition retains a pinned evicted snapshot without another request", async t => {
  const provider = new SharedSchemaProvider(1), source = connector("Date");
  const first = visual(t, provider, "A", source);
  const peer = visual(t, provider, "A", source);
  await first.hydrateInBackground();
  const boot = Promise.withResolvers();
  const preload = first.preload.bind(first);
  first.preload = async () => { await boot.promise; await preload(); };
  const reading = first.analyzeQuery(dax);
  await visual(t, provider, "B", connector("Text")).hydrateInBackground();
  assert.equal(peer.exportSchemaJson(), null);
  await peer.hydrateInBackground();
  boot.resolve();
  await reading;
  assert.ok(peer.exportSchemaJson());
  assert.match((await peer.rewrite(dax, request)).dax, dateLiteral);
  assert.equal(source.calls.length, 4);
});
