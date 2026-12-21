import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { normalizeHighlightResult } from "dax-interact";

const month = { name: "Month", type: "date" }, id = { name: "ID", hidden: true };
const label = { name: "Product" }, sales = { name: "Sales", format: "$#,0" }, units = { name: "Units" };
const baseline = {
  columns: [month, label, id, sales, units], caption: "Monthly sales",
  rows: [["Jan", "Bolt", 2, 20, 4], ["Jan", "Bolt", 1, 30, 5], ["Feb", "Bolt", 1, 40, 6]],
};
const paired = {
  ...baseline, columns: [month, label, id, sales, { name: "__hl_Sales" }, units, { name: "[__hl_Units]" }],
  rows: [["Jan", "Bolt", 2, 20, null, 4, null], ["Jan", "Bolt", 1, 30, 0, 5, null], ["Feb", "Bolt", 1, 40, null, 6, null]],
};
const subset = {
  columns: [units, id, month, { name: "Amount" }],
  rows: [[null, 1, "Feb", null], [null, 1, "Jan", 0]],
};
const options = {
  groupingKeys: ["Month", "ID"],
  measures: [{ name: "Sales", highlight: "Amount" }, { name: "Units", paired: "[__hl_Units]", missing: 0 }],
};
const single = { appliedStrategy: { highlightMode: "singleQuery" }, table: paired, pairedPresence: [false, true, true] };
const dual = { appliedStrategy: { highlightMode: "dualQuery" }, table: baseline, highlightTable: subset };
const cached = { appliedStrategy: { highlightMode: "highlightOnly" }, table: subset,
  cachedBaseline: { id: "page-1", table: baseline }, expectedBaselineId: "page-1" };
const normalize = input => normalizeHighlightResult({ ...options, ...input });

test("TypeScript consumers retain prepared-query and visual table contracts", () => {
  execFileSync(process.execPath, [fileURLToPath(import.meta.resolve("typescript/bin/tsc")),
    "--noEmit", "--strict", "--skipLibCheck", "--module", "NodeNext",
    fileURLToPath(new URL("./highlights.types.ts", import.meta.url)),
    fileURLToPath(new URL("./prepared.types.ts", import.meta.url))], { stdio: "inherit" });
});

test("singleQuery keeps declared __hl_ keys and measures but removes their paired projections", () => {
  const columns = [{ name: "__hl_ID" }, { name: "__hl_Sales" }];
  const input = {
    appliedStrategy: { highlightMode: "singleQuery" },
    table: { columns: [...columns, { name: "__hl___hl_Sales" }], rows: [[1, 30, 5]] },
    groupingKeys: ["__hl_ID"], measures: [{ name: "__hl_Sales" }],
  };
  assert.deepEqual(normalizeHighlightResult(input), {
    all: { columns, rows: [[1, 30]] }, highlighted: { columns, rows: [[1, 5]] }, matched: [true],
  });
});

test("singleQuery defaults the paired prefix inside connector brackets", () => {
  const result = normalizeHighlightResult({
    appliedStrategy: { highlightMode: "singleQuery" },
    table: { columns: [{ name: "[Sales]" }, { name: "[__hl_Sales]" }], rows: [[30, 5]] },
    groupingKeys: [], measures: [{ name: "[Sales]" }],
  });
  assert.deepEqual(result.highlighted, { columns: [{ name: "[Sales]" }], rows: [[5]] });
});

test("all strategies preserve baseline identity, order and metadata; only absent groups use replacements", () => {
  const before = structuredClone([single, dual, cached]);
  for (const missing of [null, 0]) {
    for (const input of [single, dual, cached]) {
      const result = normalize({ ...input, measures: [{ ...options.measures[0], missing }, options.measures[1]] });
      assert.deepEqual(result, {
        all: baseline, matched: [false, true, true],
        highlighted: { ...baseline, rows: [
          ["Jan", "Bolt", 2, missing, 0], ["Jan", "Bolt", 1, 0, null], ["Feb", "Bolt", 1, null, null],
        ] },
      });
    }
  }
  assert.deepEqual([single, dual, cached], before);
});

