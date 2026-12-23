import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { DaxClient } from "dax-interact";
import { daxPlugin } from "dax-interact/build";
import { path, read, schema } from "./fixtures.mjs";

function cli(status, ...args) {
  const child = spawnSync(process.execPath, [fileURLToPath(new URL("../dist/cli.js", import.meta.url)), ...args],
    { encoding: "utf8" });
  assert.equal(child.status, status, child.stderr || child.stdout);
  return child;
}

test("prepared output identity matches a synthetic connector result and both JSON CLIs", async t => {
  const { query, table } = JSON.parse(readFileSync(new URL("./output-result.json", import.meta.url), "utf8"));
  const root = mkdtempSync(join(tmpdir(), "dax-outputs-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "query.dax"), model = join(root, "schema.json"), input = join(root, "request.json");
  const typed = structuredClone(schema);
  typed.measures.find(m => m.name === "Net sales EUR").dataType = "Currency";
  const request = { orderBy: [{ column: { table: "Trend Date", column: "Year Month" } }] };
  writeFileSync(file, query);
  writeFileSync(model, JSON.stringify(typed));
  writeFileSync(input, JSON.stringify(request));
  const client = new DaxClient({ schema: typed });
  t.after(() => client.dispose());
  const plan = await client.prepare(query);
  const { analysis } = plan;
  assert.deepEqual(await client.analyzeQuery(query), analysis);
  assert.equal(analysis.outputColumnsComplete, true);
  assert.deepEqual(analysis.outputColumns.map(({ table, name }) => `${table ?? ""}[${name}]`),
    table.columns.map(c => c.name));
  assert.deepEqual(analysis.outputColumns.map(c => table.rows[0][c.ordinal]), ["2026-01", 7, 14]);
  assert.equal(analysis.outputColumns[1].dataType, "Currency");
  assert.equal(analysis.outputColumns[2].lineage.kind, "derived");
  const { addedOutputColumns } = await plan.rewrite(request);
  assert.deepEqual(addedOutputColumns, [{ ordinal: 0, table: "Trend Date", name: "Month Start", role: "sortHelper" }]);
  assert.equal((await plan.rewrite()).addedOutputColumns, undefined);
  plan.release();
  for (const [command, extra] of [["check", []], ["rewrite", ["--request", input]]]) {
    const args = [command, file, "--schema", model, "--json", ...extra];
    const verify = result => command === "check" ? assert.deepEqual(result[0].analysis, analysis)
      : assert.deepEqual(result.addedOutputColumns, addedOutputColumns);
    verify(JSON.parse(cli(0, ...args).stdout));
    if (process.env.DAX_INTERACT_CLI) {
      const native = spawnSync(process.env.DAX_INTERACT_CLI, args, { encoding: "utf8" });
      assert.equal(native.status, 0, native.stderr || native.stdout);
      verify(JSON.parse(native.stdout));
    }
  }
});

test("explain reads the shared catalog and rejects unknown or malformed codes", () => {
  const catalog = JSON.parse(readFileSync(new URL("../../../crates/dax-interact-cli/src/diagnostics.json", import.meta.url)));
  const entry = catalog.find(d => d.code === "DAXR1002_UNKNOWN_REFERENCE");
  assert.deepEqual(JSON.parse(cli(0, "explain", "DAXR1002", "--json").stdout), entry);
  const text = cli(0, "explain", entry.code).stdout;
  for (const value of [entry.severity, entry.cause, entry.example.dax, entry.fix, entry.escapeHatch])
    assert.ok(text.includes(value));
  const bad = cli(2, "explain", "DAXR1002_WRONG");
  assert.equal(bad.stdout, "");
  assert.match(bad.stderr, /Unknown diagnostic code: DAXR1002_WRONG/);
  cli(2, "explain");
  cli(2, "explain", entry.code, "--strict");
  if (process.env.DAX_INTERACT_CLI) {
    const native = spawnSync(process.env.DAX_INTERACT_CLI, ["explain", entry.code], { encoding: "utf8" });
    assert.equal(native.status, 0, native.stderr);
    assert.equal(native.stdout, text);
  }
});

test("strict check locates only real Rayfin filter comments and leaves the template alone", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-marker-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "query.dax");
  const marker = "/*__FILTER_ARGUMENTS__*/";
  const prefix = `ROW("😀", "${marker}") `;
  const dax = `-- ${marker}\r\nEVALUATE\r\n${prefix}${marker}\r\n  ${marker}`;
  writeFileSync(file, dax);
  const args = ["check", file, "--schema", path("schema.json"), "--strict"];
  const code = "DAXR3040_RAYFIN_FILTER_MARKER";
  const { stderr } = cli(0, ...args);
  assert.ok(stderr.includes(`dax-interact explain ${code}`));
  const result = cli(0, ...args, "--json");
  assert.equal(result.stderr, "");
  const diagnostics = JSON.parse(result.stdout)[0].analysis.diagnostics.filter(d => d.code === code);
  assert.deepEqual(diagnostics.map(d => [d.severity, d.span]), [
    ["info", { line: 3, col: prefix.length + 1, length: marker.length }],
    ["info", { line: 4, col: 3, length: marker.length }],
  ]);
  if (process.env.DAX_INTERACT_CLI) {
    const native = spawnSync(process.env.DAX_INTERACT_CLI, [...args, "--json"], { encoding: "utf8" });
    assert.equal(native.status, 0, native.stderr);
    assert.deepEqual(JSON.parse(native.stdout), JSON.parse(result.stdout));
  }
  assert.equal(readFileSync(file, "utf8"), dax);
  assert.match(cli(1, "check", file, "--strict").stderr, /DAXR3001_SCHEMA_UNAVAILABLE/);
});

