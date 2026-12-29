import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, unlinkSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runInNewContext } from "node:vm";
import { compileDaxFilters, resolveInteractionConfiguration } from "@microsoft/fabric-interaction-manager";
import { DaxClient, defineInteractiveQuery, fromCachedSchema, fromFabric, checkQueries, suggestBindings } from "dax-interact";
import { checkFiles, daxPlugin } from "dax-interact/build";
import { createEngine } from "../dist/engine.js";
import { queries, fields, set, account, source, request, schema, read, path } from "./fixtures.mjs";

const kpi = 'EVALUATE ROW("Sales", [Net sales EUR])';
test("target routing survives SDK projection, prepared caching and clears without bypass", async t => {
  const events = [];
  const client = new DaxClient({ onInspect: event => events.push(event) });
  t.after(() => client.dispose());
  const dax = read("countries.dax.txt");
  const config = { targets: { map: [{ discriminators: { __slot: "map" } }] } };
  const targeted = { targets: { map: request } };
  const prepared = await client.prepare({ dax, ...config });
  t.after(() => prepared.release());
  config.targets.map[0].discriminators.__slot = "wrong";
  const result = await prepared.rewrite(targeted);
  assert.equal(result.appliedStrategy.injectedSites, 2);
  assert.equal(events.at(-1).query.targets.map[0].discriminators.__slot, "map");
  assert.deepEqual(events.at(-1).request.targets.map.filters, request.filters);
  assert.equal((await prepared.rewrite()).dax, dax);
  config.targets.map[0].discriminators.__slot = "map";
  assert.equal((await client.rewrite(dax, { config, ...targeted })).dax, result.dax);
  const otherRealm = runInNewContext("JSON.parse(input)", { input: JSON.stringify(targeted) });
  assert.equal((await prepared.rewrite(otherRealm)).dax, result.dax);
  for (const invalid of [
    { config, targets: new Map([["map", request]]) },
    { config, targets: Object.create(Object.assign(Object.create(null), targeted.targets)) },
    { config, targets: Object.create(Object.defineProperty(Object.create(null), "map", { value: request })) },
    { config, targets: Object.defineProperty({}, "map", { value: request }) },
    { config, targets: { map: new Map([["filters", request.filters]]) } },
    { config: { targets: new Map(Object.entries(config.targets)) } },
    targeted, { config, targets: { unknown: {} } }, { config, targets: { map: { filter: request.filters } } },
    { config, targets: { map: { filters: null } } }, { config, targets: { map: { highlights: request.filters, highlightOutputs: [] } } },
    { config: { targets: { map: [{ tableVar: "Missing" }] } } },
    { config: { targets: { map: [{ discriminators: { __slot: "map", __part: undefined } }] } } },
  ]) {
    const rejected = await client.rewrite({ dax, defaultDax: "EVALUATE {1}" }, invalid);
    assert.equal(rejected.status, "refused", JSON.stringify(rejected));
    assert.equal(rejected.dax, undefined);
    assert.equal(rejected.highlightDax, undefined);
  }
  await assert.rejects(client.buildSlicerQuery({ field: fields.type }, targeted), /global filters only/);
});

test("slicer options preserve a Fabric match-none filter and reject invalid cursors", async () => {
  const client = new DaxClient({ schema });
  const unhydrated = new DaxClient();
  const options = { field: fields.type, key: fields.key, pageSize: 2 };
  try {
    await assert.rejects(unhydrated.buildSlicerQuery(options), /DAXR3001_SCHEMA_UNAVAILABLE: .*require a model schema/);
    const empty = fromFabric(fields, { predicates: [set("month")] });
    const page = await client.buildSlicerQuery(options, empty);
    assert.match(page.dax, /TOPN\(2, CALCULATETABLE\(.+KEEPFILTERS\(FILTER\(ALL\('Trend Date'\[Month Start\]\), \(\(FALSE\(\)\)\)\)\)/);
    assert.deepEqual(page.cursorFields.map(f => f.column), ["Account Type", "Key"]);
    const after = { stateHash: page.stateHash, values: ["Retail", 42] };
    await assert.rejects(client.buildSlicerQuery({ ...options, after }), /DAXR2031_CURSOR/);
    await assert.rejects(client.buildSlicerQuery({ ...options, after: { ...after, values: ["Retail"] } }, empty), /DAXR2031_CURSOR/);
    await assert.rejects(client.buildSlicerQuery({ ...options, after: { ...after, values: ["Retail", NaN] } }, empty), /finite number/);
    await assert.rejects(client.buildSlicerQuery({ ...options, after: { ...after, values: [, 42] } }, empty), /explicit null/);
    for (const key of [Number.MAX_SAFE_INTEGER + 1, Number.MIN_SAFE_INTEGER - 1]) {
      await assert.rejects(client.buildSlicerQuery({ ...options, after: { ...after, values: ["Retail", key] } }, empty), /safe integer/);
    }
    const boundary = await client.buildSlicerQuery({ ...options, after: { ...after, values: ["Retail", Number.MAX_SAFE_INTEGER] } }, empty);
    assert.match(boundary.dax, /'Account'\[Key\] > 9007199254740991/);
    const next = await client.buildSlicerQuery({ ...options, after }, empty);
    assert.match(next.dax, /'Account'\[Key\] > 42/);
  } finally { client.dispose(); unhydrated.dispose(); }
});

test("slicer cursors reject lossy Currency values in sort, display and key order", async () => {
  const table = "Prices";
  const client = new DaxClient({ schema: { tables: [{ name: table }], measures: [], relationships: [],
    columns: [
      { table, name: "Sort", dataType: "Currency" },
      { table, name: "Display", dataType: "Currency", sortByColumn: "Sort" },
      { table, name: "Key", dataType: "Currency" },
      { table, name: "Other", dataType: "Double" },
    ] } });
  try {
    const options = { field: { table, column: "Display" }, key: { table, column: "Key" } };
    const { stateHash } = await client.buildSlicerQuery(options);
    const seek = values => client.buildSlicerQuery({ ...options, after: { stateHash, values } });
    const boundary = await seek([null, 900719925474.0991, -900719925474.0991]);
    assert.match(boundary.dax, /'Prices'\[Display\] > 900719925474\.0991/);
    assert.match(boundary.dax, /'Prices'\[Key\] > -900719925474\.0991/);
    for (const values of [[900719925474.0992, 1, 2], [1, 900719925474.0993, 2], [1, 2, -900719925474.0992],
      [1, 2, 900719925475], [1, 2, 549755813888.0003]]) {
      await assert.rejects(seek(values), /DAXR2031_CURSOR: .*Currency/);
    }
    const field = { table, column: "Other" };
    const first = await client.buildSlicerQuery({ field });
    const next = await client.buildSlicerQuery({ field, after: { stateHash: first.stateHash, values: [900719925474.0992] } });
    assert.match(next.dax, /'Prices'\[Other\] > 900719925474\.0992/);
  } finally { client.dispose(); }
});

const parameterized = defineInteractiveQuery({
  dax: `EVALUATE CALCULATETABLE(ROW("Sales", [Net sales EUR]), TREATAS(@Types, 'Account'[Account Type]))`,
  parameters: { Types: { kind: "filterValues", column: fields.type, default: ["Retail"], onEmpty: "useDefault" } },
});

test("binding suggestions cross WASM without changing the template or registering a binding", async () => {
  const column = { table: "Item", column: "Color", dataType: "string" };
  const client = new DaxClient({ schema: { tables: [{ name: "Item" }],
    columns: [{ table: "Item", name: "Color", dataType: "string" }], measures: [], relationships: [] } });
  const dax = "EVALUATE TREATAS(@Colors, 'Item'[Color])";
  try {
    const { suggestions, diagnostics } = await suggestBindings(dax, client);
    assert.deepEqual(diagnostics, []);
    assert.equal(suggestions.length, 1);
    const [s] = suggestions;
    assert.equal(s.name, "Colors");
    assert.equal(s.evidence, "schemaConfirmed");
    assert.deepEqual(s.spans, [{ line: 1, col: 18, length: 7 }]);
    assert.deepEqual(s.binding, { kind: "filterValues", column });
    const request = { parameters: { Colors: ["red"] } };
    assert.equal((await client.rewrite(dax, request)).status, "refused");
    const approved = { dax, parameters: { [s.name]: s.binding } };
    assert.deepEqual(await client.suggestBindings(approved), { suggestions: [], diagnostics: [] });
    assert.equal((await client.rewrite(approved, request)).dax, `EVALUATE TREATAS({ "red" }, 'Item'[Color])`);
  } finally { client.dispose(); }
});

test("explanation is opt-in per call, including prepared rewrites and cold bypass", async () => {
  const client = new DaxClient({ schema });
  try {
    const bypass = await client.rewrite(kpi, { explain: true });
    assert.equal(bypass.dax, kpi);
    assert.equal(bypass.metrics.wasmBootMs, 0);
    assert.deepEqual(bypass.explanation.decisions, []);
    const prepared = await client.prepare(parameterized);
    const plain = await prepared.rewrite(request);
    const traced = await prepared.rewrite({ ...request, explain: true });
    assert.equal(traced.status, "ok");
    assert.equal("explanation" in plain, false);
    assert.equal(traced.dax, plain.dax);
    assert.equal(traced.stateHash, plain.stateHash);
    assert.deepEqual(traced.appliedStrategy, plain.appliedStrategy);
    assert.equal(traced.explanation.decisions[0].role, "filterValues");
    assert.doesNotMatch(JSON.stringify(traced.explanation), /Account|Types|Sales|Retail/i);
    assert.equal((await prepared.rewrite({ ...request, explain: false })).explanation, undefined);
  } finally { client.dispose(); }
});

test("inspection captures direct and prepared rewrites without changing caller explanations", async () => {
  const events = [], timings = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event), onMetrics: m => timings.push(m) });
  try {
    const dual = { highlights: request.filters, highlightOutputs: [{ name: "Sales" }], highlightMode: "dualQuery", explain: false };
    const result = await client.rewrite(kpi, dual);
    assert.equal("explanation" in result, false);
    assert.match(result.highlightDax, /Key Account/);
    const [event] = events;
    assert.deepEqual(event.query, { dax: kpi });
    assert.deepEqual(event.request, dual);
    assert.ok(event.result.explanation.decisions.some(d => d.output === "highlightDax"));
    assert.deepEqual(event.result, { ...result, explanation: event.result.explanation });
    assert.deepEqual(timings, [result.metrics]);

    const template = structuredClone(parameterized);
    const prepared = await client.prepare(template);
    template.dax = "changed";
    template.parameters.Types.default[0] = "changed";
    const plain = await prepared.rewrite(request);
    assert.equal("explanation" in plain, false);
    assert.deepEqual(events[1].query, parameterized);
    assert.deepEqual(events[1].request, request);
    assert.equal(events[1].result.explanation.decisions[0].role, "filterValues");
    const explained = await prepared.rewrite({ ...request, explain: true });
    assert.deepEqual(events[2].result, explained);
    assert.deepEqual(explained.explanation, events[1].result.explanation);
    assert.equal(events.length, 3);
    assert.equal(timings.length, 4);
  } finally { client.dispose(); }
});

