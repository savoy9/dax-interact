import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { dirname, join } from "node:path";

process.chdir(import.meta.dirname);
const target = "wasm32-unknown-unknown";
const { target_directory, workspace_root, packages } = JSON.parse(execFileSync("cargo",
  ["metadata", "--locked", "--format-version", "1", "--filter-platform", target], { encoding: "utf8" }));
// Rust panic locations otherwise embed the builder's home and registry mirror in the WASM.
const roots = new Set(packages.filter(pkg => pkg.source).map(pkg => dirname(dirname(pkg.manifest_path))));
const flags = [...roots].map(root => `--remap-path-prefix=${root}=deps`);
flags.push(`--remap-path-prefix=${workspace_root}=workspace`);
execFileSync("cargo", ["build", "--locked", "--release", "--target", target, "-p", "dax-interact-wasm",
  "--config", `target.${target}.rustflags=${JSON.stringify(flags)}`], { stdio: "inherit" });
rmSync("dist", { recursive: true, force: true });
execFileSync("wasm-bindgen", ["--target", "web", "--out-dir", "dist",
  join(target_directory, target, "release", "dax_interact_wasm.wasm")], { stdio: "inherit" });
