import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { wire, wireBaseline } from "./holdout/dry-run.mjs";
import { gradeTrace } from "./holdout/grade.mjs";
import { gradeT2 } from "./holdout/t2/grade.mjs";
import { checkTemplate } from "./holdout/t3/grade.mjs";
import { footprint, phase, prepare, scorecard } from "./holdout/t3/trial.mjs";
import { gradeT4 } from "./holdout/t4/grade.mjs";

const { values } = parseArgs({ options: {
  "dry-run": { type: "boolean" }, driver: { type: "string" }, out: { type: "string" },
  task: { type: "string", default: "T1" },
} });
const grade = { T1: gradeTrace, T2: gradeT2, T4: gradeT4 };
const churn = values.task === "T3";
if (!churn && !Object.hasOwn(grade, values.task)) throw new Error("Expected --task T1, T2, T3 or T4.");
const overlay = values.task === "T1" ? "" : values.task.toLowerCase();
if (Boolean(values["dry-run"]) === Boolean(values.driver))
  throw new Error("Specify exactly one of --dry-run or --driver <node-script>.");
const here = import.meta.dirname;
const repo = resolve(here, "../..");
const sdk = join(repo, "packages/dax-interact");
const output = resolve(values.out ?? join(here, "scorecard"));

function trial(arm) {
  const temp = mkdtempSync(join(tmpdir(), "spaceparts-"));
  const seed = join(temp, "seed");
  const app = join(temp, "app");
  const result = { arm, pass: false, checks: {}, daxFilesModified: null, steps: [], errors: [] };
  if (churn) Object.assign(result, { invalid: true, pass: null });
  const run = (command, args, options = {}) =>
    execFileSync(command, args, { cwd: app, stdio: "inherit", ...options });
  const git = (...args) => run("git", args, { stdio: "pipe", encoding: "utf8" }).trim();
  const check = (name, action) => {
    try {
      action();
      result.checks[name] = true;
    } catch (error) {
      result.checks[name] = false;
      result.errors.push(`${name}: ${error.message}`);
    }
  };
  try {
    // A separate history keeps the grader, other arm and reference code out of git show.
    for (const file of ["package.json", "tsconfig.json", "index.html", "LICENSE", "src"])
      cpSync(join(here, "fixtures/spaceparts", file), join(seed, file), { recursive: true });
    if (churn) wireBaseline(seed, arm);
    if (overlay) cpSync(join(here, "fixtures", overlay), join(seed, "src"), { recursive: true });
    if (values.task === "T2" || churn) {
      const schema = JSON.parse(readFileSync(join(repo, "crates/dax-interact-core/tests/fixtures/schema.json"), "utf8"));
      for (const name of ["Budget EUR", "Budget attainment", "Budget gap EUR"])
        schema.measures.push({ table: "Invoices", name });
      if (churn) {
        schema.tables.push({ name: "Date" });
        schema.columns.push({ table: "Date", name: "Year Month", dataType: "String" },
          { table: "Date", name: "Date", dataType: "DateTime", isKey: true });
        schema.relationships.push({ fromTable: "Invoices", fromColumn: "Billing Date", toTable: "Date", toColumn: "Date" });
      }
      writeFileSync(join(seed, "src/schema.json"), JSON.stringify(schema, null, 2) + "\n");
    }
    writeFileSync(join(seed, ".gitignore"), "node_modules/\ndist/\n");
    function copyPrompt(dir) {
      cpSync(join(here, overlay ? `task-${overlay}.md` : "task.md"), join(dir, "task.md"));
      cpSync(join(here, `arm-${arm.toLowerCase()}.md`), join(dir, "quickstart.md"));
    }
    if (churn) copyPrompt(seed);
    const init = (...args) => run("git", args, { cwd: seed, stdio: "pipe" });
    init("init", "-q");
    init("add", ".");
    init("-c", "user.name=Eval", "-c", "user.email=eval@example.invalid", "commit", "--no-gpg-sign", "-qm",
      "SpaceParts Overview and Detail\n\nCo-authored-by: Copilot App <223556219+Copilot@users.noreply.github.com>");
    init("worktree", "add", "-q", "--detach", app, "HEAD");
    const base = git("rev-parse", "HEAD");
    if (!churn) copyPrompt(app);
    const install = ["install", "--legacy-peer-deps", "--no-package-lock", "--no-audit", "--no-fund", "--prefer-offline"];
    const npm = (args, options) => process.platform === "win32"
      ? run("cmd.exe", ["/d", "/c", "npm", ...args], options)
      : run("npm", args, options);
    const env = { ...process.env };
    if (arm === "B") {
      const tarball = npm(["pack", "--silent", "--pack-destination", temp],
        { cwd: sdk, stdio: "pipe", encoding: "utf8" }).trim();
      install.push("--no-save", `../${tarball}`);
      env.PATH = join(app, "node_modules/.bin") + delimiter + process.env.PATH;
    }
    npm(install);

    const snapshot = churn ? prepare(app, arm, run, git, result) : base;
    if (churn) Object.assign(result, { invalid: false, pass: false });
    check("driver", () => {
      if (values.driver) run(process.execPath, [resolve(values.driver), arm], { env });
      else wire(app, arm, values.task);
    });
    if (churn) Object.assign(result, footprint(git, snapshot));
    else {
      git("add", "-A", "--", "*.dax");
      result.daxFilesModified = git("diff", "--cached", "--no-renames", "--name-only", "-z", base, "--", "*.dax")
        .split("\0").filter(Boolean).length;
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
      result.repair.pass = result.pass;
      return result;
    }
    if (overlay) cpSync(join(here, "holdout", overlay, "cases.mjs"), join(app, "cases.mjs"));
    cpSync(join(here, "holdout", overlay, "scenario.tsx"), join(app, "holdout.test.tsx"));
    if (values["dry-run"] && !overlay) {
      cpSync(join(here, "holdout/manager.test.ts"), join(app, "manager.test.ts"));
      check("manager concurrency", () => node("vitest/vitest.mjs", "run", "manager.test.ts"));
    }
    check("scenario", () => node("vitest/vitest.mjs", "run", "holdout.test.tsx"));
    const capture = join(app, "capture.json");
    if (!existsSync(capture)) throw new Error("No interaction trace captured.");
    const steps = JSON.parse(readFileSync(capture, "utf8"));
    if (!steps.length) throw new Error("Empty interaction trace.");
    const { steps: trace, errors } = grade[values.task](steps, arm);
    result.steps = trace;
    result.checks.holdout = result.checks.scenario && errors.length === 0;
    result.errors.push(...errors);
    result.pass = result.errors.length === 0;
  } catch (error) {
    result.errors.push(error.message);
  } finally {
    rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
  }
  return result;
}

