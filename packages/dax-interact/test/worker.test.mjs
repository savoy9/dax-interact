import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { Worker as Thread } from "node:worker_threads";
import { DaxClient, DaxInputError } from "../dist/runtime.js";
import { DaxWorkerClient } from "dax-interact/worker";

const fixture = name => readFileSync(new URL(`../../../tests/DaxInteract.Tests/Fixtures/${name}`, import.meta.url), "utf8");
const options = {
  workerUrl: new URL("../dist/worker-entry.js", import.meta.url),
  runtimeUrl: new URL("../dist/_framework/dotnet.js", import.meta.url).href,
  schema: JSON.parse(fixture("schema.json")),
};
const request = JSON.parse(fixture("request.json"));

function useWorker(t, Worker) {
  const previous = globalThis.Worker;
  globalThis.Worker = Worker;
  t.after(() => {
    if (previous) globalThis.Worker = previous;
    else delete globalThis.Worker;
  });
}

test("worker entry matches prepared WASM rewrites, refusals and preparation errors", async t => {
  useWorker(t, class extends Thread {
    constructor(url) {
      super(new URL("./worker-host.mjs", import.meta.url), { workerData: url.href });
      this.on("message", data => this.onmessage({ data }));
      this.on("error", error => this.onerror(error));
    }
  });
  const main = new DaxClient(options);
  const worker = new DaxWorkerClient(options);
  t.after(() => { main.dispose(); worker.dispose(); });
  const invalid = new DaxWorkerClient({ ...options, schema: { tables: [null] } });
  t.after(() => invalid.dispose());
  await Promise.all([invalid.preload(), invalid.prepare("EVALUATE {1}")].map(p =>
    assert.rejects(p, error => error instanceof DaxInputError &&
      error.result.diagnostics[0].code === "DAXR1004_INVALID_REQUEST")));
  await Promise.all([main.preload(), worker.preload()]);
  const sort = JSON.parse(fixture("sort.json"));
  const dax = fixture("invoice-lines.dax");
  const [local, remote] = await Promise.all([main.prepare(dax), worker.prepare(dax)]);
  assert.deepEqual(remote.analysis, local.analysis);
  const first = await main.rewrite(local.handle, sort);
  assert.ok(first.stateHash);
  const dual = { highlights: request.filters, highlightMode: "dualQuery" };
  const inputs = [request, dual, { ...dual, explain: true }, sort,
    { ...sort, startAt: { stateHash: first.stateHash, values: [50, 42] } }];
  const results = await Promise.all(inputs.map(input => worker.rewrite(remote.handle, input)));
  for (const [i, input] of inputs.entries()) {
    const { metrics: localTiming, ...expected } = await main.rewrite(local.handle, input);
    const { metrics: remoteTiming, ...actual } = results[i];
    assert.deepEqual(actual, expected);
  }
  assert.ok(results[1].highlightDax);
  assert.ok(results[2].explanation.decisions.length > 0);
  assert.equal(results[3].explanation, undefined);
  assert.equal(results.at(-1).status, "refused");
  await assert.rejects(worker.prepare({ dax, parameters: { N: { kind: "scalar", default: NaN } } }),
    error => error instanceof DaxInputError && error.result.diagnostics[0].code === "DAXR1004_INVALID_REQUEST");
  const preparing = worker.prepare({ dax });
  const releasing = worker.release(remote.handle);
  const repeated = await preparing;
  assert.equal(repeated.handle.id, remote.handle.id);
  assert.equal(await releasing, true);
  await assert.rejects(worker.rewrite(repeated.handle), /released/);
  assert.equal(await worker.release(remote.handle), false);
  await assert.rejects(worker.rewrite(remote.handle), /released/);
});

function controlled(t) {
  const workers = [];
  useWorker(t, class {
    messages = [];
    constructor(url, config) {
      assert.equal(url, options.workerUrl);
      assert.deepEqual(config, { type: "module" });
      workers.push(this);
    }
    postMessage(message) { this.messages.push(structuredClone(message)); }
    reply(value) {
      const { id, command } = this.messages.at(-1);
      this.onmessage({ data: { id, reply: { kind: command.kind, value } } });
    }
    terminate() { this.terminated = true; }
  });
  return workers;
}

