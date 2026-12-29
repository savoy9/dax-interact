import type { assessMeaningfulness, LogicalColumn, LogicalTable, MappedOutputs, ScenarioCoverage, SemanticType } from "./verification.js";

export interface NumericTolerance {
  absTol?: number | string;
  relTol?: number | string;
}

export interface OutputPolicy {
  columns?: readonly LogicalColumn[];
  keys?: readonly string[];
  ordered?: boolean;
  tolerances?: Readonly<Record<string, NumericTolerance>>;
  numericCompatibility?: readonly string[];
}

export interface ComparisonPolicy {
  tolerance?: NumericTolerance;
  outputs?: Readonly<Record<string, OutputPolicy>>;
}

type Reason = "missingReference" | "unexpectedOutput" | "missingOutput" | "invalidSchema" |
  "referenceSchema" | "columnMismatch" | "missingType" | "typeMismatch" | "invalidRow" |
  "duplicateReferenceKey" | "duplicateCandidateKey" | "rowCount" | "missingKey" | "rowMismatch";
type Status = "match" | "different" | "inconclusive";
export interface OutputComparison {
  status: Status;
  reason?: Reason;
}
interface ExampleSide {
  columns: LogicalTable["columns"];
  index?: number;
  row?: LogicalTable["rows"][number];
}
export interface ComparisonResult {
  status: Status;
  outputs: Readonly<Record<string, OutputComparison>>;
  getCounterexample(output: string): { reference?: ExampleSide; candidate?: ExampleSide } | undefined;
}

type ExecutionFailure = { status: "executionFailed" };
type ScenarioEvidence = MappedOutputs | ExecutionFailure;
export interface ScenarioComparisonInput {
  coverage: ScenarioCoverage;
  meaningfulness?: ReturnType<typeof assessMeaningfulness>;
  reference?: ScenarioEvidence;
  candidate?: ScenarioEvidence;
}

function exclusions(side: MappedOutputs) {
  return {
    rows: side.accounting.filter(entry => entry.kind === "excludedRow").length,
    columns: side.accounting.filter(entry => entry.kind === "excludedColumn").length,
  };
}

function failed(side?: ScenarioEvidence): side is ExecutionFailure {
  return !!side && "status" in side && side.status === "executionFailed";
}

export type ScenarioComparison = { scenarioId: string } & (
  | { status: "notCovered" | "notApplicable" | "invalidTestCase" | "executionFailed" }
  | { status: "inconclusive"; reason: "notObserved" | "missingEvidence" | "scenarioMismatch" }
  | { exclusions: Record<"reference" | "candidate", ReturnType<typeof exclusions>> } & (
    | { status: "inconclusive"; reason: "incompleteMapping" }
    | { status: Status; comparison: ComparisonResult }
  )
);

/** Gate comparison on the same covered scenario and complete evidence from both implementations. */
export function compareScenario({ coverage, meaningfulness, reference, candidate }: ScenarioComparisonInput,
  policy: ComparisonPolicy = {}): ScenarioComparison {
  const scenarioId = coverage.id;
  if (coverage.status !== "covered") return { scenarioId, status: coverage.status };
  if (meaningfulness?.status === "invalidTestCase") return { scenarioId, status: "invalidTestCase" };
  if (failed(reference) || failed(candidate)) return { scenarioId, status: "executionFailed" };
  if (meaningfulness?.status === "notObserved")
    return { scenarioId, status: "inconclusive", reason: "notObserved" };
  if (!reference || !candidate)
    return { scenarioId, status: "inconclusive", reason: "missingEvidence" };
  if (reference.scenarioId !== scenarioId || candidate.scenarioId !== scenarioId)
    return { scenarioId, status: "inconclusive", reason: "scenarioMismatch" };
  const summary = { scenarioId, exclusions: { reference: exclusions(reference), candidate: exclusions(candidate) } };
  if (!reference.complete || !candidate.complete)
    return { ...summary, status: "inconclusive", reason: "incompleteMapping" };
  const comparison = compareLogicalOutputs(reference.outputs, candidate.outputs, policy);
  return { ...summary, status: comparison.status, comparison };
}

