import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

export function installPacked(root) {
  const npm = (cwd, ...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args],
    { cwd, encoding: "utf8" });
  const [pack] = JSON.parse(npm(process.cwd(), "pack", "--json", "--pack-destination", root));
  const modules = ["build", "bypass", "cli", "contracts", "dax_interact_wasm", "engine", "fabric",
    "highlights", "index", "json", "react", "runtime", "target"];
  const expected = ["LICENSE", "README.md", "package.json", "dist/dax_interact_wasm_bg.wasm",
    "dist/dax_interact_wasm_bg.wasm.d.ts", ...modules.flatMap(name => [`dist/${name}.js`, `dist/${name}.d.ts`])];
  assert.deepEqual(pack.files.map(file => file.path).sort(), expected.sort());

  writeFileSync(join(root, "package.json"), JSON.stringify({ name: "vite-example", type: "module" }));
  npm(root, "install", "--offline", "--no-audit", "--no-fund", "./" + pack.filename);
  writeFileSync(join(root, "query.dax"), 'EVALUATE ROW("Value", 1)');
  writeFileSync(join(root, "request.json"), "{}");
  const cli = (command, ...args) => JSON.parse(npm(root, "exec", "--offline", "--", "dax-interact",
    command, "query.dax", "--json", ...args));
  assert.equal(cli("check")[0].path, "query.dax");
  assert.equal(cli("rewrite", "--request", "request.json").dax, 'EVALUATE ROW("Value", 1)');
  assert.equal(cli("bench", "--request", "request.json", "--iterations", "2").iterations, 2);
  return join(root, pack.filename);
}
