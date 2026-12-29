import test from "node:test";
import assert from "node:assert/strict";
import { assessMeaningfulness, mapQueryResults } from "dax-interact/verification";
import { compareLogicalOutputs, compareScenario } from "dax-interact/verification/comparison";

const id = { name: "id", type: "text" }, value = { name: "value", type: "decimalNumber" };
const table = (rows, columns = [id, value]) => ({ columns, rows });
const series = (type, ...values) => table(values.map(v => [v]), [{ name: "value", type }]);
const compare = (a, b, output = {}, tolerance) =>
  compareLogicalOutputs({ sales: a }, { sales: b }, { outputs: { sales: output }, tolerance });
const result = (...args) => compare(...args).outputs.sales;

test("named outputs ignore column order but not missing, extra, renamed or ambiguous columns", () => {
  const a = table([["A", 1], ["B", null]]);
  const b = table([[null, "B"], [1, "A"]], [value, id]);
  assert.equal(compare(a, b).status, "match");
  for (const other of [
    table([], [id]), table([], [id, value, { name: "extra", type: "text" }]),
    table([], [id, { ...value, name: "renamed" }]),
  ]) assert.equal(result(a, other).reason, "columnMismatch");
  assert.equal(result(a, table([], [id, id])).status, "inconclusive");
  const report = compareLogicalOutputs({ sales: a, margin: a }, { sales: b, profit: b });
  assert.equal(report.status, "different");
  assert.equal(report.outputs.sales.status, "match");
  assert.equal(report.outputs.margin.reason, "missingOutput");
  assert.equal(report.outputs.profit.reason, "unexpectedOutput");
  assert.equal(compareLogicalOutputs({}, {}).status, "inconclusive");
  assert.equal(compareLogicalOutputs({}, {}, { outputs: { sales: {} } }).outputs.sales.reason, "missingReference");
});

test("author schema takes precedence, including when both implementations agree on the wrong shape", () => {
  const a = series("wholeNumber", 2);
  assert.equal(result(a, a, { columns: [value] }).reason, "referenceSchema");
  assert.equal(result(a, a, { columns: [id] }).status, "inconclusive");
  assert.equal(result(a, a, { columns: [value], numericCompatibility: ["value"] }).status, "match");
  const b = series("decimalNumber", 2);
  assert.equal(result(a, b).reason, "typeMismatch");
  assert.equal(result(a, b, { numericCompatibility: ["value"] }).status, "match");
  assert.equal(result(a, series("text", "2"), { numericCompatibility: ["value"] }).reason, "typeMismatch");
});

test("empty and all-BLANK outputs still need Power BI type evidence", () => {
  for (const cells of [[], [null]]) {
    const a = series("date", ...cells), b = series("dateTime", ...cells);
    const unknown = series(undefined, ...cells);
    assert.equal(result(a, a).status, "match");
    assert.equal(result(a, b).reason, "typeMismatch");
    assert.equal(result(a, unknown).reason, "missingType");
    assert.equal(result(unknown, a, { columns: a.columns }).status, "inconclusive");
    assert.equal(result(unknown, unknown).status, "inconclusive");
  }
  for (const [type, v] of [["wholeNumber", 0], ["boolean", false], ["text", ""]])
    assert.equal(result(series(type, null), series(type, v)).status, "different");
  for (const invalid of [table([["A"]]), table([["A", undefined]]), table([["A", Infinity]])])
    assert.equal(result(invalid, invalid).reason, "invalidRow");
});

test("a type change cannot mask missing type evidence when columns are reordered", () => {
  const a = table([], [{ name: "id" }, value]), b = table([], [id, { ...value, type: "text" }]);
  for (const columns of [[id, value], [value, id]]) {
    assert.equal(result(a, b, { columns }).status, "inconclusive");
    assert.equal(result(table([]), table([], [{ name: "id" }, b.columns[1]]), { columns }).status, "inconclusive");
  }
});

test("Whole Number and scaled Fixed Decimal reject out-of-range evidence before comparison", () => {
  for (const [type, min, max, below, above] of [
    ["wholeNumber", -(2n ** 63n), 2n ** 63n - 1n, -(2n ** 63n) - 1n, 2n ** 63n],
    ["fixedDecimal", "-922337203685477.5808", "922337203685477.5807", "-922337203685477.5809", "922337203685477.5808"],
  ]) {
    const valid = series(type, min, max), invalid = series(type, below, above);
    assert.equal(result(valid, valid).status, "match");
    assert.equal(result(invalid, invalid).status, "inconclusive");
    assert.equal(result(invalid, table([], [id])).reason, "invalidRow");
    assert.equal(compareLogicalOutputs({ sales: invalid }, {}).status, "inconclusive");
    assert.equal(result(valid, series(type, min, above)).status, "inconclusive");
  }
});

