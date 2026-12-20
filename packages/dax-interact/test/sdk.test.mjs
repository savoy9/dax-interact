import test from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { compileDaxFilters, resolveInteractionConfiguration } from "@microsoft/fabric-interaction-manager";
import { DaxClient, defineInteractiveQuery, fromCachedSchema, fromFabric, checkQueries } from "dax-interact";
import { checkFiles } from "dax-interact/build";
import { queries, fields, set, account, source, request, schema, read, path } from "./fixtures.mjs";

const kpi = 'EVALUATE ROW("Sales", [Net sales EUR])';
const parameterized = defineInteractiveQuery({
  dax: `EVALUATE CALCULATETABLE(ROW("Sales", [Net sales EUR]), TREATAS(@Types, 'Account'[Account Type]))`,
  parameters: { Types: { kind: "filterValues", column: fields.type, default: ["Retail"], onEmpty: "useDefault" } },
});

test("cold bypass cannot touch WASM, even for build-expanded defaults", async () => {
  const seen = [];
  const client = new DaxClient({ runtimeUrl: "file:///missing.js", onMetrics: m => seen.push(m) });
  for (const dax of Object.values(queries)) {
    const result = await client.rewrite(dax, { filters: [], highlights: [] });
    assert.equal(result.dax, dax);
    assert.equal(result.metrics.wasmBootMs, 0);
    assert.equal(result.metrics.prepareMs, 0);
  }
  assert.equal((await client.rewrite({ ...parameterized, defaultDax: kpi })).dax, kpi);
  const annotated = `-- @dax-interact: filter-target\nEVALUATE ROW("Email", "a@b")`;
  assert.equal((await client.rewrite(annotated)).dax, annotated);
  assert.equal(seen.length, 8);
});

