import { isUtf8 } from "node:buffer";
import { lstatSync, readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { publish } from "./schema-import.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";

export const configName = "dax-interact.config.json";

export function read(path: string) {
  try { return readFileSync(path, "utf8").replace(/^\uFEFF/, ""); }
  catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT")
      throw new Error(`File not found: ${path}`, { cause: error });
    throw error;
  }
}

export function initProject(engine: WasmEngine, args: string[]) {
  if (args.length && (args.length !== 1 || args[0] !== "--force"))
    throw new Error("Usage: dax-interact init [--force]");
  const force = args.length === 1;
  const existing = lstatSync(configName, { throwIfNoEntry: false });
  if (existing && !existing.isFile()) throw new Error(`${configName} is not a regular file.`);
  if (existing && !force) throw new Error(`${configName} already exists. Use --force to replace it.`);
  const windows = process.platform === "win32";
  const queries: string[] = [], catalogs: string[] = [];
  const snapshots: Record<string, string | null> = {};
  function scan(dir: string, inModels: boolean) {
    for (const entry of readdirSync(dir || ".", { withFileTypes: true })) {
      const name = windows ? entry.name.toLowerCase() : entry.name;
      const file = dir ? `${dir}/${entry.name}` : entry.name;
      if (entry.isDirectory()) {
        if (![".git", "node_modules", "dist", "target"].includes(name)) scan(file, inModels || name === "models");
      } else if (entry.isFile()) {
        if (extname(name) === ".dax") queries.push(file);
        else if (name === "model.sqlite") catalogs.push(file);
        else if (name === "schema.json" || name.endsWith("-schema.json") || name.endsWith(".schema.json") ||
            inModels && name.endsWith(".json")) {
          const bytes = readFileSync(file);
          snapshots[file] = isUtf8(bytes) ? bytes.toString("utf8") : null;
        }
      }
    }
  }
  scan("", false);
  const [contents, report]: [string, string] = JSON.parse(
    engine.cliInitProject(queries, JSON.stringify(snapshots), catalogs, windows));
  if (force) publish(configName, contents);
  else writeFileSync(configName, contents, { flag: "wx" });
  console.log(report);
}

export interface ProjectQuery {
  path: string;
  schema?: string;
  strict: boolean;
  /** QueryConfig JSON, preserving large numeric defaults. */
  config?: string;
}

export function discover(start: string) {
  for (let dir = resolve(start); ; dir = dirname(dir)) {
    const path = join(dir, configName);
    if (lstatSync(path, { throwIfNoEntry: false })) return path;
    if (dirname(dir) === dir) return undefined;
  }
}

function linkTarget(path: string) {
  try { return statSync(path, { throwIfNoEntry: false }); }
  catch (error) {
    // Native Path::is_file/is_dir both return false when target metadata is unavailable.
    if (error instanceof Error && "syscall" in error && error.syscall === "stat") return undefined;
    throw error;
  }
}

function prefix(path: string) {
  return path.endsWith(sep) || path.endsWith("/") ? path : path + sep;
}

export interface InventoryOptions {
  foldExtension?: boolean;
  onDirectoryLink?: (path: string, target: string | undefined) => void;
}

function collectQueries(path: string, files: string[], ancestors: Set<string>, options: InventoryOptions, linked = false) {
  // Only suppress cycles; distinct aliases must each appear under their original path.
  const target = realpathSync.native(path);
  if (linked) options.onDirectoryLink?.(path, target);
  if (ancestors.has(target)) return;
  ancestors.add(target);
  const base = prefix(path);
  for (const entry of readdirSync(path, { withFileTypes: true })) {
    const child = base + entry.name;
    const link = entry.isSymbolicLink();
    const info = link ? linkTarget(child) : entry;
    if (!info) options.onDirectoryLink?.(child, undefined);
    else if (info.isDirectory()) collectQueries(child, files, ancestors, options, link);
    else if (info.isFile()) {
      const extension = extname(entry.name);
      if ((options.foldExtension ? extension.toLowerCase() : extension) === ".dax") files.push(child);
    }
  }
  ancestors.delete(target);
}

export function inventory(dir: string, options: InventoryOptions = {}) {
  const files: string[] = [];
  // Vite accepts mixed-case extensions. Core still matches POSIX globs case-sensitively.
  collectQueries(dir, files, new Set(), { ...options, foldExtension: options.foldExtension || process.platform === "win32" });
  return files.sort();
}

type Resolved = { path: string; schema: string | null; strict: boolean; config: string | null };

export function resolveInventory(engine: WasmEngine, project: string, raw: string, paths: string[], file: boolean): Resolved[] {
  try {
    return JSON.parse(engine.resolveProject(raw, paths, file, process.platform === "win32"));
  } catch (error) {
    throw new Error(`${project}: ${error instanceof Error ? error.message : error}`, { cause: error });
  }
}

export function queryPaths(path: string, hasConfig: boolean) {
  if (!statSync(path, { throwIfNoEntry: false })?.isDirectory()) return [path];
  if (hasConfig) throw new Error("--config applies to a single query file, not a directory.");
  const files = inventory(path);
  if (!files.length) throw new Error("No .dax files found.");
  return files;
}

export function resolveQueries(engine: WasmEngine, start: string,
  { path, hasConfig = false, ...options }: InventoryOptions & { path?: string; hasConfig?: boolean } = {}): ProjectQuery[] {
  const file = path !== undefined && !statSync(path, { throwIfNoEntry: false })?.isDirectory();
  if (hasConfig && !file) throw new Error("--config applies to a single query file, not a directory.");
  const project = discover(start);
  let result: ProjectQuery[];
  if (!project) {
    if (path === undefined) throw new Error(`No ${configName} found. Supply a query file or directory.`);
    result = queryPaths(path, hasConfig).map(path => ({ path, strict: false }));
  } else {
    const root = dirname(project);
    // The config determines membership, so snapshot its root before reading either input.
    options.onDirectoryLink?.(root, realpathSync.native(root));
    const raw = read(project);
    const paths = (file ? [path] : inventory(root, options)).map(p => {
      const child = relative(root, p);
      const name = child === ".." || child.startsWith(".." + sep) || isAbsolute(child) ? resolve(p) : child;
      return name.replaceAll(sep, "/");
    });
    const queries = resolveInventory(engine, project, raw, paths, file);
    result = [];
    for (const query of queries) {
      let name = resolve(root, query.path);
      if (file) name = path;
      else if (path !== undefined) {
        const child = relative(path, name);
        if (child.startsWith(".." + sep) || isAbsolute(child)) continue;
        name = prefix(path) + child;
      }
      result.push({ path: name, strict: query.strict, config: query.config ?? undefined,
        schema: query.schema ? resolve(root, query.schema) : undefined });
    }
  }
  if (!result.length) throw new Error("No .dax files found.");
  return result;
}
