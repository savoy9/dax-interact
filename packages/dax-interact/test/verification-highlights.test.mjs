import test from "node:test";
import assert from "node:assert/strict";
import { compareHighlightOutputs, highlightEvidence } from "dax-interact/verification/highlights";

const columns = ["ID", "Sales", "Margin", "Units"].map(name => ({ name, type: "wholeNumber" }));
const baseline = { columns, rows: [[1, 100, 20, 5], [2, 200, 40, 6], [3, 300, 60, 7], [4, 400, 80, 8]] };
const contract = {
  active: true, expectedBaselineId: "orders:west",
  analysis: {
    outputColumnsComplete: true, groupingKeysComplete: true,
    outputColumns: columns.map(({ name }, ordinal) => ({
      name, ordinal, role: ordinal ? "measure" : "groupingKey", lineage: { kind: "unknown" },
    })),
  },
  groupingKeys: [{ name: "ID" }],
  highlightOutputs: [{ name: "Sales", missing: 0 }, { ordinal: 2, missing: null }],
};
const paired = {
  physicalQueryCount: 1, appliedStrategy: { highlightMode: "singleQuery" },
  addedOutputColumns: [
    { role: "highlight", name: "PairB", ordinal: 4, baseline: { name: "Margin", ordinal: 2 } },
    { role: "highlight", name: "PairA", ordinal: 5, baseline: { name: "Sales", ordinal: 1 } },
  ],
  table: {
    columns: [...columns, { name: "PairB", type: "wholeNumber" }, { name: "PairA", type: "wholeNumber" }],
    rows: [[1, 100, 20, 5, 0, null], [2, 200, 40, 6, null, 0], [3, 300, 60, 7, null, null], [4, 400, 80, 8, 3, 15]],
  },
  pairedPresence: [true, true, false, true],
};
const subset = {
  columns: [columns[3], columns[1], columns[0], columns[2]],
  rows: [[99, 15, 4, 3], [98, 0, 2, null], [97, null, 1, 0]],
};
const dual = {
  physicalQueryCount: 2, appliedStrategy: { highlightMode: "dualQuery" }, table: baseline, highlightTable: subset,
};
const cached = {
  physicalQueryCount: 1, appliedStrategy: { highlightMode: "highlightOnly" }, table: subset,
  cachedBaseline: { id: "orders:west", table: baseline },
};
const cleared = { physicalQueryCount: 1, appliedStrategy: {}, table: baseline };
const empty = { ...dual, highlightTable: { ...subset, rows: [] } };

test("strategy evidence keeps baseline keys, preserved values, returned BLANK/zero and absent replacements", () => {
  for (const observation of [paired, dual, cached]) {
    const evidence = highlightEvidence(contract, observation);
    assert.deepEqual(evidence.keys, ["ID"]);
    assert.deepEqual(evidence.baseline, baseline);
    assert.deepEqual(evidence.highlighted, {
      columns, rows: [[1, null, 0, 5], [2, 0, null, 6], [3, 0, null, 7], [4, 15, 3, 8]],
    });
    assert.deepEqual(evidence.matched, [true, true, false, true]);
  }
});

test("unknown membership, active-empty and clear remain separate observations", () => {
  const unknown = highlightEvidence(contract, { ...paired, pairedPresence: undefined });
  assert.deepEqual(unknown.matched, [null, null, null, null]);
  assert.equal(unknown.highlighted.rows[2][1], null);
  assert.deepEqual(highlightEvidence(contract, empty).matched, [false, false, false, false]);
  const clear = highlightEvidence({ ...contract, active: false }, cleared);
  assert.equal(clear.matched, null);
  assert.deepEqual(clear.highlighted, baseline);
  assert.equal(highlightEvidence(contract, cleared).issue, "interactionState");
  assert.equal(highlightEvidence({ ...contract, active: false }, empty).issue, "interactionState");
});

test("highlight descriptors come from the actual pair or subset, even with no subset rows", () => {
  const untypedPair = { ...paired.table, columns: [...paired.table.columns.slice(0, 5), { name: "PairA" }] };
  const result = highlightEvidence(contract, { ...paired, table: untypedPair });
  assert.equal(result.baseline.columns[1].type, "wholeNumber");
  assert.equal(result.highlighted.columns[1].type, undefined);
  const changed = { columns: [columns[3], { name: "Sales", type: "text" }, columns[0], columns[2]], rows: [] };
  assert.equal(highlightEvidence(contract, { ...dual, highlightTable: changed }).highlighted.columns[1].type, "text");
});