test("inspection projects host objects and preserves direct request bindings", async () => {
  const events = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event) });
  try {
    const query = { dax: parameterized.dax, render() {} };
    const input = { ...request, config: { parameters: parameterized.parameters } };
    const result = await client.rewrite(query, new Proxy(input, {}));
    assert.equal(result.status, "ok");
    assert.deepEqual(events[0].query, { dax: query.dax });
    assert.deepEqual(events[0].request, input);
    assert.deepEqual(events[0].result.appliedStrategy.boundParameters, ["Types"]);
  } finally { client.dispose(); }
});

test("inspection reports cold bypass and defaultDax without loading WASM", async () => {
  const events = [];
  const client = new DaxClient({ onInspect: event => events.push(event) });
  client.preload = () => assert.fail("unexpected preload");
  try {
    const plain = await client.rewrite(kpi);
    const query = { ...parameterized, defaultDax: kpi };
    const expanded = await client.rewrite(query, new Proxy({ explain: true }, {}));
    assert.equal("explanation" in plain, false);
    assert.deepEqual(events[0].result.explanation.decisions, []);
    assert.deepEqual(events[1], { query, request: { explain: true }, result: expanded });
    assert.equal(expanded.dax, kpi);
    assert.equal(events.length, 2);
  } finally { client.dispose(); }
});

test("inspection distinguishes degraded rewrites, planner and SDK refusals, and thrown errors", async () => {
  const events = [];
  const client = new DaxClient({ onInspect: event => events.push(event) });
  try {
    const prepared = await client.prepare(kpi);
    const degraded = await prepared.rewrite(request);
    assert.equal(events[0].result.status, "degraded");
    assert.deepEqual(events[0].result.diagnostics, degraded.diagnostics);
    assert.ok(events[0].result.explanation.decisions.length);
    const refused = await client.rewrite(kpi, { parameters: { Unknown: 1 } });
    assert.equal(events[1].result.status, "refused");
    assert.equal("dax" in events[1].result, false);
    assert.ok(events[1].result.diagnostics.some(d => d.severity === "error" && d.fixHint));
    assert.ok(events[1].result.explanation);
    assert.equal("explanation" in refused, false);
    const invalid = await prepared.rewrite({ parameters: { Types: [NaN] } });
    assert.equal(invalid.status, "refused");
    assert.deepEqual(events[2].result, invalid);
    assert.ok(Number.isNaN(events[2].request.parameters.Types[0]));
    const badConfig = { config: { parameters: { Types: { kind: "scalar", default: NaN } } } };
    const rejected = await client.rewrite(parameterized.dax, badConfig);
    assert.equal(rejected.status, "refused");
    assert.deepEqual(events[3].request, badConfig);
    assert.deepEqual(events[3].result, rejected);
    await assert.rejects(client.rewrite(parameterized, { config: {} }), /before preparation/);
    prepared.release();
    await assert.rejects(prepared.rewrite(), /released/);
    assert.equal(events.length, 4);
  } finally { client.dispose(); }
});

test("inspection preserves non-finite values when a proxied request is refused", async () => {
  const events = [];
  const client = new DaxClient({ onInspect: event => events.push(event) });
  try {
    const prepared = await client.prepare(kpi);
    const input = { parameters: { Types: [NaN] } };
    const result = await prepared.rewrite(new Proxy(input, {}));
    assert.equal(result.status, "refused");
    assert.equal(events.length, 1);
    assert.deepEqual(events[0], { query: { dax: kpi }, request: input, result });
    input.parameters.Types[0] = 1;
    assert.ok(Number.isNaN(events[0].request.parameters.Types[0]));

    const binding = { kind: "scalar", default: Infinity };
    const config = { parameters: { Types: new Proxy({ ...binding, render() {} }, {}) } };
    const invalid = await client.rewrite(parameterized.dax, { config, explain: false, render() {} });
    assert.equal(invalid.status, "refused");
    assert.deepEqual(events[1].request, { config: { parameters: { Types: binding } }, explain: false });

    const rank = { kind: "topN", rankingFields: [fields.key], count: -Infinity, orderBy: "[Sales]" };
    const ranked = await prepared.rewrite({ filters: [new Proxy(rank, {})] });
    assert.equal(ranked.status, "refused");
    assert.deepEqual(events[2].request, { filters: [rank] });
  } finally { client.dispose(); }
});

test("inspection retains malformed requests that fail predicate projection", async () => {
  const events = [];
  const client = new DaxClient({ onInspect: event => events.push(event) });
  try {
    const input = { filters: [{ kind: "unknown" }] };
    const result = await client.rewrite(kpi, input);
    assert.equal(result.status, "refused");
    assert.deepEqual(events[0], { query: { dax: kpi }, request: input, result });
    const proxied = { filters: new Proxy([new Proxy({ kind: "unknown", render() {} }, {})], {}), render() {} };
    const refused = await client.rewrite(kpi, proxied);
    assert.equal(refused.status, "refused");
    assert.deepEqual(events[1], { query: { dax: kpi }, request: input, result: refused });

    const values = [NaN, undefined];
    await client.rewrite(kpi, { parameters: { Types: values } });
    assert.deepEqual(events[2].request.parameters.Types, values);
  } finally { client.dispose(); }
});

test("inspection captures the requested explanation before metrics observers run", async () => {
  const events = [];
  const input = { explain: true };
  const client = new DaxClient({ onInspect: event => events.push(event), onMetrics() { input.explain = !input.explain; } });
  try {
    const prepared = await client.prepare(kpi);
    input.explain = true;
    const traced = await prepared.rewrite(input);
    assert.ok(traced.explanation);
    assert.deepEqual(events[0].request, { explain: true });
    assert.equal(input.explain, false);
    const bypass = await client.rewrite(kpi, input);
    assert.equal("explanation" in bypass, false);
    assert.deepEqual(events[1].request, { explain: false });
  } finally { client.dispose(); }
});

