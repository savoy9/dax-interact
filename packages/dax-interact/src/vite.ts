import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import type { Plugin, ViteDevServer } from "vite";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";
import type { Binding, Diagnostic, InteractiveQuery, ModelSchema, QueryAnalysis, QueryConfig, RewriteResult } from "./contracts.js";
import { canBypass } from "./bypass.js";
import { createEngine } from "./engine.js";
import { identifierKey } from "./identifiers.js";
import { configJson } from "./json.js";
import { configName, discover, read, resolveQueries, type ProjectQuery } from "./project.js";
import { publish } from "./schema-import.js";

export interface ProjectOptions {
  schema?: string;
  strict?: boolean;
  configs?: Record<string, QueryConfig | string>;
}

function settings(engine: WasmEngine, root: string, options: Pick<ProjectOptions, "schema" | "strict">) {
  return resolveQueries(engine, root).map(query => ({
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

function describe(file: string, d: Diagnostic) {
  return `${file}:${d.span.line}:${d.span.col} ${d.severity} ${d.code}: ${d.message} ${d.fixHint}`;
}

interface Input extends ProjectQuery { dax: string; model?: string }
interface Artifact { input: Input; query: InteractiveQuery; unsafeNumber: boolean; unused: Set<string> }

function compile(engine: WasmEngine, input: Input, warn: (message: string) => void): Artifact {
  const { path, dax, config, model, strict } = input;
  const plan: { handle: number; analysis: QueryAnalysis } | Extract<RewriteResult, { status: "refused" }> =
    JSON.parse(engine.prepareQuery(dax, config, model));
  try {
    const analysis = "analysis" in plan ? plan.analysis : plan;
    const errors = analysis.diagnostics.filter(d => d.severity === "error" || strict && d.severity === "warning");
    if (errors.length || !("handle" in plan) || plan.analysis.tier === "Incompatible") {
      const diagnostics = errors.length ? errors : analysis.diagnostics;
      const span = diagnostics[0]?.span;
      const message = diagnostics.map(d => describe(path, d)).join("\n") || `Incompatible DAX: ${path}`;
      throw Object.assign(new Error(message), {
        id: path, loc: span && { file: path, line: span.line, column: span.col },
      });
    }
    for (const d of analysis.diagnostics) if (d.severity === "warning") warn(describe(path, d));

    // Keep the original JSON for Core. Never ship a rounded integer in the JS query.
    let unsafeNumber = false;
    const query: InteractiveQuery = { dax, ...JSON.parse(config ?? "{}", (_, value) => {
      if (Number.isInteger(value) && !Number.isSafeInteger(value)) unsafeNumber = true;
      return value;
    }) };
    if (!unsafeNumber && Object.keys(query.parameters ?? {}).length) {
      const result: RewriteResult = JSON.parse(engine.rewritePrepared(plan.handle, "{}"));
      if (result.status === "ok" && canBypass({ ...query, defaultDax: result.dax })) query.defaultDax = result.dax;
    }
    // Core identifies unused bindings by name only in the DAXR2022 message.
    const unused = new Set(analysis.diagnostics.filter(d => d.code === "DAXR2022_UNUSED_PARAMETER").map(d => d.message));
    return { input, query, unsafeNumber, unused };
  } finally {
    if ("handle" in plan) engine.releaseQuery(plan.handle);
  }
}

function parameterType(binding: Binding, model?: ModelSchema) {
  if (binding.kind === "filterTable" || binding.kind === "filterSlot")
    return 'import("dax-interact").Predicate | import("dax-interact").Values';
  if (binding.kind === "filterValues" && binding.columns && binding.columns.length !== 1)
    return 'import("dax-interact").Values';
  const field = binding.column ?? (binding.kind === "filterValues" ? binding.columns?.[0] : undefined);
  let dataType = field?.dataType;
  if (dataType == null && field && model) {
    const table = identifierKey(field.table), column = identifierKey(field.column);
    dataType = model.columns.find(c => identifierKey(c.table) === table && identifierKey(c.name) === column)?.dataType;
  }
  let type: string;
  switch (dataType?.toLowerCase()) {
    case "integer": case "int64": case "number": case "double": case "decimal": case "currency": type = "number"; break;
    case "string": case "text": case "date": case "datetime": case "date/time": type = "string"; break;
    case "boolean": case "true/false": type = "boolean"; break;
    default: {
      const values = binding.kind === "filterValues" ? binding.default?.flat() ?? [] : [binding.default];
      const types = new Set(values.filter(value => value != null).map(value => typeof value));
      type = [...types].join(" | ") || 'NonNullable<import("dax-interact").Scalar>';
    }
  }
  if (binding.kind === "scalar") return type;
  const cell = `${type} | null`;
  return `readonly (${cell} | readonly [${cell}])[]`;
}

const banner = "// Generated by dax-interact. Do not edit.\n";

function writeTypes(root: string, artifacts: Map<string, Artifact>) {
  const names = new Map<string, Artifact | undefined>();
  for (const artifact of artifacts.values()) {
    const name = basename(artifact.input.path);
    names.set(name, names.has(name) ? undefined : artifact);
  }
  let text = banner;
  for (const [name, artifact] of names) {
    // An ambient wildcard cannot distinguish two relative imports with the same basename.
    const { dax, defaultDax, ...config } = artifact?.query ?? { dax: "" };
    const model = artifact?.input.model && JSON.parse(artifact.input.model);
    const fields = Object.entries(artifact?.query.parameters ?? {}).map(([name, binding]) => {
      if (artifact?.unused.has(`Unused binding @${name}.`)) return `${JSON.stringify(name)}?: never`;
      const required = binding.onEmpty === "error" ||
        binding.kind === "scalar" && (binding.default == null || binding.onEmpty === "elide");
      const type = parameterType(binding, model);
      return `${JSON.stringify(name)}${required ? `: ${type}` : `?: ${type} | null`}`;
    });
    text += `declare module ${JSON.stringify(`*/${name}?interact`)} {\n` +
      `  type Settings = ${JSON.stringify(config)};\n` +
      `  const query: Omit<import("dax-interact").InteractiveQuery, keyof Settings> & Settings;\n` +
      `  export default query;\n` +
      `  export type Parameters = ${artifact ? `{ ${fields.join("; ")} }` : 'NonNullable<import("dax-interact").InteractionRequest["parameters"]>'};\n}\n`;
  }
  const file = join(root, "dax-interact.generated.d.ts");
  if (existsSync(file)) {
    const previous = readFileSync(file, "utf8");
    if (!previous.startsWith(banner)) throw new Error(`Refusing to overwrite ${file}.`);
    if (previous !== text) publish(file, text);
  } else writeFileSync(file, text, { flag: "wx" });
}

// Keep Vite's types out of the build entry point for standalone Node consumers.
export function projectPlugin(options: ProjectOptions): { name: string } {
  let root = process.cwd(), server: ViteDevServer | undefined;
  let artifacts = new Map<string, Artifact>();
  const dependencies = new Set<string>();
  let failure: Error | undefined;

  async function refresh(watch: (file: string) => void, warn: (message: string) => void) {
    const engine = await createEngine();
    try {
      dependencies.clear();
      function track(file: string) {
        dependencies.add(key(file));
        watch(file);
      }
      track(discover(root) ?? join(root, configName));
      const queries = settings(engine, root, options);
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
        const input = { ...query, config, model, dax: read(query.path) };
        const previous = artifacts.get(id);
        next.set(id, previous && previous.input.dax === input.dax && previous.input.config === config &&
          previous.input.model === model && previous.input.strict === input.strict ? previous : compile(engine, input, warn));
      }
      writeTypes(root, next);
      artifacts = next;
      failure = undefined;
    } catch (error) {
      failure = error instanceof Error ? error : new Error(String(error));
      throw failure;
    } finally {
      engine.free();
    }
  }

  const plugin: Plugin = {
    name: "check-dax",
    configResolved(config) {
      root = config.root;
      server = undefined;
      artifacts.clear();
    },
    configureServer(dev) { server = dev; },
    async buildStart() {
      try { await refresh(file => this.addWatchFile(file), message => this.warn(message)); }
      catch (error) {
        if (!server || !failure) throw error;
        // Keep the dev server alive even when the first project check fails.
        server.ws.send({ type: "error", err: { ...failure, message: failure.message, stack: failure.stack ?? "" } });
      }
    },
    load(id) {
      const match = /^(.+\.dax)\?interact$/i.exec(id);
      if (!match) return;
      if (failure) throw failure;
      const artifact = artifacts.get(key(match[1]));
      if (!artifact) throw new Error(`${match[1]} is not selected by ${configName}.`);
      if (artifact.unsafeNumber) throw new Error(`${match[1]}: query configuration contains an unsafe JavaScript integer.`);
      return `export default JSON.parse(${JSON.stringify(JSON.stringify(artifact.query))});`;
    },
    async hotUpdate({ file, server, type, read }) {
      if (this.environment.name !== "client" || !dependencies.has(key(file)) &&
          !(type !== "update" && (/\.dax$/i.test(file) || basename(file) === configName))) return;
      // Vite waits for editors that truncate the file before writing it.
      if (type === "update") await read();
      for (const { moduleGraph } of Object.values(server.environments)) {
        for (const [id, mod] of moduleGraph.idToModuleMap) {
          if (/\.dax\?interact$/i.test(id)) moduleGraph.invalidateModule(mod);
        }
      }
      await refresh(path => server.watcher.add(path), message => server.config.logger.warn(message));
      server.ws.send({ type: "full-reload" });
      return [];
    },
  };
  return plugin;
}