test("reject invalid cache identities, duplicate keys and missing results; account for subset-only groups", () => {
  for (const expectedBaselineId of ["orders:east", "", undefined])
    assert.equal(highlightEvidence({ ...contract, expectedBaselineId }, cached).issue, "baselineIdentity");
  const duplicate = table => ({ ...table, rows: [...table.rows, table.rows[0]] });
  assert.equal(highlightEvidence(contract, { ...dual, table: duplicate(baseline) }).issue, "duplicateIdentity");
  assert.equal(highlightEvidence(contract, { ...cached, table: duplicate(subset) }).issue, "duplicateIdentity");
  assert.equal(highlightEvidence(contract, { ...dual, highlightTable: undefined }).issue, "missingTable");
  const extra = { ...subset, rows: [...subset.rows, [1, 7, 5, 2]] };
  const evidence = highlightEvidence(contract, { ...dual, highlightTable: extra });
  assert.deepEqual(evidence.extraSubsetRows, [3]);
  assert.deepEqual(evidence.baseline, baseline);
});

test("paired, reordered dual and cached results match by key regardless of physical counts", () => {
  const reordered = { ...dual, table: { ...baseline, rows: baseline.rows.toReversed() } };
  for (const candidate of [reordered, cached]) {
    const report = compareHighlightOutputs(contract, paired, candidate);
    assert.equal(report.status, "match");
    assert.deepEqual(report.outputs, {
      baseline: { status: "match" }, highlighted: { status: "match" }, membership: { status: "match" },
    });
    assert.deepEqual(report.physicalQueryCounts, { reference: 1, candidate: candidate.physicalQueryCount });
  }
  assert.equal(compareHighlightOutputs(contract, paired, reordered, { ordered: true }).status, "different");
});

test("a baseline-only check misses highlighted Sales swapped between IDs with unchanged totals", () => {
  const wrong = { ...cached, table: { ...subset, rows: [[99, 0, 4, 3], [98, 15, 2, null], subset.rows[2]] } };
  const report = compareHighlightOutputs(contract, paired, wrong);
  assert.equal(report.status, "different");
  assert.equal(report.outputs.baseline.status, "match");
  assert.equal(report.outputs.membership.status, "match");
  assert.deepEqual(report.outputs.highlighted, { status: "different", reason: "rowMismatch" });
  assert.doesNotMatch(JSON.stringify(report), /orders:west|Sales|15/);
  const example = report.getCounterexample("highlighted");
  assert.deepEqual(example.reference.row, [2, 0, null, 6]);
  assert.deepEqual(example.candidate.row, [2, 15, null, 6]);
});

test("membership has its own verdict even when every displayed value matches", () => {
  const absent = { ...dual, highlightTable: { ...subset, rows: [subset.rows[0], subset.rows[2]] } };
  const report = compareHighlightOutputs(contract, paired, absent);
  assert.equal(report.outputs.highlighted.status, "match");
  assert.equal(report.outputs.membership.status, "different");
  assert.equal(report.status, "different");

  const unknown = { ...paired, pairedPresence: undefined };
  const blank = { ...contract, highlightOutputs: [{ name: "Sales" }, { name: "Margin" }] };
  const partial = compareHighlightOutputs(blank, unknown, dual);
  assert.equal(partial.status, "inconclusive");
  assert.equal(partial.outputs.highlighted.status, "match");
  assert.equal(partial.outputs.membership, undefined);
  assert.deepEqual(partial.issues.reference, ["missingMembership"]);
});

test("unknown paired membership can explain a missing replacement but not unrelated differences", () => {
  const unknown = { ...paired, pairedPresence: undefined };
  const reordered = { ...dual, table: { ...baseline, rows: baseline.rows.toReversed() } };
  for (const [a, b] of [[unknown, reordered], [reordered, unknown]]) {
    const report = compareHighlightOutputs(contract, a, b);
    assert.equal(report.status, "inconclusive");
    assert.equal(report.outputs.highlighted.status, "inconclusive");
    assert.equal(report.outputs.baseline.status, "match");
  }
  const changedBaseline = { ...dual, table: { ...baseline, rows: baseline.rows.with(0, [1, 101, 20, 5]) } };
  assert.equal(compareHighlightOutputs(contract, unknown, changedBaseline).status, "different");
  const changedSubset = { ...dual, highlightTable: { ...subset, rows: subset.rows.with(0, [99, 16, 4, 3]) } };
  const independent = compareHighlightOutputs(contract, unknown, changedSubset);
  assert.equal(independent.status, "different");
  assert.deepEqual(independent.getCounterexample("highlighted").reference.row, [4, 15, 3, 8]);
  const returned = { ...dual, highlightTable: { ...subset, rows: [...subset.rows, [7, 90, 3, null]] } };
  const example = compareHighlightOutputs(contract, unknown, returned).getCounterexample("highlighted");
  assert.deepEqual(example.reference.row, [3, null, null, 7]);
  assert.deepEqual(example.candidate.row, [3, 90, null, 7]);
  const wrong = { ...unknown, table: { ...paired.table, rows: paired.table.rows.with(2, [3, 300, 60, 7, null, 9]) } };
  assert.equal(compareHighlightOutputs(contract, wrong, dual).status, "different");
  const zeros = { ...contract, highlightOutputs: [{ name: "Sales", missing: 0 }, { ordinal: 2, missing: 0 }] };
  const mixed = { ...unknown, table: { ...paired.table, rows: paired.table.rows.with(2, [3, 300, 60, 7, "0.0", null]) } };
  assert.equal(compareHighlightOutputs(zeros, mixed, dual).status, "inconclusive");
});

