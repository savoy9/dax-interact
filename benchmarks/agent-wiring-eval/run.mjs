import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { delimiter, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { baselineMs } from "./assignment.mjs";
import { wire } from "./holdout/dry-run.mjs";
import { scorecard } from "./holdout/t3/trial.mjs";
import { trial } from "./trial.mjs";

const { values } = parseArgs({ options: {
  "dry-run": { type: "boolean" }, driver: { type: "string" }, out: { type: "string" },
  task: { type: "string", default: "T1" },
} });
if (Boolean(values["dry-run"]) === Boolean(values.driver))
  throw new Error("Specify exactly one of --dry-run or --driver <node-script>.");
const output = resolve(values.out ?? join(import.meta.dirname, "scorecard"));
const churn = values.task === "T3";
const mode = values.driver ? "driver" : "dry-run";
const trials = [];
for (const arm of ["A", "B"]) {
  const result = await trial({ arm, task: values.task, dryRun: values["dry-run"], assign(app) {
    if (!values.driver) return wire(app, arm, values.task);
    const env = { ...process.env, PATH: join(app, "node_modules/.bin") + delimiter + process.env.PATH };
    try {
      execFileSync(process.execPath, [resolve(values.driver), arm], {
        cwd: app, stdio: "inherit", env, timeout: baselineMs, killSignal: "SIGKILL",
      });
    } catch (error) {
      return { error: error.message };
    }
  } });
  delete result.patch;
  trials.push(result);
}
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
  ...trials.map(t => `| ${t.arm} | ${t.invalid ? "INVALID" : t.pass ? "PASS" : "FAIL"} | ${t.daxFilesModified ?? "n/a"} | ${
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
