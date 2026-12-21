#!/usr/bin/env node
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import type { Diagnostic, QueryAnalysis, RewriteResult } from "./contracts.js";
import { createEngine } from "./engine.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";

function parse([command, path, ...args]: string[]) {
  if (!path || !["check", "rewrite", "bench"].includes(command))
    throw new Error("Usage: dax-interact check|rewrite|bench PATH [--request FILE] [--config FILE] [--schema FILE] [--strict] [--json] [--iterations N]");
  const options = new Map<string, string>();
  for (let i = 0; i < args.length; i++) {
    const flag = args[i];
    if (options.has(flag)) throw new Error(`Duplicate option: ${flag}`);
    if (flag === "--json" || flag === "--strict" && command === "check") options.set(flag, "");
    else if (i + 1 < args.length && (flag === "--schema" || flag === "--config" ||
        flag === "--request" && command !== "check" || flag === "--iterations" && command === "bench"))
      options.set(flag, args[++i]);
    else throw new Error(`Invalid or incomplete option: ${flag}`);
  }
  return { command, path, options };
}

function read(path: string) {
  return readFileSync(path, "utf8").replace(/^\uFEFF/, "");
}

function print(diagnostics: Diagnostic[]) {
  for (const d of diagnostics)
    console.error(`${d.span.line}:${d.span.col} ${d.severity} ${d.code}: ${d.message} ${d.fixHint}`);
}

function decode<T>(raw: string): T {
  const result = JSON.parse(raw);
  if (result.status === "refused" && result.diagnostics[0]?.code === "DAXR1004_INVALID_REQUEST")
    throw new Error(result.diagnostics[0].message);
  return result;
}

function check(engine: WasmEngine, path: string, options: Map<string, string>, config?: string, schema?: string) {
  const directory = statSync(path).isDirectory();
  if (directory && config !== undefined) throw new Error("--config applies to a single query file, not a directory.");
  // Keep the caller's spelling of the root (including ./) in check output.
  const prefix = path.endsWith(sep) || path.endsWith("/") ? path : path + sep;
  const extension = process.platform === "win32" ? /\.dax$/i : /\.dax$/;
  const files = directory ? readdirSync(path, { recursive: true, withFileTypes: true })
    .filter(file => file.isFile() && extension.test(file.name))
    .map(file => prefix + join(relative(path, file.parentPath), file.name)).sort() : [path];
  if (!files.length) throw new Error("No .dax files found.");
  const results = files.map(path => ({
    path, analysis: decode<QueryAnalysis>(engine.analyzeQuery(read(path), config, schema)),
  }));
  if (options.has("--json")) console.log(JSON.stringify(results));
  else for (const { path, analysis } of results) {
    const flags = Object.entries(analysis.capabilities).map(([key, value]) =>
      `${key[0].toUpperCase()}${key.slice(1)} = ${value ? "True" : "False"}`);
    console.log(`${path}: ${analysis.tier} Capabilities { ${flags.join(", ")} }`);
    print(analysis.diagnostics);
  }
  return results.some(({ analysis }) => analysis.tier === "Incompatible" ||
    options.has("--strict") && analysis.diagnostics.some(d => d.severity === "warning")) ? 1 : 0;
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

// Preserve decimal tokens when moving config across the prepared-query boundary.
function document(raw: string): Record<string, unknown> {
  const value = JSON.parse(raw, (_, value: unknown, context?: { source: string }) => {
    if (typeof value !== "number") return value;
    if (!context || !("rawJSON" in JSON) || typeof JSON.rawJSON !== "function")
      throw new Error("Numeric request documents require Node 22 or newer.");
    return JSON.rawJSON(context.source);
  });
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Expected a JSON object.");
  return value;
}

function run(engine: WasmEngine, { command, path, options }: ReturnType<typeof parse>) {
  const schema = options.has("--schema") ? read(options.get("--schema")!) : undefined;
  const config = options.has("--config") ? read(options.get("--config")!) : undefined;
  if (command === "check") return check(engine, path, options, config, schema);
  if (!options.has("--request")) throw new Error("--request is required.");
  const request = document(read(options.get("--request")!));
  if (config !== undefined) {
    if (request.config != null) throw new Error("Supply config only once.");
    request.config = document(config);
  }
  const dax = read(path);
  if (command === "bench") {
    const { config, ...input } = request;
    return bench(engine, dax, JSON.stringify(input), options.get("--iterations") ?? "1000",
      config == null ? undefined : JSON.stringify(config), schema);
  }
  const raw = engine.rewrite(dax, JSON.stringify(request), schema);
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
  const args = parse(process.argv.slice(2));
  const engine = await createEngine();
  try { process.exitCode = run(engine, args); }
  finally { engine.free(); }
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