test("inspection isolates nested mutations and observer failures without logging", async t => {
  const log = t.mock.method(console, "error", () => {});
  const query = structuredClone(parameterized), input = structuredClone(request);
  let calls = 0;
  const client = new DaxClient({ onInspect({ query, request, result }) {
    if (++calls === 2) return Promise.reject(new Error("private async failure"));
    query.parameters.Types.default[0] = "changed";
    request.filters[0].values[0] = "changed";
    result.appliedStrategy.boundParameters.length = 0;
    result.metrics.totalMs = -1;
    result.diagnostics[0].fixHint = "changed";
    result.explanation.decisions.length = 0;
    throw new Error("private observer failure");
  } });
  try {
    const result = await client.rewrite(query, { ...input, explain: true });
    assert.deepEqual(query, parameterized);
    assert.deepEqual(input, request);
    assert.deepEqual(result.appliedStrategy.boundParameters, ["Types"]);
    assert.ok(result.metrics.totalMs >= 0);
    assert.notEqual(result.diagnostics[0].fixHint, "changed");
    assert.ok(result.explanation.decisions.length);
    assert.equal((await client.rewrite(kpi)).dax, kpi);
    assert.equal(calls, 2);
    assert.equal(log.mock.callCount(), 0);
  } finally { client.dispose(); }
});

test("without inspection the client neither snapshots inputs nor requests planner decisions", async t => {
  const client = new DaxClient({ schema, onMetrics: () => {} });
  try {
    const prepared = await client.prepare(kpi);
    const clone = t.mock.method(globalThis, "structuredClone");
    const rewrite = t.mock.method(client.bridge, "rewritePrepared");
    await client.rewrite(kpi);
    await client.rewrite(kpi, request);
    await prepared.rewrite(request);
    assert.equal(clone.mock.callCount(), 0);
    assert.deepEqual(rewrite.mock.calls.map(call => JSON.parse(call.arguments[1])), [request, request]);
  } finally { client.dispose(); }
});