test("schema diff reports a new warning and only breaks strict checks", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-diff-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const old = join(root, "old.json"), next = join(root, "new.json"), file = join(root, "query.dax");
  const model = {
    tables: [{ name: "T" }, { name: "U" }], measures: [],
    columns: [{ table: "T", name: "K" }, { table: "U", name: "K" }],
    relationships: [{ fromTable: "T", fromColumn: "K", toTable: "U", toColumn: "K", isActive: true }],
  };
  writeFileSync(old, JSON.stringify(model));
  model.relationships[0].isActive = false;
  writeFileSync(next, JSON.stringify(model));
  writeFileSync(file, `EVALUATE ROW("Share", DIVIDE(COUNTROWS('T'), COUNTROWS(ALL('U'))))`);
  const diff = ["schema", "diff", old, next, root];
  for (const strict of [false, true]) {
    const args = [...diff, "--json", ...(strict ? ["--strict"] : [])];
    const status = strict ? 1 : 0;
    const { stdout, stderr } = cli(status, ...args);
    assert.equal(stderr, "");
    const report = JSON.parse(stdout);
    assert.equal(report.breaking, strict);
    assert.equal(report.objects[0].kind, "relationship");
    assert.equal(report.objects[0].new.isActive, false);
    assert.equal(report.queries[0].path, file);
    assert.equal(report.queries[0].breaking, strict);
    assert.equal(report.queries[0].old.tier, report.queries[0].new.tier);
    assert.ok(report.queries[0].new.diagnostics.some(d => d.code === "DAXR3010_FILTER_RESET"));
    if (process.env.DAX_INTERACT_CLI) {
      const native = spawnSync(process.env.DAX_INTERACT_CLI, args, { encoding: "utf8" });
      assert.equal(native.status, status, native.stderr || native.stdout);
      assert.deepEqual(JSON.parse(native.stdout), report);
    }
  }
  assert.match(cli(1, ...diff, "--strict").stdout, /BREAK .*query\.dax: Canonical -> Canonical/);
  assert.deepEqual(JSON.parse(cli(0, "schema", "diff", old, old, file, "--json").stdout),
    { objects: [], queries: [], breaking: false });
  cli(2, ...diff, "--schema", old);
  cli(2, ...diff, "--config", old);
  writeFileSync(next, "null");
  assert.equal(cli(2, ...diff, "--json").stdout, "");
});

test("check keeps relative directory prefixes and follows platform extension matching", t => {
  const root = mkdtempSync("dax-cli-");
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "nested"));
  const files = ["first.dax", join("nested", "second.dax"), join("nested", "third.DAX")];
  for (const name of files) writeFileSync(join(root, name), 'EVALUATE ROW("A", 1)');
  const expected = process.platform === "win32" ? files : files.slice(0, 2);
  for (const prefix of [`./${root}/`, `.${sep}${root}`]) {
    const results = JSON.parse(cli(0, "check", prefix, "--json").stdout);
    const base = prefix.endsWith("/") ? prefix : prefix + sep;
    assert.deepEqual(results.map(r => r.path), expected.map(name => base + name));
  }
});

test("check follows each directory alias without following ancestor cycles", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-alias-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dir = join(root, "queries");
  mkdirSync(dir);
  writeFileSync(join(dir, "query.dax"), 'EVALUATE ROW("A", 1)');
  symlinkSync(dir, join(root, "other"), "junction");
  symlinkSync(root, join(dir, "back"), "junction");
  const results = JSON.parse(cli(0, "check", root, "--json").stdout);
  assert.deepEqual(results.map(r => r.path), ["other", "queries"].map(name => join(root, name, "query.dax")));
});

