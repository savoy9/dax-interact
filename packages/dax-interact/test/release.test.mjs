import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { metadata } from "../cargo.mjs";
import { verifyDistribution } from "../distribution.mjs";

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "dax release "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

function wasmFixture(t) {
  const root = fixture(t);
  cpSync("cargo.mjs", join(root, "cargo.mjs"));
  mkdirSync(join(root, ".cargo"));
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "Cargo.toml"), `[package]
name = "dax-interact-wasm"
version = "0.1.0"
edition = "2024"
[lib]
crate-type = ["cdylib"]`);
  writeFileSync(join(root, "src/lib.rs"), "");
  const env = { ...process.env, CARGO_NET_OFFLINE: "true", CARGO_BUILD_JOBS: "1", CARGO_TARGET_DIR: join(root, "target") };
  delete env.RUSTFLAGS;
  delete env.CARGO_ENCODED_RUSTFLAGS;
  delete env.CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS;
  execFileSync("cargo", ["generate-lockfile"], { cwd: root, env });
  return { root, env };
}

test("notices use Cargo's configured build.rustc without a rustc on PATH", t => {
  const { root, env } = wasmFixture(t);
  cpSync("distribution.mjs", join(root, "distribution.mjs"));
  const sysroot = execFileSync(metadata().rustc, ["--print", "sysroot"], { encoding: "utf8" }).trim();
  symlinkSync(sysroot, join(root, "toolchain"), "junction");
  const compiler = join(root, "toolchain", "bin", process.platform === "win32" ? "rustc.exe" : "rustc");
  mkdirSync(join(root, "package/dist"), { recursive: true });
  writeFileSync(join(root, ".cargo/config.toml"), `[build]\nrustc=${JSON.stringify(compiler)}\n`);
  delete env.RUSTC;
  delete env.CARGO_BUILD_RUSTC;
  execFileSync(process.execPath, ["--input-type=module", "-e", `
    import assert from "node:assert/strict";
    import { compileWasm, metadata } from "./cargo.mjs";
    import { writeNotices, verifyDistribution } from "./distribution.mjs";
    const cargo = metadata();
    assert.equal(cargo.rustc, process.argv[1]);
    compileWasm(cargo);
    const pack = metadata();
    process.chdir("package");
    process.env.PATH = "";
    writeNotices(cargo);
    verifyDistribution(".", pack);
  `, compiler], { cwd: root, env, stdio: "pipe" });
  assert.deepEqual(readFileSync(join(root, "package/dist/COPYRIGHT-library.html")),
    readFileSync(join(sysroot, "share/doc/rust/COPYRIGHT-library.html")));
});

test("WASM compilation keeps Cargo's effective flags and remaps paths", t => {
  const { root, env } = wasmFixture(t);
  writeFileSync(join(root, "src/lib.rs"), `
#[cfg(not(kept))]
compile_error!("lost configured flag");
#[cfg(dropped)]
compile_error!("incorrect Cargo flag precedence");
#[unsafe(no_mangle)]
pub extern "C" fn source() -> *const u8 { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/path.rs")).as_ptr() }
`);
  writeFileSync(join(root, "path.rs"), "file!()");
  for (const [config, overrides] of [
    ['[build]\nrustflags=["--cfg","kept"]', {}],
    ['[build]\nrustflags="--cfg dropped"\n[target.wasm32-unknown-unknown]\nrustflags="--cfg kept"', {}],
    ["", { RUSTFLAGS: "--cfg kept" }],
    ["", { RUSTFLAGS: "--cfg dropped", CARGO_ENCODED_RUSTFLAGS: "--cfg\x1fkept" }],
  ]) {
    writeFileSync(join(root, ".cargo/config.toml"), config);
    const path = execFileSync(process.execPath, ["--input-type=module", "-e",
      `import { compileWasm, metadata } from "./cargo.mjs"; console.log(compileWasm(metadata()));`],
      { cwd: root, env: { ...env, ...overrides }, encoding: "utf8", stdio: "pipe" }).trim();
    const wasm = readFileSync(path);
    assert.ok(!wasm.includes(root));
    assert.ok(wasm.includes(join("src", "path.rs")));
  }
});

test("release rejects embedded source paths and incomplete attribution", t => {
  const root = fixture(t);
  cpSync("dist", join(root, "dist"), { recursive: true });
  const cargo = metadata();
  verifyDistribution(root, cargo);
  const notices = join(root, "dist/THIRD-PARTY-NOTICES.txt");
  const text = readFileSync(notices, "utf8");
  for (const name of ["serde", "wasm-bindgen", "dax-core", "unicode-ident", "foldhash"])
    assert.ok(text.includes(`${name} `), `Missing ${name}`);
  assert.match(text, /Unicode, Inc/i);
  assert.match(text, /Copyright \(c\) 2014 Alex Crichton/);
  writeFileSync(notices, text.slice(0, 200));
  assert.throws(() => verifyDistribution(root, cargo), /notices/i);
  writeFileSync(notices, text);
  const external = join(root, "external", "crate");
  cargo.packages.push({ manifest_path: join(external, "Cargo.toml"), id: "external" });
  for (const [file, path] of [
    ["dist/index.js", cargo.workspace_root],
    ["dist/dax_interact_wasm_bg.wasm", external],
    ["dist/cli.d.ts", JSON.stringify(dirname(cargo.packages.find(pkg => pkg.name === "serde").manifest_path))],
  ]) {
    const output = join(root, file);
    const original = readFileSync(output);
    appendFileSync(output, path);
    assert.throws(() => verifyDistribution(root, cargo), /source path/);
    writeFileSync(output, original);
  }
});
