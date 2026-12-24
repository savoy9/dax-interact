import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { baseline, cases } from "./cases.mjs";
import { gradeT2 } from "./grade.mjs";

const raw = id => readFileSync(new URL(`../../fixtures/spaceparts/src/queries/${id}.dax`, import.meta.url), "utf8");
const table = rows => ({ columns: [{ name: "Group" }, { name: "Sales" }], rows });

function dual() {
  return cases.map(({ name, account, type, subset }) => {
    const queries = [];
    const charts = {};
    for (const [id, rows] of Object.entries(baseline)) {
      const series = { all: table(structuredClone(rows)) };
      charts[id === "product-types" ? "types" : id] = series;
      queries.push(raw(id));
      if (!subset?.[id]) continue;
      const field = account ? "'Customers'[Key Account Name]" : "'Product Type'[Type]";
      queries.push(raw(id).replace('"Sales"', `TREATAS({"${account ?? type}"}, ${field}), "Sales"`));
      series.highlighted = table(rows.map(([group]) => [group, subset[id][group] ?? 0]));
    }
    return { name, queries, charts, clientTtqMs: queries.map(() => 1) };
  });
}

test("zero and blank preserve absent groups, including the active empty Trend", () => {
  const trace = dual();
  trace[2].charts.types.highlighted.rows[0][1] = null;
  const { steps, errors } = gradeT2(trace, "A");
  assert.deepEqual(errors, []);
  assert.deepEqual(steps[2].queryRoles, ["baseline", "baseline", "highlight", "baseline", "highlight"]);
  assert.equal(steps[4].fanOut.trend.requestCount, 2);
  assert.equal(steps[5].fanOut.trend.requestCount, 1);
  assert.match(gradeT2(trace, "B").errors.join("\n"), /expected singleQuery, got baseline\+highlight/);
});

test("reject dropped groups, positional alignment, mutated baselines and stale overlays", () => {
  for (const corrupt of [
    steps => steps[2].charts.types.highlighted.rows.shift(),
    steps => steps[1].charts.types.highlighted.rows.reverse(),
    steps => { steps[3].charts.accounts.all.rows[0][1] = 0; },
    steps => { steps[1].charts.types.highlighted.rows[0][1] = 220; },
    steps => { delete steps[4].charts.trend.highlighted; },
    steps => { steps[5].charts.accounts.highlighted = steps[4].charts.accounts.highlighted; },
    steps => { steps[1].charts.trend.highlighted.columns.pop(); },
  ]) {
    const trace = dual();
    corrupt(trace);
    assert.notDeepEqual(gradeT2(trace, "A").errors, []);
  }
});

test("reject cross-filtering, stale DAX on switch, duplicate clear requests and truncated traces", () => {
  const trace = dual();
  trace[1].queries.splice(1, 1);
  trace[2].queries[4] = trace[1].queries[3];
  trace[5].queries.push(raw("trend"));
  trace.pop();
  const { steps, errors } = gradeT2(trace, "A");
  assert.match(errors.join("\n"), /account: product-types expected dualQuery, got highlight/);
  assert.match(errors.join("\n"), /switch account: unexpected query/);
  assert.match(errors.join("\n"), /clear product: trend expected baseline/);
  assert.match(errors.join("\n"), /Incomplete/);
  assert.equal(steps[5].count, 4);
  assert.equal(steps[5].fanOut.trend.requestCount, 2);
  assert.equal(steps[2].queryRoles[4], null);
  assert.equal(steps[2].queries[4], trace[2].queries[4]);
});
