import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { verify } from "./verify.mjs";

const read = name => JSON.parse(readFileSync(new URL(name, import.meta.url), "utf8"));
function sample() {
  const manifest = read("manifest.json");
  const artifact = read("synthetic.json");
  return { manifest, artifact, cases: manifest.cases, records: artifact.records,
    run: () => verify(manifest, artifact) };
}

test("reports observations independently, preserving unknown server time and measured zero", () => {
  const { run, records } = sample();
  records[0].serverDurationMs = 0;
  records[1].requestCount = 3;
  records.reverse();
  const { cases } = run();
  assert.equal(cases[0].serverDurationMs, 0);
  assert.deepEqual(cases[1], {
    id: "B/month/product-types", control: "positive", rowCount: 2, skipped: false,
    appliedStrategy: "singleQuery", requestCount: 3, clientTtqMs: 2, serverDurationMs: null,
  });
  assert.equal(cases[2].control, "intentionalEmpty");
  assert.equal(cases[2].rowCount, 0);
});

for (const [reason, change, message] of [
  ["wrong artifact", ({ artifact }) => artifact.artifactId = "other", /identity/],
  ["empty manifest", ({ cases }) => cases.length = 0, /nonempty case list/],
  ["duplicate expectation", ({ cases }) => cases.push(cases[0]), /manifest: duplicate/],
  ["duplicate replacing a case", ({ records }) => records[1] = records[0], /artifact: duplicate/],
  ["missing intentional empty", ({ records }) => records.pop(), /missing case/],
  ["unexpected record", ({ records }) => records.push({ id: "extra" }), /unexpected case/],
  ["skipped case", ({ records }) => records[2].skipped = true, /required case skipped/],
  ["missing check", ({ records }) => delete records[0].checks.complete, /complete must be true/],
  ["false check", ({ records }) => records[2].checks.querySucceeded = false, /querySucceeded must be true/],
  ["truthy check", ({ records }) => records[0].checks.complete = "true", /complete must be true/],
  ["empty checks policy", ({ cases }) => cases[1].requiredChecks = [], /missing required checks/],
  ["empty positive on both sides", ({ cases, records }) => cases[0].rows = records[0].rows = [], /nonempty positive/],
  ["nonempty subset", ({ records }) => records[2].rows.push({ Type: "Other", Sales: 0 }), /intentional empty/],
  ["missing baseline group", ({ records }) => records[1].rows.shift(), /row count/],
  ["blank as zero", ({ records }) => records[1].rows[0].HighlightedSales = 0, /measure mismatch/],
  ["omitted blank", ({ records }) => delete records[1].rows[0].HighlightedSales, /columns/],
  ["missing key", ({ records }) => delete records[0].rows[0]["Month Start"], /columns/],
  ["different second key", ({ records }) => records[0].rows[0]["Month Start"] = "2022-06-02", /row 1/],
  ["ordered permutation", ({ records }) => records[0].rows.reverse(), /row 1/],
  ["outside tolerance", ({ records }) => records[0].rows[0].Sales = 750.002, /row 1/],
  ["implicit tolerance", ({ cases }) => cases[0].measures.Sales = null, /policy/],
  ["fractional request count", ({ records }) => records[0].requestCount = 1.5, /metrics/],
  ["missing client time", ({ records }) => delete records[0].clientTtqMs, /metrics/],
  ["negative server time", ({ records }) => records[1].serverDurationMs = -1, /metrics/],
]) {
  test(`rejects ${reason}`, () => {
    const data = sample();
    change(data);
    assert.throws(data.run, message);
  });
}

test("swapping sales across groups fails despite equal counts, totals and keys", () => {
  const { records, run } = sample();
  const [a, b] = records[1].rows;
  [a.Sales, b.Sales] = [b.Sales, a.Sales];
  assert.throws(run, /measure mismatch/);
});

test("unordered comparison preserves typed keys and duplicate frequencies", () => {
  const { cases, records, run } = sample();
  const row = Type => ({ Type, Sales: 10, HighlightedSales: null });
  cases[1].rows = [row(1), row("1"), row(1)];
  records[1].rows = [row(1), row(1), row("1")];
  assert.equal(run().pass, true);
  records[1].rows[0] = row("1");
  assert.throws(run, /multiplicity/);
});

test("overlapping tolerances allow a one-to-one match but never reuse a row", () => {
  const { cases, records, run } = sample();
  const row = Sales => ({ Type: "Other", Sales, HighlightedSales: null });
  cases[1].measures.Sales = 1;
  cases[1].rows = [row(2), row(1)];
  records[1].rows = [row(1), row(3)];
  assert.equal(run().pass, true);
  records[1].rows[1] = row(4);
  assert.throws(run, /measure mismatch/);
});

test("entry point emits JSON and fails closed on incompatible input", () => {
  const cli = (...args) => spawnSync(process.execPath, ["verify.mjs", ...args],
    { cwd: import.meta.dirname, encoding: "utf8" });
  const success = cli();
  assert.equal(success.status, 0, success.stderr);
  assert.deepEqual(JSON.parse(success.stdout), sample().run());
  const failure = cli("manifest.json", "manifest.json");
  assert.equal(failure.status, 1);
  assert.equal(JSON.parse(failure.stderr).pass, false);
});