test("cold bypass cannot touch WASM, even for build-expanded defaults", async () => {
  const seen = [];
  const client = new DaxClient({ onMetrics: m => seen.push(m) });
  client.preload = () => assert.fail("unexpected preload");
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
    const prepared = await client.prepare(dax);
    assert.equal((await client.prepare(dax)).metrics.prepareMs, 0);
    const filtered = await client.rewrite(dax, request);
    assert.equal(filtered.status, "ok", JSON.stringify(filtered.diagnostics));
    assert.match(filtered.dax, /KEEPFILTERS\(/);
    assert.match(filtered.dax, /TREATAS\(\{ "Key Account" \}, 'Account'\[Account Type\]/);
    assert.equal(filtered.metrics.prepareMs, 0);
    const paired = await prepared.rewrite({ ...highlight, highlightOutputs: [{ name: "Sales" }], highlightMode: "singleQuery" });
    assert.match(paired.dax, /"__hl_Sales"/);
    assert.equal(paired.highlightDax, undefined);
    assert.equal(prepared.release(), true);
    assert.equal(prepared.release(), false);
    await assert.rejects(prepared.rewrite(), /released/);
  }
  assert.equal(observed.length, 24);
  for (const m of observed) {
    assert.deepEqual(Object.keys(m), ["wasmBootMs", "schemaWaitMs", "prepareMs", "rewriteMs", "totalMs"]);
    assert.ok(Object.values(m).every(n => n >= 0));
  }
  client.dispose();
  await assert.rejects(client.prepare(kpi), /disposed/);
});

const dateModel = {
  tables: [{ name: "T" }], measures: [], relationships: [],
  columns: ["D", "K", "X"].map((name, i) => ({ table: "T", name, dataType: ["Date", "String", "Double"][i] })),
};
const sinceJanuary = { kind: "range", column: { table: "T", column: "D", dataType: "Date" }, lower: "2024-01-01" };

test("GROUPBY filters the summary variable before CURRENTGROUP consumes its alias", async () => {
  const dax = `DEFINE
  VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], "V", SUM('T'[X]))
EVALUATE
  GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))`;
  for (const schema of [undefined, dateModel]) {
    const client = new DaxClient({ schema });
    try {
      const analysis = await client.analyzeQuery(dax);
      assert.equal(analysis.tier, "Canonical");
      assert.equal(analysis.capabilities.crossFilter, true);
      const rewritten = await client.rewrite(dax, { filters: [sinceJanuary] });
      assert.equal(rewritten.status, schema ? "ok" : "degraded");
      assert.ok(rewritten.dax.includes(`'T'[D] >= dt"2024-01-01T00:00:00"`));
      assert.ok(rewritten.dax.endsWith(`VAR G = SUMMARIZECOLUMNS('T'[D], 'T'[K], KEEPFILTERS(__ix_f1), "V", SUM('T'[X]))
EVALUATE
  GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))`));
    } finally { client.dispose(); }
  }
});

test("prepared GROUPBY narrows the inner summary without enabling paired highlights", async () => {
  const model = { ...dateModel, columns: [...dateModel.columns, { table: "T", name: "Flag", dataType: "String" }] };
  const summary = `SUMMARIZECOLUMNS('T'[D], 'T'[K], "V", SUM('T'[X]))`;
  const key = { kind: "set", column: { table: "T", column: "K" }, values: ["x"] };
  for (const schema of [model, undefined]) {
    const client = new DaxClient({ schema });
    try {
      for (const input of [summary, `CALCULATETABLE(${summary}, 'T'[Flag] = "keep")`]) {
        const dax = `DEFINE VAR G = ${input}\nEVALUATE GROUPBY(G, 'T'[D], "N", SUMX(CURRENTGROUP(), IF([V] > 0, 1, 0)))`;
        const analysis = await client.analyzeQuery(dax);
        assert.equal(analysis.tier, "Canonical");
        assert.equal(analysis.capabilities.crossFilter, true);
        assert.equal(analysis.capabilities.singleQueryHighlight, false);
        const prepared = await client.prepare(dax);
        for (const [filter, value] of [[key, `TREATAS({ "x" }, 'T'[K])`], [sinceJanuary, "__ix_f1"]]) {
          const result = await prepared.rewrite({ filters: [filter] });
          assert.equal(result.status, schema ? "ok" : "degraded", JSON.stringify(result.diagnostics));
          assert.ok(result.dax.endsWith(dax.slice(7).replace(`"V",`, `KEEPFILTERS(${value}), "V",`)), result.dax);
        }
        const highlight = { highlights: [key], highlightOutputs: [{ name: "N" }] };
        const paired = await prepared.rewrite({ ...highlight, highlightMode: "singleQuery" });
        assert.ok(!paired.dax && paired.diagnostics.some(d => d.code === "DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT"));
        const dual = await prepared.rewrite({ ...highlight, highlightMode: "dualQuery" });
        assert.equal(dual.dax, dax);
        assert.ok(dual.highlightDax.endsWith(dax.slice(7).replace(`"V",`, `KEEPFILTERS(__ix_hl1), "V",`)));
        prepared.release();
      }
    } finally { client.dispose(); }
  }
});

test("FILTER preserves the result alias and intersects ALL keys before SELECTCOLUMNS", async () => {
  const result = `EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], "V", SUM('T'[X])), 'T'[K]="x"), NOT ISBLANK([V]))`;
  const projection = `EVALUATE SELECTCOLUMNS(FILTER(ALL('T'[D]), 'T'[D] <= TODAY()), "Day", 'T'[D])`;
  for (const schema of [undefined, dateModel]) {
    const client = new DaxClient({ schema });
    try {
      for (const dax of [result, projection]) {
        assert.equal((await client.analyzeQuery(dax)).tier, "Canonical");
        const rewritten = await client.rewrite(dax, { filters: [sinceJanuary] });
        assert.equal(rewritten.status, schema ? "ok" : "degraded");
        assert.ok(rewritten.dax.includes(`'T'[D] >= dt"2024-01-01T00:00:00"`));
        assert.ok(rewritten.dax.endsWith(dax === result
          ? `EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS('T'[D], KEEPFILTERS(__ix_f1), "V", SUM('T'[X])), 'T'[K]="x", KEEPFILTERS(__ix_f1)), NOT ISBLANK([V]))`
          : `EVALUATE SELECTCOLUMNS(FILTER(INTERSECT(ALL('T'[D]), __ix_f1), 'T'[D] <= TODAY()), "Day", 'T'[D])`));
      }
    } finally { client.dispose(); }
  }
});

test("prepared date windows intersect keys before projection and preserve rolling context", async () => {
  const day = { table: "Calendar", column: "Day", dataType: "Date" };
  const model = {
    tables: [{ name: "Calendar" }], relationships: [],
    columns: [{ table: "Calendar", name: "Day", dataType: "Date" }, { table: "Calendar", name: "Year", dataType: "Int64" }],
    measures: [{ table: "Calendar", name: "Amount" }],
  };
  const field = `'Calendar'[Day]`;
  const keys = bound => `SELECTCOLUMNS(FILTER(ALL(${field}), ${bound}), "AsOfDay", ${field})`;
  const window = keys(`${field} >= AnchorDay - 6 && ${field} <= AnchorDay`);
  const anchor = "DEFINE VAR AnchorDay = DATE(2024, 1, 31)";
  const rolling = `ADDCOLUMNS(DayKeys, "Rolling", VAR CurrentDay = [AsOfDay] RETURN CALCULATE([Amount], DATESINPERIOD(${field}, CurrentDay, -3, DAY)))`;
  const keyOnly = (projection, prefix = "") => [
    `${prefix}EVALUATE ${projection}`,
    `${prefix}EVALUATE ADDCOLUMNS(${projection}, "V", [Amount])`,
    "V",
  ];
  const selection = { kind: "range", column: day, lower: "2024-01-29", upper: "2024-02-02" };
  for (const schema of [model, undefined]) {
    const client = new DaxClient({ schema });
    try {
      for (const [dax, baseline = dax, name = "Rolling"] of [
        keyOnly(keys(`${field} <= TODAY()`)),
        keyOnly(keys(`${field} > dt"2024-01-24" && ${field} < dt"2024-02-01"`)),
        keyOnly(window, `${anchor}\n`),
        [`${anchor}\nVAR DayKeys = ${window}\nEVALUATE ${rolling}`],
        [`${anchor}\nVAR Bounded = FILTER(ALL(${field}), ${field} >= AnchorDay - 6 && ${field} <= AnchorDay)\nVAR DayKeys = SELECTCOLUMNS(Bounded, "AsOfDay", ${field})\nEVALUATE ${rolling}`],
      ]) {
        const prepared = await client.prepare(dax);
        const filtered = await prepared.rewrite({ filters: [selection] });
        const target = baseline === dax ? prepared : await client.prepare(baseline);
        const dual = await target.rewrite({ highlights: [selection], highlightOutputs: [{ name }], highlightMode: "dualQuery" });
        if (target !== prepared) target.release();
        assert.equal(filtered.status, schema ? "ok" : "degraded", JSON.stringify(filtered.diagnostics));
        assert.equal(dual.dax, baseline, JSON.stringify(dual.diagnostics));
        for (const [output, template] of [[filtered.dax, dax], [dual.highlightDax, baseline]]) {
          const variable = output.match(/VAR (__ix_\w+) = FILTER/)[1];
          assert.ok(output.includes(`${field} >= dt"2024-01-29T00:00:00" && ${field} <= dt"2024-02-02T00:00:00"`));
          assert.ok(output.endsWith(template.replace(/^DEFINE /, "").replace(`ALL(${field})`, `INTERSECT(ALL(${field}), ${variable})`)), output);
        }
        for (const filters of [[], [{ kind: "set", column: day, values: [] }]]) {
          assert.equal((await prepared.rewrite({ filters })).dax, dax);
        }
        const unrelated = await prepared.rewrite({ filters: [{ kind: "set", column: { table: "Calendar", column: "Year" }, values: [2024] }] });
        assert.ok(!unrelated.dax && unrelated.diagnostics.some(d => d.code === "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
        prepared.release();
      }
    } finally { client.dispose(); }
  }
});

test("prepared result FILTER keeps scoped calculations separate from the interaction", async () => {
  const model = {
    ...dateModel,
    columns: [...dateModel.columns, { table: "T", name: "Flag", dataType: "String" }],
    measures: [{ table: "T", name: "Amount" }],
  };
  const sum = `SUM('T'[X])`;
  const scoped = `CALCULATE([Amount], 'T'[Flag] = "a")`;
  const flags = `'T'[Flag] IN { "a", "b" }`;
  const select = column => ({ kind: "set", column: { table: "T", column }, values: [column === "K" ? "x" : "b"] });
  for (const schema of [undefined, model]) {
    const client = new DaxClient({ schema });
    try {
      for (const [extraKey, expression, outer] of [
        [false, sum, `'T'[K]="x"`], [true, sum, flags], [false, scoped, flags], [true, scoped, flags],
      ]) {
        const keys = extraKey ? `'T'[D], 'T'[K]` : `'T'[D]`;
        const dax = `EVALUATE FILTER(CALCULATETABLE(SUMMARIZECOLUMNS(${keys}, "V", ${expression}), ${outer}), NOT ISBLANK([V]))`;
        assert.equal((await client.analyzeQuery(dax)).tier, "Canonical");
        const prepared = await client.prepare(dax);
        const filtered = await prepared.rewrite({ filters: [sinceJanuary] });
        assert.equal(filtered.status, schema ? "ok" : "degraded", JSON.stringify(filtered.diagnostics));
        const dual = await prepared.rewrite({ highlights: [sinceJanuary], highlightOutputs: [{ name: "V" }], highlightMode: "dualQuery" });
        assert.equal(dual.dax, dax);
        for (const output of [filtered.dax, dual.highlightDax]) {
          assert.ok(output.includes(`'T'[D] >= dt"2024-01-01T00:00:00"`));
          const keep = output.match(/KEEPFILTERS\(__ix_\w+\)/g);
          assert.equal(keep.length, outer === flags ? 1 : 2);
          assert.ok(output.endsWith(dax.replace(keys, `${keys}, ${keep[0]}`)
            .replace(outer, outer === flags ? outer : `${outer}, ${keep[0]}`)));
        }
        if (expression === scoped) {
          const conflict = await prepared.rewrite({ filters: [select("Flag")] });
          assert.ok(!conflict.dax && !conflict.highlightDax);
          assert.ok(conflict.diagnostics.some(d => d.code === "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
          if (!extraKey) {
            const byKey = await prepared.rewrite({ filters: [select("K")] });
            assert.ok(byKey.dax.includes(`TREATAS({ "x" }, 'T'[K])`));
          }
        }
        prepared.release();
      }
    } finally { client.dispose(); }
  }
});

test("prepared single-slot UNION filters the title and pre-rank summary, never the projections", async () => {
  const dax = read("countries.dax.txt");
  const model = {
    tables: ["Geo", "Dates", "Sales"].map(name => ({ name })), relationships: [],
    columns: [{ table: "Geo", name: "Country", dataType: "String" }, { table: "Dates", name: "Month", dataType: "String" }],
    measures: [{ table: "Sales", name: "Amount" }],
  };
  const selection = { kind: "set", column: { table: "Geo", column: "Country" }, values: ["C"] };
  const expected = variable => dax.replace("DEFINE", `DEFINE\nVAR ${variable} = TREATAS({ "C" }, 'Geo'[Country])\n`)
    .replaceAll("PeriodRows, ", `PeriodRows, KEEPFILTERS(${variable}), `);
  for (const schema of [model, undefined]) {
    const client = new DaxClient({ schema });
    try {
      const analysis = await client.analyzeQuery(dax);
      assert.equal(analysis.tier, "Canonical", JSON.stringify(analysis.diagnostics));
      assert.equal(analysis.capabilities.crossFilter, true);
      assert.equal(analysis.capabilities.dynamicSort, false);
      assert.equal(analysis.capabilities.singleQueryHighlight, !!schema);
      const prepared = await client.prepare(dax);
      const filtered = await prepared.rewrite({ filters: [selection] });
      assert.equal(filtered.status, schema ? "ok" : "degraded");
      assert.equal(filtered.dax, expected("__ix_f1"));
      const highlight = { highlights: [selection], highlightOutputs: [{ name: "Count" }] };
      const dual = await prepared.rewrite(highlight);
      assert.equal(dual.dax, dax);
      assert.equal(dual.highlightDax, expected("__ix_hl1"));
      const ranked = await prepared.rewrite({ ...highlight, highlightOutputs: [{ name: "Value" }] });
      if (schema) {
        assert.equal(ranked.appliedStrategy.highlightMode, "singleQuery");
        assert.match(ranked.dax, /IGNORE\(CALCULATE\('Sales'\[Amount\], KEEPFILTERS\(__ix_hl1\)\)\)/);
      } else {
        assert.equal(ranked.status, "refused");
        assert.ok(!ranked.dax && !ranked.highlightDax);
      }
      for (const request of [
        { ...highlight, highlightMode: "singleQuery" },
        { filters: [{ ...selection, mode: "nonVisual" }] },
        { filters: [{ ...selection, mode: "replace" }] },
      ]) {
        const result = await prepared.rewrite(request);
        assert.equal(result.status, "refused");
        assert.ok(!result.dax && !result.highlightDax);
      }
      prepared.release();
    } finally { client.dispose(); }
  }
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
  ] }), /\(1, "A"\), \(2, "B"\)/);
  assert.match(await emit(source({ ...set("type", null, "A"), excluded: true })), /EXCEPT.*BLANK\(\)/s);
  assert.match(await emit(source(set("type"))), /FALSE\(\)/);
  const range = { type: "range", fieldId: "key", min: { kind: "value", value: 2, inclusive: false } };
  const text = { type: "text", fieldId: "type", terms: ["A", "B"], operator: "contains", match: "all", caseSensitive: true, negated: true };
  const disjunction = await emit({ ...account, selections: [
    { predicates: [text, range] }, { predicates: [{ type: "blank", fieldId: "key", operator: "isBlank" }] },
  ] });
  assert.match(disjunction, /NOT\(NOT\(ISBLANK.*CONTAINSSTRINGEXACT.*&&.*CONTAINSSTRINGEXACT/s);
  assert.match(disjunction, /> 2/);
  assert.match(disjunction, /\|\|/);
  assert.match(await emit(source({ type: "datePart", fieldId: "month", part: "semester", values: [1, 2] })), /INT\(\(MONTH.*IN \{ 1, 2 \}/s);
  assert.match(await emit(source(set("month", "2025-05-01T00:00:00.123"))), /dt"2025-05-01T00:00:00.123"/);
  const rank = { type: "topN", fieldId: "key", count: 3, direction: "bottom", orderByFieldId: "sales" };
  assert.match(await emit({ ...source(rank), sourceId: "rank", incomingFilters: [account] }), /TOPN\(3.*Net sales EUR\]\), ASC, 'Account'\[Key\], ASC.*Key Account.*REMOVEFILTERS/s);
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
  const prepared = await client.prepare(kpi);
  const hydration = client.hydrateInBackground();
  assert.equal(client.hydrateInBackground(), hydration);
  const result = await prepared.rewrite(request);
  assert.equal(calls.length, 4);
  assert.ok(result.metrics.schemaWaitMs > 0);
  assert.equal((await client.prepare(kpi)).metrics.prepareMs, 0);
  assert.equal(result.status, "ok", JSON.stringify(result.diagnostics));
  const cached = fromCachedSchema(client.exportSchemaJson());
  await cached.hydrateInBackground();
  assert.equal((await cached.rewrite(kpi, request)).metrics.schemaWaitMs, 0);
  assert.deepEqual(JSON.parse(cached.exportSchemaJson()), JSON.parse(client.exportSchemaJson()));
  cached.dispose();
  client.dispose();
});

test("SpaceParts INFO.VIEW hydration exports resolved column types without field hints", async () => {
  const views = JSON.parse(read("spaceparts-live-infoview.json"));
  const client = new DaxClient({ executeQuery: async dax => ({
    table: views[dax.split(".")[2].slice(0, -2).toLowerCase()],
  }) });
  await client.hydrateInBackground();
  const { columns } = JSON.parse(client.exportSchemaJson());
  const types = { Text: "string", Integer: "int64", "True/False": "boolean",
    Number: "Number", Date: "Date", Currency: "Currency" };
  assert.deepEqual(new Set(views.columns.map(c => c.DataType)), new Set(Object.keys(types)));
  assert.deepEqual(columns.map(c => c.dataType), views.columns.map(c => types[c.DataType]));

  const result = await client.rewrite(kpi, { filters: [
    { kind: "set", column: { table: "Invoices", column: "Customer Key" }, values: ["ABC"] },
    { kind: "set", column: { table: "Invoices", column: "Product Key" }, values: [42] },
    { kind: "set", column: { table: "Invoices", column: "OTD Indicator" }, values: [true] },
    { kind: "set", column: { table: "Invoices", column: "Billing Date" }, values: ["2026-01-01"] },
  ] });
  assert.equal(result.status, "ok", JSON.stringify(result.diagnostics));
  assert.match(result.dax, /dt"2026-01-01T00:00:00"/);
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

// Independent reference: .NET CLI at 5aa07054, check FILE --schema schema.json --json
// (add --config bindings.json for the parameterized template below). The output
// metadata below is additive to the legacy reference.
const capabilities = { crossFilter: true, singleQueryHighlight: true, dynamicSort: true, topNPaging: false };
const roundTwoAnalysis = {
  tier: "Canonical", capabilities, diagnostics: [],
  outputColumnsComplete: false,
  outputColumns: ["Year Month", "Month Start", "Sales", "Budget", "ReturnsPct", "OTD"].map((name, i) => ({
    name, ...(i < 2 ? { table: "Trend Date" } : {}), ordinal: null, role: "unknown", lineage: { kind: "unknown" },
  })),
  variables: [
    { name: "WindowStart", classification: "evaluation", tables: [] },
    { name: "WindowEnd", classification: "evaluation", tables: [] },
    { name: "Months", classification: "dimensionGrain", tables: [] },
    { name: "MonthFilter", classification: "filterTable", tables: ["Trend Date"] },
    { name: "Grain", classification: "dimensionGrain", tables: ["Trend Date"] },
    { name: "MonthKeys", classification: "dimensionGrain", tables: ["Trend Date"] },
  ],
};
const configuredAnalysis = {
  tier: "Hybrid", capabilities, variables: [], diagnostics: [], outputColumnsComplete: true,
  outputColumns: [{ name: "Sales", ordinal: 0, role: "measure",
    lineage: { kind: "direct", source: { kind: "measure", table: "Invoices", name: "Net sales EUR" } } }],
};

test("build checks support strict warnings and match the reference CLI with and without config", async () => {
  const cli = process.env.DAX_INTERACT_CLI;
  if (process.env.CI) assert.ok(cli, "SDK CI must provide the native DAX_INTERACT_CLI executable");
  const files = [path("04-round-2.dax")];
  const options = { schema: path("schema.json") };
  const results = await checkFiles(files, options);
  assert.deepEqual(results, [{ path: files[0], analysis: roundTwoAnalysis }]);
  if (cli) assert.deepEqual(await checkFiles(files, { ...options, cli }), results);
  await assert.rejects(checkFiles(files, { strict: true }), /DAXR3001/);
  const directory = mkdtempSync(join(tmpdir(), "dax-check-"));
  const file = join(directory, "query.dax"), config = join(directory, "bindings.json");
  const bindings = { parameters: parameterized.parameters };
  writeFileSync(file, parameterized.dax);
  writeFileSync(config, JSON.stringify(bindings));
  try {
    await assert.rejects(checkFiles([file], options), /Incompatible/);
    for (const input of [bindings, config]) {
      const configured = { ...options, configs: { [file]: input } };
      const checked = await checkFiles([file], configured);
      await daxPlugin([file], configured).buildStart();
      assert.deepEqual(checked, [{ path: file, analysis: configuredAnalysis }]);
      if (cli) assert.deepEqual(await checkFiles([file], { ...configured, cli }), checked);
    }
    const invalid = { parameters: { Types: { kind: "filterValues" } } };
    const batch = await checkQueries({ valid: parameterized, invalid: { dax: parameterized.dax, ...invalid } });
    const diagnostic = batch[1].analysis.diagnostics.find(d => d.code === "DAXR2021_BINDING");
    assert.equal(diagnostic.span.col, parameterized.dax.indexOf("@Types") + 1);
    writeFileSync(config, JSON.stringify(invalid));
    for (const input of [invalid, config]) {
      const configured = { ...options, configs: { [file]: input } };
      await assert.rejects(checkFiles([file], configured), /Incompatible DAX: .*DAXR2021_BINDING/);
      if (cli) await assert.rejects(checkFiles([file], { ...configured, cli }), /Incompatible DAX: .*DAXR2021_BINDING/);
    }
    writeFileSync(config, JSON.stringify({ ...bindings, onEmty: "error" }));
    await assert.rejects(checkFiles([file], { ...options, configs: { [file]: config } }), /DAXR1004/);
  } finally {
    unlinkSync(config);
    unlinkSync(file);
    rmdirSync(directory);
  }
});

test("SDK and WASM select prepared outputs and report the actual strategy and pair mapping", async () => {
  const dax = `EVALUATE ROW("Sales", [Net sales EUR], "Amount", [Invoiced EUR], "Rate", DIVIDE([Net sales EUR], [Invoiced EUR]))`;
  const bridge = await createEngine();
  const client = new DaxClient({ schema });
  const metadata = JSON.stringify(schema);
  const { handle } = JSON.parse(bridge.prepareQuery(dax, null, metadata));
  try {
    const plan = await client.prepare(dax);
    const active = { highlights: request.filters };
    for (const [input, mode] of [
      [{ ...active, highlightOutputs: [{ name: "Rate" }] }, "singleQuery"],
      [{ ...active, highlightOutputs: [{ name: "Amount", ordinal: 1 }], highlightMode: "singleQuery" }, "singleQuery"],
      [{ ...active, highlightOutputs: [{ ordinal: 0 }], highlightMode: "dualQuery" }, "dualQuery"],
      [{ ...active, highlightOutputs: [{ ordinal: 1 }], baselineCached: true }, "highlightOnly"],
      [{ highlights: [], highlightOutputs: [{ name: "Rate" }] }, undefined],
    ]) {
      const json = JSON.stringify(input);
      for (const result of [await plan.rewrite(input), await client.rewrite(dax, input),
        JSON.parse(bridge.rewritePrepared(handle, json)), JSON.parse(bridge.rewrite(dax, json, metadata))]) {
        assert.equal(result.status, "ok", JSON.stringify(result.diagnostics));
        assert.equal(result.appliedStrategy.highlightMode, mode);
        if (mode === "singleQuery") {
          const [ref] = input.highlightOutputs;
          assert.deepEqual(result.addedOutputColumns, [{ role: "highlight", name: `__hl_${ref.name}`, ordinal: 3,
            baseline: { name: ref.name, ordinal: ref.ordinal ?? 2 } }]);
          assert.equal(result.dax.match(/__hl_/g).length, 1);
          assert.ok(result.dax.includes(ref.ordinal === 1 ? "CALCULATE([Invoiced EUR]," : "CALCULATE(DIVIDE("));
        } else {
          assert.equal(result.addedOutputColumns, undefined);
          assert.ok((result.highlightDax ?? result.dax).includes(dax.slice("EVALUATE ".length)));
          assert.equal(result.highlightDax !== undefined, mode === "dualQuery");
        }
      }
    }
    for (const highlightOutputs of [undefined, [], "all", [{ name: "Missing" }], [{ ordinal: 9 }]]) {
      const input = { ...active, highlightOutputs };
      assert.equal((await plan.rewrite(input)).status, "refused");
      assert.equal(JSON.parse(bridge.rewritePrepared(handle, JSON.stringify(input))).status, "refused");
    }
    const keys = `EVALUATE SUMMARIZECOLUMNS('Account'[Key], 'Customers'[Key], "Amount", [Invoiced EUR])`;
    const ambiguous = await client.rewrite(keys, { ...active, highlightOutputs: [{ name: "Key" }] });
    assert.equal(ambiguous.status, "refused");
    assert.ok(ambiguous.diagnostics.some(d => d.message.includes("Ambiguous highlight output")));
    const byPosition = await client.rewrite(keys, { ...active, highlightOutputs: [{ ordinal: 2 }] });
    assert.deepEqual(byPosition.addedOutputColumns[0].baseline, { name: "Amount", ordinal: 2 });
    const duplicate = dax.replace('"Sales"', '"AMOUNT"');
    const refused = JSON.parse(bridge.rewrite(duplicate, JSON.stringify({ ...active, highlightOutputs: [{ ordinal: 1 }] }), metadata));
    assert.equal(refused.status, "refused");
    assert.ok(refused.diagnostics.some(d => d.code === "DAXR2004_AMBIGUOUS_FILTER_TARGET"));
    const empty = fromFabric(fields, { revision: 2, filters: [], highlight: source(set("type")) });
    assert.equal((await plan.rewrite(empty)).status, "refused");
    assert.match((await plan.rewrite({ ...empty, highlightOutputs: [{ name: "Rate" }] })).dax, /FALSE\(\)/);
  } finally {
    client.dispose();
    bridge.releaseQuery(handle);
    bridge.free();
  }
});

test("one-shot bridge agrees with prepared output and release invalidates the Core handle", async () => {
  const bridge = await createEngine();
  const json = JSON.stringify(request), metadata = JSON.stringify(schema);
  const { handle } = JSON.parse(bridge.prepareQuery(kpi, null, metadata));
  const oneShot = JSON.parse(bridge.rewrite(kpi, json, metadata));
  assert.equal(oneShot.status, "ok");
  assert.equal(JSON.parse(bridge.rewritePrepared(handle, json)).dax, oneShot.dax);
  for (const raw of [
    bridge.prepareQuery(kpi, "{", null), bridge.analyzeQuery(kpi, null, "{}"),
    bridge.rewritePrepared(handle, '{"filters":"wrong"}'), bridge.rewrite(kpi, "{", null),
    bridge.rewritePrepared(handle, JSON.stringify({ filters: [{ ...request.filters[0], values: ["\ud800"] }] })),
    bridge.rewrite(parameterized.dax, JSON.stringify({ config: { parameters: parameterized.parameters },
      parameters: { Types: { kind: "\ud800" } } }), null),
    bridge.buildSchemaFromInfoViews('[{"\\ud800":1}]', "[]", "[]", "[]", false, null),
    bridge.buildSchemaFromInfoViews('[{"Name":"\\ud800"}]', "[]", "[]", "[]", false, null),
    bridge.buildSchemaFromInfoViews("[]", "null", "[]", "[]", false, null),
  ]) {
    const result = JSON.parse(raw);
    assert.equal(result.status, "refused");
    assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
  }
  assert.ok(bridge.releaseQuery(handle));
  assert.equal(JSON.parse(bridge.rewritePrepared(handle, json)).diagnostics[0].code, "DAXR1003_HANDLE");
  bridge.free();
});

test("malformed escaped property names produce structured refusals across WASM exports", async () => {
  const bridge = await createEngine();
  const { dax, parameters } = parameterized;
  const { handle } = JSON.parse(bridge.prepareQuery(dax, JSON.stringify({ parameters }), null));
  function refused(raw) {
    const result = JSON.parse(raw);
    assert.equal(result.status, "refused");
    assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
  }
  for (const bad of [{ "\ud800": 1 }, { kind: "set", "\ud800": 1 }, { "\ud800": 1, kind: "set" }]) {
    const config = JSON.stringify({ parameters: { Types: { ...parameters.Types, default: bad } } });
    refused(bridge.prepareQuery(dax, config, null));
    refused(bridge.analyzeQuery(dax, config, null));
    refused(bridge.rewrite(dax, JSON.stringify({ config: { parameters }, parameters: { Types: bad } }), null));
    refused(bridge.rewritePrepared(handle, JSON.stringify({ parameters: { Types: bad } })));
  }
  for (const payload of [{ "\ud800": 1 }, { table: { "\ud800": 1 } }])
    refused(bridge.buildSchemaFromInfoViews(JSON.stringify(payload), "[]", "[]", "[]", false, null));
  assert.ok(bridge.releaseQuery(handle));
  bridge.free();
});

test("Fabric rejects invalid values, grouped identities, duplicate sources and ranking scopes", () => {
  const rank = { type: "topN", fieldId: "key", count: 4, orderByFieldId: "sales" };
  const ranked = { ...source(rank), sourceId: "rank" };
  const adapt = (item, catalog = fields) => fromFabric(catalog, { filters: [item], revision: 1 });
  for (const value of [NaN, Infinity, -Infinity, new Date()]) {
    assert.throws(() => adapt(source(set("key", value))), /finite|Date/);
    assert.throws(() => adapt(source({ type: "range", fieldId: "key", min: { kind: "value", value } })), /finite|Date/);
  }
  assert.throws(() => fromFabric(fields, { filters: [], highlight: ranked }), /highlight/);
  assert.throws(() => adapt({ ...ranked, incomingFilters: [source(rank)] }), /rankingScope/);
  assert.throws(() => adapt({ ...account, incomingFilters: [ranked] }), /only valid/);
  assert.throws(() => adapt(source({ ...rank, count: 2 ** 53 })), /safe integer/);
  assert.throws(() => adapt(source({ ...rank, aggregation: "sum" })), /measure/);
  assert.throws(() => adapt(source({ ...rank, orderByFieldId: "type", aggregation: "sum" })), /numeric/);
  assert.throws(() => adapt(source(set("key", 1), set("alias", 2)), {
    ...fields, alias: { ...fields.key, table: "ACCOUNT", column: "KEY" },
  }), /distinct/);
  assert.throws(() => fromFabric(fields, { filters: [account], highlight: account }), /Duplicate/);
  assert.throws(() => adapt({ ...ranked, incomingFilters: [account, account] }), /Duplicate/);
  const grouped = { ...fields, type: { ...fields.type, groupOnKeys: ["key"] } };
  assert.throws(() => adapt(source(set("type", "A"), set("alias", "A"), set("key", 1)), {
    ...grouped, alias: { ...fields.type, table: "ACCOUNT", column: "account type" },
  }), /distinct/);
  assert.throws(() => adapt(source(set("type", "A", "B")), grouped), /group-on/);
  assert.throws(() => adapt(source({ ...rank, fieldId: "type" }), grouped), /group-on/);
  assert.throws(() => adapt(source(set("key", "7"))), /number/);
  assert.throws(() => adapt(source({ type: "range", fieldId: "type" })), /range/);
  assert.throws(() => adapt(source({ type: "datePart", fieldId: "month", part: "month", values: [13] })), /date-part/);
  assert.throws(() => adapt(source(set("month", "2026-02-30T00:00:00"))), /Invalid/);
});

test("single-column binding applies a date hint to untyped selections without schema", async () => {
  const client = new DaxClient();
  const column = { table: "Invoices", column: "Billing Date" };
  const query = { dax: `EVALUATE CALCULATETABLE(ROW("N", 1), @Dates)`,
    parameters: { Dates: { kind: "filterSlot", column: { ...column, dataType: "date" } } } };
  const run = lower => client.rewrite(query, { filters: [{ kind: "range", column, lower }] });
  assert.match((await run("2025-01-01")).dax, /dt"2025-01-01T00:00:00"/);
  assert.equal((await run("not-a-date")).status, "refused");
  client.dispose();
});

test("direct SDK projection refuses non-finite numbers and unsafe ranking counts before serialization", async () => {
  const client = new DaxClient({ schema });
  const rank = count => ({ kind: "topN", count, rankingFields: [fields.key], orderBy: "[Net sales EUR]" });
  const requests = [
    { filters: [{ kind: "set", column: fields.key, values: [NaN] }] },
    { filters: [{ kind: "range", column: fields.key, lower: -Infinity, upper: 10 }] },
    { parameters: { Types: [[Infinity]] } },
    { startAt: { stateHash: "old", values: [NaN] } },
    ...[0, -1, 1.1, 2 ** 53, Infinity].map(count => ({ filters: [rank(count)] })),
  ];
  for (const input of requests) {
    const result = await client.rewrite(kpi, input);
    assert.equal(result.status, "refused");
    assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
  }
  await assert.rejects(client.prepare({ ...parameterized, parameters: {
    Types: { ...parameterized.parameters.Types, default: [NaN] },
  } }), /finite number/);
  client.dispose();
});

test("safe-integer ranking and reversed Fabric tuples reach the configured binding", async () => {
  const client = new DaxClient({ schema });
  const rank = { type: "topN", fieldId: "key", count: Number.MAX_SAFE_INTEGER, orderByFieldId: "sales" };
  const result = await client.rewrite(kpi, fromFabric(fields, source(rank).selections[0]));
  assert.match(result.dax, /TOPN\(9007199254740991,/);
  const query = {
    dax: `EVALUATE CALCULATETABLE(ROW("N", 1), TREATAS(@Pair, 'Account'[Account Type], 'Account'[Key]))`,
    parameters: { Pair: { kind: "filterValues", columns: [fields.type, fields.key], default: [["old", 0]] } },
  };
  const interaction = fromFabric(fields, source(set("key", 9), set("type", "new")).selections[0]);
  const tuple = await client.rewrite(query, interaction);
  assert.match(tuple.dax, /\("new", 9\)/);
  assert.doesNotMatch(tuple.dax, /old/);
  const reversed = fromFabric(fields, source(set("type", "new"), set("key", 9)).selections[0]);
  assert.equal((await client.rewrite(kpi, interaction)).stateHash, (await client.rewrite(kpi, reversed)).stateHash);
  client.dispose();
});

test("request projection drops structural extras and never overrides DAX or bypasses required bindings", async () => {
  const client = new DaxClient({ schema: { ...schema, extra: true, columns: schema.columns.map(c => ({ ...c, extra: true })) } });
  const config = { dax: "wrong", defaultDax: "also wrong", extra: true };
  assert.equal((await client.rewrite(kpi, { config })).dax, kpi);
  const column = { ...fields.type, kind: "column", groupOnKeys: ["key"] };
  const binding = { ...parameterized.parameters.Types, column, extra: true };
  const result = await client.rewrite(parameterized.dax, { config: { ...config, parameters: { Types: binding } },
    filters: [{ ...request.filters[0], column, columns: undefined, extra: 1 }], extra: 2 });
  assert.match(result.dax, /"Key Account"/);
  const sort = { orderBy: [{ alias: "Sales", extra: true }], startAt: { values: [1], stateHash: "old", extra: true } };
  assert.equal((await client.rewrite(queries["invoice-lines.dax"], sort)).status, "ok");
  const required = { ...parameterized, defaultDax: kpi, parameters: { Types: { ...binding, onEmpty: "error" } } };
  assert.equal((await client.rewrite(required)).status, "refused");
  assert.equal((await client.rewrite({ ...required, parameters: { Types: { ...binding, default: [] } } })).status, "refused");
  assert.equal((await client.rewrite({ dax: 'EVALUATE ROW("N", @N)', defaultDax: kpi,
    parameters: { N: { kind: "scalar" } } })).status, "refused");
  for (const p of [null, { kind: "unknown" }, { kind: "range", lower: 1 }])
    assert.equal((await client.rewrite(kpi, { filters: [p] })).status, "refused");
  assert.match((await client.rewrite({ ...parameterized, defaultDax: "EVALUATE @Missing" })).dax, /Retail/);
  client.dispose();
});

test("inherited toJSON cannot hide named bindings or a pinned projection on clear", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  class Bindings {
    sales = { groupingKeys: [], highlightOutputs: [{ name: "Removed" }] };
    toJSON() { return undefined; }
  }
  class Snapshot extends Array { toJSON() { return undefined; } }
  const { outputColumns } = await client.analyzeQuery(kpi);
  const expectedOutputs = new Snapshot({ ...outputColumns[0], name: "OldSales" });
  for (const result of [
    await client.rewrite({ dax: kpi, defaultDax: kpi, bindings: new Bindings() }),
    await client.rewrite(kpi, { config: { expectedOutputs } }),
  ]) {
    assert.equal(result.status, "refused");
    assert.ok(result.diagnostics.some(d => d.code === "DAXR2025_QUERY_BINDING"));
  }
});

test("SDK projects named bindings and nested lineage by index without host metadata", async t => {
  const events = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event) });
  t.after(() => client.dispose());
  const dax = `EVALUATE SELECTCOLUMNS('Account', "ID", 'Account'[Key],
    "Ratio", DIVIDE([Net sales EUR], [Invoiced EUR]))`;
  const seed = await client.analyzeQuery(dax);
  class HostArray extends Array {
    [Symbol.iterator]() { throw new Error("Use indexed values"); }
    toJSON() { throw new Error("Use projected values"); }
  }
  const extra = value => ({ ...value, label: "UI only" });
  const expectedOutputs = seed.outputColumns.map(column => {
    const { lineage } = column;
    return extra({ ...column, lineage: extra(lineage.kind === "direct"
      ? { ...lineage, source: extra(lineage.source) }
      : { ...lineage, dependencies: new HostArray(...lineage.dependencies.map(extra)) }) });
  });
  const bindings = { ratio: extra({ componentIds: new HostArray("chart"),
    groupingKeys: new HostArray(extra({ name: "ID", ordinal: 0 })),
    highlightOutputs: new HostArray(extra({ ordinal: 1, missing: 0 })) }) };
  assert.deepEqual(await client.analyzeQuery({ dax, bindings, expectedOutputs }), seed);
  assert.equal((await client.rewrite({ dax, bindings, expectedOutputs })).status, "ok");
  assert.deepEqual(events[0].query, { dax, expectedOutputs: seed.outputColumns, bindings: { ratio: {
    componentIds: ["chart"], groupingKeys: [{ name: "ID", ordinal: 0 }], highlightOutputs: [{ ordinal: 1, missing: 0 }],
  } } });
  const filters = [{ kind: "unknown" }];
  const refused = await client.rewrite(dax, { filters, config: { bindings, expectedOutputs } });
  assert.equal(refused.status, "refused");
  assert.deepEqual(events[1].request, { filters, config: {
    bindings: events[0].query.bindings, expectedOutputs: seed.outputColumns,
  } });
  const malformed = { Types: { kind: "filterTable", default: { kind: "unknown" } } };
  assert.equal((await client.rewrite({ dax, bindings, expectedOutputs, parameters: malformed })).status, "refused");
  assert.deepEqual(events[2].query, { ...events[0].query, parameters: malformed });
  expectedOutputs[1].lineage.dependencies[0].name = "Removed";
  const drift = await client.rewrite({ dax, bindings, expectedOutputs });
  assert.equal(drift.status, "refused");
  assert.ok(drift.diagnostics.some(d => d.code === "DAXR2025_QUERY_BINDING"));
});

test("inspection keeps malformed declarations without copying valid siblings' metadata", async t => {
  const events = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event) });
  t.after(() => client.dispose());
  const { outputColumns } = await client.analyzeQuery(kpi);
  const sales = { groupingKeys: [], highlightOutputs: [{ name: "Sales" }] };
  const invalid = { groupingKeys: null, highlightOutputs: [] };
  const result = await client.rewrite({ dax: kpi,
    bindings: { sales: { ...sales, label: "UI only" }, invalid },
    expectedOutputs: [{ ...outputColumns[0], label: "UI only" }, {}],
  });
  assert.equal(result.status, "refused");
  assert.deepEqual(events[0].query, { dax: kpi, bindings: { sales, invalid }, expectedOutputs: [...outputColumns, {}] });
});

