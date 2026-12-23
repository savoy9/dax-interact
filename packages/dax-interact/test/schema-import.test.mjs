import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const cli = fileURLToPath(new URL("../dist/cli.js", import.meta.url));
const node = [process.execPath, cli];
const commands = process.env.DAX_INTERACT_CLI ? [node, [process.env.DAX_INTERACT_CLI]] : [node];
const options = ["--case-sensitive", "true"];
const json = ["tables", "columns", "relationships", "measures"].flatMap(view => [`--${view}`, `${view}.json`]);

function run(cwd, [exe, ...prefix], status, ...args) {
  const result = spawnSync(exe, [...prefix, ...args], { cwd, encoding: "utf8" });
  assert.equal(result.status, status, result.stderr || result.stdout);
  if (status === 2) assert.equal(result.stdout, "");
  return result;
}

function fixture(t) {
  const cwd = mkdtempSync(join(tmpdir(), "dax-import-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const views = {
    tables: [
      { Name: "Sales", IsHidden: false, CalculationGroupPrecedence: null },
      { Name: "Date", IsHidden: true, CalculationGroupPrecedence: null },
    ],
    columns: [
      { Table: "Sales", Name: "Ship", DataType: "Integer", IsKey: false, IsHidden: true, SortByColumn: null },
      { Table: "Sales", Name: "Order", DataType: "Integer", IsKey: false, IsHidden: true, SortByColumn: null },
      { Table: "Date", Name: "Month", DataType: "Text", IsKey: false, IsHidden: false, SortByColumn: "Key" },
      { Table: "Date", Name: "Key", DataType: "Integer", IsKey: true, IsHidden: true, SortByColumn: null },
    ],
    relationships: ["Ship", "Order"].map(FromColumn => ({
      FromTable: "Sales", FromColumn, ToTable: "Date", ToColumn: "Key", FromCardinality: "Many",
      ToCardinality: "One", CrossFilteringBehavior: "BothDirections", IsActive: FromColumn === "Order",
    })),
    measures: [{ Table: "Sales", Name: "Total", Expression: "not exported" }],
  };
  function save(view, payload) {
    writeFileSync(join(cwd, `${view}.json`), JSON.stringify(payload));
  }
  for (const [view, objects] of Object.entries(views)) {
    const columns = Object.keys(objects[0]).map(key => ({ name: `[${key}]` }));
    save(view, { status: "success", table: { columns, rows: objects.map(Object.values) } });
  }
  return { cwd, views, save };
}

test("Rayfin positional and object rows give identical sorted native and Node snapshots", t => {
  const { cwd, views, save } = fixture(t);
  const expected = run(cwd, node, 0, "schema", "import", ...json, ...options).stdout;
  const schema = JSON.parse(expected);
  assert.equal(schema.caseSensitive, true);
  assert.deepEqual(schema.tables.map(row => row.name), ["Date", "Sales"]);
  assert.deepEqual(schema.columns.map(row => row.name), ["Key", "Month", "Order", "Ship"]);
  assert.equal(schema.columns[1].sortByColumn, "Key");
  assert.deepEqual(schema.measures, [{ table: "Sales", name: "Total" }]);
  assert.deepEqual(schema.relationships[0], { fromTable: "Sales", fromColumn: "Order", toTable: "Date",
    toColumn: "Key", fromCardinality: "Many", toCardinality: "One", crossFilterBehavior: "BothDirections", isActive: true });
  assert.equal(schema.relationships[1].isActive, false);
  writeFileSync(join(cwd, "query.dax"), "EVALUATE VALUES('Date'[Month])");
  writeFileSync(join(cwd, "request.json"), "{}");
  for (const cmd of commands) {
    assert.equal(run(cwd, cmd, 0, "schema", "import", ...json, ...options, "--output", "schema.json").stdout, "");
    assert.equal(readFileSync(join(cwd, "schema.json"), "utf8"), expected);
    run(cwd, cmd, 0, "check", "query.dax", "--schema", "schema.json");
    const rewrite = run(cwd, cmd, 0, "rewrite", "query.dax", "--schema", "schema.json", "--request", "request.json", "--json");
    assert.equal(JSON.parse(rewrite.stdout).appliedStrategy.usedSchema, true);
  }
  for (const [view, rows] of Object.entries(views)) save(view, rows.reverse());
  for (const cmd of commands) assert.equal(run(cwd, cmd, 0, "schema", "import", ...json, ...options).stdout, expected);
});

test("schema import refuses partial results, missing fields and broken references without publishing", t => {
  const { cwd, views, save } = fixture(t);
  const output = join(cwd, "schema.json");
  for (const cmd of commands) {
    const fail = (...args) => run(cwd, cmd, 2, "schema", "import", ...args, "--output", "schema.json");
    assert.match(fail(...json).stderr, /EVALUATE ROW\("Insensitive", "a" = "A"\)/);
    fail(...json, "--case-sensitive", "yes");
    fail(...json, ...options, ...options);
    fail(...json.slice(0, -2), ...options);
    fail(...json, ...options, "--catalog", "model.sqlite");
    for (const [view, bad] of [
      ["tables", []],
      ["columns", { table: { columns: [{ name: "Name" }], rows: [["X", "extra"]] } }],
      ["columns", { table: { truncated: true, rows: views.columns } }],
      ["columns", views.columns.map(c => ({ ...c, SortByColumn: "unknown" }))],
      ["columns", views.columns.map(c => ({ ...c, SortByColumn: undefined }))],
      ["relationships", [{ ...views.relationships[0], FromColumn: "missing" }]],
      ["relationships", [{ ...views.relationships[0], FromCardinality: null }]],
      ["relationships", [{ ...views.relationships[0], CrossFilteringBehavior: "unknown" }]],
      ["relationships", [{ ...views.relationships[0], IsActive: undefined }]],
      ["relationships", { table: { columns: [{ name: "Name" }], rows: [] } }],
      ["relationships", [...views.relationships, { ...views.relationships[0], ToTable: "DATE" }]],
      ["measures", { status: "error", table: { rows: [] } }],
    ]) {
      save(view, bad);
      fail(...json, ...options);
      assert.equal(existsSync(output), false);
      save(view, views[view]);
    }
    run(cwd, cmd, 2, "schema", "import", ...json, ...options, "--output", ".");
    assert.equal(readdirSync(cwd).length, 4);
  }
});

test("v3 SQLite import matches JSON; other formats and incomplete catalogs preserve existing output", async t => {
  let db;
  t.after(() => db?.close());
  const { cwd, views } = fixture(t);
  const catalog = ["schema", "import", "--catalog", "model.sqlite", ...options, "--output", "schema.json"];
  const [major, minor] = process.versions.node.split(".").map(Number);
  if (major === 22 && minor < 13 || major === 23 && minor < 4) {
    assert.match(run(cwd, node, 2, ...catalog).stderr, /node:sqlite/);
    return;
  }
  if (process.allowedNodeEnvironmentFlags.has("--no-experimental-sqlite")) {
    const disabled = [process.execPath, "--no-experimental-sqlite", cli];
    assert.match(run(cwd, disabled, 2, ...catalog).stderr, /node:sqlite/);
    run(cwd, disabled, 0, "schema", "import", ...json, ...options);
  }
  const { DatabaseSync } = await import("node:sqlite");
  db = new DatabaseSync(join(cwd, "model.sqlite"));
  db.exec(`CREATE TABLE catalog_status(status TEXT, incomplete INTEGER, notes TEXT, format_version INTEGER);
    INSERT INTO catalog_status VALUES ('complete', 0, '[]', 3)`);
  for (const [view, rows] of Object.entries(views)) {
    const keys = Object.keys(rows[0]);
    db.exec(`CREATE TABLE info_view_${view} (${keys.map(k => `[${k}]`).join(",")})`);
    const insert = db.prepare(`INSERT INTO info_view_${view} VALUES (${keys.map(() => "?").join(",")})`);
    for (const row of rows.reverse()) insert.run(...Object.values(row).map(v => typeof v === "boolean" ? Number(v) : v));
  }
  const expected = run(cwd, node, 0, "schema", "import", ...json, ...options).stdout;
  assert.equal(run(cwd, node, 0, ...catalog).stdout, "");
  const output = join(cwd, "schema.json");
  assert.equal(readFileSync(output, "utf8"), expected);
  db.exec("ALTER TABLE info_view_measures ADD COLUMN DataType TEXT; UPDATE info_view_measures SET DataType = 'Currency'");
  run(cwd, node, 0, ...catalog);
  assert.deepEqual(JSON.parse(readFileSync(output, "utf8")).measures,
    [{ table: "Sales", name: "Total", dataType: "Currency" }]);
  writeFileSync(output, "keep");
  for (const [sql, error] of [
    ["UPDATE catalog_status SET format_version = 4", /format_version 4/],
    ["UPDATE catalog_status SET format_version = 3, incomplete = 1", /incomplete/i],
    ["UPDATE catalog_status SET status = 'incomplete', incomplete = 0", /incomplete/i],
    ["UPDATE catalog_status SET status = 'complete'; DROP TABLE info_view_measures", /info_view_measures/],
  ]) {
    db.exec(sql);
    assert.match(run(cwd, node, 2, ...catalog).stderr, error);
    assert.equal(readFileSync(output, "utf8"), "keep");
  }
});
