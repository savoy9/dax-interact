import { execFileSync } from "node:child_process";
import { copyFileSync, rmSync } from "node:fs";
import { compileWasm, metadata } from "./cargo.mjs";
import { writeNotices } from "./distribution.mjs";

process.chdir(import.meta.dirname);
const cargo = metadata();
const wasm = compileWasm(cargo);
rmSync("dist", { recursive: true, force: true });
execFileSync("wasm-bindgen", ["--target", "web", "--out-dir", "dist", wasm], { stdio: "inherit" });
writeNotices(cargo);
copyFileSync("../../crates/dax-interact-cli/src/diagnostics.json", "dist/diagnostics.json");