test("inspection isolates malformed nested entries from host metadata", async t => {
  const events = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event) });
  t.after(() => client.dispose());
  const extra = value => ({ ...value, label: "UI only" });
  const binding = { groupingKeys: [{ name: "ID" }], highlightOutputs: [{ name: "Sales" }, {}] };
  const dependency = { kind: "measure", table: "Account", name: "Sales" };
  const output = { name: "Ratio", ordinal: 1, role: "expression",
    lineage: { kind: "derived", dependencies: [dependency, null] } };
  const config = {
    bindings: { sales: extra({ groupingKeys: binding.groupingKeys.map(extra),
      highlightOutputs: [extra(binding.highlightOutputs[0]), extra({})] }) },
    expectedOutputs: [extra({ ...output, lineage: extra({ ...output.lineage, dependencies: [extra(dependency), null] }) })],
  };
  assert.equal((await client.rewrite(kpi, { config })).status, "refused");
  assert.deepEqual(events[0].request.config, { bindings: { sales: binding }, expectedOutputs: [output] });
});

test("invalid binding ordinals point to prepared references and retain the refused config", async t => {
  const events = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event) });
  t.after(() => client.dispose());
  for (const binding of [
    { groupingKeys: [{ name: "ID", ordinal: null }], highlightOutputs: [{ name: "Sales" }] },
    { groupingKeys: [], highlightOutputs: [{ ordinal: 0.5 }] },
  ]) {
    const config = { bindings: { sales: binding } };
    const message = /binding.*ordinal.*zero-based.*integer.*prepared.*name/i;
    await assert.rejects(client.prepare({ dax: kpi, ...config }), message);
    const refused = await client.rewrite(kpi, { config });
    assert.equal(refused.status, "refused");
    assert.equal(refused.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
    assert.match(refused.diagnostics[0].message, message);
    assert.doesNotMatch(refused.diagnostics[0].message, /expectedOutputs/);
    assert.deepEqual(events.at(-1).request.config, config);
  }
});

