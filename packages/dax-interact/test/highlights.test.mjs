import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { DaxClient, normalizeHighlightResult } from "dax-interact";
import { highlightEvidence } from "dax-interact/verification/highlights";
import { read, request, schema } from "./fixtures.mjs";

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

test("unpacked packet pairs apply only to their target; padding is not membership evidence", async t => {
  const client = new DaxClient({ schema: {
    tables: [{ name: "Sales" }, { name: "Geo" }, { name: "Dates" }],
    measures: [{ table: "Sales", name: "Amount" }], relationships: [],
    columns: [{ table: "Sales", name: "Channel" }, { table: "Geo", name: "Country" }, { table: "Dates", name: "Month" }],
  } });
  t.after(() => client.dispose());
  const plan = await client.prepare({ dax: read("countries.dax.txt"),
    targets: { body: [{ tableVar: "Ranked" }], heading: [{ discriminators: { __part: 0 } }] } });
  const highlightOutputs = [{ name: "Value" }];
  const result = await plan.rewrite({ targets: { body: {
    highlights: [{ kind: "set", column: { table: "Sales", column: "Channel" }, values: ["Web"] }], highlightOutputs,
  } } });
  assert.equal(result.appliedStrategy.highlightMode, "singleQuery", JSON.stringify(result));
  const { appliedStrategy, addedOutputColumns } = result;
  assert.deepEqual(addedOutputColumns, [{ name: "__hl_Value", ordinal: 6, role: "highlight",
    baseline: { name: "Value", ordinal: 3 }, targetIds: ["body"] }]);
  const base = { analysis: plan.analysis, appliedStrategy, addedOutputColumns, connectorMapping: "ordinal" };
  const columns = [...plan.analysis.outputColumns, ...addedOutputColumns];
  const table = { columns, rows: [["map", 1, "A", 10, null, null, 0], ["map", 1, "B", 9, null, null, null]] };
  const body = { ...base, table, targetId: "body", groupingKeys: [{ name: "Name" }], highlightOutputs: [{ name: "Value", missing: 0 }] };
  const unknown = normalizeHighlightResult(body);
  assert.deepEqual(unknown.matched, [null, null]);
  assert.deepEqual(unknown.highlighted.rows.map(row => row[3]), [0, null]);
  const known = normalizeHighlightResult({ ...body, pairedPresence: [true, false] });
  assert.deepEqual(known.highlighted.rows.map(row => row[3]), [0, 0]);
  assert.deepEqual(known.matched, [true, false]);
  const header = ["map", 0, null, null, "Countries", 2];
  const untouched = normalizeHighlightResult({ ...base, table: { columns, rows: [[...header, null]] },
    targetId: "heading", groupingKeys: [] });
  assert.equal(untouched.matched, null);
  assert.deepEqual(untouched.highlighted.rows, [header]);
  assert.deepEqual(untouched.all.columns, plan.analysis.outputColumns);
  assert.throws(() => normalizeHighlightResult({ ...body, targetId: undefined }), /targetId/);
  assert.throws(() => normalizeHighlightResult({ ...body, targetId: "heading" }), /selected highlight pairs/);
});

test("an explicitly inactive header keeps its count even when the body shares the target", () => {
  const columns = [{ name: "Part", ordinal: 0 }, { name: "Amount", ordinal: 1 }];
  const header = { columns, rows: [[0, 3]] };
  const pair = { name: "Pair", role: "highlight", baseline: columns[1], ordinal: 2, targetIds: ["geo"] };
  const base = { analysis: { outputColumnsComplete: true, outputColumns: columns }, groupingKeys: ["Part"],
    targetId: "geo", inactive: true };
  const empty = { columns, rows: [] };
  const cache = { appliedStrategy: { highlightMode: "highlightOnly" }, table: empty,
    cachedBaseline: { id: "current", table: header }, expectedBaselineId: "current" };
  for (const observation of [
    { appliedStrategy: { highlightMode: "singleQuery" }, addedOutputColumns: [pair],
      table: { columns: [...columns, pair], rows: [[0, 3, null]] } },
    { appliedStrategy: { highlightMode: "dualQuery" }, table: header, highlightTable: empty }, cache,
  ]) {
    const input = { ...base, ...observation };
    assert.deepEqual(normalizeHighlightResult(input), { all: header, highlighted: header, matched: null, extraSubsetRows: [] });
    assert.throws(() => normalizeHighlightResult({ ...input, highlightOutputs: [{ name: "Amount" }] }), /inactive/);
  }
  assert.throws(() => normalizeHighlightResult({ ...base, ...cache, expectedBaselineId: "stale" }), /matching/);
});

