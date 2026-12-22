import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { installPacked } from "./test/packed.mjs";

const tag = process.argv[2];
const { name, version } = JSON.parse(readFileSync("package.json", "utf8"));
assert.equal(name, "dax-interact");
assert.match(version, /^\d+\.\d+\.\d+$/);
assert.equal(tag, `v${version}`, `Expected release tag v${version}, got ${tag}`);
const lock = JSON.parse(readFileSync("package-lock.json", "utf8"));
assert.equal(lock.version, version, "Stale npm lockfile version");
assert.equal(lock.packages[""].version, version, "Stale npm lockfile root package");
const { packages } = JSON.parse(execFileSync("cargo",
  ["metadata", "--locked", "--format-version", "1", "--no-deps"], { encoding: "utf8" }));
for (const crate of packages)
  assert.equal(crate.version, version, `${crate.name} version does not match ${name}@${version}`);

const root = mkdtempSync(join(tmpdir(), "dax-release-"));
try {
  const tarball = installPacked(root);
  const wasm = readFileSync(join(root, "node_modules/dax-interact/dist/dax_interact_wasm_bg.wasm"));
  assert.ok(!wasm.includes(process.env.CARGO_HOME || join(homedir(), ".cargo")),
    "Packed WASM embeds local Cargo paths; check for overriding RUSTFLAGS");
  copyFileSync(tarball, "dax-interact.tgz");
  console.log(`Verified ${name}@${version}: dax-interact.tgz`);
} finally {
  rmSync(root, { recursive: true, force: true });
}