test("expectedOutputs requires complete analysis but inspection retains unknown ordinals", async t => {
  const events = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event) });
  t.after(() => client.dispose());
  const dax = queries["04-round-2.dax"];
  const seed = await client.analyzeQuery(dax);
  assert.equal(seed.outputColumnsComplete, false);
  assert.equal(seed.outputColumns[0].ordinal, null);
  const config = { expectedOutputs: seed.outputColumns };
  const message = /expectedOutputs.*complete/i;
  await assert.rejects(client.prepare({ dax, ...config }), message);
  const refused = await client.rewrite(dax, { config });
  assert.equal(refused.status, "refused");
  assert.equal(refused.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
  assert.match(refused.diagnostics[0].message, message);
  assert.deepEqual(events[0].request.config, config);
});

test("binding primitives cannot be erased or substituted by toJSON", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const erased = { toJSON() { return undefined; } };
  const zero = { toJSON() { return 0; } };
  const { outputColumns: [output] } = await client.analyzeQuery(kpi);
  const sales = { groupingKeys: [], highlightOutputs: [{ ordinal: 0 }] };
  for (const config of [
    ...[{ name: erased, ordinal: 0 }, { name: "Sales", ordinal: zero }, { ordinal: 0, missing: zero }]
      .map(selection => ({ bindings: { sales: { ...sales, highlightOutputs: [selection] } } })),
    { bindings: { sales: { ...sales, componentIds: [{ toJSON() { return "chart"; } }] } } },
    { expectedOutputs: [{ ...output, ordinal: zero }] },
    { expectedOutputs: [{ ...output, name: { toJSON() { return output.name; } } }] },
  ]) {
    const result = await client.rewrite({ dax: kpi, ...config });
    assert.equal(result.status, "refused");
    assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
  }
});