test("CROSSJOIN pairs use final operand positions and leave other cards at baseline", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const dax = `DEFINE VAR SalesCards = ROW("Sales", [Net sales EUR])
    VAR OtherCards = CALCULATETABLE(VAR t = [Invoiced EUR] RETURN ROW("Other", t * 2, "Gross", [Invoiced EUR]),
      TREATAS({"2026-01"}, 'Trend Date'[Year Month]))
    EVALUATE CROSSJOIN(SalesCards, OtherCards)`;
  const plan = await client.prepare({ dax, targets: { left: [{ tableVar: "SalesCards" }], right: [{ tableVar: "OtherCards" }] } });
  t.after(() => plan.release());
  const effect = name => ({ highlights: request.filters, highlightOutputs: [{ name }] });
  const result = await plan.rewrite({ targets: { right: effect("Gross"), left: effect("Sales") } });
  const { appliedStrategy, addedOutputColumns } = result;
  assert.equal(appliedStrategy.highlightMode, "singleQuery");
  assert.deepEqual(addedOutputColumns.map(({ ordinal, baseline, targetIds }) => [ordinal, baseline.ordinal, targetIds]),
    [[1, 0, ["left"]], [4, 2, ["right"]]]);
  const table = { columns: ["a", "b", "c", "d", "e"].map(name => ({ name })), rows: [[100, 20, 140, 70, 0]] };
  for (const [targetId, name, expected] of [["left", "Sales", [20, 140, 70]], ["right", "Gross", [100, 140, 0]]]) {
    const normalized = normalizeHighlightResult({ analysis: plan.analysis, appliedStrategy, addedOutputColumns,
      table, connectorMapping: "ordinal", groupingKeys: [], targetId, highlightOutputs: [{ name }] });
    assert.deepEqual(normalized.all.rows, [[100, 140, 70]]);
    assert.deepEqual(normalized.highlighted.rows, [expected]);
    const evidence = highlightEvidence({ active: true, analysis: plan.analysis, groupingKeys: [], targetId, highlightOutputs: [{ name }] },
      { appliedStrategy, addedOutputColumns, connectorMapping: "ordinal", table, physicalQueryCount: 1 });
    assert.deepEqual(evidence.highlighted.rows, normalized.highlighted.rows);
  }
  const targets = { right: effect("Other") };
  const dual = await plan.rewrite({ targets });
  assert.equal(dual.appliedStrategy.highlightMode, "dualQuery");
  assert.equal(dual.dax, dax);
  assert.match(dual.highlightDax, /'Trend Date'\[Year Month\]\), KEEPFILTERS\(__ix_hl1\)\)/);
  assert.equal((await plan.rewrite({ targets, baselineCached: true })).dax, dual.highlightDax);
  const forced = await plan.rewrite({ targets, highlightMode: "singleQuery" });
  assert.equal(forced.status, "refused");
  assert.ok(!forced.dax && !forced.highlightDax);
});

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

test("a legacy measure missing its string name reports the baseline column error", () => {
  assert.throws(() => normalize({ ...dual, measures: [{}] }), /Missing baseline column reference/);
  assert.throws(() => normalize({ ...single, measures: [{ name: 1 }] }), /Missing baseline column reference/);
});

test("a separate-query key missing its highlight reference reports the highlight column error", () => {
  const input = { ...dual,
    analysis: { outputColumnsComplete: false, outputColumns: [{ name: "Sales", role: "unknown", ordinal: null }] },
    highlightOutputs: [{ name: "Sales", highlight: "Amount" }] };
  assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: ["Month", null] }), /Missing baseline column reference/);
  for (const key of [{ baseline: "ID" }, { baseline: "ID", highlight: null }, { baseline: "ID", highlight: { name: 1 } }])
    assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: ["Month", key] }), /Missing highlight column reference/);
});

test("real rewrites align duplicate headers across strategies, keeping hidden keys, sort helpers and authored __hl_ outputs", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const plan = await client.prepare(`EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month], 'Account'[Key],
    "Sales", [Net sales EUR], "__hl_Units", [Invoiced EUR])`);
  const highlightOutputs = [{ ordinal: 2, missing: 0 }];
  const columns = [{ name: "Sort" }, month, { name: "Month", hidden: true }, sales, { name: "__hl_Units" }];
  const all = { columns, caption: "By account", rows: [
    [1, "Jan", 2, 20, 4], [1, "Jan", 1, 30, 5], [2, "Feb", 1, 40, 6],
  ] };
  const separate = { columns, rows: [[2, "Feb", 1, null, 99], [1, "Jan", 1, 0, 98]] };
  const expected = {
    all, matched: [false, true, true], extraSubsetRows: [],
    highlighted: { ...all, rows: [[1, "Jan", 2, 0, 4], [1, "Jan", 1, 0, 5], [2, "Feb", 1, null, 6]] },
  };
  for (const highlightMode of ["singleQuery", "dualQuery", "highlightOnly"]) {
    const result = await plan.rewrite({
      highlights: request.filters, highlightOutputs, highlightMode, baselineCached: true,
      orderBy: [{ column: { table: "Trend Date", column: "Year Month" } }],
    });
    assert.equal(result.appliedStrategy.highlightMode, highlightMode);
    const data = {
      singleQuery: { table: { ...all, columns: [...columns, sales],
        rows: all.rows.map((row, i) => [...row, i === 1 ? 0 : null]) }, pairedPresence: expected.matched },
      dualQuery: { table: all, highlightTable: separate },
      highlightOnly: { table: separate, cachedBaseline: { id: "jan-feb", table: all }, expectedBaselineId: "jan-feb" },
    }[highlightMode];
    const input = { ...data, analysis: plan.analysis, highlightOutputs,
      appliedStrategy: result.appliedStrategy, addedOutputColumns: result.addedOutputColumns };
    const before = structuredClone(input);
    assert.deepEqual(normalizeHighlightResult({ ...input, connectorMapping: "ordinal" }), expected);
    assert.deepEqual(normalizeHighlightResult({ ...input, connectorMapping: "ordinal",
      groupingKeys: [{ ordinal: 0 }, { ordinal: 1 }] }), expected);
    assert.deepEqual(normalizeHighlightResult({ ...input, connectorMapping: "ordinal", groupingKeys: [2, 1, 0] }), expected);
    assert.throws(() => normalizeHighlightResult({ ...input, connectorMapping: "ordinal", groupingKeys: [2, 1] }),
      /Insufficient groupingKeys/);
    assert.throws(() => normalizeHighlightResult({ ...input, connectorMapping: "ordinal", groupingKeys: [0, 1] }),
      /Insufficient groupingKeys/);
    const mapped = overrides => normalizeHighlightResult({ ...input, connectorMapping: "ordinal",
      highlightOutputs: [{ ...highlightOutputs[0], ...overrides }] });
    assert.deepEqual(mapped({ baseline: 3, highlight: highlightMode === "singleQuery" ? 5 : 3 }), expected);
    assert.throws(() => mapped({ baseline: 4 }), /ordinal/);
    assert.throws(() => mapped({ highlight: "__hl_Units" }), /ordinal/);
    assert.deepEqual(input, before);
    assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: ["Month"] }), /Ambiguous baseline column/);
    assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: [1] }), /Insufficient groupingKeys/);
    if (highlightMode === "highlightOnly")
      assert.throws(() => normalizeHighlightResult({ ...input, expectedBaselineId: "other" }), /matching.*expectedBaselineId/);
  }
});