// Canonical base-ten rationals keep exact keys and inclusive tolerance boundaries.
interface Decimal { n: bigint; d: bigint }
type Cell = Decimal | string | boolean | null;
const zero = { n: 0n, d: 1n };
function decimal(value: unknown): Decimal | undefined {
  if (typeof value === "bigint") return { n: value, d: 1n };
  if (typeof value === "number" && Number.isFinite(value)) value = String(value);
  if (typeof value !== "string" || value.length > 1024) return;
  const match = /^([+-]?)(\d+)(?:\.(\d+))?(?:[eE]([+-]?\d+))?$/.exec(value);
  if (!match) return;
  const [, sign, whole, fraction = "", exponent = "0"] = match;
  if (Math.abs(Number(exponent)) > 1024) return;
  const digits = whole + fraction, significant = digits.replace(/0+$/, "");
  if (!significant) return zero;
  const power = Number(exponent) - fraction.length + digits.length - significant.length;
  const n = BigInt(sign + significant);
  return power >= 0 ? { n: n * 10n ** BigInt(power), d: 1n } : { n, d: 10n ** BigInt(-power) };
}

function tolerance({ absTol = 0, relTol = 0 }: NumericTolerance) {
  const absolute = decimal(absTol), relative = decimal(relTol);
  if (!absolute || !relative || absolute.n < 0n || relative.n < 0n)
    throw new Error("Expected finite nonnegative numeric tolerances.");
  return absolute.n || relative.n ? { absolute, relative } : undefined;
}
type Tolerance = ReturnType<typeof tolerance>;
const abs = (n: bigint) => n < 0n ? -n : n;

function equal(a: Cell, b: Cell, tol: Tolerance) {
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return a === b;
  if (!tol) return a.n === b.n && a.d === b.d;
  const x = a.n * b.d, y = b.n * a.d, distance = abs(x - y);
  const { absolute, relative } = tol;
  return distance * absolute.d <= absolute.n * a.d * b.d ||
    distance * relative.d <= relative.n * (abs(x) > abs(y) ? abs(x) : abs(y));
}

function numeric(type: SemanticType) {
  return type === "wholeNumber" || type === "fixedDecimal" || type === "decimalNumber";
}

function cell(value: unknown, type: SemanticType): Cell | undefined {
  if (value === null) return null;
  if (type === "boolean") return typeof value === "boolean" ? value : undefined;
  if (!numeric(type)) return typeof value === "string" ? value : undefined;
  if (type !== "decimalNumber" && typeof value === "number" && !Number.isSafeInteger(value)) return;
  if (type === "decimalNumber" && typeof value === "bigint") return;
  const parsed = decimal(value);
  if (!parsed || (type === "wholeNumber" && parsed.d !== 1n) ||
      (type === "fixedDecimal" && parsed.d > 10000n)) return;
  return parsed;
}

function signature(row: Cell[], positions: number[]) {
  return JSON.stringify(positions.map(i => {
    const value = row[i];
    return value !== null && typeof value === "object" ? [String(value.n), String(value.d)] : value;
  }));
}

// Reassign earlier matches along an augmenting path. Greedy pairing loses valid
// matches when a later row has a narrower choice of candidates.
function unmatched(left: number[], right: number[], matches: (a: number, b: number) => boolean) {
  const owner = new Map<number, number>(), partner = new Map<number, number>();
  for (const start of left) {
    const queue = [start], via = new Map<number, number>();
    let free: number | undefined;
    search: for (const a of queue) {
      for (const b of right) {
        if (via.has(b) || !matches(a, b)) continue;
        via.set(b, a);
        const next = owner.get(b);
        if (next === undefined) {
          free = b;
          break search;
        }
        queue.push(next);
      }
    }
    if (free === undefined) return start;
    while (free !== undefined) {
      const a = via.get(free)!;
      owner.set(free, a);
      const old = partner.get(a);
      partner.set(a, free);
      free = old;
    }
  }
}