test("inspection strips metadata from malformed scalar slots and valid parameter fields", async t => {
  const events = [];
  const client = new DaxClient({ schema, onInspect: event => events.push(event) });
  t.after(() => client.dispose());
  const host = { label: "UI only", toJSON() { return "Sales"; } };
  const column = { table: "Account", column: "Key" };
  const parameters = { Types: { kind: "filterTable", columns: [{ ...column, label: "UI only" }, null],
    default: { kind: "unknown" } } };
  const sales = { componentIds: [host], groupingKeys: [{ name: host, ordinal: 0 }],
    highlightOutputs: [{ name: "Sales", missing: host }] };
  const result = await client.rewrite({ dax: kpi, bindings: { sales }, parameters });
  assert.equal(result.status, "refused");
  assert.deepEqual(events[0].query, { dax: kpi,
    bindings: { sales: { componentIds: [{}], groupingKeys: [{ name: {}, ordinal: 0 }],
      highlightOutputs: [{ name: "Sales", missing: {} }] } },
    parameters: { Types: { kind: "filterTable", columns: [column, null], default: { kind: "unknown" } } },
  });
});

test("malformed declaration containers cannot project to absent or empty contracts", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  for (const config of [{ bindings: [] }, { bindings: null }, { expectedOutputs: null },
    { bindings: { sales: { componentIds: null, groupingKeys: [], highlightOutputs: [{ name: "Sales" }] } } }]) {
    const result = await client.rewrite(kpi, { config });
    assert.equal(result.status, "refused");
    assert.equal(result.diagnostics[0].code, "DAXR1004_INVALID_REQUEST");
  }
});

