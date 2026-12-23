#!/usr/bin/env node
import { readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { extname, sep } from "node:path";
import type { Diagnostic, QueryAnalysis, RewriteResult } from "./contracts.js";
import { createEngine } from "./engine.js";
import { importSchema } from "./schema-import.js";
import type { WasmEngine } from "../dist/dax_interact_wasm.js";

function parse([command, path, ...args]: string[]) {
  const diff = command === "schema" && path === "diff" ? args.splice(0, 2) : undefined;
  if (diff) path = args.shift() ?? "";
  if (!path || (diff ? [...diff, path].some(p => !p || p.startsWith("--")) : !["check", "rewrite", "bench"].includes(command)))
    throw new Error(`Usage: dax-interact check|rewrite|bench PATH [--request FILE] [--config FILE] [--schema FILE] [--strict] [--json] [--iterations N]
       dax-interact explain CODE [--json]
       dax-interact schema import (--catalog FILE | --tables FILE --columns FILE --relationships FILE --measures FILE) --case-sensitive true|false [--output FILE]
       dax-interact schema diff OLD NEW PATH [--config FILE] [--strict] [--json]`);
  const checking = command === "check" || diff !== undefined;
  const options = new Map<string, string>();
  for (let i = 0; i < args.length; i++) {
    const flag = args[i];
    if (options.has(flag)) throw new Error(`Duplicate option: ${flag}`);
    if (flag === "--json" || flag === "--strict" && checking) options.set(flag, "");
    else if (i + 1 < args.length && (flag === "--schema" && !diff || flag === "--config" ||
        flag === "--request" && !checking || flag === "--iterations" && command === "bench"))
      options.set(flag, args[++i]);
    else throw new Error(`Invalid or incomplete option: ${flag}`);
  }
  return { command, path, options, diff };
}

function read(path: string) {
  return readFileSync(path, "utf8").replace(/^\uFEFF/, "");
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

function linkTarget(path: string) {
  try { return statSync(path, { throwIfNoEntry: false }); }
  catch (error) {
    // Native Path::is_file/is_dir both return false when target metadata is unavailable.
    if (error instanceof Error && "syscall" in error && error.syscall === "stat") return undefined;
    throw error;
  }
}

function collectQueries(path: string, files: string[], ancestors: Set<string>) {
  // Only suppress cycles; distinct aliases must each appear under their original path.
  const target = realpathSync.native(path);
  if (ancestors.has(target)) return;
  ancestors.add(target);
  const prefix = path.endsWith(sep) || path.endsWith("/") ? path : path + sep;
  for (const entry of readdirSync(path, { withFileTypes: true })) {
    const child = prefix + entry.name;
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

function queryPaths(path: string, config?: string) {
  const files: string[] = [];
  if (statSync(path).isDirectory()) {
    if (config !== undefined) throw new Error("--config applies to a single query file, not a directory.");
    collectQueries(path, files, new Set());
    files.sort();
  } else files.push(path);
  if (!files.length) throw new Error("No .dax files found.");
  return files;
}

function check(engine: WasmEngine, files: string[], options: Map<string, string>, config?: string, schema?: string) {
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

function run(engine: WasmEngine, { command, path, options, diff }: ReturnType<typeof parse>) {
  const schema = options.has("--schema") ? read(options.get("--schema")!) : undefined;
  const config = options.has("--config") ? read(options.get("--config")!) : undefined;
  if (diff) {
    const files = queryPaths(path, config);
    const [breaking, output]: [boolean, string] = JSON.parse(engine.cliDiffSchema(
      read(diff[0]), read(diff[1]), JSON.stringify(files.map(file => [file, read(file)])),
      config, options.has("--strict"), options.has("--json")));
    console.log(output);
    return breaking ? 1 : 0;
  }
  if (command === "check") return check(engine, queryPaths(path, config), options, config, schema);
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
    const query = args[0] === "schema" && args[1] === "import" ? undefined : parse(args);
    const engine = await createEngine();
    try {
      if (query) process.exitCode = run(engine, query);
      else await importSchema(engine, args.slice(2));
    }
    finally { engine.free(); }
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