test("keyed comparison detects swaps with identical counts and totals; examples stay local", () => {
  const a = table([["private A", 51], ["private B", 42]]);
  const b = table([["private B", 51], ["private A", 42]]);
  const policy = { keys: ["id"] };
  const report = compare(a, b, policy);
  assert.equal(report.status, "different");
  assert.equal(report.outputs.sales.reason, "rowMismatch");
  assert.doesNotMatch(JSON.stringify(report), /private|42|51/);
  const example = report.getCounterexample("sales");
  assert.deepEqual(example.reference.row, a.rows[0]);
  assert.deepEqual(example.candidate.row, b.rows[1]);
  assert.equal(compare(a, a, policy).getCounterexample("sales"), undefined);
  assert.equal(result(a, table([...a.rows].reverse()), policy).status, "match");
  assert.equal(result(a, table([...a.rows].reverse()), { ...policy, ordered: true }).status, "different");
  assert.equal(result(a, table([["private C", 51], ["private B", 42]]), policy).reason, "missingKey");
});

test("declared keys are exact, even under tolerance; duplicate reference invalidates the assumption", () => {
  const policy = { keys: ["value"] };
  const a = series("decimalNumber", 1, 2), duplicates = series("decimalNumber", 1, "1.00");
  assert.deepEqual(result(duplicates, duplicates, policy), { status: "inconclusive", reason: "duplicateReferenceKey" });
  assert.equal(result(duplicates, table([], [id]), policy).reason, "duplicateReferenceKey");
  assert.deepEqual(result(a, duplicates, policy), { status: "different", reason: "duplicateCandidateKey" });
  assert.equal(result(a, series("decimalNumber", 1.01, 2), policy, { absTol: 1 }).reason, "missingKey");
  assert.throws(() => compare(a, a, { keys: ["missing"] }), /keys/);
  assert.throws(() => compare(a, a, { ...policy, tolerances: { value: { absTol: 1 } } }), /exact/);
  const composite = table([["a,b", null], ["a", 1]]);
  assert.equal(result(composite, composite, { keys: ["id", "value"] }).status, "match");
});

test("default bag comparison counts duplicates; order matters only when requested", () => {
  const a = series("text", "A", "A", "B"), b = series("text", "B", "A", "A");
  assert.equal(result(a, b).status, "match");
  assert.equal(result(a, b, { ordered: true }).status, "different");
  assert.equal(result(a, series("text", "A", "B", "B")).status, "different");
  const missing = compare(a, series("text", "A", "B"));
  assert.equal(missing.outputs.sales.reason, "rowCount");
  assert.deepEqual(missing.getCounterexample("sales").reference.row, ["A"]);
});

test("large equivalent decimal bags preserve duplicates under a nonzero tolerance", () => {
  const values = Array.from({ length: 10_000 }, (_, i) => i % 5000);
  const a = series("decimalNumber", ...values);
  const b = series("decimalNumber", ...values.toReversed().map(n => `${n}.00`));
  assert.equal(result(a, b, {}, { absTol: "0.1" }).status, "match");
});

test("overlapping windows require a perfect one-to-one matching, not greedy matching or reuse", () => {
  const nums = (...vs) => series("decimalNumber", ...vs);
  const tol = { absTol: 1 };
  assert.equal(result(nums(1, 0), nums(0, 2), {}, tol).status, "match");
  assert.equal(result(nums(1, 2, 0), nums(0, 1, 3), {}, tol).status, "match");
  assert.equal(result(nums(1, 1, 4), nums(0, 3, 4), {}, tol).status, "different");
  assert.equal(result(nums(0, null), nums(0, 0), {}, tol).status, "different");
});

test("decimal comparison is inclusive, symmetric and exact by default; overrides replace suite defaults", () => {
  const num = v => series("decimalNumber", v);
  assert.equal(result(num(0.3), num(0.4)).status, "different");
  assert.equal(result(num(0.3), num(0.4), {}, { absTol: 0.1 }).status, "match");
  assert.equal(result(num("3e-1"), num("0.40000000000000001"), {}, { absTol: "0.1" }).status, "different");
  assert.equal(result(num(-90), num(-100), {}, { relTol: 0.1 }).status, "match");
  assert.equal(result(num(-100), num(-90), {}, { relTol: "1e-1" }).status, "match");
  assert.equal(result(num(100), num(89), {}, { absTol: 2, relTol: 0.1 }).status, "different");
  assert.equal(result(num(0.3), num(0.4), { tolerances: { value: { absTol: 0 } } }, { absTol: 1 }).status, "different");
  assert.throws(() => compare(num(1), num(1), {}, { absTol: -1 }), /nonnegative/);
  assert.throws(() => compare(num(1), num(1), {}, { relTol: NaN }), /nonnegative/);
});

