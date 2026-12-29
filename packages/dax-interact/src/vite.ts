import { existsSync, readFileSync, realpathSync, statSync, unwatchFile, watch, watchFile, writeFileSync, type FSWatcher, type Stats } from "node:fs";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import type { Plugin, ViteDevServer } from "vite";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";
import type { Binding, Diagnostic, InteractiveQuery, ModelSchema, QueryAnalysis, QueryConfig, RewriteResult } from "./contracts.js";
import { canBypass } from "./bypass.js";
import { createEngine } from "./engine.js";
import { identifierKey } from "./identifiers.js";
import { configJson } from "./json.js";
import { configName, discover, read, resolveInventory, resolveQueries, type InventoryOptions, type ProjectQuery } from "./project.js";
import { publish } from "./schema-import.js";

export interface ProjectOptions {
  schema?: string;
  strict?: boolean;
  configs?: Record<string, QueryConfig | string>;
}

function settings(engine: WasmEngine, root: string, options: Pick<ProjectOptions, "schema" | "strict">,
  inventory?: InventoryOptions) {
  return resolveQueries(engine, root, inventory).map(query => ({
    ...query, strict: options.strict ?? query.strict,
    schema: options.schema === undefined ? query.schema : resolve(root, options.schema),
  }));
}

/** Discover from a build root, returning absolute query and schema paths. */
export async function resolveProject(root = process.cwd(), options: Pick<ProjectOptions, "schema" | "strict"> = {}): Promise<ProjectQuery[]> {
  const engine = await createEngine();
  try { return settings(engine, root, options); }
  finally { engine.free(); }
}

function key(path: string) {
  return process.platform === "win32" ? resolve(path).toLowerCase() : resolve(path);
}

function devSource(path: string) {
  const target = realpathSync.native(path);
  // Resolve links without replacing a mapped drive in Vite's allow list with its UNC spelling.
  return process.platform === "win32" && target.startsWith("\\\\") ? realpathSync(path) : target;
}

function selectedDirectories(project: string, queries: ProjectQuery[], links: Map<string, string | undefined>) {
  const root = dirname(project);
  const paths = new Map<string, string | undefined>();
  for (const query of queries) {
    for (let dir = dirname(query.path); !paths.has(dir); dir = dirname(dir)) {
      paths.set(dir, realpathSync.native(dir));
      if (dir === root) break;
    }
  }
  // Keep the target seen by inventory, not a new target observed during compilation.
  for (const [link, target] of links) paths.set(link, target);
  return paths;
}

// Standalone SDK consumers need no Vite installation.
async function devSourcePolicy(config: ViteDevServer["environments"]["client"]["config"]) {
  const { isFileLoadingAllowed, normalizePath } = await import("vite");
  return ({ path, source }: Input) =>
    isFileLoadingAllowed(config, normalizePath(path)) && isFileLoadingAllowed(config, normalizePath(source));
}

function outside(root: string, path: string) {
  const child = relative(root, path);
  return child === ".." || child.startsWith(".." + sep) || isAbsolute(child);
}

