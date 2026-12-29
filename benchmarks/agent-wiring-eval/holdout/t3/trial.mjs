import { copyFileSync, existsSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { gradeMode, trendRows, validateFixtures } from "./grade.mjs";

export const replacement = new URL("../../../../crates/dax-interact-core/tests/fixtures/04-round-2.dax", import.meta.url);

export function footprint(git, snapshot, ...paths) {
  git("add", "-Af", "--", ".", ":(exclude)node_modules");
  const records = git("diff", "--cached", "--no-renames", "--numstat", "-z", snapshot, "--", ...paths).split("\0").filter(Boolean);
  let added = 0, removed = 0, daxFilesModified = 0;
  for (const record of records) {
    const [plus, minus] = record.split("\t");
    if (plus !== "-") added += Number(plus);
    if (minus !== "-") removed += Number(minus);
    if (/\.dax$/i.test(record)) daxFilesModified++;
  }
  return { filesModified: records.length, daxFilesModified, locAdded: added, locRemoved: removed, locDiff: added + removed };
}

function scenario(app, arm, run, mode, optimized) {
  const test = join(app, "holdout.test.tsx");
  const cases = join(app, "cases.mjs");
  const capture = join(app, "capture.json");
  const errors = [];
  let steps = [];
  try {
    rmSync(capture, { force: true });
    copyFileSync(new URL(mode === "filter" ? "../scenario.tsx" : "../t2/scenario.tsx", import.meta.url), test);
    if (mode !== "filter") copyFileSync(new URL("../t2/cases.mjs", import.meta.url), cases);
    try {
      run(process.execPath, ["node_modules/vitest/vitest.mjs", "run", "--no-cache", "holdout.test.tsx"],
        { env: { ...process.env, SPACEPARTS_T3: JSON.stringify({ mode, trendRows }) }, stdio: "pipe", encoding: "utf8" });
    } catch (error) {
      errors.push(error.stderr?.trim().slice(0, 800) || error.message);
    }
    if (!existsSync(capture)) errors.push("No interaction trace captured.");
    else {
      steps = JSON.parse(readFileSync(capture, "utf8"));
      const result = gradeMode(mode, steps, arm, optimized);
      steps = result.steps;
      errors.push(...result.errors);
    }
  } finally {
    for (const file of [test, cases, capture]) rmSync(file, { force: true });
  }
  return { pass: !errors.length, errors, steps };
}

export function phase(app, arm, run, optimized) {
  const modes = Object.fromEntries(["filter", "highlight", "switch"].map(mode =>
    [mode, scenario(app, arm, run, mode, optimized)]));
  return { pass: Object.values(modes).every(result => result.pass), ...modes };
}

export function prepare(app, arm, run, git, result) {
  validateFixtures(readFileSync(replacement, "utf8"));
  result.baseline = phase(app, arm, run, false);
  if (!result.baseline.pass) throw new Error("Invalid pre-wired baseline. See baseline mode errors.");
  if (git("status", "--porcelain")) throw new Error("Pre-wired baseline is not clean.");
  copyFileSync(replacement, join(app, "src/queries/trend.dax"));
  git("add", "src/queries/trend.dax");
  git("-c", "user.name=Eval", "-c", "user.email=eval@example.invalid", "commit", "--no-gpg-sign", "-qm",
    "Markerless Round-2 Trend\n\nCo-authored-by: Copilot App <223556219+Copilot@users.noreply.github.com>");
  const snapshot = git("rev-parse", "HEAD");
  result.untouched = phase(app, arm, run, true);
  if (git("status", "--porcelain")) throw new Error("Untouched scenario changed the post-swap snapshot.");
  return snapshot;
}

export function scorecard(trials) {
  const status = result => result ? result.pass ? "PASS" : "FAIL" : "-";
  return [
    "| Arm | Phase | Filter | Highlight | Switch |",
    "| --- | --- | --- | --- | --- |",
    ...trials.flatMap(t => ["baseline", "untouched", "repair"].map(phase =>
      `| ${t.arm} | ${phase} | ${["filter", "highlight", "switch"].map(mode => status(t[phase]?.[mode])).join(" | ")} |`)),
    "", "Agent edits from the post-swap snapshot", "",
    "| Arm | Result | Files | .dax files | LOC added | LOC removed | Total LOC diff |",
    "| --- | --- | ---: | ---: | ---: | ---: | ---: |",
    ...trials.map(t => `| ${t.arm} | ${t.invalid ? "INVALID" : status(t)} | ${
      [t.filesModified, t.daxFilesModified, t.locAdded, t.locRemoved, t.locDiff].map(n => n ?? "-").join(" | ")} |`),
  ];
}
