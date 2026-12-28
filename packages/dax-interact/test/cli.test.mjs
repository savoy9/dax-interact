import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { DaxClient, normalizeHighlightResult } from "dax-interact";
import { daxPlugin, resolveProject } from "dax-interact/build";
import { path, read, request, schema } from "./fixtures.mjs";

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
  assert.deepEqual(addedOutputColumns, [
    { ordinal: 0, table: "Trend Date", name: "Month Start", role: "sortHelper", dataType: "DateTime" },
  ]);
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

function projectCheck(cwd, status, ...args) {
  const check = ["check", ...args, "--json"];
  const options = { cwd, encoding: "utf8" };
  const node = spawnSync(process.execPath, [fileURLToPath(new URL("../dist/cli.js", import.meta.url)), ...check], options);
  assert.equal(node.status, status, node.stderr || node.stdout);
  if (status === 2) assert.equal(node.stdout, "");
  else assert.equal(node.stderr, "");
  if (process.env.DAX_INTERACT_CLI) {
    const native = spawnSync(process.env.DAX_INTERACT_CLI, check, options);
    assert.equal(native.status, status, native.stderr || native.stdout);
    assert.equal(native.stderr.trim(), node.stderr.trim());
    if (status === 2) assert.equal(native.stdout, "");
    else assert.deepEqual(JSON.parse(native.stdout), JSON.parse(node.stdout));
  }
  return status === 2 ? node.stderr : JSON.parse(node.stdout);
}

test("project resolution preserves explicit empty bindings on clear", async t => {
  const root = mkdtempSync(join(tmpdir(), "dax-empty-bindings-"));
  const client = new DaxClient();
  t.after(() => { client.dispose(); rmSync(root, { recursive: true, force: true }); });
  const dax = "EVALUATE ROW(";
  const settings = { bindings: {} };
  writeFileSync(join(root, "dax-interact.config.json"), JSON.stringify({ queries: { "bound.dax": settings } }));
  for (const file of ["bound.dax", "plain.dax"]) writeFileSync(join(root, file), dax);
  const [bound, plain] = await resolveProject(root);
  assert.equal(plain.config, undefined);
  const direct = await client.rewrite({ dax, ...settings });
  assert.equal(direct.status, "refused");
  const resolved = bound.config && JSON.parse(bound.config);
  assert.equal((await client.rewrite({ dax, ...resolved })).status, direct.status);
  assert.deepEqual(resolved, settings);
});

test("named uses share a template and consumer without inferring routing or overwriting expectations", async t => {
  const root = mkdtempSync(join(tmpdir(), "dax-bindings-"));
  const client = new DaxClient({ schema });
  t.after(() => { client.dispose(); rmSync(root, { recursive: true, force: true }); });
  const dax = `EVALUATE SELECTCOLUMNS('Account', "ID", 'Account'[Key], "Type", 'Account'[Account Type],
    "Sales", [Net sales EUR], "Ratio", DIVIDE([Net sales EUR], [Invoiced EUR]))`;
  const file = join(root, "detail.dax"), config = join(root, "dax-interact.config.json");
  const bindings = {
    amounts: { componentIds: ["summary", "detail"], groupingKeys: [{ name: "ID" }], highlightOutputs: [{ name: "Sales" }] },
    rates: { groupingKeys: [{ ordinal: 0 }, { name: "type" }], highlightOutputs: [{ ordinal: 3, missing: 0 }] },
  };
  const total = { componentIds: ["summary"], groupingKeys: [], highlightOutputs: [{ name: "Total" }] };
  const seed = await client.analyzeQuery(dax);
  const settings = { bindings, expectedOutputs: seed.outputColumns };
  const raw = JSON.stringify({ schema: "schema.json", queries: {
    "detail.dax": settings, "total.dax": { bindings: { grandTotal: total } },
  } });
  writeFileSync(config, raw);
  writeFileSync(join(root, "schema.json"), JSON.stringify(schema));
  writeFileSync(file, dax);
  writeFileSync(join(root, "total.dax"), 'EVALUATE ROW("Total", [Net sales EUR])');
  writeFileSync(join(root, "filter.dax"), dax);
  const [detail, filter, totals] = await resolveProject(root);
  assert.deepEqual(JSON.parse(detail.config), settings);
  assert.equal(filter.config, undefined);
  assert.deepEqual(JSON.parse(totals.config), { bindings: { grandTotal: total } });
  assert.deepEqual(projectCheck(root, 0)[0].analysis, seed);
  const plan = await client.prepare({ dax, ...settings });
  assert.deepEqual(plan.analysis, seed);
  assert.equal((await plan.rewrite({ highlights: request.filters })).status, "refused");
  const table = { columns: seed.outputColumns, rows: [[1, "A", 20, 2]] };
  for (const [use, expected] of [[bindings.amounts, [1, "A", null, 2]], [bindings.rates, [1, "A", 20, 0]]]) {
    const { groupingKeys, highlightOutputs } = use;
    const result = await plan.rewrite({ highlights: request.filters, highlightOutputs, highlightMode: "dualQuery" });
    assert.equal(result.dax, dax);
    const aligned = normalizeHighlightResult({ analysis: plan.analysis, groupingKeys, highlightOutputs,
      appliedStrategy: result.appliedStrategy, table, highlightTable: { ...table, rows: [] } });
    assert.deepEqual(aligned.highlighted.rows, [expected]);
  }
  plan.release();
  const changed = dax.replace('"Ratio"', '"Rate"');
  writeFileSync(file, changed);
  const mismatch = projectCheck(root, 1, "detail.dax")[0].analysis;
  assert.match(mismatch.diagnostics.find(d => d.code === "DAXR2025_QUERY_BINDING").message, /expectedOutputs\[3\]/);
  assert.deepEqual(await client.analyzeQuery({ dax: changed, ...settings }), mismatch);
  assert.equal((await client.rewrite({ dax: changed, defaultDax: dax, ...settings })).status, "refused");
  assert.equal((await client.rewrite(changed, { config: settings })).status, "refused");
  assert.equal(readFileSync(config, "utf8"), raw);
  assert.equal(readFileSync(file, "utf8"), changed);
});