function queryDirectories(engine: WasmEngine, root: string, project: string) {
  const dir = dirname(project), external = new Map<string, boolean>();
  if (key(dir) === key(root)) return external;
  const raw = read(project);
  // Like Core's project initializer, validate selectors without requiring any matches.
  resolveInventory(engine, project, raw, [], true);
  const { include }: { include?: string[] } = JSON.parse(raw);
  for (const pattern of include ?? ["**/*.dax"]) {
    // Once present, an exact include is tracked as a file instead of a directory.
    let glob = pattern.search(/[*?[]/);
    if (glob < 0) {
      if (existsSync(resolve(dir, pattern))) continue;
      glob = pattern.length;
    }
    const base = resolve(dir, pattern.slice(0, pattern.lastIndexOf("/", glob) + 1));
    const recursive = pattern.includes("/", glob) || pattern.slice(glob) === "**";
    if (outside(root, base) && statSync(base, { throwIfNoEntry: false })?.isDirectory())
      external.set(base, external.get(base) || recursive);
  }
  return external;
}

function describe(file: string, d: Diagnostic) {
  return `${file}:${d.span.line}:${d.span.col} ${d.severity} ${d.code}: ${d.message} ${d.fixHint}`;
}

interface Input extends ProjectQuery { source: string; dax: string; model?: string }
interface Artifact { input: Input; query: InteractiveQuery; unsafeNumber: boolean; unused: Set<string>; requiredFilter?: string }

// Compare decimal values, not spelling: 1.20e1 and 12 must have the same key.
function decimalKey(token: string) {
  const [mantissa, exponent = "0"] = token.split(/[eE]/);
  const [whole, fraction = ""] = mantissa.split(".");
  if (!/[1-9]/.test(mantissa)) return "0";
  const digits = (whole + fraction).replace(/^(-?)0+/, "$1");
  return `${digits.replace(/0+$/, "")}e${Number(exponent) + digits.length - fraction.length}`;
}

function compile(engine: WasmEngine, input: Input, warn: (message: string) => void, allowed?: (input: Input) => boolean): Artifact {
  const { path, dax, config, model, strict } = input;
  const plan: { handle: number; analysis: QueryAnalysis } | Extract<RewriteResult, { status: "refused" }> =
    JSON.parse(engine.prepareQuery(dax, config, model));
  try {
    const analysis = "analysis" in plan ? plan.analysis : plan;
    const errors = analysis.diagnostics.filter(d => d.severity === "error" || strict && d.severity === "warning");
    if (errors.length || !("handle" in plan) || plan.analysis.tier === "Incompatible") {
      if (allowed && !allowed(input))
        throw new Error("A query blocked by Vite's server.fs policy failed validation. Run the CLI locally: dax-interact check.");
      const diagnostics = errors.length ? errors : analysis.diagnostics;
      const span = diagnostics[0]?.span;
      const message = diagnostics.map(d => describe(path, d)).join("\n") || `Incompatible DAX: ${path}`;
      throw Object.assign(new Error(message), {
        id: path, loc: span && { file: path, line: span.line, column: span.col - 1 },
      });
    }
    for (const d of analysis.diagnostics) if (d.severity === "warning") warn(describe(path, d));

    // Core sees the source tokens, while the exported query goes through JS numbers.
    let unsafeNumber = false;
    const query: InteractiveQuery = { dax, ...JSON.parse(config ?? "{}", (_, value, context?: { source?: string }) => {
      if (typeof value === "number" && (!Number.isFinite(value) || Number.isInteger(value) && !Number.isSafeInteger(value) ||
          context?.source && decimalKey(context.source) !== decimalKey(String(value)))) unsafeNumber = true;
      return value;
    }) };
    let requiredFilter: string | undefined;
    const names = Object.keys(query.parameters ?? {});
    const unused = new Set<string>();
    if (!unsafeNumber && names.length) {
      const result: RewriteResult = JSON.parse(engine.rewritePrepared(plan.handle, "{}"));
      if (result.status === "ok" && canBypass({ ...query, defaultDax: result.dax })) query.defaultDax = result.dax;
      // Core reports the authored parameter sites even when the default rewrite is refused.
      const bound = result.appliedStrategy.boundParameters;
      if (analysis.diagnostics.some(d => d.code === "DAXR2022_UNUSED_PARAMETER")) {
        const used = new Set(bound.map(identifierKey));
        for (const name of names) if (!used.has(identifierKey(name))) unused.add(name);
      }
      // A non-elidable TREATAS reports the expression, not the parameter. Don't guess between bindings.
      if (result.status === "refused" && bound.length === 1 &&
          result.diagnostics.some(d => d.code === "DAXR2020_UNBOUND_REQUIRED_PARAMETER"))
        requiredFilter = identifierKey(bound[0]);
    }
    return { input, query, unsafeNumber, unused, requiredFilter };
  } finally {
    if ("handle" in plan) engine.releaseQuery(plan.handle);
  }
}

function scalarTypes(dataType?: string) {
  switch (dataType?.toLowerCase()) {
    case "integer": case "int64": case "number": case "double": case "decimal": case "currency": return ["number"];
    case "string": case "text": return ["string"];
    case "date": case "datetime": case "date/time": return ["string", "number"];
    case "boolean": case "true/false": return ["boolean"];
  }
}

function valueRow(width: number, cell = 'import("dax-interact").Scalar') {
  if (!width) return 'import("dax-interact").Values[number]';
  if (width === 1) return `${cell} | readonly [${cell}]`;
  // Predicates can reorder columns, but each row must still match the binding's width.
  return `readonly [${Array<string>(width).fill(cell).join(", ")}]`;
}

function valueList(row: string, required: boolean) {
  return required ? `readonly [${row}, ...(${row})[]]` : `readonly (${row})[]`;
}

function filterValuesType(row: string, binding: Extract<Binding, { kind: "filterValues" }>, required: boolean) {
  const values = valueList(row, required);
  const mode = binding.default?.length ? '"keepFilters" | "replace"' : '"keepFilters"';
  return `${values} | (import("dax-interact").Predicate & { kind: "set"; operator?: "in" | "tupleSet"; mode?: ${mode}; values: ${values} })`;
}

function parameterType(binding: Binding, required: boolean, model?: ModelSchema) {
  if (binding.kind !== "scalar" && binding.kind !== "filterValues") {
    const width = binding.columns?.length || (binding.column ? 1 : 0);
    const values = valueList(valueRow(width), required);
    const base = 'import("dax-interact").Predicate';
    let predicate = required || width
      ? `(Exclude<${base}, { kind: "set" }> | (${base} & { kind: "set"; values: ${values} }))`
      : base;
    const preset = binding.default;
    const hasDefault = preset && ("kind" in preset
      ? preset.kind !== "set" || preset.values.length > 0 : preset.length > 0);
    if (!hasDefault) predicate += ' & { mode?: "keepFilters" | "nonVisual" }';
    if (width) return `${predicate} | ${values}`;
    return required ? predicate : `${predicate} | readonly []`;
  }
  if (binding.kind === "filterValues" && binding.columns && binding.columns.length > 1)
    return filterValuesType(valueRow(binding.columns.length), binding, required);
  const field = binding.column ?? (binding.kind === "filterValues" ? binding.columns?.[0] : undefined);
  let modelType: string | undefined;
  if (field && model) {
    const table = identifierKey(field.table), column = identifierKey(field.column);
    modelType = model.columns.find(c => identifierKey(c.table) === table && identifierKey(c.name) === column)?.dataType;
  }
  // Core recognizes binary, but it has no corresponding SDK scalar type.
  const types = new Set(scalarTypes(modelType) ??
    (modelType?.toLowerCase() !== "binary" ? scalarTypes(field?.dataType) : undefined));
  if (types.size) {
    const defaults = binding.kind === "scalar" ? [binding.default] : binding.default?.flat() ?? [];
    for (const value of defaults) if (value != null) types.add(typeof value);
  }
  const type = [...types].join(" | ") || 'NonNullable<import("dax-interact").Scalar>';
  if (binding.kind === "scalar") return type;
  return filterValuesType(valueRow(1, `${type} | null`), binding, required);
}

const banner = "// Generated by dax-interact. Do not edit.\n";
const declarationsFile = "dax-interact.generated.d.ts";
const interactiveImport = /^(.+\.dax)\?interact$/i;

export function queryDeclarations(artifacts: Iterable<Artifact>, allowed?: (input: Input) => boolean) {
  const patterns = new Map<string, Artifact | undefined>();
  const fallbacks = new Set<string>();
  for (const artifact of artifacts) {
    const name = basename(artifact.input.path);
    if (name.includes("*")) {
      fallbacks.add(`*${extname(name)}?interact`);
      continue;
    }
    const pattern = `*/${name}?interact`;
    // Denied queries still participate in basename collisions, but never contribute settings.
    const generic = patterns.has(pattern) || artifact.unsafeNumber || (allowed && !allowed(artifact.input));
    patterns.set(pattern, generic ? undefined : artifact);
  }
  // TypeScript allows only one wildcard and breaks equal-prefix ties by declaration order.
  for (const fallback of fallbacks) patterns.set(fallback, undefined);
  const models = new Map<string, ModelSchema>();
  let text = banner;
  for (const [pattern, artifact] of patterns) {
    // An ambient wildcard cannot distinguish two relative imports with the same basename.
    const { dax, defaultDax, ...config } = artifact?.query ?? { dax: "" };
    const raw = artifact?.input.model;
    const model: ModelSchema | undefined = raw ? models.get(raw) ?? JSON.parse(raw) : undefined;
    if (raw && model) models.set(raw, model);
    const fields = Object.entries(artifact?.query.parameters ?? {}).map(([name, binding]) => {
      if (artifact?.unused.has(name)) return `${JSON.stringify(name)}?: never`;
      const required = binding.onEmpty === "error" ||
        binding.kind === "filterValues" && artifact?.requiredFilter === identifierKey(name) ||
        binding.kind === "scalar" && (binding.default == null || binding.onEmpty === "elide");
      const type = parameterType(binding, required, model);
      return `${JSON.stringify(name)}${required ? `: ${type}` : `?: ${type} | null`}`;
    });
    const parameters = !artifact ? 'NonNullable<import("dax-interact").InteractionRequest["parameters"]>'
      : fields.length ? `{ ${fields.join("; ")} }` : "Record<string, never>";
    text += `declare module ${JSON.stringify(pattern)} {\n` +
      `  type Settings = ${JSON.stringify(config)};\n` +
      `  const query: Omit<import("dax-interact").InteractiveQuery, keyof Settings> & Settings;\n` +
      `  export default query;\n` +
      `  export type Parameters = ${parameters};\n}\n`;
  }
  return text;
}

function writeTypes(root: string, text: string) {
  const file = join(root, declarationsFile);
  if (existsSync(file)) {
    const previous = readFileSync(file, "utf8");
    if (!previous.startsWith(banner)) throw new Error(`Refusing to overwrite ${file}.`);
    if (previous !== text) publish(file, text);
  } else writeFileSync(file, text, { flag: "wx" });
}

function invalidateImports(server: ViteDevServer) {
  for (const { moduleGraph } of Object.values(server.environments)) {
    for (const [id, mod] of moduleGraph.idToModuleMap) {
      if (interactiveImport.test(id)) moduleGraph.invalidateModule(mod);
    }
  }
}

// Keep Vite's types out of the build entry point for standalone Node consumers.
export function projectPlugin(options: ProjectOptions): { name: string } {
  let root = process.cwd(), server: ViteDevServer | undefined;
  let artifacts = new Map<string, Artifact>();
  let selection: { project: string; queries: ProjectQuery[]; directories: Map<string, string | undefined> } | undefined;
  const dependencies = new Set<string>();
  const dependencyWatches = new Map<string, () => void>();
  const directories = new Map<string, { watcher: FSWatcher; recursive: boolean }>();
  let failure: Error | undefined;

  function watchQueryDirectories(dev: ViteDevServer, next: Map<string, boolean>) {
    for (const [dir, current] of directories) {
      if (next.get(dir) === current.recursive) continue;
      current.watcher.close();
      directories.delete(dir);
    }
    for (const [dir, recursive] of next) {
      if (directories.has(dir)) continue;
      // Vite 6 can finish its one-time ready event before a late add() silently
      // inventories new files. Attach synchronously; leave known files to Vite.
      const watcher = watch(dir, { recursive }, (event, name) => {
        if (event !== "rename" || !name || !/\.dax$/i.test(name)) return;
        const file = join(dir, name);
        if (outside(root, file) && !dependencies.has(key(file)) && existsSync(file))
          dev.watcher.emit("add", file);
      });
      watcher.on("error", error => dev.config.logger.error(`${dir}: ${error.message}`));
      directories.set(dir, { watcher, recursive });
    }
  }

  async function refresh(trackFile: (file: string) => void, warn: (message: string) => void, updatedFile?: string) {
    const engine = await createEngine();
    try {
      const allowed = server && await devSourcePolicy(server.environments.client.config);
      dependencies.clear();
      const dev = server;
      function track(file: string) {
        const id = key(file);
        dependencies.add(id);
        trackFile(file);
        // Vite ignores node_modules even for explicitly added files. Watch only selected
        // inputs there, never a package tree or a path subject to custom ignore rules.
        if (!dev || dev.config.server.watch === null || dev.config.server.watch?.ignored ||
            !id.split(sep).includes("node_modules") || dependencyWatches.has(id)) return;
        // watchFile can report the same previous stats on removal and recreation.
        let present = existsSync(file);
        const changed = (current: Stats) => {
          const exists = current.nlink !== 0;
          const event = !exists ? "unlink" : present ? "change" : "add";
          present = exists;
          dev.watcher.emit(event, file);
        };
        watchFile(file, { interval: 250 }, changed);
        dependencyWatches.set(id, () => unwatchFile(file, changed));
      }
      const project = discover(root);
      track(project ?? join(root, configName));
      if (server && project && server.config.server.watch !== null)
        watchQueryDirectories(server, queryDirectories(engine, root, project));
      // A directory link can be retargeted under an existing query name, changing its siblings too.
      const cached = updatedFile && !failure && selection && selection.project === project && artifacts.has(key(updatedFile)) &&
        [...selection.directories].every(([path, source]) => (existsSync(path) ? realpathSync.native(path) : undefined) === source) &&
        [...artifacts.values()].every(({ input }) => existsSync(input.path) && devSource(input.path) === input.source)
        ? selection : undefined;
      // A previously empty linked subtree has no selected file to check.
      const links = new Map<string, string | undefined>();
      const queries = cached?.queries ?? settings(engine, root, options, {
        foldExtension: true, onDirectoryLink: (path, target) => links.set(path, target),
      });
      const overrides = new Map(Object.entries(options.configs ?? {}).map(([file, value]) => [key(resolve(root, file)), value]));
      const models = new Map<string, string>();
      const next = new Map<string, Artifact>();
      for (const query of queries) {
        track(query.path);
        if (query.schema) track(query.schema);
        const override = overrides.get(key(query.path));
        if (typeof override === "string") track(resolve(root, override));
      }
      for (const query of queries) {
        const id = key(query.path), override = overrides.get(id);
        const config = typeof override === "string" ? read(resolve(root, override)) : override ? configJson(override) : query.config;
        const model = query.schema && (models.get(query.schema) ?? read(query.schema));
        if (query.schema && model !== undefined) models.set(query.schema, model);
        const previous = artifacts.get(id);
        const source = cached && previous ? previous.input.source : server ? devSource(query.path) : query.path;
        const input = { ...query, config, model, source, dax: read(source) };
        next.set(id, previous && previous.input.source === source && previous.input.dax === input.dax &&
          previous.input.config === config && previous.input.model === model && previous.input.strict === input.strict
          ? previous : compile(engine, input, warn, allowed));
      }
      writeTypes(root, queryDeclarations(next.values(), allowed));
      artifacts = next;
      selection = server && project ? cached ?? { project, queries, directories: selectedDirectories(project, queries, links) } : undefined;
      failure = undefined;
      for (const [id, stop] of dependencyWatches) {
        if (dependencies.has(id)) continue;
        stop();
        dependencyWatches.delete(id);
      }
    } catch (error) {
      // An exact include can fail before track() sees its missing file.
      for (const id of dependencyWatches.keys()) dependencies.add(id);
      failure = error instanceof Error ? error : new Error(String(error));
      throw failure;
    } finally {
      engine.free();
    }
  }

  function tracked(file: string, type: string) {
    return dependencies.has(key(file)) ||
      type !== "update" && (/\.dax$/i.test(file) || basename(file) === configName);
  }

  async function refreshImports(dev: ViteDevServer, file: string, type: string) {
    const previous = artifacts, recovering = !!failure;
    let unchanged = false;
    try {
      await refresh(path => dev.watcher.add(path), message => dev.config.logger.warn(message),
        type === "update" ? file : undefined);
      // A directory watch also sees excluded files. Let Core decide whether anything changed.
      unchanged = type === "create" && outside(root, file) && !recovering &&
        previous.size === artifacts.size && [...previous].every(([id, value]) => artifacts.get(id) === value);
    } finally {
      if (!unchanged) invalidateImports(dev);
    }
    return !unchanged;
  }

  const plugin: Plugin = {
    name: "check-dax",
    enforce: "pre",
    configResolved(config) {
      root = config.root;
      server = undefined;
      artifacts.clear();
      selection = undefined;
    },
    configureServer(dev) { server = dev; },
    closeBundle() {
      for (const { watcher } of directories.values()) watcher.close();
      directories.clear();
      for (const stop of dependencyWatches.values()) stop();
      dependencyWatches.clear();
    },
    async buildStart() {
      try { await refresh(file => this.addWatchFile(file), message => this.warn(message)); }
      catch (error) {
        if (!server || !failure) throw error;
        // A prior production build may have emitted settings outside this dev server's policy.
        const file = join(root, declarationsFile);
        if (existsSync(file) && readFileSync(file, "utf8").startsWith(banner)) publish(file, banner);
        // Keep the dev server alive even when the first project check fails.
        server.ws.send({ type: "error", err: { ...failure, message: failure.message, stack: failure.stack ?? "" } });
      }
    },
    resolveId(source, importer) {
      const file = interactiveImport.exec(source)?.[1];
      if (!file) return;
      // Vite normally resolves symlinks to their target, but each selected path has its own settings.
      const path = isAbsolute(file) && artifacts.has(key(file)) ? file
        : file.startsWith("/") ? resolve(root, "." + file)
        : importer && /^\.\.?\//.test(file) ? resolve(dirname(importer), file) : undefined;
      const selected = path && artifacts.get(key(path));
      if (selected) return selected.input.path.replaceAll(sep, "/") + "?interact";
    },
    async load(id) {
      const match = interactiveImport.exec(id);
      if (!match) return;
      if (failure) throw failure;
      const artifact = artifacts.get(key(match[1]));
      if (!artifact) throw new Error(`${match[1]} is not selected by ${configName}.`);
      if (server) {
        const allowed = await devSourcePolicy(this.environment.config);
        const { path, source } = artifact.input;
        if (!allowed(artifact.input) || devSource(path) !== source)
          throw new Error("Cannot serve this DAX query under Vite's server.fs policy.");
      }
      if (artifact.unsafeNumber) throw new Error(`${match[1]}: query configuration contains an unsafe JavaScript integer, non-finite number or lossy decimal.`);
      return `export default JSON.parse(${JSON.stringify(JSON.stringify(artifact.query))});`;
    },
    async watchChange(file, { event }) {
      // Vite skips hotUpdate when HMR is disabled, but still delivers file events.
      if (!server || server.config.server.hmr !== false || this.environment.name !== "client" || !tracked(file, event)) return;
      // Unlike hotUpdate, watchChange has no read() to settle a coalesced truncate/write.
      if (event === "update") {
        for (let i = 0; i < 10 && statSync(file, { throwIfNoEntry: false })?.size === 0; i++)
          await delay(10);
      }
      try { await refreshImports(server, file, event); }
      catch (error) {
        if (!failure) throw error;
        server.config.logger.error(failure.message);
      }
    },
    async hotUpdate({ file, server, type, read }) {
      if (this.environment.name !== "client" || !tracked(file, type)) return;
      // Vite waits for editors that truncate the file before writing it.
      if (type === "update") await read();
      if (!await refreshImports(server, file, type)) return;
      server.ws.send({ type: "full-reload" });
      return [];
    },
  };
  return plugin;
}