const analysis = {
  outputColumnsComplete: true,
  groupingKeysComplete: true,
  outputColumns: [
    { name: "ID", table: "Item", role: "groupingKey", ordinal: 0 },
    { name: "Sales", role: "measure", ordinal: 1 },
    { name: "Rate", role: "expression", ordinal: 2 },
    { name: "__hl_Units", role: "measure", ordinal: 3 },
  ],
};
const selected = {
  analysis, highlightOutputs: [{ name: "sales", missing: 0 }, { name: "Rate", ordinal: 2 }],
  table: { columns: [{ name: "Item[ID]" }, { name: "[Sales]" }, { name: "Rate" }, { name: "__hl_Units" }],
    rows: [[1, 12, 3, 4], [2, 20, 5, 4], [3, 30, 6, 5]] },
};
const selectedPairs = {
  ...selected, appliedStrategy: single.appliedStrategy,
  addedOutputColumns: [
    { role: "highlight", name: "PairB", ordinal: 4, baseline: { name: "Rate", ordinal: 2 } },
    { role: "highlight", name: "PairA", ordinal: 5, baseline: { name: "Sales", ordinal: 1 } },
  ],
  table: { columns: [...selected.table.columns, { name: "[PairB]" }, { name: "PairA" }],
    rows: [[1, 12, 3, 4, null, null], [2, 20, 5, 4, null, 0], [3, 30, 6, 5, null, null]] },
};

test("actual pair identities, not prefixes or selection order, distinguish unknown, absent, BLANK and zero", () => {
  const unknown = normalizeHighlightResult(selectedPairs);
  assert.deepEqual(unknown.all, selected.table);
  assert.deepEqual(unknown.matched, [null, null, null]);
  assert.deepEqual(unknown.highlighted.rows, [[1, null, null, 4], [2, 0, null, 4], [3, null, null, 5]]);
  const known = normalizeHighlightResult({ ...selectedPairs, pairedPresence: [false, true, true] });
  assert.deepEqual(known.highlighted.rows, [[1, 0, null, 4], [2, 0, null, 4], [3, null, null, 5]]);
  const separate = normalizeHighlightResult({
    ...selected, appliedStrategy: dual.appliedStrategy,
    highlightTable: { columns: [{ name: "Rate" }, id, sales, units],
      rows: [[null, 3, null, 80], [4, 99, 20, 5], [null, 2, 0, 40]] },
  });
  assert.deepEqual(separate, { ...known, extraSubsetRows: [1] });
});

test("non-BLANK pairs cannot establish membership, even when all selected values are non-BLANK", () => {
  const table = { ...selectedPairs.table, rows: [[1, 12, 3, 4, 5, 0]] };
  const input = { ...selectedPairs, table };
  const unknown = normalizeHighlightResult(input);
  assert.deepEqual(unknown.matched, [null]);
  assert.deepEqual(unknown.highlighted.rows, [[1, 0, 5, 4]]);
  const absent = normalizeHighlightResult({ ...input, pairedPresence: [false] });
  assert.deepEqual(absent.matched, [false]);
  assert.deepEqual(absent.highlighted.rows, [[1, 0, null, 4]]);
});

test("unsafe Int64 grouping keys throw on either side but exact strings distinguish adjacent IDs", () => {
  const first = "9007199254740992", second = "9007199254740993";
  const align = (baselineId, subsetId) => normalizeHighlightResult({
    ...selected, appliedStrategy: dual.appliedStrategy,
    table: { ...selected.table, rows: [[baselineId, 12, 3, 4]] },
    highlightTable: { ...selected.table, rows: [[subsetId, 99, 5, 6]] },
  });
  assert.equal(Number(first), Number(second));
  assert.throws(() => align(Number(first), Number(second)), /Unsafe integer.*baseline.*exact IDs as strings/);
  assert.throws(() => align(first, Number(second)), /Unsafe integer.*highlight.*exact IDs as strings/);
  assert.throws(() => align(-Number(first), second), /Unsafe integer.*baseline/);

  const distinct = align(first, second);
  assert.deepEqual(distinct.matched, [false]);
  assert.deepEqual(distinct.highlighted.rows, [[first, 0, null, 4]]);
  assert.deepEqual(distinct.extraSubsetRows, [0]);
  for (const key of [first, second, Number.MAX_SAFE_INTEGER, Number.MIN_SAFE_INTEGER, 1.5]) {
    const match = align(key, key);
    assert.deepEqual(match.matched, [true]);
    assert.deepEqual(match.highlighted.rows, [[key, 99, 5, 4]]);
  }
});