test("a cleared highlight, empty subset and paired BLANKs have different membership", () => {
  assert.deepEqual(normalize({ appliedStrategy: {}, table: baseline }), { all: baseline, highlighted: baseline, matched: null });
  const empty = normalize({ ...dual, highlightTable: { ...subset, rows: [] } });
  assert.deepEqual(empty.matched, [false, false, false]);
  assert.deepEqual(empty.highlighted.rows, baseline.rows.map(row => [...row.slice(0, 3), null, 0]));
  assert.deepEqual(normalize({ ...cached, table: { ...subset, rows: [] } }), empty);
  const emptyPairs = paired.rows.map(row => row.map((v, i) => i === 4 || i === 6 ? null : v));
  assert.deepEqual(normalize({ ...single, table: { ...paired, rows: emptyPairs }, pairedPresence: [false, false, false] }), empty);
  const blanks = normalize({ ...single, pairedPresence: undefined });
  assert.deepEqual(blanks.matched, [true, true, true]);
  assert.deepEqual(blanks.highlighted.rows[0].slice(3), [null, null]);
  const kpi = { columns: [sales], rows: [[20]] };
  const result = normalize({ ...dual, table: kpi, highlightTable: { ...kpi, rows: [[0]] },
    groupingKeys: [], measures: [{ name: "Sales" }] });
  assert.deepEqual(result.highlighted.rows, [[0]]);
});

test("typed tuples avoid delimiter and scalar collisions and never add subset-only groups", () => {
  const keys = [["a|b", "c"], ["a", "b|c"], [null, 1], [null, "1"], [false, 1], ["false", 1]];
  const table = { columns: [month, id, sales], rows: keys.map(key => [...key, 50]) };
  const rows = keys.map((key, i) => [...key, i]);
  const result = normalize({ ...dual, table, measures: [{ name: "Sales" }],
    highlightTable: { ...table, rows: [["extra", 1, 70], ...rows.toReversed()] } });
  assert.deepEqual(result.highlighted, { ...table, rows });
});

test("rejects stale or unidentified baselines, unresolved modes and missing results", () => {
  for (const overrides of [{ cachedBaseline: undefined }, { expectedBaselineId: undefined },
    { expectedBaselineId: "page-2" }, { cachedBaseline: { table: baseline } },
    { expectedBaselineId: "", cachedBaseline: { id: "", table: baseline } }])
    assert.throws(() => normalize({ ...cached, ...overrides }), /matching.*expectedBaselineId/);
  assert.throws(() => normalize({ ...dual, appliedStrategy: { highlightMode: "auto" } }), /applied highlight strategy/);
  assert.throws(() => normalize({ ...dual, highlightTable: undefined }), /dualQuery requires/);
  assert.throws(() => normalize({ ...cached, table: undefined }), /result table/);
  assert.throws(() => normalize({ ...single, pairedPresence: [false] }), /one boolean/);
  assert.throws(() => normalize({ ...single, pairedPresence: [false, 1, true] }), /boolean.*row 1/);
});

test("rejects duplicate keys, missing or ambiguous columns and malformed rows before alignment", () => {
  assert.throws(() => normalize({ ...dual, groupingKeys: ["Month"] }), /Duplicate baseline grouping key/);
  assert.throws(() => normalize({ ...dual, highlightTable: { ...subset, rows: [...subset.rows, subset.rows[0]] } }),
    /Duplicate highlight grouping key/);
  assert.throws(() => normalize({ ...dual, groupingKeys: ["Month", "Key"] }), /Missing baseline column: Key/);
  assert.throws(() => normalize({ ...dual, highlightTable: { columns: [month, id, units], rows: [] } }),
    /Missing highlight column: Amount/);
  assert.throws(() => normalize({ ...dual, table: { columns: [id, id], rows: [] } }), /Ambiguous baseline column: ID/);
  assert.throws(() => normalize({ ...single, measures: [{ name: "Sales" }] }), /Unmapped paired column.*__hl_Units/);
  assert.throws(() => normalize({ ...single, measures: [{ name: "Sales", paired: "Sales" }] }), /Ambiguous mapping/);
  assert.throws(() => normalize({ ...dual, measures: [{ name: "Sales", missing: -1 }] }), /null or 0/);
  for (const [row, error] of [[[1], /4 cells/], [[1, NaN, "Jan", 2], /scalar key/],
    [[1, {}, "Jan", 2], /scalar key/], [[undefined, 1, "Jan", 2], /finite number or null/]])
    assert.throws(() => normalize({ ...dual, highlightTable: { ...subset, rows: [row] } }), error);
});