test("SpaceParts: Fabric filter, paired highlights, handle reuse, disposal and telemetry", async () => {
  const observed = [];
  const client = new DaxClient({ schema, onMetrics: m => observed.push(m) });
  const configuration = resolveInteractionConfiguration({
    semanticModelId: "demo", fields, components: { slicer: { kind: "slicer" } },
  });
  const state = { revision: 1, filters: [account] };
  assert.ok(compileDaxFilters(configuration, state).baseline.length);
  const highlight = fromFabric(fields, { revision: 2, filters: [], highlight: account });
  const checks = await checkQueries(queries, client);
  assert.equal(checks.length, 6);
  for (const { path, analysis } of checks) {
    assert.equal(analysis.tier, "Canonical");
    const dax = queries[path];
    const { handle } = await client.prepare(dax);
    assert.equal((await client.prepare(dax)).handle, handle);
    const filtered = await client.rewrite(dax, request);
    assert.equal(filtered.status, "ok", JSON.stringify(filtered.diagnostics));
    assert.match(filtered.dax, /KEEPFILTERS\(/);
    assert.match(filtered.dax, /TREATAS\(\{ "Key Account" \}, 'Account'\[Account Type\]/);
    assert.equal(filtered.metrics.prepareMs, 0);
    const paired = await client.rewrite(handle, { ...highlight, highlightMode: "singleQuery" });
    assert.match(paired.dax, /"__hl_Sales"/);
    assert.equal(paired.highlightDax, undefined);
    assert.equal(client.release(handle), true);
    assert.equal(client.release(handle), false);
    await assert.rejects(client.rewrite(handle), /released/);
  }
  assert.equal(observed.length, 24);
  for (const m of observed) {
    assert.deepEqual(Object.keys(m), ["wasmBootMs", "schemaWaitMs", "prepareMs", "rewriteMs", "totalMs"]);
    assert.ok(Object.values(m).every(n => n >= 0));
  }
  client.dispose();
  await assert.rejects(client.prepare(kpi), /disposed/);
});

test("Fabric preserves identity keys, tuple order, AND/OR, exclusions, blank, range, dates and ranking scope", async () => {
  const client = new DaxClient({ schema });
  async function emit(contribution, catalog = fields) {
    const result = await client.rewrite(kpi, fromFabric(catalog, { filters: [contribution], revision: 0 }));
    assert.equal(result.status, "ok", JSON.stringify(result.diagnostics));
    return result.dax;
  }
  const keyed = { ...fields, type: { ...fields.type, groupOnKeys: ["key"] } };
  assert.match(await emit(source(set("type", "A"), set("key", 5)), keyed), /TREATAS\(\{ 5 \}, 'Account'\[Key\]/);
  assert.match(await emit({ ...account, selections: [
    { predicates: [set("type", "A"), set("key", 1)] }, { predicates: [set("key", 2), set("type", "B")] },
  ] }), /\("A", 1\), \("B", 2\)/);
  assert.match(await emit(source({ ...set("type", null, "A"), excluded: true })), /EXCEPT.*BLANK\(\)/s);
  assert.match(await emit(source(set("type"))), /FALSE\(\)/);
  const range = { type: "range", fieldId: "key", min: { kind: "value", value: 2, inclusive: false } };
  const text = { type: "text", fieldId: "type", terms: ["A", "B"], operator: "contains", match: "all", caseSensitive: true, negated: true };
  const disjunction = await emit({ ...account, selections: [
    { predicates: [text, range] }, { predicates: [{ type: "blank", fieldId: "key", operator: "isBlank" }] },
  ] });
  assert.match(disjunction, /NOT\(NOT\(ISBLANK.*CONTAINSSTRINGEXACT.*&&.*CONTAINSSTRINGEXACT.*> 2.*\|\|.*ISBLANK/s);
  assert.match(await emit(source({ type: "datePart", fieldId: "month", part: "semester", values: [1, 2] })), /INT\(\(MONTH.*IN \{ 1, 2 \}/s);
  assert.match(await emit(source(set("month", "2025-05-01T00:00:00.123"))), /dt"2025-05-01T00:00:00.123"/);
  const rank = { type: "topN", fieldId: "key", count: 3, direction: "bottom", orderByFieldId: "sales" };
  assert.match(await emit({ ...source(rank), incomingFilters: [account] }), /TOPN\(3.*Net sales EUR\]\), ASC, 'Account'\[Key\], ASC.*Key Account.*REMOVEFILTERS/s);
  assert.match(await emit(source({ ...rank, orderByFieldId: "key", aggregation: "sum" })), /CALCULATE\(SUM\('Account'\[Key\]\)\)/);
  client.dispose();
});

test("sort aligns TOPN and ORDER BY, refuses capped cursor and pages uncapped invoices", async () => {
  const client = new DaxClient({ schema });
  const dax = queries["invoice-lines.dax"];
  const sort = JSON.parse(read("sort.json"));
  const first = await client.rewrite(dax, sort);
  assert.match(first.dax, /TOPN\([\s\S]*\[Invoice line sales EUR\], DESC, 'Invoices'\[Ingestion Row Id\], ASC/);
  assert.match(first.dax, /ORDER BY \[Sales\] DESC, \[RowId\] ASC/);
  const page = stateHash => ({ ...sort, startAt: { stateHash, values: [50, 42] } });
  const capped = await client.rewrite(dax, page(first.stateHash));
  assert.ok(capped.diagnostics.some(d => d.code === "DAXR2032_CAPPED_CURSOR"));
  const uncapped = dax.replace(/TOPN\([\s\S]*?\n    \),/, "CALCULATETABLE('Invoices'),");
  const start = await client.rewrite(uncapped, sort);
  assert.match((await client.rewrite(uncapped, page(start.stateHash))).dax, /START AT 50, 42/);
  client.dispose();
});

test("defaults are replaceable, empty input restores defaults or elides the filter", async () => {
  const client = new DaxClient({ schema });
  assert.match((await client.rewrite(parameterized)).dax, /"Retail"/);
  const result = await client.rewrite(parameterized, fromFabric(fields, account.selections[0]));
  assert.match(result.dax, /"Key Account"/);
  assert.doesNotMatch(result.dax, /Retail/);
  assert.match((await client.rewrite(parameterized, { parameters: { Types: [] } })).dax, /"Retail"/);
  const empty = await client.rewrite({ ...parameterized, parameters: { Types: { kind: "filterValues", column: fields.type, onEmpty: "elide" } } });
  assert.doesNotMatch(empty.dax, /TREATAS|@Types/);
  const slots = defineInteractiveQuery({
    dax: 'EVALUATE CALCULATETABLE(ROW("Count", @Count), @Types, @Remaining)',
    parameters: {
      Count: { kind: "scalar", default: 5 },
      Types: { kind: "filterTable", column: fields.type },
      Remaining: { kind: "filterSlot" },
    },
  });
  const combined = await client.rewrite(slots, { parameters: { Count: 7 },
    filters: [...request.filters, { kind: "range", column: fields.key, lower: 2 }] });
  assert.match(combined.dax, /"Count", 7.*Key Account.*\[Key\] >= 2/s);
  client.dispose();
});

test("early interactions await four background views; a cache needs no connector", async () => {
  const calls = [];
  const client = new DaxClient({ executeQuery: async dax => {
    calls.push(dax);
    await new Promise(resolve => setTimeout(resolve, 15));
    const rows = schema[dax.split(".")[2].slice(0, -2).toLowerCase()];
    const names = [...new Set(rows.flatMap(Object.keys))];
    return { table: { columns: names.map(name => ({ name: `[${name}]` })), rows: rows.map(row => names.map(name => row[name])) } };
  } });
  const { handle } = await client.prepare(kpi);
  const hydration = client.hydrateInBackground();
  assert.equal(client.hydrateInBackground(), hydration);
  const result = await client.rewrite(handle, request);
  assert.equal(calls.length, 4);
  assert.ok(result.metrics.schemaWaitMs > 0);
  assert.equal((await client.prepare(kpi)).handle, handle);
  assert.equal(result.status, "ok", JSON.stringify(result.diagnostics));
  const cached = fromCachedSchema(client.exportSchemaJson());
  await cached.hydrateInBackground();
  assert.equal((await cached.rewrite(kpi, request)).metrics.schemaWaitMs, 0);
  assert.deepEqual(JSON.parse(cached.exportSchemaJson()), JSON.parse(client.exportSchemaJson()));
  cached.dispose();
  client.dispose();
});

test("unauthorized and stalled views degrade to syntax-only rewrites", async () => {
  for (const executeQuery of [async () => { throw new Error("403"); }, () => new Promise(() => {})]) {
    const client = new DaxClient({ executeQuery, timeoutMs: 10 });
    void client.hydrateInBackground();
    const result = await client.rewrite(parameterized, request);
    assert.equal(result.status, "degraded");
    assert.match(result.dax, /"Key Account"/);
    assert.ok(result.diagnostics.some(d => d.code === "DAXR3001_SCHEMA_UNAVAILABLE"));
    client.dispose();
  }
});

test("build checks support strict warnings and CLI parity", async () => {
  const files = [path("04-round-2.dax")];
  const options = { schema: path("schema.json") };
  const results = await checkFiles(files, options);
  assert.equal(results[0].analysis.tier, "Canonical");
  await assert.rejects(checkFiles(files, { strict: true }), /DAXR3001/);
  const cli = fileURLToPath(new URL(`../../../src/DaxInteract.Cli/bin/Release/net9.0/dax-interact${process.platform === "win32" ? ".exe" : ""}`, import.meta.url));
  if (existsSync(cli)) assert.deepEqual(await checkFiles(files, { ...options, cli }), results);
});

test("one-shot bridge agrees with prepared output and release invalidates the Core handle", async () => {
  const { dotnet } = await import("dax-interact/_framework/dotnet.js");
  const runtime = await dotnet.create();
  const bridge = (await runtime.getAssemblyExports("DaxInteract.Wasm.dll")).DaxInteract.Wasm.Bridge;
  const json = JSON.stringify(request), metadata = JSON.stringify(schema);
  const { handle } = JSON.parse(bridge.PrepareQuery(kpi, null, metadata));
  const oneShot = JSON.parse(bridge.Rewrite(kpi, json, metadata));
  assert.equal(oneShot.status, "ok");
  assert.equal(JSON.parse(bridge.RewritePrepared(handle, json)).dax, oneShot.dax);
  assert.ok(bridge.ReleaseQuery(handle));
  assert.equal(JSON.parse(bridge.RewritePrepared(handle, json)).diagnostics[0].code, "DAXR1003_HANDLE");
});