test("Currency grouping keys reject lossy ticks on either side but exact strings stay distinct", async t => {
  const model = structuredClone(schema);
  model.columns.find(c => c.table === "Account" && c.name === "Key").dataType = "Currency";
  const client = new DaxClient({ schema: model });
  t.after(() => client.dispose());
  const plan = await client.prepare(`EVALUATE SUMMARIZECOLUMNS('Account'[Key], "Sales", [Net sales EUR])`);
  const highlightOutputs = [{ name: "Sales" }];
  const { appliedStrategy, addedOutputColumns } = await plan.rewrite({
    highlights: request.filters, highlightOutputs, highlightMode: "dualQuery",
  });
  const key = { name: "Account[Key]" };
  const align = (a, b, overrides = {}) => normalizeHighlightResult({
    analysis: plan.analysis, appliedStrategy, addedOutputColumns, highlightOutputs,
    table: { columns: [key, sales], rows: [[a, 10]] },
    highlightTable: { columns: [sales, key], rows: [[99, b]] },
    ...overrides,
  });
  const first = "900719925474.0981", second = "900719925474.0982";
  assert.equal(Number(first), Number(second));
  assert.throws(() => align(Number(first), Number(second)), /Unsafe Currency.*baseline.*exact.*strings/);
  assert.throws(() => align(first, -Number(second), { groupingKeys: [{ baseline: 0, highlight: 1 }] }),
    /Unsafe Currency.*highlight.*exact.*strings/);
  for (const value of [549755813888.0003, 900719925474.0992, -900719925475])
    assert.throws(() => align(value, first), /Unsafe Currency.*baseline/);
  const distinct = align(first, second);
  assert.deepEqual(distinct.matched, [false]);
  assert.deepEqual(distinct.highlighted.rows, [[first, null]]);
  assert.deepEqual(distinct.extraSubsetRows, [0]);
  for (const value of [first, second, null, 0, 0.0003, 900719925474.0991, -900719925474.0991])
    assert.deepEqual(align(value, value).highlighted.rows, [[value, 99]]);
});

test("Currency checks follow mapped key positions, not other fractions or selected values", () => {
  const lossy = 900719925474.0981;
  const columns = [id, id, id, id];
  const align = (dataType, value) => normalizeHighlightResult({
    ...selected, appliedStrategy: dual.appliedStrategy, connectorMapping: "ordinal",
    analysis: { ...analysis, outputColumns: analysis.outputColumns.map((o, i) =>
      ({ ...o, dataType: i === 0 ? "Double" : i === 3 ? dataType : "Currency" })) },
    groupingKeys: [3, 0],
    table: { columns, rows: [[lossy, 10, 0, value]] },
    highlightTable: { columns, rows: [[lossy, lossy, 5, value]] },
  });
  assert.throws(() => align("currency", lossy), /Unsafe Currency.*baseline/);
  for (const [type, value] of [["Currency", 1.5], ["Double", lossy], [undefined, lossy]])
    assert.deepEqual(align(type, value).highlighted.rows, [[lossy, lossy, 5, value]]);
});

test("a projected Currency key can be mapped by one side without retyping a proven key", () => {
  const lossy = 900719925474.0981;
  const input = {
    analysis: { outputColumnsComplete: true, groupingKeysComplete: true, outputColumns: [
      { name: "ID", table: "A", ordinal: 0, role: "groupingKey", dataType: "Double" },
      { name: "ID", table: "B", ordinal: 1, role: "column", dataType: "Currency" },
      { name: "Sales", ordinal: 2, role: "measure" },
    ] },
    appliedStrategy: cached.appliedStrategy, highlightOutputs: [{ name: "Sales" }],
    cachedBaseline: { id: "prices", table: { columns: [id, { name: "Price" }, sales], rows: [[lossy, 1, 10]] } },
    expectedBaselineId: "prices",
    table: { columns: [sales, { name: "A[ID]" }, { name: "B[ID]" }], rows: [[99, lossy, lossy]] },
  };
  assert.deepEqual(normalizeHighlightResult(input).highlighted.rows, [[lossy, 1, 99]]);
  const groupingKeys = [{ baseline: "ID", highlight: "A[ID]" }, { baseline: "Price", highlight: "B[ID]" }];
  assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys }), /Unsafe Currency.*highlight.*B\[ID\]/);
});

test("overrides must pair every proven key and rollup flag across reordered connector tables", () => {
  const total = { name: "Total" };
  const columns = [month, id, label, total, sales];
  const roles = ["groupingKey", "groupingKey", "expression", "rollupFlag", "measure"];
  const input = {
    analysis: { outputColumnsComplete: true, groupingKeysComplete: true,
      outputColumns: columns.map(({ name }, ordinal) => ({ name, ordinal, role: roles[ordinal] })) },
    appliedStrategy: dual.appliedStrategy, highlightOutputs: [{ name: "Sales" }],
    table: { columns, rows: [["Jan", 1, "Bolt", false, 10]] },
    highlightTable: { columns: [sales, total, label, month, id], rows: [[99, false, "Bolt", "Jan", 2]] },
  };
  const keys = [{ baseline: 1, highlight: 4 }, "Month", "Total"];
  const result = normalizeHighlightResult({ ...input, groupingKeys: keys });
  assert.deepEqual(result.matched, [false]);
  assert.deepEqual(result.extraSubsetRows, [0]);
  assert.deepEqual(result.highlighted.rows, [["Jan", 1, "Bolt", false, null]]);
  for (const groupingKeys of [
    ["Month", "Product", "Total"], ["Month", "ID", "Product"],
    [{ baseline: 1, highlight: 2 }, "Month", "Total"],
    [{ baseline: 2, highlight: 4 }, "Month", "Total"],
    [{ baseline: 1, highlight: 1 }, "Month", { baseline: 3, highlight: 4 }],
  ]) assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys }), /Insufficient groupingKeys/);
  const repeated = input.analysis.outputColumns.map(c => c.name === "ID" ? { ...c, name: "Month" } : c);
  assert.throws(() => normalizeHighlightResult({ ...input, analysis: { ...input.analysis, outputColumns: repeated },
    groupingKeys: keys }), /Insufficient groupingKeys/);
});

