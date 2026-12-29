import { execFileSync } from "node:child_process";
import { cpSync, existsSync, lstatSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, relative, resolve } from "node:path";
import { wireBaseline } from "./holdout/dry-run.mjs";
import { gradeTrace } from "./holdout/grade.mjs";
import { gradeT2 } from "./holdout/t2/grade.mjs";
import { checkTemplate } from "./holdout/t3/grade.mjs";
import { footprint, phase, prepare } from "./holdout/t3/trial.mjs";
import { gradeT4 } from "./holdout/t4/grade.mjs";

const grade = { T1: gradeTrace, T2: gradeT2, T4: gradeT4 };
const here = import.meta.dirname;
const repo = resolve(here, "../..");
const sdk = join(repo, "packages/dax-interact");

function installDependencies(app, arm, temp, run, measuredSdk) {
  const install = ["install", "--legacy-peer-deps", "--no-package-lock", "--no-audit", "--no-fund", "--prefer-offline"];
  const npm = (args, options) => process.platform === "win32"
    ? run("cmd.exe", ["/d", "/c", "npm", ...args], options)
    : run("npm", args, options);
  if (arm === "B") {
    const tarball = measuredSdk ? "measured.tgz" : npm(["pack", "--silent", "--pack-destination", temp],
      { cwd: sdk, stdio: "pipe", encoding: "utf8" }).trim();
    if (measuredSdk) writeFileSync(join(temp, tarball), measuredSdk);
    install.push("--no-save", `../${tarball}`);
  }
  npm(install);
  if (arm === "B") rmSync(join(app, "node_modules/dax-interact/skills"), { recursive: true, force: true });
}

const reserved = new Set(["dist", "capture.json", "holdout.test.tsx", "cases.mjs"]);

function copySources(from, to) {
  cpSync(from, to, { recursive: true, filter(path) {
    const name = basename(path).toLowerCase();
    if (name === ".git" || name === "node_modules" || name.endsWith(".tsbuildinfo") ||
        reserved.has(relative(from, path).toLowerCase())) return false;
    if (lstatSync(path).isSymbolicLink()) throw new Error("Submission must contain ordinary files.");
    return true;
  } });
}