const mode = values.driver ? "driver" : "dry-run";
const trials = ["A", "B"].map(trial);
const comparison = values.task === "T2" ? [
  "", "Requests by target (A / B)", "",
  "| Step | Key Accounts | Product Types | Trend | Total |",
  "| --- | ---: | ---: | ---: | ---: |",
  ...Array.from(new Set(trials.flatMap(t => t.steps.map(s => s.name))), name => {
    const steps = trials.map(t => t.steps.find(s => s.name === name));
    const counts = ["accounts", "product-types", "trend", "total"].map(id =>
      steps.map(s => (id === "total" ? s?.count : s?.fanOut[id].requestCount) ?? "-").join(" / "));
    return `| ${name} | ${counts.join(" | ")} |`;
  }),
] : [];
const summary = churn ? scorecard(trials) : [
  "| Arm | Result | .dax files changed | Requests by step |",
  "| --- | --- | ---: | --- |",
  ...trials.map(t => `| ${t.arm} | ${t.pass ? "PASS" : "FAIL"} | ${t.daxFilesModified ?? "n/a"} | ${
    t.steps.map(s => `${s.name}: ${s.count}`).join(", ") || "not captured"} |`),
];
const markdown = [
  `# SpaceParts ${values.task} (${mode})`, "", ...summary,
  ...comparison, "", ...trials.flatMap(t => t.errors.map(message => `- ${t.arm}: ${message}`)), "",
].join("\n");
mkdirSync(output, { recursive: true });
writeFileSync(join(output, "scorecard.json"), JSON.stringify({ mode, task: values.task, trials }, null, 2) + "\n");
writeFileSync(join(output, "scorecard.md"), markdown);
console.log(markdown);
if (trials.some(t => !t.pass)) process.exitCode = 1;
