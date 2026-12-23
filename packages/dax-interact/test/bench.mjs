import { readFileSync } from "node:fs";
import { brotliCompressSync, gzipSync } from "node:zlib";
import { DaxClient } from "dax-interact";
import { queries, request, schema } from "./fixtures.mjs";

const engine = new DaxClient({ schema });
const start = performance.now();
await engine.preload();
console.log("Cold preload (ms)", performance.now() - start);
async function block(prepared, count, input = request) {
  const times = [];
  for (let i = 0; i < count; i++) {
    const before = performance.now();
    const result = await prepared.rewrite(input);
    if (result.status !== "ok") throw new Error(JSON.stringify(result.diagnostics));
    times.push(performance.now() - before);
    if (Boolean(result.explanation?.decisions.length) !== Boolean(input.explain)) throw new Error("Unexpected trace state");
  }
  return times;
}
function p95(times) {
  return times.sort((a, b) => a - b)[Math.ceil(times.length * 0.95) - 1].toFixed(3);
}
const warmup = await engine.prepare('EVALUATE ROW("Sales", [Net sales EUR])');
await block(warmup, 200);
warmup.release();
for (const file of ["03-round-1.dax", "04-round-2.dax"]) {
  const preparations = [];
  for (let i = 0; i < 350; i++) {
    const before = performance.now();
    const plan = await engine.prepare(queries[file]);
    if (i >= 50) preparations.push(performance.now() - before);
    plan.release(); // Evict the plan, not the warm WASM engine.
  }
  console.log(file, "warm preparation p95 ms", p95(preparations));
}
const fixtures = [];
for (const [file, dax] of Object.entries(queries)) {
  const prepared = await engine.prepare(dax);
  fixtures.push({ file, prepared, first: p95(await block(prepared, 100)), steady: [] });
}
for (let round = 0; round < fixtures.length; round++) {
  for (const fixture of fixtures) fixture.steady.push(...await block(fixture.prepared, 100));
  fixtures.push(fixtures.shift());
}
for (const { file, first, steady } of fixtures) {
  console.log(file, "first-block p95 ms", first, "steady p95 ms", p95(steady));
}
const { file, prepared } = fixtures.find(f => f.file === "04-round-2.dax");
const explained = { ...request, explain: true };
const modes = [{ input: request, times: [] }, { input: explained, times: [] }];
for (const mode of modes) await block(prepared, 100, mode.input);
for (let round = 0; round < 6; round++) {
  for (const mode of modes) mode.times.push(...await block(prepared, 100, mode.input));
  modes.reverse();
}
for (const { input, times } of modes) console.log(file, "explain", !!input.explain, "prepared p95 ms", p95(times));
engine.dispose();
const sizes = { raw: 0, gzip: 0, brotli: 0 };
for (const file of ["dax_interact_wasm.js", "dax_interact_wasm_bg.wasm"]) {
  const bytes = readFileSync(`dist/${file}`);
  sizes.raw += bytes.length;
  sizes.gzip += gzipSync(bytes).length;
  sizes.brotli += brotliCompressSync(bytes).length;
}
console.log("Runtime bytes (per-file compression)", sizes);