test("a rewrite-added grouping column distinguishes subtotals in inferred and explicit keys", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const plan = await client.prepare(`EVALUATE SUMMARIZECOLUMNS(
    ROLLUPADDISSUBTOTAL('Trend Date'[Year Month], "Total"),
    "Label", 'Trend Date'[Year Month], "Sales", [Net sales EUR])`);
  const highlightOutputs = [{ name: "Sales" }];
  const { dax, highlightDax, appliedStrategy, addedOutputColumns } = await plan.rewrite({
    highlights: request.filters, highlightOutputs, highlightMode: "dualQuery", orderBy: [{ alias: "Label" }],
  });
  for (const query of [dax, highlightDax]) assert.match(query, /SUMMARIZECOLUMNS\('Trend Date'\[Month Start\],/);
  const columns = [...addedOutputColumns, ...plan.analysis.outputColumns];
  const input = {
    analysis: plan.analysis, appliedStrategy, addedOutputColumns, highlightOutputs,
    table: { columns, rows: [["2026-01-01", null, true, "Jan", 10]] },
    highlightTable: { columns, rows: [["2026-02-01", null, true, "Feb", 99]] },
  };
  const keys = ["Year Month", "Total"];
  for (const groupingKeys of [undefined, [...keys, "Month Start"]]) {
    const result = normalizeHighlightResult({ ...input, groupingKeys });
    assert.deepEqual(result.matched, [false]);
    assert.deepEqual(result.highlighted.rows, [["2026-01-01", null, true, "Jan", null]]);
    assert.deepEqual(result.extraSubsetRows, [0]);
  }
  assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: keys }), /Insufficient groupingKeys/);
  assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: [...keys, "Label"] }), /Insufficient groupingKeys/);
  for (const groupingKeys of [[{ name: "Year Month" }], [{ ordinal: 1 }], [{ ordinal: 0 }, { name: "Label" }],
    [{ ordinal: 0 }, "Total"],
    [{ ordinal: 0 }, { baseline: "Total", highlight: "Total" }]]) {
    assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys }), /Insufficient groupingKeys/);
  }

  const { addedOutputColumns: omitted, ...withoutAdditions } = input;
  const error = /result\.addedOutputColumns/;
  for (const groupingKeys of [undefined, keys]) {
    assert.throws(() => normalizeHighlightResult({ ...withoutAdditions, groupingKeys }), error);
  }
  const preparedOnly = table => ({
    columns: plan.analysis.outputColumns, rows: table.rows.map(row => row.slice(omitted.length)),
  });
  for (const side of ["table", "highlightTable"]) {
    const shorter = preparedOnly(input[side]);
    assert.throws(() => normalizeHighlightResult({ ...withoutAdditions, [side]: shorter }), error);
    assert.throws(() => normalizeHighlightResult({ ...input, [side]: shorter }), error);
  }
  assert.throws(() => normalizeHighlightResult({ ...withoutAdditions, connectorMapping: "ordinal" }), error);
});

test("prepared bindings distinguish subtotals by the rewrite-added grouping key", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const dax = `EVALUATE SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL('Trend Date'[Year Month], "Total"),
    "Label", 'Trend Date'[Year Month], "Sales", [Net sales EUR])`;
  const bindings = {
    named: { groupingKeys: [{ name: "Year Month" }, { name: "Total" }], highlightOutputs: [{ name: "Sales" }] },
    ordinal: { groupingKeys: [{ ordinal: 0 }, { ordinal: 1 }], highlightOutputs: [{ ordinal: 3 }] },
  };
  const plan = await client.prepare({ dax, bindings });
  for (const binding of Object.values(bindings)) {
    const { appliedStrategy, addedOutputColumns } = await plan.rewrite({
      highlights: request.filters, highlightOutputs: binding.highlightOutputs, highlightMode: "dualQuery",
      orderBy: [{ alias: "Label" }],
    });
    assert.equal(addedOutputColumns[0].name, "Month Start");
    const columns = [...addedOutputColumns, ...plan.analysis.outputColumns];
    const input = { analysis: plan.analysis, appliedStrategy, addedOutputColumns, ...binding,
      table: { columns, rows: [["Jan", null, true, null, 10], ["Feb", null, true, null, 20]] },
      highlightTable: { columns: [...columns.slice(1), columns[0]], rows: [[null, true, null, 99, "Feb"]] } };
    const result = normalizeHighlightResult(input);
    assert.deepEqual(result.matched, [false, true]);
    assert.deepEqual(result.highlighted.rows, [["Jan", null, true, null, null], ["Feb", null, true, null, 99]]);
    assert.deepEqual(result.extraSubsetRows, []);
    const withHelper = key => normalizeHighlightResult({ ...input, groupingKeys: [...binding.groupingKeys, key] });
    assert.throws(() => withHelper({ name: "month start" }),
      /"Month Start".*rewrite-added.*not a prepared.*automatically.*connector/i);
    assert.deepEqual(withHelper("Month Start"), result);
    assert.deepEqual(withHelper({ baseline: 0, highlight: 4 }), result);
    assert.throws(() => withHelper({ name: "Year Month", ordinal: 1 }), /Missing or ambiguous prepared grouping key/);
    const duplicateNames = plan.analysis.outputColumns.map(c =>
      c.name === "Label" || c.name === "Sales" ? { ...c, name: "Month Start" } : c);
    assert.throws(() => normalizeHighlightResult({ ...input, analysis: { ...input.analysis, outputColumns: duplicateNames },
      groupingKeys: [{ name: "Month Start" }] }), /Missing or ambiguous prepared grouping key/);
    assert.throws(() => normalizeHighlightResult({ ...input, addedOutputColumns: [] }), /result\.addedOutputColumns/);
    const ambiguous = { ...input.table, columns: columns.map(c => c.name === "Label" ? columns[0] : c) };
    assert.throws(() => normalizeHighlightResult({ ...input, table: ambiguous }), /Ambiguous baseline column/);
  }
});

