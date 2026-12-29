#!/usr/bin/env node
import { readFileSync, statSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import type { CoveragePage, CoverageReport } from "./coverage.js";
import type { Diagnostic, QueryAnalysis, RewriteResult } from "./contracts.js";
import { createEngine } from "./engine.js";
import { discover, initProject, inventory, queryPaths, read, resolveQueries, type ProjectQuery } from "./project.js";
import { importSchema } from "./schema-import.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";

function parse([command, ...args]: string[]) {
  const diff = command === "schema" && args[0] === "diff" ? args.splice(0, 3).slice(1) : undefined;
  const path = command === "check" && args[0]?.startsWith("--") ? undefined : args.shift();
  if (command !== "check" && (!path || (diff ? [...diff, path].some(p => !p || p.startsWith("--")) :
      !["rewrite", "bench", "coverage"].includes(command))))
    throw new Error(`Usage: dax-interact check [PATH] [--config FILE] [--schema FILE] [--strict] [--json]
       dax-interact coverage PAGE [--queries DIR] [--schema FILE] [--json]
       dax-interact init [--force]
       dax-interact rewrite|bench PATH [--request FILE] [--config FILE] [--schema FILE] [--json] [--iterations N]
       dax-interact explain CODE [--json]
       dax-interact schema import (--catalog FILE | --tables FILE --columns FILE --relationships FILE --measures FILE) --case-sensitive true|false [--output FILE]
       dax-interact schema diff OLD NEW PATH [--config FILE] [--strict] [--json]`);
  const checking = command === "check" || diff !== undefined;
  const options = new Map<string, string>();
  for (let i = 0; i < args.length; i++) {
    const flag = args[i];
    if (options.has(flag)) throw new Error(`Duplicate option: ${flag}`);
    if (flag === "--json" || flag === "--strict" && checking) options.set(flag, "");
    else if (command === "coverage") {
      if (!["--queries", "--schema"].includes(flag) || !args[i + 1] || args[i + 1].startsWith("--"))
        throw new Error(`Invalid or incomplete option: ${flag}`);
      options.set(flag, args[++i]);
    } else if (i + 1 < args.length && (flag === "--schema" && !diff || flag === "--config" ||
        flag === "--request" && !checking || flag === "--iterations" && command === "bench"))
      options.set(flag, args[++i]);
    else throw new Error(`Invalid or incomplete option: ${flag}`);
  }
  return { command, path, options, diff };
}

function printCoverage(report: CoverageReport) {
  console.log(report.scope);
  for (const source of report.sources) {
    const { sourceId, queryId, association, reason, missing } = source;
    console.log(`source: ${sourceId} ${queryId ?? "-"} (${association}) ${source.failed ? "FAIL " : ""}` +
      `${source.code ?? "ok"} ${reason ?? ""} ${missing.join(", ")}`);
  }
  for (const row of report.rows) {
    const { sourceId, probe, effect, targetId, queryId, bindingId, association, strategy, status, code, reason } = row;
    const verdict = row.accepted && row.failed ? "accepted; FAIL" :
      row.accepted ? "accepted" : row.failed ? "FAIL" : status === "fallback" ? "warning" : "";
    console.log(`${sourceId} ${probe.kind}(${probe.fields.join(", ")}) -> ${targetId} ${effect} ` +
      `${queryId ?? "-"} ${bindingId ?? "-"} (${association}) ${status} ${verdict} ${code}`);
    const mode = strategy?.highlightMode ?? (effect === "highlight" ? "no highlight applied" : "filter");
    if (strategy) console.log(`  strategy: ${mode}; injected sites: ${strategy.injectedSites}; ` +
      `bound parameters: ${strategy.boundParameters.join(", ") || "-"}`);
    console.log(`  ${reason.replaceAll("\n", "\n  ")}`);
    for (const d of row.diagnostics ?? []) console.log(`  ${d.severity} ${d.code}: ${d.message}`);
  }
}

async function coverage(engine: WasmEngine, path: string, options: Map<string, string>) {
  const { checkPageCoverage } = await import("./coverage.js");
  const page: CoveragePage = JSON.parse(read(path));
  const project = discover(process.cwd());
  const root = project ? dirname(project) : process.cwd();
  const dir = options.get("--queries");
  let files: ProjectQuery[];
  if (project) {
    if (dir) throw new Error("Use the project's include patterns instead of --queries.");
    files = resolveQueries(engine, root);
  } else {
    const dirs = dir ? [dir] : ["queries", join("src", "queries")].filter(d => statSync(d, { throwIfNoEntry: false })?.isDirectory());
    files = dirs.flatMap(dir => inventory(dir)).map(path => ({ path, strict: false }));
  }
  const schemas = new Map<string, string>();
  const queries = Object.fromEntries(files.map(file => {
    const model = options.get("--schema") ?? file.schema;
    const schema = model ? schemas.get(model) ?? read(model) : undefined;
    if (model && schema) schemas.set(model, schema);
    return [relative(root, file.path).replaceAll(sep, "/"), { query: read(file.path), config: file.config, schema }];
  }));
  const report = await checkPageCoverage(page, { queries });
  if (options.has("--json")) console.log(JSON.stringify(report));
  else printCoverage(report);
  return report.failed ? 1 : 0;
}

function print(diagnostics: Diagnostic[]) {
  for (const d of diagnostics)
    console.error(`${d.span.line}:${d.span.col} ${d.severity} ${d.code}: ${d.message} ${d.fixHint} (dax-interact explain ${d.code})`);
}

function explain([code, ...args]: string[]) {
  if (!code || code.startsWith("-") || args.length && (args.length !== 1 || args[0] !== "--json"))
    throw new Error("Usage: dax-interact explain CODE [--json]");
  const catalog: { code: string; severity: string; cause: string; example: Record<string, unknown>;
    fix: string; escapeHatch: string }[] = JSON.parse(readFileSync(new URL("./diagnostics.json", import.meta.url), "utf8"));
  const entry = catalog.find(d => d.code === code || d.code.split("_", 1)[0] === code);
  if (!entry) throw new Error(`Unknown diagnostic code: ${code}`);
  if (args.length) return console.log(JSON.stringify(entry));
  console.log(`${entry.code} (${entry.severity})`);
  console.log(`Cause: ${entry.cause}`);
  console.log(`Example (${entry.example.operation}):`);
  for (const [key, value] of Object.entries(entry.example)) {
    if (key !== "operation") console.log(key === "dax" ? `  ${value}` : `  ${key}: ${JSON.stringify(value)}`);
  }
  console.log(`Fix: ${entry.fix}`);
  console.log(`Escape hatch: ${entry.escapeHatch}`);
}

function decode<T>(raw: string): T {
  const result = JSON.parse(raw);
  if (result.status === "refused" && result.diagnostics[0]?.code === "DAXR1004_INVALID_REQUEST")
    throw new Error(`${result.diagnostics[0].message} (dax-interact explain DAXR1004_INVALID_REQUEST)`);
  return result;
}

function check(engine: WasmEngine, path: string | undefined, options: Map<string, string>, config?: string, schema?: string) {
  const queries = resolveQueries(engine, process.cwd(), { path, hasConfig: config !== undefined });
  const schemas = new Map<string, string>();
  const results = queries.map(query => {
    let model = schema;
    if (model === undefined && query.schema) {
      model = schemas.get(query.schema) ?? read(query.schema);
      schemas.set(query.schema, model);
    }
    const analysis = decode<QueryAnalysis>(engine.analyzeQuery(read(query.path), config ?? query.config, model));
    return { path: query.path, analysis };
  });
  if (options.has("--json")) console.log(JSON.stringify(results));
  else for (const { path, analysis } of results) {
    const flags = Object.entries(analysis.capabilities).map(([key, value]) =>
      `${key[0].toUpperCase()}${key.slice(1)} = ${value ? "True" : "False"}`);
    console.log(`${path}: ${analysis.tier} Capabilities { ${flags.join(", ")} }`);
    print(analysis.diagnostics);
  }
  return results.some(({ analysis }, i) => analysis.tier === "Incompatible" ||
    (options.has("--strict") || queries[i].strict) && analysis.diagnostics.some(d => d.severity === "warning")) ? 1 : 0;
}

function bench(engine: WasmEngine, dax: string, request: string, count: string, config?: string, schema?: string) {
  const iterations = Number(count);
  if (!/^\+?\d+$/.test(count.trim()) || iterations < 1 || iterations > 2147483647)
    throw new Error("Expected a positive iteration count.");
  const { handle, metrics } = decode<{ handle: number; metrics: { prepareMs: number } }>(
    engine.prepareQuery(dax, config, schema));
  const times: number[] = [];
  for (let i = -50; i < iterations; i++) {
    const start = performance.now();
    const result = decode<RewriteResult>(engine.rewritePrepared(handle, request));
    if (result.status === "refused") {
      print(result.diagnostics);
      return 1;
    }
    if (i >= 0) times.push(performance.now() - start);
  }
  times.sort((a, b) => a - b);
  const percentile = (p: number) => times[Math.ceil(iterations * p) - 1];
  console.log(JSON.stringify({ prepareMs: metrics.prepareMs, iterations, p50Ms: percentile(.5),
    p95Ms: percentile(.95), meanMs: times.reduce((a, b) => a + b) / iterations }));
  return 0;
}

function run(engine: WasmEngine, { command, path, options, diff }: ReturnType<typeof parse>) {
  const schema = options.has("--schema") ? read(options.get("--schema")!) : undefined;
  const config = options.has("--config") ? read(options.get("--config")!) : undefined;
  if (command === "check") return check(engine, path, options, config, schema);
  if (!path) throw new Error("A query path is required.");
  if (diff) {
    const files = queryPaths(path, config !== undefined);
    const [breaking, output]: [boolean, string] = JSON.parse(engine.cliDiffSchema(
      read(diff[0]), read(diff[1]), JSON.stringify(files.map(file => [file, read(file)])),
      config, options.has("--strict"), options.has("--json")));
    console.log(output);
    return breaking ? 1 : 0;
  }
  if (!options.has("--request")) throw new Error("--request is required.");
  const input = engine.cliRequest(read(options.get("--request")!), config, command === "bench");
  const dax = read(path);
  if (command === "bench") {
    const { request, config } = JSON.parse(input);
    return bench(engine, dax, request, options.get("--iterations") ?? "1000", config, schema);
  }
  const raw = engine.rewrite(dax, input, schema);
  const result = decode<RewriteResult>(raw);
  if (options.has("--json")) console.log(raw);
  else {
    print(result.diagnostics);
    if (result.dax != null) console.log(result.dax);
    if (result.highlightDax != null) console.log("-- Highlight query\n" + result.highlightDax);
  }
  return result.status === "refused" ? 1 : 0;
}

try {
  const args = process.argv.slice(2);
  if (args[0] === "explain") explain(args.slice(1));
  else {
    const query = args[0] === "init" || args[0] === "schema" && args[1] === "import" ? undefined : parse(args);
    const engine = await createEngine();
    try {
      if (query?.command === "coverage") process.exitCode = await coverage(engine, query.path!, query.options);
      else if (query) process.exitCode = run(engine, query);
      else if (args[0] === "init") initProject(engine, args.slice(1));
      else await importSchema(engine, args.slice(2));
    }
    finally { engine.free(); }
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
