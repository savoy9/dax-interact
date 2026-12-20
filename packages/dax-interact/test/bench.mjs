import { readFileSync, readdirSync } from "node:fs";
import { brotliCompressSync, gzipSync } from "node:zlib";
import { DaxClient } from "dax-interact";
import { queries, request, schema } from "./fixtures.mjs";

const engine = new DaxClient({ schema });
const start = performance.now();
await engine.preload();
console.log("Cold preload (ms)", performance.now() - start);
async function block(handle, count, input = request) {
  const times = [];
  for (let i = 0; i < count; i++) {
    const before = performance.now();
    const result = await engine.rewrite(handle, input);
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
await block(warmup.handle, 200);
engine.release(warmup.handle);
const fixtures = [];
for (const [file, dax] of Object.entries(queries)) {
  const { handle } = await engine.prepare(dax);
  fixtures.push({ file, handle, first: p95(await block(handle, 100)), steady: [] });
}
for (let round = 0; round < fixtures.length; round++) {
  for (const fixture of fixtures) fixture.steady.push(...await block(fixture.handle, 100));
  fixtures.push(fixtures.shift());
}
for (const { file, first, steady } of fixtures) {
  console.log(file, "first-block p95 ms", first, "steady p95 ms", p95(steady));
}
const { file, handle } = fixtures.find(f => f.file === "04-round-2.dax");
const explained = { ...request, explain: true };
const modes = [{ input: request, times: [] }, { input: explained, times: [] }];
for (const mode of modes) await block(handle, 100, mode.input);
for (let round = 0; round < 6; round++) {
  for (const mode of modes) mode.times.push(...await block(handle, 100, mode.input));
  modes.reverse();
}
for (const { input, times } of modes) console.log(file, "explain", !!input.explain, "prepared p95 ms", p95(times));
engine.dispose();
const sizes = { raw: 0, gzip: 0, brotli: 0 };
for (const file of readdirSync("dist/_framework")) {
  const bytes = readFileSync(`dist/_framework/${file}`);
  sizes.raw += bytes.length;
  sizes.gzip += gzipSync(bytes).length;
  sizes.brotli += brotliCompressSync(bytes).length;
}
console.log("Runtime bytes (per-file compression)", sizes);