test("a generated grouping sort key retains Currency precision checks in both results", async t => {
  const model = structuredClone(schema);
  model.columns.find(c => c.table === "Trend Date" && c.name === "Month Start").dataType = "Currency";
  const client = new DaxClient({ schema: model });
  t.after(() => client.dispose());
  const plan = await client.prepare(`EVALUATE SUMMARIZECOLUMNS(
    ROLLUPADDISSUBTOTAL('Trend Date'[Year Month], "Total"),
    "Label", 'Trend Date'[Year Month], "Sales", [Net sales EUR])`);
  const highlightOutputs = [{ name: "Sales" }];
  const { dax, highlightDax, appliedStrategy, addedOutputColumns } = await plan.rewrite({
    highlights: request.filters, highlightOutputs, highlightMode: "dualQuery", orderBy: [{ alias: "Label" }],
  });
  for (const query of [dax, highlightDax]) assert.match(query, /SUMMARIZECOLUMNS\('Trend Date'\[Month Start\],/);
  const columns = [...addedOutputColumns, ...plan.analysis.outputColumns].map(({ name }) => ({ name }));
  const first = "900719925474.0981", second = "900719925474.0982";
  for (const mapping of [{}, { connectorMapping: "ordinal", groupingKeys: [1, 0, 2] },
    { groupingKeys: [{ name: "Year Month" }, { name: "Total" }] },
    { connectorMapping: "ordinal", groupingKeys: [{ ordinal: 0 }, { ordinal: 1 }] }]) {
    const align = (a, b) => normalizeHighlightResult({
      analysis: plan.analysis, appliedStrategy, addedOutputColumns, highlightOutputs, ...mapping,
      table: { columns, rows: [[a, null, true, null, 10]] },
      highlightTable: { columns, rows: [[b, null, true, null, 99]] },
    });
    assert.throws(() => align(Number(first), Number(second)), /Unsafe Currency.*baseline.*Month Start/);
    assert.throws(() => align(first, Number(second)), /Unsafe Currency.*highlight.*Month Start/);
    const distinct = align(first, second);
    assert.deepEqual(distinct.highlighted.rows, [[first, null, true, null, null]]);
    assert.deepEqual(distinct.extraSubsetRows, [0]);
    for (const key of [first, second, 1.2345]) assert.deepEqual(align(key, key).matched, [true]);
  }
  assert.equal(addedOutputColumns[0].dataType, "Currency");
});

test("a rewrite-added SELECTCOLUMNS sort alias is not a required key", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const plan = await client.prepare(`EVALUATE SELECTCOLUMNS('Trend Date',
    "Label", 'Trend Date'[Year Month], "Sales", [Net sales EUR])`);
  const highlightOutputs = [{ name: "Sales" }];
  const { dax, appliedStrategy, addedOutputColumns } = await plan.rewrite({
    highlights: request.filters, highlightOutputs, highlightMode: "dualQuery", orderBy: [{ alias: "Label" }],
  });
  assert.match(dax, /"__ix_sort0", 'Trend Date'\[Month Start\]/);
  const columns = [...plan.analysis.outputColumns, ...addedOutputColumns];
  const result = normalizeHighlightResult({
    analysis: plan.analysis, appliedStrategy, addedOutputColumns, highlightOutputs, groupingKeys: ["Label"],
    table: { columns, rows: [["Jan", 10, "2026-01-01"]] },
    highlightTable: { columns, rows: [["Jan", 5, "2026-01-01"]] },
  });
  assert.deepEqual(result.highlighted.rows, [["Jan", 5, "2026-01-01"]]);
  const prepared = normalizeHighlightResult({
    analysis: plan.analysis, appliedStrategy, addedOutputColumns, highlightOutputs, groupingKeys: [{ name: "Label" }],
    table: { columns, rows: [["Jan", 10, "2026-01-01"]] },
    highlightTable: { columns, rows: [["Jan", 5, "2025-01-01"]] },
  });
  assert.deepEqual(prepared.highlighted.rows, result.highlighted.rows);
  assert.throws(() => normalizeHighlightResult({
    analysis: plan.analysis, appliedStrategy, addedOutputColumns, highlightOutputs,
    groupingKeys: [{ name: "Label" }, { name: "__ix_sort0" }], table: result.all, highlightTable: result.highlighted,
  }), /Missing or ambiguous prepared grouping key/);
});

test("inferred highlight identity includes authored grouping keys reclassified as sort helpers", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const plan = await client.prepare(`EVALUATE SUMMARIZECOLUMNS('Trend Date'[Year Month],
    'Trend Date'[Month Start], "Sales", [Net sales EUR])`);
  const highlightOutputs = [{ name: "Sales" }];
  const { appliedStrategy, addedOutputColumns } = await plan.rewrite({
    highlights: request.filters, highlightOutputs, highlightMode: "dualQuery",
  });
  const { analysis } = plan, columns = analysis.outputColumns;
  assert.equal(columns[1].role, "sortHelper");
  assert.equal(columns[1].isGroupingKey, true);
  const input = {
    analysis, appliedStrategy, addedOutputColumns, highlightOutputs,
    table: { columns, rows: [["Jan", "2025-01-01", 10], ["Jan", "2026-01-01", 20]] },
    highlightTable: { columns, rows: [["Jan", "2026-01-01", 7]] },
  };
  const result = normalizeHighlightResult(input);
  assert.deepEqual(result.matched, [false, true]);
  assert.deepEqual(result.highlighted.rows, [["Jan", "2025-01-01", null], ["Jan", "2026-01-01", 7]]);
  assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: ["Year Month"] }), /Insufficient groupingKeys/);
});