test("init produces repeatable, unassigned projects in both CLIs", async t => {
  const root = mkdtempSync(join(tmpdir(), "dax-init-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const config = join(root, "dax-interact.config.json");
  const node = fileURLToPath(new URL("../dist/cli.js", import.meta.url));
  function init(status, ...args) {
    const options = { cwd: root, encoding: "utf8" };
    const result = spawnSync(process.execPath, [node, "init", ...args], options);
    assert.equal(result.status, status, result.stderr);
    const settings = readFileSync(config, "utf8");
    if (process.env.DAX_INTERACT_CLI) {
      if (!status) rmSync(config);
      const native = spawnSync(process.env.DAX_INTERACT_CLI, ["init", ...args], options);
      assert.equal(native.status, status, native.stderr);
      assert.equal(native.stdout, result.stdout);
      assert.equal(native.stderr, result.stderr);
      assert.equal(readFileSync(config, "utf8"), settings);
    }
    return result.stdout;
  }
  assert.match(init(0), /No \.dax files found/);
  assert.match(projectCheck(root, 2), /No \.dax/);
  writeFileSync(config, '{"strict":true}');
  init(2);
  init(2, "--force", "extra");
  assert.equal(readFileSync(config, "utf8"), '{"strict":true}');
  const query = join(root, "q.dax");
  writeFileSync(query, 'EVALUATE ROW("N", 1)');
  writeFileSync(join(root, "schema.json"), JSON.stringify(schema));
  const simple = init(0, "--force");
  assert.match(simple, /Named model: schema.json/);
  assert.equal((await resolveProject(root))[0].schema, undefined);
  assert.equal(projectCheck(root, 0).length, 1);

  mkdirSync(join(root, "archive", "Models"), { recursive: true });
  const mixed = "archive/Models/stock.json";
  writeFileSync(join(root, mixed), JSON.stringify(schema));
  const report = init(0, "--force");
  assert.equal(report.includes(`Named model: ${mixed}`), process.platform === "win32");
  const models = JSON.parse(readFileSync(config)).models;
  assert.equal(models[mixed]?.schema, process.platform === "win32" ? mixed : undefined);

  mkdirSync(join(root, "models"));
  mkdirSync(join(root, "dist"));
  writeFileSync(join(root, "models", "stock.json"), JSON.stringify(schema));
  writeFileSync(join(root, "models", "bad.json"), Buffer.from([0xff]));
  writeFileSync(join(root, "models", "missing.json"), "{");
  writeFileSync(join(root, "models", "model.sqlite"), "unopened");
  writeFileSync(join(root, "dist", "ignored.dax"), "EVALUATE @Missing");
  writeFileSync(join(root, "a.dax"), 'EVALUATE ROW("N", 2)');
  const multi = init(0, "--force");
  assert.equal(init(0, "--force"), multi);
  assert.match(multi, /Query: a.dax\nQuery: q.dax/);
  assert.match(multi, /Skipped models\/bad\.json: expected UTF-8\nSkipped models\/missing\.json/);
  assert.match(multi, /Skipped models\/missing.json/);
  assert.match(multi, /models\/model.sqlite/);
  assert.doesNotMatch(multi, /ignored/);
  const expected = ["models/stock.json", "schema.json"];
  if (process.platform === "win32") expected.unshift(mixed);
  assert.deepEqual(Object.keys(JSON.parse(readFileSync(config)).models), expected);
  assert.deepEqual((await resolveProject(root)).map(q => q.schema), [undefined, undefined]);
  assert.equal(projectCheck(root, 0).length, 2);

  const bom = join(root, "schema.json");
  writeFileSync(bom, "\uFEFF" + JSON.stringify(schema));
  assert.match(init(0, "--force"), /Named model: schema\.json/);
  writeFileSync(bom, "\uFEFF\uFEFF" + JSON.stringify(schema));
  assert.match(init(0, "--force"), /Skipped schema\.json:/);
  assert.equal(JSON.parse(readFileSync(config)).models["schema.json"], undefined);
});

test("project checks apply per-query settings from the nearest root in both CLIs", async t => {
  const parent = mkdtempSync(join(tmpdir(), "dax-project-"));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const root = join(parent, "app"), dir = join(root, "queries"), nested = join(dir, "detail");
  mkdirSync(nested, { recursive: true });
  const name = "dax-interact.config.json";
  writeFileSync(join(parent, name), '{"unknown":true}');
  const binding = table => ({ kind: "scalar", column: { table, column: "Id" } });
  for (const table of ["Sales", "Inventory"]) {
    writeFileSync(join(root, `${table}.json`), JSON.stringify({
      tables: [{ name: table }], columns: [{ table, name: "Id", dataType: "int64" }],
      relationships: [], measures: [],
    }));
  }
  const project = {
    version: 1, schema: "./Sales.json", strict: true, models: {
      stock: { schema: "Inventory.json" }, sales: { schema: "Sales.json" },
    },
    include: ["queries/**/*.dax"], exclude: ["queries/archive.dax"],
    queries: {
      "queries/detail/*.dax": { model: "stock", parameters: { Id: binding("Inventory") } },
      "queries/detail/sales.dax": { model: "sales", parameters: { Id: binding("Sales") } },
      "queries/loose.dax": { strict: false, parameters: { Extra: { kind: "scalar" } } },
    },
  };
  writeFileSync(join(root, name), JSON.stringify(project));
  for (const file of ["sales.dax", "stock.dax"]) writeFileSync(join(nested, file), 'EVALUATE ROW("Id", @Id)');
  for (const file of ["plain.dax", "loose.dax"]) writeFileSync(join(dir, file), 'EVALUATE ROW("N", 1)');
  writeFileSync(join(dir, "archive.dax"), "EVALUATE @Missing");
  writeFileSync(join(root, "outside.dax"), "EVALUATE @Missing");
  const all = projectCheck(nested, 0);
  assert.deepEqual(all.map(q => q.path), [join(nested, "sales.dax"), join(nested, "stock.dax"),
    join(dir, "loose.dax"), join(dir, "plain.dax")]);
  assert.ok(all[2].analysis.diagnostics.some(d => d.code === "DAXR2022_UNUSED_PARAMETER"));
  assert.ok(all[3].analysis.diagnostics.every(d => d.severity === "info"));
  const folder = projectCheck(nested, 0, ".");
  assert.deepEqual(folder.map(q => q.analysis), all.slice(0, 2).map(q => q.analysis));
  if (process.platform === "win32")
    assert.deepEqual(projectCheck(dir, 0, "DETAIL").map(q => q.analysis), folder.map(q => q.analysis));
  assert.deepEqual(projectCheck(nested, 1, "--strict"), all);
  const overridden = projectCheck(nested, 1, ".", "--schema", join("..", "..", "Sales.json"));
  assert.ok(overridden[1].analysis.diagnostics.some(d => d.code === "DAXR2021_BINDING"));
  assert.equal(projectCheck(nested, 1, join("..", "archive.dax"))[0].analysis.tier, "Incompatible");
  writeFileSync(join(nested, "single.json"), "{}");
  assert.ok(projectCheck(nested, 1, "sales.dax", "--config", "single.json")[0].analysis.diagnostics
    .some(d => d.code === "DAXR2020_UNBOUND_REQUIRED_PARAMETER"));
  assert.match(projectCheck(nested, 2, "--config", "single.json"), /single query file/);
  assert.deepEqual((await resolveProject(nested)).map(q => q.schema),
    ["Sales", "Inventory", "Sales", "Sales"].map(table => join(root, table + ".json")));
  const explicit = await resolveProject(nested, { schema: "custom.json", strict: false });
  assert.ok(explicit.every(q => !q.strict && q.schema === join(nested, "custom.json")));
});

test("Windows project checks match non-ASCII folder case and keep the requested alias",
  { skip: process.platform !== "win32" }, t => {
    const root = mkdtempSync(join(tmpdir(), "dax-project-case-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    writeFileSync(join(root, "dax-interact.config.json"), "{}");
    const dir = join(root, "queries");
    mkdirSync(dir);
    writeFileSync(join(dir, "query.dax"), 'EVALUATE ROW("N", 1)');
    symlinkSync(dir, join(root, "\u00c5"), "junction");
    const rows = projectCheck(root, 0, "\u00e5");
    assert.deepEqual(rows.map(q => q.path), [join("\u00e5", "query.dax")]);
  });

test("both CLIs reject stale declarations, conflicts and missing inputs without partial output", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-invalid-project-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const config = join(root, "dax-interact.config.json");
  writeFileSync(join(root, "q.dax"), 'EVALUATE ROW("N", 1)');
  assert.match(projectCheck(root, 2), /No dax-interact\.config\.json/);
  for (const [settings, error] of [
    [{ include: ["*.dax", "gone/**/*.dax"] }, /gone/],
    [{ queries: { "missing.dax": {} } }, /missing\.dax/],
    [{ queries: { "missing/*.dax": {} } }, /missing/],
    [{ exclude: ["q.dax"], queries: { "q.dax": {} } }, /matched 'q\.dax'/],
    [{ queries: { "q.dax": { parameters: { N: { kind: "scalar", typo: 1 } } } } }, /typo/],
    [{ models: { a: { schema: "a.json" }, b: { schema: "b.json" } },
      queries: { "*.dax": { model: "a" }, "q.*": { model: "b" } } }, /q\.dax: conflicting model/],
    [{ schema: "missing.json" }, /File not found: .*missing\.json/],
  ]) {
    writeFileSync(config, JSON.stringify(settings));
    assert.match(projectCheck(root, 2), error);
    assert.match(projectCheck(root, 2, "."), error);
  }
  projectCheck(root, 0, "--schema", path("schema.json"));
  assert.match(projectCheck(root, 2, "missing.dax", "--schema", path("schema.json")), /File not found: missing\.dax/);
});

test("project-relative globs do not match a parent segment of an explicit external file", t => {
  const parent = mkdtempSync(join(tmpdir(), "dax-external-"));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const root = join(parent, "app");
  mkdirSync(root);
  writeFileSync(join(root, "dax-interact.config.json"), JSON.stringify({
    queries: { "*/q.dax": { strict: true } },
  }));
  writeFileSync(join(parent, "q.dax"), 'EVALUATE ROW("N", 1)');
  const file = join("..", "q.dax");
  assert.equal(projectCheck(root, 0, file)[0].path, file);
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
    [`EVALUATE ROW("Selected", CALCULATE([Net sales EUR], ALLSELECTED('Account'[Key])))`, 0],
    [`EVALUATE ROW("N", COUNTROWS(ALLSELECTED('Account'[Key])))`, 1],
    [`EVALUATE ROW("Rank", RANKX(ALLNOBLANKROW('Account'[Key]), [Net sales EUR]))`, 0],
    [`EVALUATE ROW("Total", CALCULATE([Net sales EUR], ALLEXCEPT('Account', 'Account'[Key])))`, 1],
    [`EVALUATE ROW("Total", CALCULATE([Net sales EUR], ALLCROSSFILTERED('Invoices')))`, 1],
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
