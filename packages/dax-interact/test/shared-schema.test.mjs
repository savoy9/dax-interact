import test from "node:test";
import assert from "node:assert/strict";
import { DaxClient, SharedSchemaProvider } from "dax-interact";

const dax = `EVALUATE ROW("N", COUNTROWS('T'))`;
const request = { filters: [{ kind: "set", column: { table: "T", column: "Day" }, values: ["2025-01-01"] }] };
const scope = "A/viewer/1";

function connector(label, { positional = false, type = "Text", wait } = {}) {
  const views = {
    TABLES: [{ Name: "T" }, { Name: label }],
    COLUMNS: [{ Table: "T", Name: "Day", DataType: type }],
    RELATIONSHIPS: [],
    MEASURES: [{ Table: "T", Name: "Total" }],
  };
  const calls = [];
  const executeQuery = async query => {
    calls.push(query);
    await wait?.();
    const rows = views[query.split(".")[2].slice(0, -2)];
    if (!positional) return { table: rows };
    const columns = Object.keys(rows[0] ?? {}).map(name => ({ name: `[${name}]` }));
    return { table: { columns, rows: rows.map(row => Object.values(row)) } };
  };
  return { calls, executeQuery };
}

function client(t, provider, key, source, options) {
  const visual = new DaxClient({ sharedSchema: { provider, scope: key }, executeQuery: source.executeQuery, ...options });
  t.after(() => visual.dispose());
  return visual;
}

function label(visual) {
  return JSON.parse(visual.exportSchemaJson()).tables[1].name;
}

function holdBoot(t, visual) {
  const gate = Promise.withResolvers();
  const boot = visual.boot.bind(visual);
  t.mock.method(visual, "boot", () => gate.promise.then(boot));
  return gate.resolve;
}

