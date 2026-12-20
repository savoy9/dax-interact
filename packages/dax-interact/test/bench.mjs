import { readFileSync, readdirSync } from "node:fs";
import { brotliCompressSync, gzipSync } from "node:zlib";
import { DaxClient } from "dax-interact";
import { queries, request, schema } from "./fixtures.mjs";

const engine = new DaxClient({ schema });
const start = performance.now();
await engine.preload();
console.log("Cold preload (ms)", performance.now() - start);
for (const [file, dax] of Object.entries(queries)) {
  const { handle } = await engine.prepare(dax);
  const times = [];
  for (let i = -50; i < 200; i++) {
    const before = performance.now();
    const result = await engine.rewrite(handle, request);
    if (result.status !== "ok") throw new Error(JSON.stringify(result.diagnostics));
    if (i >= 0) times.push(performance.now() - before);
  }
  console.log(file, "p95 ms", times.sort((a, b) => a - b)[189].toFixed(3));
}
engine.dispose();
const sizes = { raw: 0, gzip: 0, brotli: 0 };
for (const file of readdirSync("dist/_framework")) {
  const bytes = readFileSync(`dist/_framework/${file}`);
  sizes.raw += bytes.length;
  sizes.gzip += gzipSync(bytes).length;
  sizes.brotli += brotliCompressSync(bytes).length;
}
console.log("Runtime bytes (per-file compression)", sizes);