test("check includes linked query files under their visible names", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-link-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const target = join(root, "input.txt"), alias = join(root, "visible.dax");
  writeFileSync(target, "EVALUATE @Missing");
  try { symlinkSync(target, alias, "file"); }
  catch (error) {
    if (process.platform === "win32" && error.code === "EPERM") return t.skip("File links require Windows developer mode.");
    throw error;
  }
  if (process.platform !== "win32") symlinkSync("loop.dax", join(root, "loop.dax"));
  assert.deepEqual(JSON.parse(cli(1, "check", root, "--json").stdout).map(row => row.path), [alias]);
});

test("check skips unavailable symlink targets but still checks accessible queries",
  { skip: process.platform === "win32" }, t => {
    const root = mkdtempSync(join(tmpdir(), "dax-unavailable-"));
    const queries = join(root, "queries"), denied = join(root, "denied");
    mkdirSync(queries);
    mkdirSync(denied);
    t.after(() => {
      chmodSync(denied, 0o700);
      rmSync(root, { recursive: true, force: true });
    });
    const file = join(queries, "query.dax");
    writeFileSync(file, 'EVALUATE ROW("A", 1)');
    symlinkSync(join(file, "child.dax"), join(queries, "unavailable.dax"));
    if (process.getuid() !== 0) {
      writeFileSync(join(denied, "private.dax"), "EVALUATE @Missing");
      symlinkSync(join(denied, "private.dax"), join(queries, "private.dax"));
      chmodSync(denied, 0);
      cli(2, "check", denied);
    }
    const args = ["check", queries, "--json"];
    const expected = JSON.parse(cli(0, "check", file, "--json").stdout);
    if (process.env.DAX_INTERACT_CLI) {
      const native = spawnSync(process.env.DAX_INTERACT_CLI, args, { encoding: "utf8" });
      assert.equal(native.status, 0, native.stderr);
      assert.deepEqual(JSON.parse(native.stdout), expected);
    }
    assert.deepEqual(JSON.parse(cli(0, ...args).stdout), expected);
  });

test("check recurses in order, enforces strict warnings and distinguishes input failures", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-cli-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  cli(2, "check", root);
  const file = join(root, "test.dax");
  writeFileSync(file, 'EVALUATE ROW("A", 1)');
  assert.match(cli(1, "check", file, "--strict").stderr, /DAXR3001/);
  const results = JSON.parse(cli(0, "check", path("."), "--schema", path("schema.json"), "--json").stdout);
  assert.equal(results.length, 6);
  assert.deepEqual(results.map(r => r.path), results.map(r => r.path).sort());
  assert.ok(results.every(r => r.analysis.tier === "Canonical"));
  cli(2, "check", root, "--config", path("empty-config.json"));
  cli(2, "check", file, "--json", "--json");
  cli(2, "rewrite", file, "--request", path("schema.json"));
  cli(2, "rewrite", file, "--request", file);
  cli(2, "bench", file, "--request", path("request.json"), "--iterations", "0");
  writeFileSync(file, "EVALUATE @Missing");
  cli(1, "check", file);
  const refused = JSON.parse(cli(1, "rewrite", file, "--request", path("request.json"), "--json").stdout);
  assert.equal(refused.status, "refused");
  assert.equal("dax" in refused, false);
  const diagnostic = refused.diagnostics.find(d => d.code === "DAXR2020_UNBOUND_REQUIRED_PARAMETER");
  assert.equal(diagnostic.severity, "error");
  assert.deepEqual(diagnostic.span, { line: 1, col: 10, length: 8 });
  assert.ok(diagnostic.fixHint.length);
  assert.match(cli(1, "bench", file, "--request", path("request.json")).stderr, /DAXR/);
});

