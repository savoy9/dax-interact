import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { tableFromIPC } from "apache-arrow";
import { compareEvidence, loadBaseline, runVerification, saveBaseline } from "dax-interact/verification/replay";

const scope = { model: "private model", effectiveIdentity: "private identity", securityContext: "private role",
  dataVersion: "refresh 1" };
const interaction = { period: "private period", filters: ["closed"] };
const sales = { columns: [{ name: "value", type: "decimalNumber" }], rows: [["0.3"]] };
const margin = { columns: [{ name: "value", type: "fixedDecimal" }], rows: [["922337203685477.5807"]] };
const set = (output, table) => ({
  id: output, mappings: [{ output, columns: table.columns.map(({ name }) => ({ from: name })) }],
});
const request = (id, ...resultSets) => ({ id, dax: `private DAX ${id}`, resultSets });
const plan = { version: 1, scenarioId: "private scenario",
  requests: [request("combined", set("sales", sales), set("margin", margin))] };
const run = (overrides = {}) => runVerification({
  scope, interaction, plan, runner: async () => ({ resultSets: [sales, margin], clientElapsedMs: 2 }), ...overrides,
});
const summary = (a, b, options) => compareEvidence(a, b, options).summary;

async function directory(t) {
  const root = await mkdtemp(join(tmpdir(), "dax-verification-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  return join(root, "nested", "reference");
}

test("one host call per request, not per result set; a changed physical plan is not a difference", async () => {
  const reference = await run();
  const calls = [];
  const candidate = await run({
    plan: { ...plan, requests: [request("a", set("sales", sales)), request("b", set("margin", margin))] },
    runner: async (query, execution) => {
      assert.deepEqual(execution, scope);
      calls.push(query.id);
      return { resultSets: [query.id === "a" ? sales : margin], clientElapsedMs: query.id === "a" ? 3 : 4 };
    },
  });
  assert.deepEqual(calls, ["a", "b"]);
  assert.deepEqual(summary(reference, candidate), {
    status: "match", freshness: "same",
    exclusions: { reference: { rows: 0, columns: 0 }, candidate: { rows: 0, columns: 0 } },
    reference: { physicalQueryCount: 1, clientElapsedMs: 2 },
    candidate: { physicalQueryCount: 2, clientElapsedMs: 7 },
  });
  const untimed = await run({ runner: async () => ({ resultSets: [sales, margin] }) });
  assert.equal(summary(reference, untimed).candidate.clientElapsedMs, null);
});

test("replay reports counts, not private exclusions, for each side", async t => {
  const dir = await directory(t);
  const mapped = set("sales", sales);
  mapped.mappings[0].where = { column: "kind", equals: "current" };
  mapped.excludeRows = [{ where: { column: "kind", equals: "retired" }, reason: "private reason" }];
  mapped.excludeColumns = [{ column: "sort", reason: "private column" }];
  const table = { columns: [...sales.columns, { name: "kind", type: "text" }, { name: "sort", type: "wholeNumber" }],
    rows: [["0.3", "current", 1], ["0.4", "retired", 2]] };
  const source = await run({ plan: { ...plan, requests: [request("combined", mapped, set("margin", margin))] },
    runner: async () => ({ resultSets: [table, margin] }) });
  await saveBaseline(dir, source, { approval: "synthetic" });
  const saved = await loadBaseline(dir), plain = await run();
  const report = summary(saved, plain);
  assert.equal(report.status, "match");
  assert.deepEqual(report.exclusions, { reference: { rows: 1, columns: 1 }, candidate: { rows: 0, columns: 0 } });
  assert.deepEqual(summary(plain, saved).exclusions.candidate, report.exclusions.reference);
  assert.doesNotMatch(JSON.stringify(report), /private|retired|sort/);
});

test("a host may reuse its result buffer between requests without rewriting history", async () => {
  const table = Object.assign(Object.create({ get columns() { return sales.columns; } }), {
    rows: [[0]], close() {},
  });
  const capture = first => run({
    plan: { ...plan, requests: [request("a", set("sales", table)), request("b", set("sales", table))] },
    runner: async ({ id }) => {
      table.rows[0][0] = id === "a" ? first : 2;
      return { resultSets: [table] };
    },
  });
  const a = await capture(1), b = await capture(9);
  assert.deepEqual(a.getLocal().outputs.sales.rows, [[1], [2]]);
  assert.equal(summary(a, b).status, "different");
});

test("saved comparison policy and freshness are independent of age and verdict", async t => {
  const dir = await directory(t);
  const policy = { tolerance: { absTol: "0.1" }, outputs: { sales: { ordered: true } } };
  await saveBaseline(dir, await run(), { approval: "approved", policy });
  const path = join(dir, "manifest.json");
  const manifest = JSON.parse(await readFile(path, "utf8"));
  assert.equal(manifest.approval, "approved");
  assert.deepEqual(manifest.policy, policy);
  assert.deepEqual(manifest.scope, scope);
  assert.equal(manifest.mappings[0].resultSets.length, 2);
  assert.doesNotMatch(JSON.stringify(manifest), /private DAX|922337/);
  assert.equal(await readFile(join(dir, ".gitignore"), "utf8"), "*\n");
  manifest.capturedAt = "2000-01-01T00:00:00Z";
  await writeFile(path, JSON.stringify(manifest));
  const historical = await loadBaseline(dir);
  for (const [version, value, freshness, status] of [
    ["refresh 2", "0.3", "different", "match"],
    ["refresh 2", "0.4", "different", "match"],
    ["refresh 2", "0.4000000000000000001", "different", "different"],
    [undefined, "0.3", "unknown", "match"],
  ]) {
    const observed = await run({ scope: { ...scope, dataVersion: version },
      runner: async () => ({ resultSets: [{ ...sales, rows: [[value]] }, margin] }) });
    const report = compareEvidence(historical, observed);
    assert.equal(report.summary.status, status);
    assert.equal(report.summary.freshness, freshness);
    assert.doesNotMatch(JSON.stringify([observed, historical, report]), /private|refresh|922337|0\.4/);
    if (status === "different")
      assert.deepEqual(report.getLocal().comparison.getCounterexample("sales").candidate.row, [value]);
    if (value === "0.4") assert.equal(summary(historical, observed, { policy: {} }).status, "different");
  }
});

test("Arrow round-trips positional cells, typed empty tables and all-BLANK columns without inference", async t => {
  const dir = await directory(t);
  const columns = ["wholeNumber", "fixedDecimal", "decimalNumber", "boolean", "text", "date", "dateTime", "time"]
    .map((type, i) => ({ name: String(10 - i), type }));
  const values = [9223372036854775807n, "-922337203685477.5808", "0.3000000000000000001", false, "",
    "2022-01-01", "2022-01-01T00:00:00", "12:00:00"];
  const tables = { typed: { columns, rows: [values] }, empty: { columns, rows: [] },
    blanks: { columns, rows: [columns.map(() => null)] } };
  const sets = Object.entries(tables).map(([name, table]) => set(name, table));
  const source = await run({ plan: { ...plan, requests: [request("multi", ...sets)] },
    runner: async () => ({ resultSets: Object.values(tables) }) });
  await saveBaseline(dir, source, { approval: "synthetic" });
  const saved = await loadBaseline(dir);
  assert.deepEqual(saved.getLocal().outputs, tables);
  assert.equal(summary(saved, source).status, "match");
  for (let i = 0; i < sets.length; i++) {
    const table = tableFromIPC(await readFile(join(dir, `${i}.arrow`)));
    assert.deepEqual(table.schema.fields.map(f => ({ name: f.name, type: f.metadata.get("semanticType") })), columns);
  }
  await assert.rejects(saveBaseline(dir, source, { approval: "synthetic" }), /EEXIST/);
});

test("replay preserves leading U+FEFF in text and accepts equivalent exact integer spellings", async t => {
  const dir = await directory(t);
  const table = { columns: [{ name: "key", type: "wholeNumber" }, { name: "label", type: "text" }],
    rows: [["1.0", "\uFEFFabc"], ["1e2", "abc"]] };
  const source = await run({ plan: { ...plan, requests: [request("letters", set("letters", table))] },
    runner: async () => ({ resultSets: [table] }) });
  await saveBaseline(dir, source, { approval: "synthetic" });
  const saved = await loadBaseline(dir);
  assert.deepEqual(saved.getLocal().outputs.letters.rows, [[1n, "\uFEFFabc"], [100n, "abc"]]);
  assert.equal(summary(saved, source).status, "match");
});

test("an encoding failure on a later output leaves the destination available for retry", async t => {
  const dir = await directory(t);
  const text = { columns: [{ name: "value", type: "text" }], rows: [["\uD800"]] };
  const source = await run({ runner: async () => ({ resultSets: [sales, text] }) });
  await assert.rejects(saveBaseline(dir, source, { approval: "synthetic" }), /Invalid Unicode/);
  assert.equal((await loadBaseline(dir)).getLocal().status, "inconclusive");
  await saveBaseline(dir, await run(), { approval: "synthetic" });
  assert.equal(summary(await loadBaseline(dir), await run()).status, "match");
});

test("scope differences require individual acknowledgment; interaction and requested outputs cannot be waived", async () => {
  const a = await run();
  const optional = await run({ interaction: { ...interaction, highlight: undefined } });
  assert.equal(summary(a, optional).status, "match");
  await assert.rejects(run({ interaction: { filters: [NaN] } }), /portable/);
  await assert.rejects(run({ interaction: { filters: [undefined] } }), /portable/);
  for (const key of ["model", "effectiveIdentity", "securityContext"]) {
    const b = await run({ scope: { ...scope, [key]: "other" } });
    assert.equal(summary(a, b).status, "inconclusive");
    assert.equal(summary(a, b, { acknowledge: [key] }).status, "match");
  }
  for (const b of [
    await run({ interaction: { ...interaction, filters: ["open"] } }),
    await run({ plan: { ...plan, scenarioId: "other" } }),
    await run({ plan: { ...plan, requests: [request("combined", set("profit", sales), set("margin", margin))] } }),
  ]) assert.equal(summary(a, b, { acknowledge: ["model"] }).status, "inconclusive");
});

test("failed or incomplete execution never passes or becomes an approved empty baseline", async t => {
  const dir = await directory(t);
  const reference = await run();
  let submitted = false;
  await assert.rejects(run({ plan: { ...plan, version: 2 }, runner: async () => { submitted = true; } }), /version/);
  assert.equal(submitted, false);
  const failed = await run({ runner: async () => { throw new Error("private engine failure"); } });
  assert.equal(summary(reference, failed).status, "executionFailed");
  assert.equal(summary(reference, failed).exclusions.candidate, null);
  assert.equal(failed.metrics.physicalQueryCount, 1);
  assert.match(failed.getLocal().error.message, /private engine/);
  assert.doesNotMatch(JSON.stringify(compareEvidence(reference, failed)), /private/);
  const embedded = await run({ runner: async () => ({ resultSets: [], error: "private DAX error" }) });
  assert.equal(summary(reference, embedded).status, "executionFailed");
  await assert.rejects(saveBaseline(dir, reference, {}), /approval/);
  await assert.rejects(saveBaseline(dir, failed, { approval: "approved" }), /failed/);
  for (const response of [
    { resultSets: [sales] }, { resultSets: [sales, margin, margin] }, { resultSets: [sales, margin], complete: false },
    { resultSets: [{ ...sales, rows: [null] }, margin] },
    { resultSets: [{ columns: [{ name: "value" }], rows: [] }, margin] },
    { resultSets: [{ columns: [...sales.columns, { name: "extra", type: "text" }], rows: [[1, "private"]] }, margin] },
  ]) {
    const incomplete = await run({ runner: async () => response });
    assert.equal(summary(reference, incomplete).status, "inconclusive");
    await assert.rejects(saveBaseline(dir, incomplete, { approval: "approved" }));
  }
});

test("missing or incompatible manifest, schema, completeness or IPC data is inconclusive", async t => {
  const dir = await directory(t);
  const source = await run();
  const check = async () => assert.equal(summary(await loadBaseline(dir), source).status, "inconclusive");
  await check();
  await saveBaseline(dir, source, { approval: "synthetic" });
  const path = join(dir, "manifest.json"), json = await readFile(path, "utf8");
  for (const change of [
    m => m.version++, m => delete m.approval, m => delete m.scope.securityContext,
    m => m.complete = false, m => m.accounting.push({ kind: "unmappedRow", row: 0 }),
    m => delete m.mappings[0].resultSets[0].mappings[0].columns, m => m.outputs.pop(), m => m.outputs[0].rowCount++,
    m => m.mappings[0].resultSets[0].mappings[0].columns[0].as = "Wrong",
    m => m.outputs[0].columns[0].type = "fixedDecimal",
  ]) {
    const manifest = JSON.parse(json);
    change(manifest);
    await writeFile(path, JSON.stringify(manifest));
    await check();
  }
  await writeFile(path, json);
  await writeFile(join(dir, "0.arrow"), "corrupt");
  await check();
});
