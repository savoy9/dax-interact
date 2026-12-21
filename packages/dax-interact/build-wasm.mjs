import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { join } from "node:path";

process.chdir(import.meta.dirname);
const target = "wasm32-unknown-unknown";
const { target_directory } = JSON.parse(execFileSync("cargo",
  ["metadata", "--locked", "--format-version", "1", "--no-deps"], { encoding: "utf8" }));
execFileSync("cargo", ["build", "--locked", "--release", "--target", target, "-p", "dax-interact-wasm"],
  { stdio: "inherit" });
rmSync("dist", { recursive: true, force: true });
execFileSync("wasm-bindgen", ["--target", "web", "--out-dir", "dist",
  join(target_directory, target, "release", "dax_interact_wasm.wasm")], { stdio: "inherit" });