test("rollup overrides must include authored grouping keys used for sorting", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  for (const { query, partial, baselineKey, subsetKey, flagged } of [
    {
      flagged: true,
      query: `SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL('Trend Date'[Month Start], "MSTotal",
        'Trend Date'[Year Month], "YMTotal"), "Sales", [Net sales EUR])`,
      partial: ["Year Month", "MSTotal", "YMTotal"],
      baselineKey: ["2026-01-01", null, false, true], subsetKey: ["2026-02-01", null, false, true],
    },
    {
      flagged: false,
      query: `SUMMARIZE('Trend Date', ROLLUP('Trend Date'[Year Month], 'Trend Date'[Month Start]),
        "Sales", [Net sales EUR])`,
      partial: ["Year Month"],
      baselineKey: ["Jan", null], subsetKey: ["Jan", "2026-01-01"],
    },
  ]) {
    const { analysis } = await client.prepare(`EVALUATE ${query}`);
    const columns = analysis.outputColumns;
    assert.equal(columns.find(c => c.name === "Month Start").isGroupingKey, true);
    const input = {
      analysis, appliedStrategy: dual.appliedStrategy, highlightOutputs: [{ name: "Sales" }],
      table: { columns, rows: [[...baselineKey, 10]] },
      highlightTable: { columns, rows: [[...subsetKey, 99]] },
    };
    assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: partial }), /Insufficient groupingKeys/);
    const older = { ...analysis, outputColumns: columns.map(({ isGroupingKey, ...column }) => column) };
    assert.throws(() => normalizeHighlightResult({ ...input, analysis: older, groupingKeys: partial }),
      /Insufficient groupingKeys/);
    const result = normalizeHighlightResult({ ...input, groupingKeys: [...partial, "Month Start"] });
    if (flagged) assert.deepEqual(normalizeHighlightResult(input), result);
    else assert.throws(() => normalizeHighlightResult(input), /explicit groupingKeys/);
    assert.deepEqual(result.matched, [false]);
    assert.deepEqual(result.extraSubsetRows, [0]);
    assert.deepEqual(result.highlighted.rows, [[...baselineKey, null]]);
  }
});

test("a projected sort helper that was not a grouping key is not required in overrides", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const { analysis } = await client.prepare(`EVALUATE SELECTCOLUMNS('Trend Date',
    'Trend Date'[Year Month], "Sort", 'Trend Date'[Month Start], "Sales", [Net sales EUR])`);
  const columns = analysis.outputColumns;
  assert.equal(columns[1].isGroupingKey, false);
  assert.notEqual(analysis.groupingKeysComplete, true);
  const result = normalizeHighlightResult({
    analysis, appliedStrategy: dual.appliedStrategy, highlightOutputs: [{ name: "Sales" }],
    groupingKeys: ["Year Month"],
    table: { columns, rows: [["Jan", "2026-01-01", 10]] },
    highlightTable: { columns, rows: [["Jan", "2026-01-01", 5]] },
  });
  assert.deepEqual(result.highlighted.rows, [["Jan", "2026-01-01", 5]]);
});

test("prepared grouping references take precedence over connector metadata", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const dax = `EVALUATE SELECTCOLUMNS('Account', "ID", 'Account'[Key],
    "Type", 'Account'[Account Type], "Sales", [Net sales EUR])`;
  const mapping = { baseline: "Type", highlight: "Type" };
  const virtual = ref => new Proxy(mapping, { get: (target, key) => ref[key] ?? target[key] });
  for (const key of [{ ...mapping, name: "ID" }, { ...mapping, ordinal: 0 }, virtual({ name: "ID" }), virtual({ ordinal: 0 })]) {
    const binding = { groupingKeys: [key], highlightOutputs: [{ name: "Sales" }] };
    const { analysis } = await client.prepare({ dax, bindings: { sales: binding } });
    const columns = analysis.outputColumns;
    const result = normalizeHighlightResult({ analysis, ...binding, appliedStrategy: dual.appliedStrategy,
      table: { columns, rows: [[1, "A", 10]] }, highlightTable: { columns, rows: [[2, "A", 99]] } });
    assert.deepEqual(result.highlighted.rows, [[1, "A", null]]);
    assert.deepEqual(result.extraSubsetRows, [0]);
  }
});

test("a complete SELECTCOLUMNS shape cannot prove identity after dropping part or all of a ranked grouping", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const ranked = `TOPN(1, SUMMARIZECOLUMNS('Account'[Key], 'Account'[Account Type], "Sales", [Net sales EUR]), [Sales])`;
  for (const keepType of [true, false]) {
    const plan = await client.prepare(`EVALUATE SELECTCOLUMNS(${ranked}, ${keepType ? "'Account'[Account Type]," : ""} "Sales", [Sales])`);
    const columns = plan.analysis.outputColumns;
    assert.equal(plan.analysis.outputColumnsComplete, true);
    assert.deepEqual(columns.map(c => c.role), keepType ? ["groupingKey", "measure"] : ["measure"]);
    const input = {
      analysis: plan.analysis, appliedStrategy: dual.appliedStrategy, highlightOutputs: [{ name: "Sales" }],
      table: { columns, rows: [keepType ? ["A", 10] : [10]] },
      highlightTable: { columns, rows: [keepType ? ["A", 99] : [99]] },
    };
    assert.throws(() => normalizeHighlightResult(input), /explicit groupingKeys/);
    if (keepType) assert.throws(() => normalizeHighlightResult({ ...input, groupingKeys: [] }), /Insufficient groupingKeys/);
  }
});

test("active empty membership agrees across applied strategies, unlike a clear", () => {
  const empty = { ...selected.table, rows: [] };
  const expected = {
    all: selected.table, matched: [false, false, false], extraSubsetRows: [],
    highlighted: { ...selected.table, rows: [[1, 0, null, 4], [2, 0, null, 4], [3, 0, null, 5]] },
  };
  for (const input of [
    { ...selected, appliedStrategy: dual.appliedStrategy, highlightTable: empty },
    { ...selected, appliedStrategy: cached.appliedStrategy, table: empty,
      cachedBaseline: { id: "current", table: selected.table }, expectedBaselineId: "current" },
    { ...selectedPairs, pairedPresence: [false, false, false],
      table: { ...selectedPairs.table, rows: selected.table.rows.map(row => [...row, null, null]) } },
  ]) assert.deepEqual(normalizeHighlightResult(input), expected);
  const cleared = normalizeHighlightResult({ ...selected, appliedStrategy: {} });
  assert.equal(cleared.matched, null);
  assert.deepEqual(cleared.highlighted, selected.table);
});