interface Finding extends OutputComparison { left?: number; right?: number }
function different(reason: Reason, left?: number, right?: number): Finding {
  return { status: "different", reason, left, right };
}
function insufficient(reason: Reason, left?: number, right?: number): Finding {
  return { status: "inconclusive", reason, left, right };
}
const match: Finding = { status: "match" };

function groups(rows: Cell[][], positions: number[]) {
  const index = new Map<string, number[]>();
  rows.forEach((row, i) => {
    const key = signature(row, positions);
    const group = index.get(key);
    if (group) group.push(i);
    else index.set(key, [i]);
  });
  return index;
}

function compareRows(a: Cell[][], b: Cell[][], keys: number[] | undefined, ordered: boolean,
  tolerances: Tolerance[]): Finding {
  const same = (i: number, j: number) => a[i].every((v, k) => equal(v, b[j][k], tolerances[k]));
  function compareOrdered() {
    if (a.length !== b.length) return different("rowCount", b.length < a.length ? b.length : undefined,
      a.length < b.length ? a.length : undefined);
    const i = a.findIndex((_, i) => !same(i, i));
    return i < 0 ? match : different("rowMismatch", i, i);
  }
  if (ordered && !keys) return compareOrdered();
  const exact = tolerances.flatMap((tol, i) => tol ? [] : [i]);
  const left = groups(a, keys ?? exact), right = groups(b, keys ?? exact);
  if (keys) {
    for (const group of left.values()) if (group.length > 1) return insufficient("duplicateReferenceKey", group[1]);
    for (const group of right.values()) if (group.length > 1) return different("duplicateCandidateKey", undefined, group[1]);
  }
  if (ordered) return compareOrdered();
  if (a.length !== b.length) {
    const extra = (source: typeof left, other: typeof right) => {
      for (const [key, rows] of source) {
        const count = other.get(key)?.length ?? 0;
        if (rows.length > count) return rows[count];
      }
    };
    return different("rowCount", extra(left, right), extra(right, left));
  }
  for (const [key, rows] of left) {
    const candidates = right.get(key);
    if (!candidates) return different(keys ? "missingKey" : "rowMismatch", rows[0]);
    if (keys) {
      if (!same(rows[0], candidates[0])) return different("rowMismatch", rows[0], candidates[0]);
    } else if (rows.length !== candidates.length) {
      return different("rowMismatch", rows[0], candidates[0]);
    } else if (exact.length !== tolerances.length) {
      const i = unmatched(rows, candidates, same);
      if (i !== undefined) return different("rowMismatch", i);
    }
  }
  return match;
}

function validSchema(columns: readonly LogicalColumn[]) {
  return columns.length > 0 && columns.every(c => typeof c.name === "string" && c.name.trim()) &&
    new Set(columns.map(c => c.name)).size === columns.length;
}
function known(type: SemanticType | undefined): type is SemanticType {
  return type !== undefined && (numeric(type) || ["text", "boolean", "date", "time", "dateTime"].includes(type));
}

function normalize(table: LogicalTable, positions: number[]) {
  const rows: Cell[][] = [];
  for (const row of table.rows) {
    if (!Array.isArray(row) || row.length !== positions.length) return rows.length;
    const cells: Cell[] = [];
    for (const i of positions) {
      const value = cell(row[i], table.columns[i].type!);
      if (value === undefined) return rows.length;
      cells.push(value);
    }
    rows.push(cells);
  }
  return rows;
}