export async function trial({ arm, task, assign, dryRun = false, install = installDependencies, measuredSdk,
  checkTimeoutMs = 180_000 }) {
  const churn = task === "T3";
  if (!churn && !Object.hasOwn(grade, task)) throw new Error("Expected --task T1, T2, T3 or T4.");
  const overlay = task === "T1" ? "" : task.toLowerCase();
  const temp = mkdtempSync(join(tmpdir(), "spaceparts-"));
  const app = join(temp, "app");
  let workspace;
  const result = { arm, pass: null, invalid: true, checks: {}, daxFilesModified: null, steps: [], errors: [] };
  const run = (command, args, options = {}) => {
    const grading = command === process.execPath;
    // Terminating Vitest must also stop a worker stuck in submitted synchronous code.
    if (grading && basename(args[0]) === "vitest.mjs") args = [...args, "--pool=threads"];
    try {
      return execFileSync(command, args, { cwd: app, stdio: "pipe", encoding: "utf8", ...options,
        ...(grading && { timeout: checkTimeoutMs, killSignal: "SIGKILL" }) });
    } catch (error) {
      if (!grading || error.code !== "ETIMEDOUT") throw error;
      const check = args.join(" ");
      (result.gradingTimeouts ??= []).push({ check, timeoutMs: checkTimeoutMs });
      throw new Error(`Grading timeout after ${checkTimeoutMs} ms: ${check}`, { cause: error });
    }
  };
  const git = (...args) => run("git", args, { stdio: "pipe", encoding: "utf8" }).trim();
  const check = (name, action) => {
    try {
      action();
      result.checks[name] = true;
    } catch (error) {
      result.checks[name] = false;
      result.errors.push(`${name}: ${error.message}\n${error.stdout ?? ""}`.trim());
    }
  };
  try {
    // Git and all preflight checks stay in the trusted copy, never in the assignment.
    for (const file of ["package.json", "tsconfig.json", "index.html", "LICENSE", "src"])
      cpSync(join(here, "fixtures/spaceparts", file), join(app, file), { recursive: true });
    if (churn) wireBaseline(app, arm);
    if (overlay) cpSync(join(here, "fixtures", overlay), join(app, "src"), { recursive: true });
    if (task === "T2" || churn) {
      const schema = JSON.parse(readFileSync(join(repo, "crates/dax-interact-core/tests/fixtures/schema.json"), "utf8"));
      for (const name of ["Budget EUR", "Budget attainment", "Budget gap EUR"])
        schema.measures.push({ table: "Invoices", name });
      if (churn) {
        schema.tables.push({ name: "Date" });
        schema.columns.push({ table: "Date", name: "Year Month", dataType: "String" },
          { table: "Date", name: "Date", dataType: "DateTime", isKey: true });
        schema.relationships.push({ fromTable: "Invoices", fromColumn: "Billing Date", toTable: "Date", toColumn: "Date" });
      }
      writeFileSync(join(app, "src/schema.json"), JSON.stringify(schema, null, 2) + "\n");
    }
    writeFileSync(join(app, ".gitignore"), "node_modules/\ndist/\n");
    cpSync(join(here, overlay ? `task-${overlay}.md` : "task.md"), join(app, "task.md"));
    cpSync(join(here, `arm-${arm.toLowerCase()}.md`), join(app, "quickstart.md"));
    git("init", "-q");
    git("add", ".");
    git("-c", "user.name=Eval", "-c", "user.email=eval@example.invalid", "commit", "--no-gpg-sign", "-qm",
      "SpaceParts Overview and Detail\n\nCo-authored-by: Copilot App <223556219+Copilot@users.noreply.github.com>");
    install(app, arm, temp, run, measuredSdk);
    const snapshot = churn ? prepare(app, arm, run, git, result) : git("rev-parse", "HEAD");
    workspace = mkdtempSync(join(tmpdir(), "assignment-"));
    copySources(app, workspace);
    cpSync(join(app, "node_modules"), join(workspace, "node_modules"), {
      recursive: true, verbatimSymlinks: true,
      filter: path => ![".vite", ".vite-temp", ".cache"].includes(basename(path)),
    });
    result.assignment = await assign(workspace);
    if (result.assignment?.invalid) {
      result.errors.push(result.assignment.invalid);
      return result;
    }
    if (result.assignment?.incident) return result;
    result.invalid = false;
    result.pass = false;
    result.checks.driver = !result.assignment?.error;
    if (!result.checks.driver) result.errors.push(`driver: ${result.assignment.error}`);

    // Freeze a separate submission, including deletions, before any grading runs.
    for (const name of readdirSync(app)) {
      if (name !== ".git" && name !== "node_modules") rmSync(join(app, name), { recursive: true, force: true });
    }
    copySources(workspace, app);
    Object.assign(result, footprint(git, snapshot));
    result.locDelta = result.locAdded - result.locRemoved;
    result.interaction = footprint(git, snapshot, "src/*.ts", "src/*.tsx", "src/*.js", "src/*.jsx", "src/*.mjs",
      ":(icase)src/*.dax", ":(exclude)*.test.*", ":(exclude)*.spec.*");
    const patch = join(temp, "submission.diff");
    git("diff", "--cached", "--no-renames", `--output=${patch}`, snapshot);
    result.patch = readFileSync(patch, "utf8");
    if (!result.checks.driver) return result;
    const protectedChanges = git("diff", "--cached", "--no-renames", "--name-only", snapshot, "--",
      "package.json", "tsconfig*.json", "vite.config.*", "vitest.config.*", "*.test.*", "*.spec.*");
    result.checks.fixture = !protectedChanges;
    if (protectedChanges) {
      result.errors.push(`Modified protected tests or build checks: ${protectedChanges}`);
      return result;
    }

    const node = (bin, ...args) => run(process.execPath, [join("node_modules", bin), ...args]);
    check("typecheck", () => node("typescript/bin/tsc", "-b"));
    check("build", () => {
      node("vite/bin/vite.js", "build");
      if (arm === "B") {
        const assets = readdirSync(join(app, "dist"), { recursive: true }).filter(name => name.endsWith(".wasm"));
        const wasm = readFileSync(join(app, "node_modules/dax-interact/dist/dax_interact_wasm_bg.wasm"));
        if (assets.length !== 1 || !readFileSync(join(app, "dist", assets[0])).equals(wasm))
          throw new Error("Expected the packaged dax-interact WASM asset in the Vite build.");
      }
    });
    check("test", () => node("vitest/vitest.mjs", "run"));
    if (arm === "B") check("check", () => node("dax-interact/dist/cli.js", "check", "src/queries"));

    if (churn) {
      check("optimizedTemplate", () => checkTemplate(readFileSync(join(app, "src/queries/trend.dax"), "utf8")));
      result.repair = phase(app, arm, run, true);
      result.checks.holdout = result.repair.pass;
      for (const mode of ["filter", "highlight", "switch"]) {
        const scenario = result.repair[mode];
        result.errors.push(...scenario.errors.map(error => `${mode}: ${error}`));
        result.steps.push(...scenario.steps.map(step => ({ ...step, scenario: mode })));
      }
      result.pass = !result.errors.length;
      return result;
    }
    if (overlay) cpSync(join(here, "holdout", overlay, "cases.mjs"), join(app, "cases.mjs"));
    cpSync(join(here, "holdout", overlay, "scenario.tsx"), join(app, "holdout.test.tsx"));
    if (dryRun && !overlay) {
      cpSync(join(here, "holdout/manager.test.ts"), join(app, "manager.test.ts"));
      check("manager concurrency", () => node("vitest/vitest.mjs", "run", "manager.test.ts"));
    }
    check("scenario", () => node("vitest/vitest.mjs", "run", "holdout.test.tsx"));
    const capture = join(app, "capture.json");
    if (!existsSync(capture)) throw new Error("No interaction trace captured.");
    const steps = JSON.parse(readFileSync(capture, "utf8"));
    if (!steps.length) throw new Error("Empty interaction trace.");
    const { steps: trace, errors } = grade[task](steps, arm);
    result.steps = trace;
    result.checks.holdout = result.checks.scenario && errors.length === 0;
    result.errors.push(...errors);
    result.pass = result.errors.length === 0;
  } catch (error) {
    result.errors.push(error.message);
  } finally {
    if (workspace) rmSync(workspace, { recursive: true, force: true, maxRetries: 3 });
    rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
  }
  return result;
}
