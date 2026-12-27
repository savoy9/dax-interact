import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DaxClient, type CheckResult, type ModelSchema } from "./index.js";
import { configJson } from "./json.js";
import { projectPlugin, type ProjectOptions } from "./vite.js";

export type { ProjectQuery } from "./project.js";

export { resolveProject, type ProjectOptions } from "./vite.js";

export interface CheckOptions extends ProjectOptions {
  cli?: string;
}

export function daxPlugin(files: string[], options?: CheckOptions): { name: string; buildStart(): Promise<void> };
export function daxPlugin(options?: ProjectOptions): ReturnType<typeof projectPlugin>;
export function daxPlugin(files: undefined, options: ProjectOptions): ReturnType<typeof projectPlugin>;
export function daxPlugin(files?: string[] | ProjectOptions, options: CheckOptions = {}) {
  if (!Array.isArray(files)) return projectPlugin(files ?? options);
  return { name: "check-dax", async buildStart() { await checkFiles(files, options); } };
}

/** Run in a build script or a Vite buildStart hook. CLI and WASM use the same diagnostics. */
export async function checkFiles(files: string[], options: CheckOptions = {}) {
  const { cli, schema, strict } = options;
  let results: CheckResult[];
  if (cli) {
    results = files.flatMap((file): CheckResult[] => {
      const args = ["check", file, "--json"];
      if (schema) args.push("--schema", schema);
      const config = options.configs?.[file];
      const temp = typeof config === "object" ? mkdtempSync(join(tmpdir(), "dax-interact-")) : undefined;
      const path = temp && join(temp, "config.json");
      try {
        if (path && typeof config === "object") writeFileSync(path, configJson(config));
        if (config) args.push("--config", typeof config === "string" ? config : path!);
        const child = spawnSync(cli, args, { encoding: "utf8" });
        if (child.error) throw child.error;
        if (child.status !== 0 && child.status !== 1) throw new Error(child.stderr || `CLI exited ${child.status}`);
        return JSON.parse(child.stdout);
      } finally {
        if (temp && path) {
          rmSync(path, { force: true });
          rmdirSync(temp);
        }
      }
    });
  } else {
    const model: ModelSchema | undefined = schema ? JSON.parse(readFileSync(schema, "utf8")) : undefined;
    const engine = new DaxClient({ schema: model });
    try {
      results = await Promise.all(files.map(async file => {
        const input = options.configs?.[file];
        const config = typeof input === "string" ? readFileSync(input, "utf8") : input && configJson(input);
        return { path: file, analysis: await engine.analyzeQuery(readFileSync(file, "utf8"), config) };
      }));
    } finally {
      engine.dispose();
    }
  }
  const failures = results.filter(({ analysis }) => analysis.tier === "Incompatible" ||
    analysis.diagnostics.some(d => d.severity === "error" || strict && d.severity === "warning"));
  if (failures.length) throw new Error(`Incompatible DAX: ${JSON.stringify(failures)}`);
  return results;
}
