import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export function installPacked(root) {
  const npm = (cwd, ...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args],
    { cwd, encoding: "utf8" });
  const [pack] = JSON.parse(npm(process.cwd(), "pack", "--json", "--pack-destination", root));
  const modules = ["build", "bypass", "cli", "contracts", "coverage", "dax_interact_wasm", "engine", "fabric",
    "highlights", "identifiers", "index", "json", "project", "react", "runtime", "schema-import", "schema-provider", "target",
    "verification", "verification-arrow", "verification-comparison", "verification-fabric", "verification-highlights",
    "verification-mapping", "verification-numeric", "verification-replay", "vite"];
  const expected = ["LICENSE", "README.md", "package.json", "dax-interact.config.schema.json", "dist/dax_interact_wasm_bg.wasm",
    "skills/dax-interact/SKILL.md", "skills/dax-interact/examples.md",
    "skills/dax-interact/targets.mjs", "skills/dax-interact/sales.dax",
    "dist/THIRD-PARTY-NOTICES.txt", "dist/COPYRIGHT-library.html", "dist/diagnostics.json",
    "dist/dax_interact_wasm_bg.wasm.d.ts", ...modules.flatMap(name => [`dist/${name}.js`, `dist/${name}.d.ts`])];
  assert.deepEqual(pack.files.map(file => file.path).sort(), expected.sort());

  writeFileSync(join(root, "package.json"), JSON.stringify({ name: "vite-example", type: "module" }));
  npm(root, "install", "--offline", "--no-audit", "--no-fund", "./" + pack.filename);
  // The optional Arrow peer must not be required for in-memory host verification.
  execFileSync(process.execPath, ["--input-type=module", "-e", `
    import { createQueryPlans, mapQueryResults, validateQueryPlan } from "dax-interact/verification";
    import { compareLogicalOutputs, compareScenario } from "dax-interact/verification/comparison";
    import { compareHighlightOutputs, highlightEvidence } from "dax-interact/verification/highlights";
    import { runVerification, compareEvidence, saveBaseline, loadBaseline } from "dax-interact/verification/replay";
  `], { cwd: root });
  const installed = join(root, "node_modules", "dax-interact");
  const { rayfinDocs } = JSON.parse(readFileSync(join(installed, "package.json"), "utf8"));
  for (const page of ["SKILL.md", "examples.md"])
    assert.match(readFileSync(join(installed, rayfinDocs.dir, page), "utf8"), /^# .*dax-interact/m);
  writeFileSync(join(root, "query.dax"), 'EVALUATE ROW("Value", 1)');
  writeFileSync(join(root, "request.json"), "{}");
  const cli = (...args) => JSON.parse(npm(root, "exec", "--offline", "--", "dax-interact", ...args));
  writeFileSync(join(root, "tables.json"), '[{"Name":"Sales","IsHidden":false,"CalculationGroupPrecedence":null}]');
  writeFileSync(join(root, "columns.json"), JSON.stringify([
    { Table: "Sales", Name: "Key", DataType: "Integer", IsKey: true, IsHidden: false, SortByColumn: null },
  ]));
  writeFileSync(join(root, "empty.json"), "[]");
  const schema = cli("schema", "import", "--case-sensitive", "false", "--tables", "tables.json",
    "--columns", "columns.json", "--relationships", "empty.json", "--measures", "empty.json");
  assert.equal(schema.columns[0].name, "Key");
  assert.equal(cli("check", "query.dax", "--json")[0].path, "query.dax");
  assert.equal(cli("explain", "DAXR1002", "--json").code, "DAXR1002_UNKNOWN_REFERENCE");
  assert.equal(cli("rewrite", "query.dax", "--json", "--request", "request.json").dax, 'EVALUATE ROW("Value", 1)');
  assert.equal(cli("bench", "query.dax", "--json", "--request", "request.json", "--iterations", "2").iterations, 2);
  return join(root, pack.filename);
}