function compareTable(reference: LogicalTable, candidate: LogicalTable,
  policy: OutputPolicy, suite: Tolerance): Finding {
  const expected = policy.columns ?? reference.columns;
  if (!validSchema(expected) || !validSchema(reference.columns) || !validSchema(candidate.columns))
    return insufficient("invalidSchema");
  const positions = (table: LogicalTable) => expected.map(c => table.columns.findIndex(other => c.name === other.name));
  const left = positions(reference), right = positions(candidate);
  if (reference.columns.length !== expected.length || left.includes(-1)) return insufficient("referenceSchema");
  if (candidate.columns.length !== expected.length || right.includes(-1)) return different("columnMismatch");
  const names = expected.map(c => c.name);
  const keys = policy.keys?.map(key => names.indexOf(key));
  const overrides = new Map(Object.entries(policy.tolerances ?? {}));
  const compatible = new Set(policy.numericCompatibility);
  if (keys && (keys.includes(-1) || new Set(keys).size !== keys.length))
    throw new Error("Expected distinct keys in the reference schema.");
  for (const name of [...overrides.keys(), ...compatible]) {
    if (!names.includes(name)) throw new Error("Unknown comparison policy column.");
  }
  const tolerances: Tolerance[] = [];
  for (const [i, column] of expected.entries()) {
    const a = reference.columns[left[i]].type, b = candidate.columns[right[i]].type;
    const type = column.type ?? a;
    if (!known(type) || !known(a) || !known(b)) return insufficient("missingType");
    const allows = (actual: SemanticType) => actual === type ||
      (compatible.has(column.name) && numeric(type) && numeric(actual));
    if (!allows(a)) return insufficient("referenceSchema");
    if (!allows(b)) return different("typeMismatch");
    const override = overrides.get(column.name);
    if ((override || compatible.has(column.name)) && !numeric(type))
      throw new Error("Numeric policy requires a numeric column.");
    if (keys?.includes(i) && override) throw new Error("Comparison keys must be exact.");
    tolerances.push(override ? tolerance(override) : type === "decimalNumber" && !keys?.includes(i) ? suite : undefined);
  }
  const a = normalize(reference, left), b = normalize(candidate, right);
  if (typeof a === "number") return insufficient("invalidRow", a);
  if (typeof b === "number") return insufficient("invalidRow", undefined, b);
  return compareRows(a, b, keys, policy.ordered ?? false, tolerances);
}

/** Compare a single scenario's complete, normalized evidence. No physical-plan metadata is consulted. */
export function compareLogicalOutputs(reference: Readonly<Record<string, LogicalTable>>,
  candidate: Readonly<Record<string, LogicalTable>>, policy: ComparisonPolicy = {}): ComparisonResult {
  const suite = tolerance(policy.tolerance ?? {});
  const a = new Map(Object.entries(reference)), b = new Map(Object.entries(candidate));
  const policies = new Map(Object.entries(policy.outputs ?? {}));
  const names = new Set([...a.keys(), ...b.keys(), ...policies.keys()]);
  const findings = new Map<string, Finding>();
  for (const name of names) {
    const left = a.get(name), right = b.get(name);
    const result = !left ? policies.has(name) ? insufficient("missingReference") : different("unexpectedOutput") :
      !right ? different("missingOutput") : compareTable(left, right, policies.get(name) ?? {}, suite);
    findings.set(name, result);
  }
  const outputs = Object.fromEntries(Array.from(findings, ([name, { status, reason }]) =>
    [name, reason ? { status, reason } : { status }] as const));
  const results = Object.values(outputs);
  const status = results.some(r => r.status === "different") ? "different" :
    !results.length || results.some(r => r.status === "inconclusive") ? "inconclusive" : "match";
  function getCounterexample(output: string) {
    const finding = findings.get(output);
    if (!finding || finding.status === "match") return;
    const side = (table: LogicalTable | undefined, index?: number) => table && ({
      columns: table.columns, index, row: index === undefined ? undefined : table.rows[index],
    });
    return { reference: side(a.get(output), finding.left), candidate: side(b.get(output), finding.right) };
  }
  return { status, outputs, getCounterexample };
}