test("exact integers and currency do not pass through binary floating point", () => {
  const whole = v => series("wholeNumber", v), fixed = v => series("fixedDecimal", v);
  const a = whole(9007199254740993n), b = whole("9007199254740992");
  assert.equal(result(a, whole("9007199254740993")).status, "match");
  assert.equal(result(a, b, {}, { relTol: 1 }).status, "different");
  assert.equal(result(a, whole(Number.MAX_SAFE_INTEGER + 1)).status, "inconclusive");
  const c = fixed("922337203685477.5807"), d = fixed("922337203685477.5806");
  assert.equal(result(c, d, {}, { absTol: 1 }).status, "different");
  assert.equal(result(c, d, { tolerances: { value: { absTol: "0.0001" } } }).status, "match");
  assert.equal(result(c, fixed(922337203685477.5807)).status, "inconclusive");
  assert.equal(result(c, fixed("1.00001")).status, "inconclusive");
});

test("coverage, assertions, execution and mapping completeness cannot masquerade as matches or differences", () => {
  const coverage = { id: "baseline", status: "covered" };
  const reference = { scenarioId: coverage.id, outputs: { sales: series("wholeNumber", 7) }, complete: true, accounting: [] };
  const candidate = { ...reference, outputs: { sales: series("wholeNumber", 8) } };
  const scenario = options => compareScenario({ coverage, reference, candidate, ...options });
  assert.equal(scenario().status, "different");
  assert.equal(scenario({ candidate: reference }).status, "match");
  assert.equal(scenario({ coverage: { ...coverage, status: "notCovered", missing: [] } }).status, "notCovered");
  assert.equal(scenario({ coverage: { ...coverage, status: "notApplicable", reason: "Not supported" } }).status, "notApplicable");
  const assertion = [{ output: "sales", kind: "nonempty" }];
  const invalid = assessMeaningfulness(assertion, { sales: { rowCount: 0 } });
  assert.equal(scenario({ meaningfulness: invalid }).status, "invalidTestCase");
  assert.equal(scenario({ meaningfulness: assessMeaningfulness(assertion, {}) }).reason, "notObserved");
  assert.equal(scenario({ reference: { status: "executionFailed" } }).status, "executionFailed");
  assert.equal(scenario({ candidate: undefined }).reason, "missingEvidence");
  assert.equal(scenario({ candidate: { ...reference, scenarioId: "select:other" } }).reason, "scenarioMismatch");
  assert.equal(scenario({ reference: { ...reference, complete: false } }).reason, "incompleteMapping");
  assert.equal(scenario({ candidate: { ...reference, complete: false } }).status, "inconclusive");
});

test("split and fused results compare by named output, including actual exclusion and unmapped evidence", () => {
  const coverage = { id: "baseline", status: "covered" };
  const plan = requests => ({ version: 1, scenarioId: coverage.id, requests });
  const columns = [{ from: "id" }, { from: "value" }];
  const parts = [["sales", "private A", 5], ["sales", "private B", 2], ["margin", "private A", null]];
  const reference = mapQueryResults(plan(parts.map(([output, key], i) => ({
    id: String(i), dax: `EVALUATE ROW("id", "${key}", "value", [${output}])`,
    resultSets: [{ id: "main", mappings: [{ output, columns }] }],
  }))), parts.map(([, key, amount], i) => ({
    requestId: String(i), resultSet: "main", table: table([[key, amount]]),
  })));
  const fused = plan([{
    id: "private request", dax: "EVALUATE UNION(SalesDetails, MarginDetails, RetiredDetails)",
    resultSets: [{
      id: "main", mappings: ["sales", "margin"].map(output => ({
        output, where: { column: "kpi", equals: output }, columns: [...columns].reverse(),
      })),
      excludeColumns: [{ column: "sort", reason: "private reason" }],
      excludeRows: [{ where: { column: "kpi", equals: "retired" }, reason: "private reason" }],
    }],
  }]);
  function run(rows) {
    const mapped = mapQueryResults(fused, [{
      requestId: "private request", resultSet: "main",
      table: table(rows.map((row, i) => [...row, i]), [{ name: "kpi", type: "text" }, id, value,
        { name: "sort", type: "wholeNumber" }]),
    }]);
    const candidate = { ...mapped, status: "captured", elapsedMs: 123, queryCount: 1 };
    return compareScenario({ coverage, reference, candidate });
  }
  const report = run([...parts].reverse().concat([["retired", "private C", 7]]));
  assert.equal(report.status, "match");
  assert.deepEqual(report.exclusions, { reference: { rows: 0, columns: 0 }, candidate: { rows: 1, columns: 1 } });
  assert.doesNotMatch(JSON.stringify(report), /private/);
  assert.equal(run([...parts, ["unexpected", "private D", 3]]).reason, "incompleteMapping");
  const changed = run([parts[0], parts[1], ["margin", "private A", 0]]);
  assert.equal(changed.status, "different");
  assert.equal(changed.comparison.outputs.sales.status, "match");
  assert.equal(changed.comparison.outputs.margin.status, "different");
});
