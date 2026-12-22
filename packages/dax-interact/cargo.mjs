import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const target = "wasm32-unknown-unknown";

export function metadata() {
  const cargo = JSON.parse(execFileSync("cargo",
    ["metadata", "--locked", "--format-version", "1", "--filter-platform", target], { encoding: "utf8" }));
  return { ...cargo, ...buildConfig() };
}

export function sourceRoots(cargo) {
  return new Set([cargo.workspace_root, ...cargo.packages.map(pkg => dirname(pkg.manifest_path))]);
}

// Stable Cargo exposes the resolved compiler and flags to build scripts, not `cargo config get`.
// Keep the SDK working directory so Cargo uses the real build's config hierarchy.
function buildConfig() {
  const root = mkdtempSync(join(tmpdir(), "dax-flags-"));
  try {
    const manifest = join(root, "Cargo.toml");
    writeFileSync(manifest, `[workspace]
[package]
name = "dax-flags"
version = "0.0.0"
edition = "2024"
[lib]
path = "lib.rs"`);
    writeFileSync(join(root, "lib.rs"), "");
    writeFileSync(join(root, "build.rs"), `fn main() {
      std::fs::write("flags", std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap()).unwrap();
      std::fs::write("rustc", std::env::var("RUSTC").unwrap()).unwrap();
    }`);
    execFileSync("cargo", ["check", "--quiet", "--offline", "--release", "--target", target,
      "--manifest-path", manifest, "--target-dir", join(root, "target")], { stdio: "inherit" });
    return {
      rustflags: readFileSync(join(root, "flags"), "utf8"),
      rustc: readFileSync(join(root, "rustc"), "utf8"),
    };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

export function compileWasm(cargo) {
  const remaps = [...sourceRoots(cargo)].map(root => `--remap-path-prefix=${root}=src`);
  const flags = [cargo.rustflags, ...remaps].filter(Boolean).join("\x1f");
  execFileSync("cargo", ["build", "--locked", "--release", "--target", target, "-p", "dax-interact-wasm"],
    { stdio: "inherit", env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags } });
  return join(cargo.target_directory, target, "release", "dax_interact_wasm.wasm");
}
