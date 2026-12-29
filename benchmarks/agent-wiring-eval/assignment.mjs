import { fork } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";

export const baselineMs = 45 * 60_000;
export const counters = ["turns", "toolCalls", "inputTokens", "outputTokens", "developmentQueries"];

// A trusted launcher, not the model, owns the isolated context and cumulative metering.
export async function assign(driver, workspace, conditions, launch = fork) {
  const home = mkdtempSync(join(tmpdir(), "assignment-home-"));
  try {
    return await execute(driver, workspace, conditions, launch, home);
  } finally {
    rmSync(home, { recursive: true, force: true, maxRetries: 3 });
  }
}

function execute(driver, workspace, conditions, launch, home) {
  const started = performance.now();
  const { budgetMs } = conditions;
  const context = randomUUID();
  const child = launch(driver, [], {
    cwd: workspace, execArgv: [], stdio: ["ignore", "ignore", "pipe", "ipc"],
    env: { PATH: join(workspace, "node_modules/.bin") + delimiter + process.env.PATH,
      HOME: home, USERPROFILE: home, TMPDIR: home, TEMP: home, TMP: home,
      SystemRoot: process.env.SystemRoot, ComSpec: process.env.ComSpec },
  });
  return new Promise(resolve => {
    let usage = null, stderr = "", failure, incident, timedOut = false;
    const expire = () => {
      timedOut = true;
      child.kill("SIGKILL");
      child.stderr.destroy();
    };
    const timer = setTimeout(expire, Math.max(0, budgetMs - (performance.now() - started)));
    child.stderr.setEncoding("utf8").on("data", chunk => { stderr = (stderr + chunk).slice(-4096); });
    child.on("error", error => { failure = error.message; });
    child.on("message", message => {
      if (timedOut || performance.now() - started >= budgetMs) return;
      const update = message?.usage;
      if (update) {
        if (!counters.every(key => Number.isSafeInteger(update[key]) && update[key] >= (usage?.[key] ?? 0))
            || !(update.costUsd == null && usage?.costUsd == null
              || Number.isFinite(update.costUsd) && update.costUsd >= (usage?.costUsd ?? 0))) {
          failure = "Invalid cumulative driver telemetry";
        } else {
          usage = Object.fromEntries([...counters, "costUsd"].map(key => [key, update[key] ?? null]));
        }
      }
      if (message?.status === "infrastructure" && typeof message.evidence === "string" && message.evidence.trim())
        incident = message.evidence;
    });
    child.once("close", (code, signal) => {
      clearTimeout(timer);
      const wallMs = Math.round(performance.now() - started);
      const telemetry = { context, usage, wallMs };
      if (timedOut || wallMs >= budgetMs)
        return resolve({ ...telemetry, timeout: true, error: "Agent exhausted assignment clock" });
      if (!failure && code === 75 && incident)
        return resolve({ ...telemetry, incident: { evidence: incident, stderr } });
      if (failure) return resolve({ ...telemetry, invalid: failure });
      if (code !== 0) return resolve({ ...telemetry, error: `Driver exited ${signal ?? code}: ${stderr}` });
      if (!usage) return resolve({ ...telemetry, invalid: "Missing driver telemetry" });
      resolve(telemetry);
    });
    child.send({ ...conditions, context, deadline: Date.now() + budgetMs - Math.ceil(performance.now() - started) });
  });
}