test("an invalid numeric replacement for text cannot erase an independent mismatch", () => {
  const text = value => {
    const table = structuredClone(paired.table);
    table.columns[5].type = "text";
    table.rows.forEach(row => row[5] = null);
    table.rows[3][5] = value;
    return { ...paired, pairedPresence: undefined, table };
  };
  const report = compareHighlightOutputs(contract, text("x"), text("y"));
  assert.equal(report.status, "different");
  assert.equal(report.getCounterexample("highlighted").reference.row[1], "x");
});

test("scoped pairs compare only the requested logical target", () => {
  const scoped = { ...paired, addedOutputColumns: paired.addedOutputColumns.map(c => ({ ...c, targetIds: ["sales"] })) };
  assert.equal(compareHighlightOutputs({ ...contract, targetId: "sales" }, dual, scoped).status, "match");
  assert.deepEqual(highlightEvidence({ ...contract, targetId: "other" }, scoped), { issue: "missingPairs" });
  for (const targetIds of ["sales", null, [], ["sales", " "], ["sales", 1], ["sales", "sales"]]) {
    const invalid = { ...scoped, addedOutputColumns: [{ ...scoped.addedOutputColumns[0], targetIds }, scoped.addedOutputColumns[1]] };
    const report = compareHighlightOutputs({ ...contract, targetId: "sales" }, dual, invalid);
    assert.equal(report.status, "inconclusive");
    assert.deepEqual(report.issues.candidate, ["missingPairs"]);
  }
});

test("inactive geo header has baseline evidence without membership on an active packet", () => {
  const columns = ["Part", "Amount"].map((name, ordinal) => ({ name, ordinal, type: "wholeNumber" }));
  const header = { columns, rows: [[0, 3]] };
  const binding = { active: true, inactive: true, targetId: "geo", groupingKeys: [{ name: "Part" }],
    analysis: { outputColumnsComplete: true, outputColumns: columns }, expectedBaselineId: "geo" };
  const pair = { name: "Pair", role: "highlight", ordinal: 2, baseline: columns[1], targetIds: ["geo"], type: "wholeNumber" };
  const single = { ...paired, pairedPresence: undefined, addedOutputColumns: [pair],
    table: { columns: [...columns, pair], rows: [[0, 3, null]] } };
  const subset = { columns, rows: [[0, 0]] };
  const evidence = highlightEvidence(binding, single);
  assert.deepEqual(evidence.highlighted, header);
  assert.equal(evidence.matched, null);
  assert.equal(evidence.missingMembership, false);
  for (const candidate of [{ ...dual, table: header, highlightTable: subset },
    { ...cached, table: subset, cachedBaseline: { id: "geo", table: header } }]) {
    const report = compareHighlightOutputs(binding, single, candidate);
    assert.equal(report.status, "match");
    assert.equal(report.outputs.membership, undefined);
  }
  const changed = { ...single, table: { ...single.table, rows: [[0, 2, null]] } };
  assert.equal(compareHighlightOutputs(binding, single, changed).status, "different");
  assert.throws(() => highlightEvidence({ ...binding, highlightOutputs: [{ name: "Amount" }] }, single), /inactive/);
});

