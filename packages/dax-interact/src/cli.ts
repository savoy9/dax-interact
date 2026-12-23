#!/usr/bin/env node
import { readFileSync } from "node:fs";
import type { Diagnostic, QueryAnalysis, RewriteResult } from "./contracts.js";
import { createEngine } from "./engine.js";
import { resolveQueries } from "./project.js";
import { importSchema } from "./schema-import.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";

function parse([command, ...args]: string[]) {
  const path = command === "check" && args[0]?.startsWith("--") ? undefined : args.shift();
  if (command !== "check" && (!path || !["rewrite", "bench"].includes(command)))
    throw new Error(`Usage: dax-interact check [PATH] [--config FILE] [--schema FILE] [--strict] [--json]
       dax-interact rewrite|bench PATH [--request FILE] [--config FILE] [--schema FILE] [--json] [--iterations N]
       dax-interact schema import (--catalog FILE | --tables FILE --columns FILE --relationships FILE --measures FILE) --case-sensitive true|false [--output FILE]`);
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
  try { return readFileSync(path, "utf8").replace(/^\uFEFF/, ""); }
  catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT")
      throw new Error(`File not found: ${path}`, { cause: error });
    throw error;
  }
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

function check(engine: WasmEngine, path: string | undefined, options: Map<string, string>, config?: string, schema?: string) {
  const queries = resolveQueries(engine, process.cwd(), path, config !== undefined);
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

function run(engine: WasmEngine, { command, path, options }: ReturnType<typeof parse>) {
  const schema = options.has("--schema") ? read(options.get("--schema")!) : undefined;
  const config = options.has("--config") ? read(options.get("--config")!) : undefined;
  if (command === "check") return check(engine, path, options, config, schema);
  if (!options.has("--request")) throw new Error("--request is required.");
  const input = engine.cliRequest(read(options.get("--request")!), config, command === "bench");
  const dax = read(path!);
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
  const query = args[0] === "schema" && args[1] === "import" ? undefined : parse(args);
  const engine = await createEngine();
  try {
    if (query) process.exitCode = run(engine, query);
    else await importSchema(engine, args.slice(2));
  }
  finally { engine.free(); }
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