test("prepare snapshots its query before implicit preload completes", async t => {
  const workers = controlled(t);
  const client = new DaxWorkerClient(options);
  t.after(() => client.dispose());
  const query = { dax: "EVALUATE {1}" };
  const preparing = client.prepare(query);
  query.dax = "EVALUATE {2}";
  const [worker] = workers;
  assert.deepEqual(worker.messages.map(m => m.command.kind), ["preload"]);
  worker.reply();
  await client.preload();
  worker.reply({ handle: 1 });
  assert.equal((await preparing).handle.id, 1);
  assert.deepEqual(worker.messages[1].command, { kind: "prepare", query: { dax: "EVALUATE {1}" } });
});

test("one schema, runtime-local handles and latest-only rewrites per visual", async t => {
  const workers = controlled(t);
  const client = new DaxWorkerClient({ ...options, executeQuery() {}, credential: "host-only" });
  const other = new DaxWorkerClient(options);
  t.after(() => { client.dispose(); other.dispose(); });
  const boot = client.preload();
  assert.equal(client.preload(), boot);
  assert.equal(workers.length, 1);
  const [worker] = workers;
  assert.deepEqual(worker.messages[0].command, { kind: "preload", runtimeUrl: options.runtimeUrl, schema: options.schema });
  worker.reply();
  await boot;
  const preparing = client.prepare("EVALUATE {1}");
  await Promise.resolve();
  worker.reply({ handle: 1 });
  const { handle } = await preparing;
  await assert.rejects(other.rewrite(handle), /different runtime/);
  await assert.rejects(other.release(handle), /different runtime/);
  await assert.rejects(client.rewrite(1), /different runtime/);
  const stale = client.rewrite(handle, request, "a");
  const selection = {};
  const unrelated = client.rewrite(handle, selection, "b");
  selection.filters = request.filters;
  const dropped = client.rewrite(handle, {}, "a");
  const latest = client.rewrite(handle, request, "a");
  await Promise.all([stale, dropped].map(p => assert.rejects(p, { name: "AbortError" })));
  assert.equal(worker.messages.length, 3);
  worker.reply({ dax: "stale" });
  worker.reply({ dax: "b" });
  worker.reply({ dax: "latest" });
  assert.deepEqual(await Promise.all([unrelated, latest]), [{ dax: "b" }, { dax: "latest" }]);
  assert.deepEqual(worker.messages.slice(2).map(m => m.command),
    [request, {}, request].map(request => ({ kind: "rewrite", handle: 1, request })));
  assert.equal(workers.length, 1);
});

test("initialization failure, crash and disposal settle pending calls and close the client", async t => {
  const workers = controlled(t);
  const failed = new DaxWorkerClient(options);
  const waiting = [failed.preload(), failed.prepare("query")];
  workers[0].onmessage({ data: { id: 1, reply: { kind: "error", message: "boot failed" } } });
  await Promise.all(waiting.map(p => assert.rejects(p, /boot failed/)));
  assert.equal(workers[0].messages.length, 1);
  assert.ok(workers[0].terminated);
  const uncloneable = new DaxWorkerClient({ ...options, schema: { invalid() {} } });
  await assert.rejects(uncloneable.prepare("query"), { name: "DataCloneError" });
  assert.equal(workers.at(-1).messages.length, 0);
  assert.ok(workers.at(-1).terminated);
  const silent = new DaxWorkerClient({ ...options, responseTimeoutMs: 10 });
  await assert.rejects(silent.prepare("query"), /preload timed out/);
  assert.ok(workers.at(-1).terminated);
  for (const crash of [true, false]) {
    const client = new DaxWorkerClient(options);
    const boot = client.preload();
    const worker = workers.at(-1);
    worker.reply();
    await boot;
    const pending = [client.prepare("one"), client.prepare("two")];
    await Promise.resolve();
    if (crash) worker.onerror({ message: "crash" });
    else client.dispose();
    const reason = crash ? /crash/ : /disposed/;
    await Promise.all([...pending, client.preload()].map(p => assert.rejects(p, reason)));
    client.dispose();
    assert.ok(worker.terminated);
  }
});