test("card pairs may follow their operands instead of the entire prepared projection", () => {
  const cards = { active: true, groupingKeys: [], highlightOutputs: [{ name: "Sales" }, { name: "Margin" }],
    analysis: { outputColumnsComplete: true, outputColumns: ["Sales", "Units", "Margin"].map((name, ordinal) => ({ name, ordinal })) } };
  const observed = { ...paired, connectorMapping: "ordinal", pairedPresence: [true],
    addedOutputColumns: [{ ...paired.addedOutputColumns[1], ordinal: 1, baseline: { name: "Sales", ordinal: 0 } },
      { ...paired.addedOutputColumns[0], ordinal: 4 }],
    table: { columns: ["Sales", "PairA", "Units", "Margin", "PairB"].map(name => ({ name, type: "wholeNumber" })),
      rows: [[100, 20, 140, 70, 0]] } };
  assert.deepEqual(highlightEvidence(cards, observed).highlighted.rows, [[20, 140, 0]]);
  const invalid = structuredClone(observed);
  invalid.addedOutputColumns[1].ordinal = 2;
  assert.deepEqual(highlightEvidence(cards, invalid), { issue: "missingPairs" });
});

test("grouping helpers, pairs and sort aliases cannot claim each other's final positions", () => {
  const observed = structuredClone(paired);
  observed.connectorMapping = "ordinal";
  observed.table.columns.unshift({ name: "Group", type: "wholeNumber" });
  observed.table.columns.push({ name: "Sort", type: "wholeNumber" });
  observed.table.rows.forEach(row => { row.unshift(1); row.push(2); });
  observed.addedOutputColumns.forEach(c => c.ordinal++);
  observed.addedOutputColumns.unshift({ role: "sortHelper", table: "T", name: "Group", ordinal: 0 });
  observed.addedOutputColumns.push({ role: "sortHelper", name: "Sort", ordinal: 7 });
  assert.equal(compareHighlightOutputs(contract, observed, observed).status, "match");
  for (const [index, position] of [[0, 2], [3, 2], [2, 7]]) {
    const invalid = structuredClone(observed);
    if (position === 7) invalid.addedOutputColumns[3].ordinal = 6;
    invalid.addedOutputColumns[index].ordinal = position;
    assert.deepEqual(highlightEvidence(contract, invalid), { issue: "missingPairs" });
  }
});

test("malformed observations are inconclusive; invalid author selections still throw", () => {
  const sparse = structuredClone(dual);
  delete sparse.highlightTable.rows[0][0];
  const pair = changes => ({ ...paired, addedOutputColumns: [
    { ...paired.addedOutputColumns[0], ...changes }, paired.addedOutputColumns[1],
  ] });
  for (const [candidate, issue] of [
    [sparse, "invalidRow"],
    [{ ...dual, table: { ...baseline, rows: [[1, 100]] } }, "invalidRow"],
    [{ ...cached, table: { ...subset, rows: [[99, Infinity, 4, 3]] } }, "invalidRow"],
    [{ ...dual, highlightTable: { ...subset, rows: [[99, 15, 2 ** 53, 3]] } }, "invalidRow"],
    [pair({ baseline: undefined }), "missingPairs"],
    [pair({ ordinal: undefined }), "missingPairs"],
    [pair({ ordinal: 0 }), "missingPairs"],
    [pair({ name: "Units" }), "missingPairs"],
    [pair({ name: "PairA" }), "missingPairs"],
    [{ ...pair({ name: "PairA" }), connectorMapping: "ordinal" }, "missingPairs"],
    [{ ...dual, addedOutputColumns: [{ role: "sortHelper", name: "Sort", ordinal: 0, table: "T", dataType: 12 }] },
      "missingPairs"],
    [{ ...paired, pairedPresence: [true] }, "missingPairs"],
  ]) {
    const report = compareHighlightOutputs(contract, paired, candidate);
    assert.equal(report.status, "inconclusive");
    assert.deepEqual(report.issues.candidate, [issue]);
  }
  assert.equal(compareHighlightOutputs(contract, pair({ ordinal: null }), dual).status, "match");
  assert.throws(() => compareHighlightOutputs({ ...contract, highlightOutputs: [{ name: "Unknown" }] }, dual, dual),
    /prepared highlight output/);
});

test("active-empty is comparable across strategies but not interchangeable with a clear", () => {
  const none = { ...paired, pairedPresence: [false, false, false, false] };
  assert.equal(compareHighlightOutputs(contract, none, empty).status, "match");
  assert.equal(compareHighlightOutputs(contract, none, cleared).status, "inconclusive");
  const clear = compareHighlightOutputs({ ...contract, active: false }, cleared, cleared);
  assert.equal(clear.status, "match");
  assert.equal(clear.outputs.membership, undefined);
});

