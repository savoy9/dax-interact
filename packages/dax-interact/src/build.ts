import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { checkQueries, DaxClient, type CheckResult, type ModelSchema } from "./index.js";

/** Run in a build script or a Vite buildStart hook. CLI and WASM use the same diagnostics. */
export async function checkFiles(files: string[], options: { cli?: string; schema?: string; strict?: boolean } = {}) {
  const { cli, schema, strict } = options;
  let results: CheckResult[];
  if (cli) {
    results = files.flatMap((file): CheckResult[] => {
      const args = ["check", file, "--json"];
      if (schema) args.push("--schema", schema);
      const child = spawnSync(cli, args, { encoding: "utf8" });
      if (child.error) throw child.error;
      if (child.status !== 0 && child.status !== 1) throw new Error(child.stderr || `CLI exited ${child.status}`);
      return JSON.parse(child.stdout);
    });
  } else {
    const model: ModelSchema | undefined = schema ? JSON.parse(readFileSync(schema, "utf8")) : undefined;
    const engine = new DaxClient({ schema: model });
    try {
      results = await checkQueries(Object.fromEntries(files.map(file => [file, readFileSync(file, "utf8")])), engine);
    } finally {
      engine.dispose();
    }
  }
  const failures = results.filter(({ analysis }) => analysis.tier === "Incompatible" ||
    analysis.diagnostics.some(d => d.severity === "error" || strict && d.severity === "warning"));
  if (failures.length) throw new Error(`Incompatible DAX: ${JSON.stringify(failures)}`);
  return results;
}
