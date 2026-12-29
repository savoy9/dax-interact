import test from "node:test";
import assert from "node:assert/strict";
import { highlightEvidence } from "../dist/verification-highlights.js";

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