test("per-client refresh updates cached plans and preserves the last snapshot on failure", async t => {
  const seed = client(t, new SharedSchemaProvider(), scope, connector("text"));
  await seed.hydrateInBackground();
  const errors = [];
  const gate = Promise.withResolvers();
  let fail = false;
  const source = connector("date", { type: "Date", wait: () => {
    if (fail) throw new Error("403");
    return gate.promise;
  } });
  const chart = DaxClient.fromCachedSchema(seed.exportSchemaJson(), {
    executeQuery: source.executeQuery, onSchemaError: error => errors.push(error),
  });
  t.after(() => chart.dispose());
  const { handle } = await chart.prepare(dax);
  assert.doesNotMatch((await chart.rewrite(handle, request)).dax, /dt"/);
  assert.equal(source.calls.length, 0);
  const refresh = chart.hydrateInBackground();
  assert.equal(chart.hydrateInBackground(), refresh);
  const reading = chart.rewrite(handle, request);
  try {
    const result = await Promise.race([reading, new Promise(resolve => setImmediate(resolve))]);
    assert.equal(result?.status, "ok", "cached rewrite blocked by background refresh");
    assert.doesNotMatch(result.dax, /dt"/);
  } finally {
    gate.resolve();
    await Promise.all([refresh, reading]);
  }
  assert.equal(source.calls.length, 4);
  assert.equal(label(chart), "date");
  assert.match((await chart.rewrite(handle, request)).dax, /dt"2025/);
  fail = true;
  await chart.hydrateInBackground();
  assert.equal(source.calls.length, 8);
  assert.deepEqual(errors.map(error => error.message), ["403"]);
  assert.equal(label(chart), "date");
  assert.match((await chart.rewrite(handle, request)).dax, /dt"2025/);
});

test("a connector reentering per-client hydration joins the current load", async t => {
  let nested;
  const source = connector("fresh", { wait: () => {
    if (source.calls.length === 1) nested = chart.hydrateInBackground();
  } });
  const chart = new DaxClient({ executeQuery: source.executeQuery });
  t.after(() => chart.dispose());
  const first = chart.hydrateInBackground();
  await first;
  assert.equal(nested, first);
  assert.equal(source.calls.length, 4);
  assert.equal(label(chart), "fresh");
});

test("a per-client error observer can immediately retry the failed load", async t => {
  let retry;
  const source = connector("retry", { wait: () => {
    if (source.calls.length <= 4) throw new Error("transient");
  } });
  const chart = new DaxClient({
    executeQuery: source.executeQuery,
    onSchemaError: () => { retry ??= chart.hydrateInBackground(); },
  });
  t.after(() => chart.dispose());
  await chart.hydrateInBackground();
  await retry;
  assert.equal(source.calls.length, 8);
  assert.equal(label(chart), "retry");
});

test("concurrent explicit hydrations can evict a snapshot without reporting an error", async t => {
  const provider = new SharedSchemaProvider(1);
  const errors = [];
  const charts = ["A", "B"].map(key => client(t, provider, key, connector(key), {
    onSchemaError: error => errors.push(error),
  }));
  await Promise.all(charts.map(chart => chart.hydrateInBackground()));
  assert.deepEqual(errors, []);
  assert.equal(charts.filter(chart => chart.exportSchemaJson()).length, 1);
});

test("engine-only waiters check for a replacement after boot before reporting invalidation", async t => {
  const provider = new SharedSchemaProvider();
  const errors = [];
  const chart = client(t, provider, scope, connector("stale"), { onSchemaError: error => errors.push(error) });
  const peer = client(t, provider, scope, connector("fresh", { type: "Date" }));
  const resume = holdBoot(t, chart);
  const reading = chart.rewrite(dax, request);
  try {
    await Promise.resolve();
    provider.invalidate(scope);
    await new Promise(resolve => setImmediate(resolve));
    await peer.hydrateInBackground();
  } finally {
    resume();
  }
  assert.match((await reading).dax, /dt"2025/);
  assert.deepEqual(errors, []);
});

test("invalidated explicit and engine waiters report once per live client without restarting", async t => {
  const provider = new SharedSchemaProvider();
  const source = connector("stale", { wait: () => new Promise(() => {}) });
  const errors = [];
  const visual = name => client(t, provider, scope, source, {
    onSchemaError: error => errors.push([name, error.message]),
  });
  const chart = visual("chart"), peer = visual("peer"), disposed = visual("disposed");
  await chart.preload();
  const waiting = Promise.all([chart.hydrateInBackground(), chart.rewrite(dax, request),
    peer.hydrateInBackground(), peer.hydrateInBackground(), disposed.hydrateInBackground()]);
  await Promise.resolve();
  disposed.dispose();
  provider.invalidate(scope);
  const results = await Promise.race([waiting, new Promise(resolve => setImmediate(resolve))]);
  assert.equal(results?.[1].status, "degraded");
  assert.deepEqual(errors.map(([name]) => name).sort(), ["chart", "peer"]);
  for (const [, message] of errors) assert.match(message, /invalidated/);
  assert.equal(source.calls.length, 4);
  assert.equal(peer.exportSchemaJson(), null);
});

test("synchronous clear during view dispatch stops subsequent requests and runtime boot", async t => {
  const provider = new SharedSchemaProvider();
  const source = connector("stale", { wait: () => provider.clear() });
  const errors = [];
  const chart = client(t, provider, scope, source, { onSchemaError: error => errors.push(error) });
  const boot = t.mock.method(chart, "boot", async () => {});
  await chart.hydrateInBackground();
  assert.deepEqual(source.calls, ["EVALUATE INFO.VIEW.TABLES()"]);
  assert.equal(boot.mock.callCount(), 0);
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /invalidated/);
  assert.equal(chart.exportSchemaJson(), null);
});

test("shared hydration is lazy, joins across clients and reuses a positional snapshot", async t => {
  const provider = new SharedSchemaProvider();
  const a = connector("A", { positional: true }), b = connector("B");
  const chart = client(t, provider, scope, a), peer = client(t, provider, scope, a);
  const unopened = client(t, provider, "B/viewer/1", b, { runtimeUrl: "file:///missing.js" });
  assert.equal((await unopened.rewrite(dax)).dax, dax);
  assert.equal((await chart.rewrite(dax)).metrics.wasmBootMs, 0);
  assert.equal(a.calls.length, 0);
  const [result] = await Promise.all([chart.rewrite(dax, request), peer.prepare(dax), peer.hydrateInBackground()]);
  assert.equal(result.status, "ok", JSON.stringify(result.diagnostics));
  assert.equal(label(chart), "A");
  assert.equal(peer.exportSchemaJson(), chart.exportSchemaJson());
  const warm = client(t, provider, scope, a);
  await warm.analyzeQuery(dax);
  assert.equal(warm.exportSchemaJson(), chart.exportSchemaJson());
  assert.deepEqual(a.calls, ["TABLES", "COLUMNS", "RELATIONSHIPS", "MEASURES"].map(view => `EVALUATE INFO.VIEW.${view}()`));
  assert.equal(b.calls.length, 0);
});

test("model, permission and version switches are independent even while the previous scope is loading", async t => {
  const provider = new SharedSchemaProvider();
  const gate = Promise.withResolvers();
  const a = connector("original", { wait: () => gate.promise });
  const old = client(t, provider, scope, a), peer = client(t, provider, scope, a);
  const loading = Promise.all([old.hydrateInBackground(), peer.hydrateInBackground()]);
  old.dispose();
  for (const key of ["B/viewer/1", "A/admin/1", "A/viewer/2"]) {
    const source = connector(key);
    const next = client(t, provider, key, source);
    await next.hydrateInBackground();
    assert.equal(label(next), key);
    assert.equal(source.calls.length, 4);
  }
  gate.resolve();
  await loading;
  assert.equal(a.calls.length, 4);
  assert.equal(old.exportSchemaJson(), null);
  assert.equal(label(peer), "original");
  await assert.rejects(old.prepare(dax), /disposed/);
});

test("concurrent rewrites on distinct scopes can both use a cache with one slot", async t => {
  const provider = new SharedSchemaProvider(1);
  const text = connector("first"), date = connector("second", { type: "Date" });
  const a = client(t, provider, "A", text), b = client(t, provider, "B", date);
  const results = await Promise.all([a.rewrite(dax, request), b.rewrite(dax, request)]);
  assert.deepEqual(results.map(r => r.status), ["ok", "ok"]);
  assert.doesNotMatch(results[0].dax, /dt"/);
  assert.match(results[1].dax, /dt"2025/);
  assert.equal(text.calls.length, 4);
  assert.equal(date.calls.length, 4);
  assert.equal([a, b].filter(c => c.exportSchemaJson()).length, 1);
});

test("explicit hydration retains the new snapshot while an older reader waits for boot", async t => {
  const provider = new SharedSchemaProvider(1);
  const first = connector("first"), second = connector("second");
  await client(t, provider, "A", first).hydrateInBackground();
  const a = client(t, provider, "A", first), b = client(t, provider, "B", second);
  const resume = holdBoot(t, a);
  const reading = a.rewrite(dax, request);
  try {
    await b.hydrateInBackground();
    assert.ok(b.exportSchemaJson());
    assert.equal(label(b), "second");
  } finally {
    resume();
    assert.equal((await reading).status, "ok");
  }
  assert.equal(a.exportSchemaJson(), null);
  await b.hydrateInBackground();
  assert.equal(label(b), "second");
  assert.equal(second.calls.length, 4);
});

test("releasing an invalidated reader cannot trim the replacement it is about to join", async t => {
  const provider = new SharedSchemaProvider(1);
  const first = connector("first"), stale = connector("stale"), fresh = connector("fresh", { type: "Date" });
  const warm = client(t, provider, "A", first), a = client(t, provider, "A", first);
  const b = client(t, provider, "B", stale), peer = client(t, provider, "B", fresh);
  await warm.hydrateInBackground();
  const resumeA = holdBoot(t, a), resumeB = holdBoot(t, b);
  const pinned = a.prepare(dax);
  const rewriting = b.rewrite(dax, request);
  try {
    await Promise.resolve();
    provider.invalidate("B");
    await peer.hydrateInBackground();
    await warm.hydrateInBackground(); // Promote A, making B the oldest snapshot.
    resumeB();
    assert.match((await rewriting).dax, /dt"2025/);
    assert.equal(stale.calls.length, 4);
    assert.equal(fresh.calls.length, 4);
  } finally {
    resumeA();
    resumeB();
    await Promise.all([pinned, rewriting]);
  }
});

test("a stalled rewrite joins a peer's replacement flight immediately after invalidation", async t => {
  const provider = new SharedSchemaProvider();
  const gate = Promise.withResolvers();
  const stale = connector("stale", { wait: () => gate.promise }), fresh = connector("fresh", { type: "Date" });
  const errors = [];
  const chart = client(t, provider, scope, stale, { timeoutMs: 10000, onSchemaError: error => errors.push(error) });
  const peer = client(t, provider, scope, fresh);
  await chart.preload();
  const rewriting = chart.rewrite(dax, request);
  try {
    await Promise.resolve();
    assert.equal(stale.calls.length, 4);
    provider.invalidate(scope);
    await peer.hydrateInBackground();
    const result = await Promise.race([rewriting, new Promise(resolve => setImmediate(resolve))]);
    assert.ok(result, "rewrite still waiting for the stale flight");
    assert.equal(result.status, "ok");
    assert.match(result.dax, /dt"2025-01-01T00:00:00"/);
    assert.equal(label(chart), "fresh");
    assert.equal(fresh.calls.length, 4);
    assert.equal(stale.calls.length, 4);
    assert.deepEqual(errors, []);
  } finally {
    gate.resolve();
    await rewriting;
  }
});

test("clearing stalled engine calls reports invalidation once without restarting the scope", async t => {
  const provider = new SharedSchemaProvider();
  const source = connector("stale", { wait: () => new Promise(() => {}) });
  const errors = [];
  const chart = client(t, provider, scope, source, { onSchemaError: error => errors.push(error) });
  await chart.preload();
  const waiting = Promise.all([chart.rewrite(dax, request), chart.analyzeQuery(dax)]);
  await Promise.resolve();
  provider.clear();
  const results = await Promise.race([waiting, new Promise(resolve => setImmediate(resolve))]);
  assert.equal(results?.[0].status, "degraded");
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /invalidated/);
  assert.equal(source.calls.length, 4);
  assert.equal(chart.exportSchemaJson(), null);
});

test("invalidate and clear discard pending generations without disturbing their replacements", async t => {
  for (const reset of [p => p.invalidate(scope), p => p.clear()]) {
    const provider = new SharedSchemaProvider();
    const gate = Promise.withResolvers();
    const stale = connector("stale", { wait: () => gate.promise }), fresh = connector("fresh");
    const errors = [];
    const options = { onSchemaError: error => errors.push(error) };
    const chart = client(t, provider, scope, stale, options), peer = client(t, provider, scope, fresh, options);
    const first = Promise.all([chart.hydrateInBackground(), peer.hydrateInBackground()]);
    await Promise.resolve();
    assert.equal(stale.calls.length, 4);
    reset(provider);
    await peer.hydrateInBackground();
    gate.resolve();
    await first;
    assert.deepEqual(errors, []);
    assert.equal(chart.exportSchemaJson(), null);
    assert.equal(label(peer), "fresh");
    await chart.hydrateInBackground();
    assert.equal(label(chart), "fresh");
    assert.equal(stale.calls.length, 4);
    assert.equal(fresh.calls.length, 4);
    provider.clear();
    assert.equal(chart.exportSchemaJson(), null);
    assert.equal(peer.exportSchemaJson(), null);
  }
});

test("invalidation refreshes explicit and implicit plans across clients without changing public handles", async t => {
  const provider = new SharedSchemaProvider();
  const text = connector("text"), date = connector("date", { type: "Date" });
  const chart = client(t, provider, scope, text), peer = client(t, provider, scope, date);
  const { handle } = await chart.prepare(dax);
  assert.doesNotMatch((await chart.rewrite(handle, request)).dax, /dt"/);
  assert.doesNotMatch((await peer.rewrite(dax, request)).dax, /dt"/);
  provider.invalidate(scope);
  assert.equal(chart.exportSchemaJson(), null);
  assert.equal(peer.exportSchemaJson(), null);
  assert.match((await peer.rewrite(dax, request)).dax, /dt"2025-01-01T00:00:00"/);
  assert.match((await chart.rewrite(handle, request)).dax, /dt"2025-01-01T00:00:00"/);
  assert.equal((await chart.prepare(dax)).handle, handle);
  assert.equal(text.calls.length, 4);
  assert.equal(date.calls.length, 4);
});

test("a denied or timed-out flight degrades both consumers and retries on next use", async t => {
  for (const timeout of [false, true]) {
    const provider = new SharedSchemaProvider();
    let unavailable = true;
    const source = connector("retry", { wait: () => {
      if (!unavailable) return;
      if (timeout) return new Promise(() => {});
      throw new Error("403");
    } });
    const errors = [];
    const options = { timeoutMs: 50, onSchemaError: error => errors.push(error) };
    const a = client(t, provider, scope, source, options), b = client(t, provider, scope, source, options);
    const [{ handle }, result] = await Promise.all([a.prepare(dax), b.rewrite(dax, request)]);
    assert.equal(result.status, "degraded");
    assert.ok(result.diagnostics.some(d => d.code === "DAXR3001_SCHEMA_UNAVAILABLE"));
    assert.equal(errors.length, 2);
    for (const error of errors) assert.match(error.message, timeout ? /timed out/ : /403/);
    assert.equal(source.calls.length, 4);
    unavailable = false;
    const retried = await Promise.all([a.rewrite(handle, request), b.rewrite(dax, request)]);
    for (const rewrite of retried) assert.equal(rewrite.status, "ok");
    assert.equal(source.calls.length, 8);
    assert.equal(label(a), "retry");
    assert.equal(label(b), "retry");
  }
});

test("LRU promotes hot scopes, bounds snapshots and rejects ambiguous configuration", async t => {
  for (const capacity of [0, -1, 1.5, Infinity]) assert.throws(() => new SharedSchemaProvider(capacity), /positive integer/);
  const provider = new SharedSchemaProvider(2);
  assert.throws(() => new DaxClient({ sharedSchema: { provider, scope: " " } }), /scope/);
  const source = connector("Lru");
  const [a, b, c] = ["A", "B", "C"].map(key => client(t, provider, key, source));
  await a.hydrateInBackground();
  assert.throws(() => DaxClient.fromCachedSchema(a.exportSchemaJson(), { sharedSchema: { provider, scope } }), /either/);
  await b.hydrateInBackground();
  await a.rewrite(dax, request);
  await c.hydrateInBackground();
  await client(t, provider, "A", source).hydrateInBackground();
  assert.equal(source.calls.length, 12);
  await client(t, provider, "B", source).hydrateInBackground();
  assert.equal(source.calls.length, 16);
});
