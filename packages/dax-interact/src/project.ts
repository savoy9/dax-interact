import { lstatSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";

const configName = "dax-interact.config.json";

export interface ProjectQuery {
  path: string;
  schema?: string;
  strict: boolean;
  /** QueryConfig JSON, preserving large numeric defaults. */
  config?: string;
}

function discover(start: string) {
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

function collectQueries(path: string, files: string[], ancestors: Set<string>) {
  // Only suppress cycles; distinct aliases must each appear under their original path.
  const target = realpathSync.native(path);
  if (ancestors.has(target)) return;
  ancestors.add(target);
  const base = prefix(path);
  for (const entry of readdirSync(path, { withFileTypes: true })) {
    const child = base + entry.name;
    const info = entry.isSymbolicLink() ? linkTarget(child) : entry;
    if (info?.isDirectory()) collectQueries(child, files, ancestors);
    else if (info?.isFile()) {
      const extension = extname(entry.name);
      if (extension === ".dax" || process.platform === "win32" && extension.toLowerCase() === ".dax")
        files.push(child);
    }
  }
  ancestors.delete(target);
}

function inventory(dir: string) {
  const files: string[] = [];
  collectQueries(dir, files, new Set());
  return files.sort();
}

type Resolved = { path: string; schema: string | null; strict: boolean; config: string | null };

export function queryPaths(path: string, hasConfig: boolean) {
  if (!statSync(path, { throwIfNoEntry: false })?.isDirectory()) return [path];
  if (hasConfig) throw new Error("--config applies to a single query file, not a directory.");
  const files = inventory(path);
  if (!files.length) throw new Error("No .dax files found.");
  return files;
}

export function resolveQueries(engine: WasmEngine, start: string, path?: string, hasConfig = false): ProjectQuery[] {
  const file = path !== undefined && !statSync(path, { throwIfNoEntry: false })?.isDirectory();
  if (hasConfig && !file) throw new Error("--config applies to a single query file, not a directory.");
  const project = discover(start);
  let result: ProjectQuery[];
  if (!project) {
    if (path === undefined) throw new Error(`No ${configName} found. Supply a query file or directory.`);
    result = queryPaths(path, hasConfig).map(path => ({ path, strict: false }));
  } else {
    const root = dirname(project);
    const raw = readFileSync(project, "utf8").replace(/^\uFEFF/, "");
    const paths = (file ? [path] : inventory(root)).map(p => {
      const child = relative(root, p);
      const name = child === ".." || child.startsWith(".." + sep) || isAbsolute(child) ? resolve(p) : child;
      return name.replaceAll(sep, "/");
    });
    let queries: Resolved[];
    try {
      queries = JSON.parse(engine.resolveProject(raw, paths, file, process.platform === "win32"));
    } catch (error) {
      throw new Error(`${project}: ${error instanceof Error ? error.message : error}`, { cause: error });
    }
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