test("prepared queries have independent lifetimes across releases, clients and concurrent preload", async () => {
  const client = new DaxClient({ schema }), other = new DaxClient({ schema });
  const [first, second] = await Promise.all([client.prepare(kpi), client.prepare(kpi)]);
  await assert.rejects(first.rewrite({ config: {} }), /before preparation/);
  assert.equal(first.release(), true);
  await assert.rejects(first.rewrite(), /released/);
  for (let i = 0; i < 260; i++) await other.rewrite(`${kpi} // ${i}`, request);
  other.dispose();
  const result = await second.rewrite(request);
  assert.equal(result.metrics.prepareMs, 0);
  assert.match(result.dax, /Key Account/);
  client.dispose();
  client.dispose();
  await assert.rejects(second.rewrite(), /disposed/);
});

test("disposal during hydration rejects direct preload without reporting a schema failure", async () => {
  const errors = [];
  const racing = new DaxClient({ executeQuery: async () => ({ table: [{ Name: "Item" }] }),
    onSchemaError: error => errors.push(error) });
  const hydration = racing.hydrateInBackground();
  const loading = racing.preload();
  racing.dispose();
  await assert.rejects(loading, /disposed/);
  await hydration;
  assert.deepEqual(errors, []);
});

test("LRU promotion retains hot plans, explicit queries survive eviction and dispose wins races", async () => {
  const client = new DaxClient({ schema });
  const prepared = await client.prepare(kpi);
  const hot = kpi + " // hot";
  await client.rewrite(hot, request);
  for (let i = 0; i < 254; i++) await client.rewrite(`${kpi} // ${i}`, request);
  await client.rewrite(hot, request);
  await client.rewrite(kpi + " // overflow", request);
  assert.equal((await client.rewrite(hot, request)).metrics.prepareMs, 0);
  assert.match((await prepared.rewrite(request)).dax, /Key Account/);
  assert.equal((await client.prepare(kpi)).metrics.prepareMs, 0);
  assert.ok(prepared.release());
  const pending = [client.prepare(kpi), client.rewrite(kpi, request)];
  await Promise.resolve();
  await Promise.resolve();
  client.dispose();
  for (const operation of pending) await assert.rejects(operation, /disposed/);
});

test("observer exceptions cannot prevent invalid schema fallback or successful rewrites", async t => {
  const log = t.mock.method(console, "error", () => {});
  const observer = () => { throw new Error("observer"); };
  const client = new DaxClient({ executeQuery: async () => ({ table: [{}] }), onMetrics: observer, onSchemaError: observer });
  await client.hydrateInBackground();
  assert.equal(client.exportSchemaJson(), null);
  const result = await client.rewrite(parameterized, request);
  assert.ok(result.diagnostics.some(d => d.code === "DAXR3001_SCHEMA_UNAVAILABLE"));
  assert.match(result.dax, /Key Account/);
  assert.equal(log.mock.callCount(), 2);
  client.dispose();
});