test("empty paired results need explicit membership and incomplete subset columns are not a verdict", () => {
  const left = { ...paired, table: { ...paired.table, rows: [] }, pairedPresence: undefined };
  const right = { ...empty, table: { ...baseline, rows: [] } };
  const unknown = compareHighlightOutputs(contract, left, right);
  assert.equal(unknown.status, "inconclusive");
  assert.equal(unknown.outputs.membership, undefined);
  assert.equal(compareHighlightOutputs(contract, { ...left, pairedPresence: [] }, right).status, "match");
  const wrongPair = { ...paired, addedOutputColumns: paired.addedOutputColumns.map(c =>
    c.name === "PairA" ? { ...c, baseline: { name: "Units", ordinal: 3 } } : c) };
  class HostTable {
    get columns() { return paired.table.columns; }
    get rows() { return paired.table.rows.map(row => row.map(v => v === null ? null : BigInt(v))); }
  }
  const table = new HostTable();
  assert.equal(compareHighlightOutputs(contract, dual, { ...paired, table }).status, "match");
  for (const addedOutputColumns of [undefined, wrongPair.addedOutputColumns]) {
    const report = compareHighlightOutputs(contract, dual, { ...paired, table, addedOutputColumns });
    assert.equal(report.status, "inconclusive");
    assert.deepEqual(report.issues.candidate, ["missingPairs"]);
  }
  for (const columns of [subset.columns.filter(c => c.name !== "Sales"),
    subset.columns.map(c => c.name === "Sales" ? { ...c, name: "Wrong" } : c)]) {
    const missing = { ...dual, highlightTable: { columns, rows: [] } };
    assert.equal(compareHighlightOutputs(contract, paired, missing).status, "inconclusive");
  }
});

test("identity and evidence failures are not refresh differences or successful empty results", () => {
  const stale = { ...cached, cachedBaseline: { ...cached.cachedBaseline, id: "other" } };
  const extra = { ...cached, table: { ...subset, rows: [...subset.rows, [1, 7, 5, 2]] } };
  const missingType = { ...subset, columns: [columns[3], { name: "Sales" }, columns[0], columns[2]] };
  for (const candidate of [stale, extra, { ...dual, highlightTable: undefined }, { ...cached, table: missingType },
    { ...paired, addedOutputColumns: undefined }, { ...paired, addedOutputColumns: paired.addedOutputColumns.slice(1) }])
    assert.equal(compareHighlightOutputs(contract, paired, candidate).status, "inconclusive");
  assert.deepEqual(compareHighlightOutputs(contract, paired, stale).issues.candidate, ["baselineIdentity"]);
  assert.equal(compareHighlightOutputs(contract, paired, { ...cached, freshness: "different" }).status, "match");
  const duplicate = { ...dual, table: { ...baseline, rows: [...baseline.rows, baseline.rows[0]] } };
  assert.equal(compareHighlightOutputs(contract, duplicate, paired).status, "inconclusive");
  assert.equal(compareHighlightOutputs(contract, paired, duplicate).status, "different");
});

test("the same typed comparison policy governs baseline, selected and preserved outputs", () => {
  const changed = { ...dual, table: { ...baseline, rows: [[1, 100, 20, 6], ...baseline.rows.slice(1)] },
    highlightTable: { ...subset, rows: [[99, 16, 4, 3], ...subset.rows.slice(1)] } };
  const exact = compareHighlightOutputs(contract, paired, changed);
  assert.equal(exact.outputs.baseline.status, "different");
  assert.equal(exact.outputs.highlighted.status, "different");
  const units = { Units: { absTol: 1 } };
  const strictSales = compareHighlightOutputs(contract, paired, changed, { tolerances: units });
  assert.equal(strictSales.outputs.baseline.status, "match");
  assert.equal(strictSales.outputs.highlighted.status, "different");
  const allowed = compareHighlightOutputs(contract, paired, changed, { tolerances: { ...units, Sales: { absTol: 1 } } });
  assert.equal(allowed.status, "match");
});

test("single-row KPIs preserve exact Whole Number evidence in paired and separate results", () => {
  const kpi = { active: true, groupingKeys: [], highlightOutputs: [{ name: "Sales" }],
    analysis: { outputColumnsComplete: true, outputColumns: [{ name: "Sales", role: "measure", ordinal: 0 }] } };
  const table = { columns: [columns[1]], rows: [[100n]] };
  const left = { ...paired, pairedPresence: [true],
    addedOutputColumns: [{ role: "highlight", name: "Pair", ordinal: 1, baseline: { name: "Sales", ordinal: 0 } }],
    table: { columns: [...table.columns, { name: "Pair", type: "wholeNumber" }], rows: [[100, 9007199254740993n]] } };
  const right = value => ({ ...dual, table, highlightTable: { ...table, rows: [[value]] } });
  assert.equal(compareHighlightOutputs(kpi, left, right("9007199254740993")).status, "match");
  assert.equal(compareHighlightOutputs(kpi, left, right("9007199254740992")).status, "different");
});
