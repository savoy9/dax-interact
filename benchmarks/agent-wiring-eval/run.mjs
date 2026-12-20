import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { wire } from "./holdout/dry-run.mjs";
import { grade } from "./holdout/grade.mjs";

const { values } = parseArgs({ options: {
  "dry-run": { type: "boolean" }, driver: { type: "string" }, out: { type: "string" },
} });
if (Boolean(values["dry-run"]) === Boolean(values.driver))
  throw new Error("Specify exactly one of --dry-run or --driver <node-script>.");
const here = import.meta.dirname;
const repo = resolve(here, "../..");
const sdk = join(repo, "packages/dax-interact");
const cli = join(repo, "src/DaxInteract.Cli/bin/Release/net9.0");
const output = resolve(values.out ?? join(here, "scorecard"));

function trial(arm) {
  const temp = mkdtempSync(join(tmpdir(), "spaceparts-"));
  const seed = join(temp, "seed");
  const app = join(temp, "app");
  const result = { arm, pass: false, checks: {}, daxFilesModified: null, steps: [], errors: [] };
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
    writeFileSync(join(seed, ".gitignore"), "node_modules/\ndist/\npublic/dax/\n");
    const init = (...args) => run("git", args, { cwd: seed, stdio: "pipe" });
    init("init", "-q");
    init("add", ".");
    init("-c", "user.name=Eval", "-c", "user.email=eval@example.invalid", "commit", "--no-gpg-sign", "-qm",
      "SpaceParts Overview\n\nCo-authored-by: Copilot App <223556219+Copilot@users.noreply.github.com>");
    init("worktree", "add", "-q", "--detach", app, "HEAD");
    const base = git("rev-parse", "HEAD");
    cpSync(join(here, "task.md"), join(app, "task.md"));
    cpSync(join(here, `arm-${arm.toLowerCase()}.md`), join(app, "quickstart.md"));
    const install = ["install", "--legacy-peer-deps", "--no-package-lock", "--no-audit", "--no-fund", "--prefer-offline"];
    if (process.platform === "win32") run("cmd.exe", ["/d", "/c", "npm", ...install]);
    else run("npm", install);
    const env = { ...process.env };
    if (arm === "B") {
      const pkg = join(app, "node_modules/dax-interact");
      mkdirSync(pkg, { recursive: true });
      cpSync(join(sdk, "package.json"), join(pkg, "package.json"));
      cpSync(join(sdk, "dist"), join(pkg, "dist"), { recursive: true });
      cpSync(join(sdk, "dist/_framework"), join(app, "public/dax/_framework"), { recursive: true });
      cpSync(cli, join(temp, "cli"), { recursive: true });
      env.PATH = join(temp, "cli") + delimiter + process.env.PATH;
    }

    check("driver", () => {
      if (values.driver) run(process.execPath, [resolve(values.driver), arm], { env });
      else wire(app, arm);
    });
    git("add", "-A", "--", "*.dax");
    result.daxFilesModified = git("diff", "--cached", "--no-renames", "--name-only", "-z", base, "--", "*.dax")
      .split("\0").filter(Boolean).length;

    const node = (bin, ...args) => run(process.execPath, [join("node_modules", bin), ...args]);
    check("typecheck", () => node("typescript/bin/tsc", "-b"));
    check("build", () => {
      node("vite/bin/vite.js", "build");
      if (arm === "B" && !existsSync(join(app, "dist/dax/_framework/dotnet.js")))
        throw new Error("Missing published dotnet.js");
    });
    check("test", () => node("vitest/vitest.mjs", "run"));
    if (arm === "B") check("check", () => run("dotnet", [join(temp, "cli/dax-interact.dll"), "check", "src/queries"]));

    cpSync(join(here, "holdout/scenario.tsx"), join(app, "holdout.test.tsx"));
    if (values["dry-run"]) {
      cpSync(join(here, "holdout/manager.test.ts"), join(app, "manager.test.ts"));
      check("manager concurrency", () => node("vitest/vitest.mjs", "run", "manager.test.ts"));
    }
    check("scenario", () => node("vitest/vitest.mjs", "run", "holdout.test.tsx"));
    const capture = join(app, "capture.json");
    if (!existsSync(capture)) throw new Error("No interaction trace captured.");
    const steps = JSON.parse(readFileSync(capture, "utf8"));
    if (!steps.length) throw new Error("Empty interaction trace.");
    result.steps = steps.map(step => ({ ...step, count: step.queries.length }));
    const errors = grade(steps);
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
const markdown = [
  `# SpaceParts T1 (${mode})`, "",
  "| Arm | Result | .dax files changed | Requests by step |",
  "| --- | --- | ---: | --- |",
  ...trials.map(t => `| ${t.arm} | ${t.pass ? "PASS" : "FAIL"} | ${t.daxFilesModified ?? "n/a"} | ${
    t.steps.map(s => `${s.name}: ${s.count}`).join(", ") || "not captured"} |`),
  "", ...trials.flatMap(t => t.errors.map(message => `- ${t.arm}: ${message}`)), "",
].join("\n");
mkdirSync(output, { recursive: true });
writeFileSync(join(output, "scorecard.json"), JSON.stringify({ mode, trials }, null, 2) + "\n");
writeFileSync(join(output, "scorecard.md"), markdown);
console.log(markdown);
if (trials.some(t => !t.pass)) process.exitCode = 1;