test("prepared names match Core without expanding sharp s to SS or folding dotless i to ASCII", async t => {
  const client = new DaxClient({ schema });
  t.after(() => client.dispose());
  const plan = await client.prepare('EVALUATE ROW("Straße", [Net sales EUR], "STRASSE", [Invoiced EUR], "ı", [Invoiced EUR], "I", [Net sales EUR])');
  const highlightOutputs = [{ name: "straße" }, { name: "i" }];
  const result = await plan.rewrite({ highlights: request.filters, highlightOutputs, highlightMode: "singleQuery" });
  assert.equal(result.status, "ok");
  const columns = [...plan.analysis.outputColumns, ...result.addedOutputColumns];
  const aligned = normalizeHighlightResult({ analysis: plan.analysis, highlightOutputs, groupingKeys: [],
    appliedStrategy: result.appliedStrategy, addedOutputColumns: result.addedOutputColumns,
    table: { columns, rows: [[1, 2, 3, 4, 5, 6]] } });
  assert.deepEqual(aligned.highlighted.rows, [[5, 2, 3, 6]]);
});

test("a clear needs no selection; an empty subset replaces only selected KPI outputs", () => {
  const table = { columns: [sales, units], rows: [[12, 4]] };
  const analysis = { outputColumnsComplete: true, outputColumns: table.columns.map(({ name }, ordinal) =>
    ({ name, ordinal, role: "measure" })) };
  const clear = normalizeHighlightResult({ table, analysis, groupingKeys: [], appliedStrategy: {} });
  assert.equal(clear.highlighted, clear.all);
  assert.deepEqual(clear.all, table);
  assert.equal(clear.matched, null);
  const input = { table, analysis, appliedStrategy: dual.appliedStrategy, highlightTable: { ...table, rows: [] } };
  assert.throws(() => normalizeHighlightResult(input), /highlightOutputs/);
  const active = { ...input, highlightOutputs: [{ ordinal: 0 }] };
  assert.throws(() => normalizeHighlightResult(active), /explicit groupingKeys/);
  const result = normalizeHighlightResult({ ...active, groupingKeys: [] });
  assert.deepEqual(result.matched, [false]);
  assert.deepEqual(result.highlighted.rows, [[null, 4]]);
  assert.throws(() => normalizeHighlightResult({ ...active, groupingKeys: [], table: { ...table, rows: [[12, 4], [2, 1]] } }),
    /Duplicate baseline grouping key/);
});

test("unproven shapes need explicit connector keys; both tables must have unique identities", () => {
  const input = {
    analysis: { outputColumnsComplete: false, outputColumns: [{ name: "Sales", role: "unknown", ordinal: null }] },
    appliedStrategy: dual.appliedStrategy, table: baseline, highlightTable: subset,
    highlightOutputs: [{ name: "Sales", baseline: 3, highlight: "Amount" }],
  };
  assert.throws(() => normalizeHighlightResult(input), /explicit groupingKeys/);
  const mapped = { ...input, groupingKeys: [{ baseline: "Month", highlight: 2 }, { baseline: 2, highlight: "ID" }] };
  assert.deepEqual(normalizeHighlightResult(mapped).highlighted.rows,
    [["Jan", "Bolt", 2, null, 4], ["Jan", "Bolt", 1, 0, 5], ["Feb", "Bolt", 1, null, 6]]);
  const keys = mapped.groupingKeys.map(key => ({ ...key, name: undefined, ordinal: undefined }));
  assert.deepEqual(normalizeHighlightResult({ ...mapped, groupingKeys: keys }), normalizeHighlightResult(mapped));
  for (const baseline of ["Month", 0]) {
    const key = new Proxy({}, { get: (_, prop) => ({ baseline, highlight: 2 })[prop] });
    assert.deepEqual(normalizeHighlightResult({ ...mapped, groupingKeys: [key, mapped.groupingKeys[1]] }),
      normalizeHighlightResult(mapped));
  }
  assert.throws(() => normalizeHighlightResult({ ...mapped, connectorMapping: "ordinal" }), /complete analysis/);
  assert.throws(() => normalizeHighlightResult({ ...mapped, groupingKeys: ["Month"] }), /Duplicate baseline/);
  assert.throws(() => normalizeHighlightResult({ ...mapped, highlightTable: { ...subset, rows: [...subset.rows, subset.rows[0]] } }),
    /Duplicate highlight/);
});

test("rejects ambiguous or inconsistent prepared selections, pairs and connector positions", () => {
  const duplicate = { ...analysis, outputColumns: analysis.outputColumns.map(o =>
    o.name === "__hl_Units" ? { ...o, name: "Sales" } : o) };
  for (const overrides of [
    { analysis: duplicate }, { highlightOutputs: [{ name: "Sales", ordinal: 0 }, { ordinal: 2 }] },
    { highlightOutputs: [{ name: "Sales" }, { ordinal: 1 }] },
    { addedOutputColumns: [] }, { addedOutputColumns: Array(2).fill(selectedPairs.addedOutputColumns[0]) },
    { groupingKeys: [] }, { groupingKeys: [1] },
    { connectorMapping: "ordinal", addedOutputColumns: selectedPairs.addedOutputColumns.map(a => ({ ...a, ordinal: 4 })) },
  ]) assert.throws(() => normalizeHighlightResult({ ...selectedPairs, ...overrides }), /ambiguous|Repeated|pairs|groupingKeys|ordinal/i);
});
