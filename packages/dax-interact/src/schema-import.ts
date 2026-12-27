import { closeSync, existsSync, openSync, readFileSync, realpathSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { dirname, join } from "node:path";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";

const views = ["--tables", "--columns", "--relationships", "--measures"];
const sqliteHint = "Catalog import requires node:sqlite with read-only support (Node 22.13+). Upgrade Node or supply the four INFO.VIEW JSON files.";

async function readCatalog(path: string) {
  const [major, minor] = process.versions.node.split(".").map(Number);
  // Earlier experimental builds can silently ignore the readOnly option.
  if (major < 22 || major === 22 && minor < 12 || major === 23 && minor < 1) throw new Error(sqliteHint);
  const { DatabaseSync } = await import("node:sqlite").catch((error: unknown) => {
    if (error instanceof Error && "code" in error && error.code === "ERR_UNKNOWN_BUILTIN_MODULE")
      throw new Error(sqliteHint, { cause: error });
    throw error;
  });
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    db.exec("BEGIN");
    const status = db.prepare("SELECT * FROM catalog_status LIMIT 2").all();
    if (status.length !== 1) throw new Error("Expected exactly one catalog_status row.");
    if (status[0].format_version !== 3)
      throw new Error(`Unsupported catalog_status.format_version ${status[0].format_version}; expected 3. Refresh with query-schema --refresh.`);
    if (status[0].status !== "complete" || status[0].incomplete !== 0)
      throw new Error("Incomplete catalog. Refresh with query-schema --refresh.");
    const rows = (sql: string) => JSON.stringify(db.prepare(sql).all());
    const hasMeasureType = db.prepare("PRAGMA table_info(info_view_measures)").all()
      .some(column => typeof column.name === "string" && column.name.toLowerCase() === "datatype");
    return [
      rows("SELECT Name, IsHidden, CalculationGroupPrecedence FROM info_view_tables"),
      rows("SELECT [Table], Name, DataType, SortByColumn, IsKey, IsHidden FROM info_view_columns"),
      rows(`SELECT FromTable, FromColumn, ToTable, ToColumn, FromCardinality, ToCardinality,
        CrossFilteringBehavior, IsActive FROM info_view_relationships`),
      rows(`SELECT [Table], Name${hasMeasureType ? ", DataType AS DataType" : ""} FROM info_view_measures`),
    ];
  } finally {
    db.close();
  }
}

export function publish(path: string, contents: string) {
  const temp = join(dirname(path), `.dax-schema-${randomUUID()}.tmp`);
  const fd = openSync(temp, "wx");
  try {
    try { writeFileSync(fd, contents); }
    finally { closeSync(fd); }
    renameSync(temp, path);
  } catch (error) {
    unlinkSync(temp);
    throw error;
  }
}

export async function importSchema(engine: WasmEngine, args: string[]) {
  const options = new Map<string, string>();
  for (let i = 0; i < args.length; i += 2) {
    const flag = args[i], value = args[i + 1];
    if (![...views, "--catalog", "--case-sensitive", "--output"].includes(flag) || !value || value.startsWith("--"))
      throw new Error(`Invalid or incomplete option: ${flag}`);
    if (options.has(flag)) throw new Error(`Duplicate option: ${flag}`);
    options.set(flag, value);
  }
  const sensitive = options.get("--case-sensitive");
  if (sensitive !== "true" && sensitive !== "false")
    throw new Error('--case-sensitive true|false is required. Confirm the model setting. Suggested probe (unverified on case-sensitive models): EVALUATE ROW("Insensitive", "a" = "A")');
  const catalog = options.get("--catalog"), output = options.get("--output");
  if (catalog ? views.some(flag => options.has(flag)) : !views.every(flag => options.has(flag)))
    throw new Error("Supply either --catalog or all of --tables, --columns, --relationships and --measures.");
  const inputs = catalog ? [catalog] : views.map(flag => options.get(flag)!);
  if (output && existsSync(output)) {
    const target = realpathSync.native(output);
    if (inputs.some(path => realpathSync.native(path) === target))
      throw new Error("--output must not replace an input file.");
  }
  const [tables, columns, relationships, measures] = catalog
    ? await readCatalog(catalog)
    : inputs.map(path => new TextDecoder("utf-8", { fatal: true }).decode(readFileSync(path)));
  const schema = engine.cliImportSchema(tables, columns, relationships, measures, sensitive === "true");
  if (output) publish(output, schema);
  else process.stdout.write(schema);
}
