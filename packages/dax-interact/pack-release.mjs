import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { metadata } from "./cargo.mjs";
import { verifyDistribution } from "./distribution.mjs";
import { installPacked } from "./test/packed.mjs";

const tag = process.argv[2];
const { name, version } = JSON.parse(readFileSync("package.json", "utf8"));
assert.equal(name, "dax-interact");
assert.match(version, /^\d+\.\d+\.\d+$/);
assert.equal(tag, `v${version}`, `Expected release tag v${version}, got ${tag}`);
const lock = JSON.parse(readFileSync("package-lock.json", "utf8"));
assert.equal(lock.version, version, "Stale npm lockfile version");
assert.equal(lock.packages[""].version, version, "Stale npm lockfile root package");
const cargo = metadata();
for (const crate of cargo.packages.filter(pkg => cargo.workspace_members.includes(pkg.id)))
  assert.equal(crate.version, version, `${crate.name} version does not match ${name}@${version}`);

const root = mkdtempSync(join(tmpdir(), "dax-release-"));
try {
  const tarball = installPacked(root);
  verifyDistribution(join(root, "node_modules/dax-interact"), cargo);
  copyFileSync(tarball, "dax-interact.tgz");
  console.log(`Verified ${name}@${version}: dax-interact.tgz`);
} finally {
  rmSync(root, { recursive: true, force: true });
}