test("strict Node, native and Vite checks agree on filter resets", async t => {
  const root = mkdtempSync(join(tmpdir(), "dax-resets-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "query.dax");
  const options = { schema: path("schema.json"), strict: true };
  const readme = readFileSync(new URL("../../../README.md", import.meta.url), "utf8").replaceAll("\r\n", "\n");
  const trend = readme.split("```dax\n")[1].split("```")[0];
  for (const [query, status] of [
    [trend, 0],
    [`EVALUATE ROW("Share", DIVIDE([Net sales EUR], CALCULATE([Net sales EUR], REMOVEFILTERS('Customers'))))`, 0],
    [`EVALUATE ROW("Rank", RANKX(ALL('Customers'[Key]), [Net sales EUR]))`, 0],
    [`EVALUATE ROW("Total", CALCULATE([Net sales EUR], ALL('Customers')))`, 1],
    [`EVALUATE ROW("Count", COUNTROWS(ALL('Customers')))`, 1],
    [`EVALUATE ROW("N", COUNTROWS(SUMMARIZECOLUMNS('Customers'[Key], ALL('Customers'))))`, 1],
    [`DEFINE\n-- @dax-interact: ignore-filters\nVAR n = [Net sales EUR]\nVAR aliasN = n\nEVALUATE ROW("Share", DIVIDE(aliasN, CALCULATE([Net sales EUR], ALL('Customers'))))`, 1],
    [`EVALUATE ROW("Share", DIVIDE(COUNTROWS('Regions'), COUNTROWS(ALL('Customers'))))`, 1],
  ]) {
    writeFileSync(file, query);
    const args = ["check", file, "--schema", options.schema, "--strict", "--json"];
    const results = JSON.parse(cli(status, ...args).stdout);
    const resets = results[0].analysis.diagnostics.filter(d => d.code === "DAXR3010_FILTER_RESET");
    assert.equal(resets.length, status, query);
    if (process.env.DAX_INTERACT_CLI) {
      const native = spawnSync(process.env.DAX_INTERACT_CLI, args, { encoding: "utf8" });
      assert.equal(native.status, status, native.stderr || native.stdout);
      assert.deepEqual(JSON.parse(native.stdout), results);
    }
    const check = daxPlugin([file], options).buildStart();
    if (status) await assert.rejects(check, /DAXR3010_FILTER_RESET/);
    else await check;
  }

  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const result = await client.rewrite(trend, {
    filters: [{ kind: "set", column: { table: "Trend Date", column: "Year Month" }, values: ["2026-01"] }],
  });
  assert.match(result.dax, /VAR __ix_f1 = TREATAS\(\{ "2026-01" \}, 'Trend Date'\[Year Month\]\)/);
  assert.match(result.dax, /KEEPFILTERS\(FILTER\(\s+ALL\('Trend Date'\),.*?\)\),\s+KEEPFILTERS\(__ix_f1\), "Sales"/s);
  assert.equal(result.dax.match(/KEEPFILTERS\(__ix_f1\)/g).length, 3);
  // Pre-classification rewrite of the README example, including its final newline.
  assert.equal(result.stateHash, "3CEEF7BC13979D6BCECCCA8619B5EF2FE103D9D6A8A5E18416D8A2EB46C7F6B9");
});

test("separate and inline bindings preserve numeric tokens across the CLI boundary", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-config-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "query.dax"), config = join(root, "config.json"), request = join(root, "request.json");
  writeFileSync(file, 'EVALUATE ROW("Value", @N)');
  const bindings = '{"parameters":{"N":{"kind":"scalar"}}}';
  writeFileSync(config, bindings);
  writeFileSync(request, '{"parameters":{"N":9007199254740993}}');
  const args = [file, "--request", request, "--config", config];
  assert.match(cli(0, "rewrite", ...args).stdout, /9007199254740993/);
  writeFileSync(request, `{"config":${bindings},"parameters":{"N":1}}`);
  cli(2, "rewrite", ...args);
  cli(0, "bench", file, "--request", request, "--iterations", "1");
});

test("rewrite and bench reject invalid overwritten request and config members", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-duplicates-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "query.dax"), request = join(root, "request.json"), config = join(root, "config.json");
  writeFileSync(file, 'EVALUATE ROW("N", 1)');
  for (const [raw, settings] of [
    [String.raw`{"parameters":{"N":"\ud800","N":"ok"}}`],
    ['{"filters":false,"filters":[]}'],
    ['{"config":{"parameters":1},"config":{}}'],
    ["{}", String.raw`{"parameters":{"N":{"kind":"scalar","default":"\ud800","default":"ok"}}}`],
  ]) {
    writeFileSync(request, raw);
    if (settings) writeFileSync(config, settings);
    for (const command of ["rewrite", "bench"]) {
      const args = [command, file, "--request", request, ...(settings ? ["--config", config] : [])];
      const result = cli(2, ...args);
      assert.equal(result.stdout, "");
      if (process.env.DAX_INTERACT_CLI) {
        const native = spawnSync(process.env.DAX_INTERACT_CLI, args, { encoding: "utf8" });
        assert.equal(native.status, result.status, native.stderr);
        assert.equal(native.stdout, result.stdout);
      }
    }
  }
});

test("rewrite JSON agrees with the SDK and bench measures prepared queries", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const args = [path("invoice-lines.dax"), "--request", path("sort.json"), "--schema", path("schema.json"),
    "--config", path("empty-config.json")];
  const { metrics, ...result } = JSON.parse(cli(0, "rewrite", ...args, "--json").stdout);
  const { metrics: sdkMetrics, ...expected } = await client.rewrite(read("invoice-lines.dax"), JSON.parse(read("sort.json")));
  assert.deepEqual(result, expected);
  assert.deepEqual(Object.keys(metrics).sort(), ["prepareMs", "rewriteMs", "totalMs"]);
  const stats = JSON.parse(cli(0, "bench", ...args, "--iterations", "3").stdout);
  assert.equal(stats.iterations, 3);
  assert.ok(stats.prepareMs >= 0 && stats.p95Ms >= stats.p50Ms && stats.meanMs > 0);
});
