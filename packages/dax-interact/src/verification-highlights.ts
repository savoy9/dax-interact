import type { QueryBinding } from "./contracts.js";
import { alignHighlights, DuplicateHighlightKey, InvalidHighlightRow, MissingHighlightColumn, MissingHighlightPair,
  type SelectedHighlightOptions } from "./highlights.js";
import { compareLogicalOutputs, type ComparisonResult, type NumericTolerance, type OutputPolicy } from "./verification-comparison.js";
import type { LogicalCell, LogicalTable } from "./verification-mapping.js";
import { cell, signature } from "./verification-values.js";

/** One author binding and resolved interaction state for both observations. */
export interface HighlightContract extends Pick<QueryBinding, "groupingKeys" | "highlightOutputs"> {
  analysis: SelectedHighlightOptions["analysis"];
  active: boolean;
  /** Host-supplied identity, independent of the observed cache entry and of replay freshness. */
  expectedBaselineId?: string;
}

export interface HighlightObservation extends Pick<SelectedHighlightOptions,
  "appliedStrategy" | "connectorMapping" | "addedOutputColumns" | "pairedPresence"> {
  table: LogicalTable;
  highlightTable?: LogicalTable;
  cachedBaseline?: { id: string; table: LogicalTable };
  physicalQueryCount: number;
}

interface Aligned {
  issue?: never;
  keys: string[];
  keyPositions: number[];
  selectedPositions: number[];
  baseline: LogicalTable;
  highlighted: LogicalTable;
  matched: (boolean | null)[] | null;
  missingMembership: boolean;
  extraSubsetRows: number[];
}
type EvidenceIssue = "interactionState" | "baselineIdentity" | "missingTable" | "missingColumns" | "missingPairs" |
  "duplicateIdentity" | "invalidRow";
type Evidence = Aligned | { issue: EvidenceIssue };
type Issue = EvidenceIssue | "missingMembership" | "extraSubsetRows";

export interface HighlightComparison extends ComparisonResult {
  physicalQueryCounts: { reference: number; candidate: number };
  issues: { reference: Issue[]; candidate: Issue[] };
}

// The connector normalizer expects exact large IDs as strings, not JS numbers.
function connectorTable({ columns, rows }: LogicalTable) {
  if (!logicalRows(rows, columns.length)) throw new InvalidHighlightRow("Expected rectangular scalar rows.");
  if (!rows.some(row => row.some(cell => typeof cell === "bigint"))) return { columns, rows };
  return { columns, rows: rows.map(row => row.map((cell, i) =>
    typeof cell === "bigint" && (columns[i]?.type === "wholeNumber" || columns[i]?.type === "fixedDecimal")
      ? String(cell) : cell)) };
}

function logicalRows(rows: readonly (readonly unknown[])[], width: number): rows is LogicalCell[][] {
  return Array.isArray(rows) && rows.every(row => Array.isArray(row) && row.length === width &&
    row.every(cell => cell === null || typeof cell === "string" || typeof cell === "boolean" ||
      typeof cell === "bigint" || Number.isFinite(cell)));
}

/** Local, value-bearing evidence. Share the comparison report instead. */
export function highlightEvidence(contract: HighlightContract, observation: HighlightObservation): Evidence {
  const { appliedStrategy, addedOutputColumns, connectorMapping, table, highlightTable, cachedBaseline,
    pairedPresence, physicalQueryCount } = observation;
  if (!Number.isSafeInteger(physicalQueryCount) || physicalQueryCount < 0)
    throw new Error("Expected a nonnegative physical query count.");
  const mode = appliedStrategy?.highlightMode;
  if (!appliedStrategy || mode === "auto" || contract.active !== (mode != null))
    return { issue: "interactionState" };
  const { analysis, groupingKeys, highlightOutputs, expectedBaselineId } = contract;
  if (mode === "highlightOnly" && (!expectedBaselineId?.trim() || expectedBaselineId !== cachedBaseline?.id))
    return { issue: "baselineIdentity" };
  const baseline = mode === "highlightOnly" ? cachedBaseline?.table : table;
  const subset = mode === "dualQuery" ? highlightTable : mode === "highlightOnly" ? table : undefined;
  if (!baseline || !table || (mode === "dualQuery" && !subset)) return { issue: "missingTable" };
  for (const observed of subset ? [baseline, subset] : [baseline]) {
    if (!Array.isArray(observed.columns) ||
        observed.columns.some(c => typeof c?.name !== "string" || !c.name.trim())) return { issue: "missingColumns" };
  }
  if (addedOutputColumns !== undefined && (!Array.isArray(addedOutputColumns) ||
      addedOutputColumns.some(c => !c?.name || (c.role === "highlight" && !c.baseline?.name))))
    return { issue: "missingPairs" };

  let aligned;
  try {
    aligned = alignHighlights({ analysis, groupingKeys, highlightOutputs, appliedStrategy, addedOutputColumns,
      connectorMapping, table: connectorTable(table), highlightTable: highlightTable && connectorTable(highlightTable),
      cachedBaseline: mode === "highlightOnly" && cachedBaseline
        ? { id: cachedBaseline.id, table: connectorTable(baseline) } : undefined,
      expectedBaselineId, pairedPresence });
  } catch (error) {
    if (error instanceof DuplicateHighlightKey) return { issue: "duplicateIdentity" };
    if (error instanceof InvalidHighlightRow) return { issue: "invalidRow" };
    if (error instanceof MissingHighlightColumn) return { issue: "missingColumns" };
    if (error instanceof MissingHighlightPair) return { issue: "missingPairs" };
    throw error;
  }
  const { result, keep, keys, sourceKeys, output, sources, extraSubsetRows } = aligned;
  if (!logicalRows(result.all.rows, keep.length) || !logicalRows(result.highlighted.rows, keep.length))
    return { issue: "invalidRow" };
  const columns = keep.map(i => baseline.columns[i]);
  const keyPositions = keys.map(i => keep.indexOf(i));
  // The visual result intentionally copies baseline metadata. For verification the
  // paired/subset descriptors are evidence, even when every selected value is BLANK.
  const selected = columns.slice();
  const source = subset ?? table;
  output.forEach((position, i) => {
    selected[position] = { name: columns[position].name, type: source.columns[sources[i]].type };
  });
  if (subset) keyPositions.forEach((position, i) => {
    selected[position] = { name: columns[position].name, type: subset.columns[sourceKeys[i]].type };
  });
  return {
    keys: keyPositions.map(i => columns[i].name),
    keyPositions,
    selectedPositions: output,
    baseline: { columns, rows: result.all.rows },
    highlighted: { columns: selected, rows: result.highlighted.rows },
    matched: result.matched,
    missingMembership: mode === "singleQuery" && pairedPresence === undefined,
    extraSubsetRows,
  };
}

function issues(evidence: Evidence): Issue[] {
  if (evidence.issue) return [evidence.issue];
  const result: Issue[] = [];
  if (evidence.missingMembership) result.push("missingMembership");
  if (evidence.extraSubsetRows.length) result.push("extraSubsetRows");
  return result;
}

function membership({ baseline, keyPositions, matched, missingMembership }: Aligned): LogicalTable | undefined {
  if (!matched || missingMembership) return;
  return {
    columns: [...keyPositions.map(i => ({ ...baseline.columns[i], name: `key:${baseline.columns[i].name}` })),
      { name: "matched", type: "boolean" }],
    rows: baseline.rows.map((row, i) => [...keyPositions.map(k => row[k]), matched[i]]),
  };
}

// Only an all-BLANK paired row can also describe an absent group. Try that
// interpretation on keys where the other observation isn't already all BLANK.
function possibleAbsence(side: Aligned, other: Aligned, contract: HighlightContract): LogicalTable {
  if (!side.missingMembership) return side.highlighted;
  const key = (e: Aligned, row: readonly LogicalCell[]) => signature(
    e.keyPositions.map(i => cell(row[i], e.highlighted.columns[i].type!)!), e.keyPositions.map((_, i) => i));
  const nonblank = new Set(other.highlighted.rows.filter(row => other.selectedPositions.some(i => row[i] !== null))
    .map(row => key(other, row)));
  const rows = side.highlighted.rows.map(row => {
    if (!side.selectedPositions.every(i => row[i] === null) || !nonblank.has(key(side, row))) return row;
    const alternative = row.slice();
    side.selectedPositions.forEach((position, i) => alternative[position] = contract.highlightOutputs[i].missing ?? null);
    return alternative;
  });
  return { ...side.highlighted, rows };
}

/** Compare one resolved interaction. Physical counts and host refresh metadata are not value evidence. */
export function compareHighlightOutputs(contract: HighlightContract, reference: HighlightObservation,
  candidate: HighlightObservation, policy: Omit<OutputPolicy, "keys"> & { tolerance?: NumericTolerance } = {}): HighlightComparison {
  const a = highlightEvidence(contract, reference), b = highlightEvidence(contract, candidate);
  const report = {
    physicalQueryCounts: { reference: reference.physicalQueryCount, candidate: candidate.physicalQueryCount },
    issues: { reference: issues(a), candidate: issues(b) },
  };
  if (a.issue || b.issue) {
    return { ...report, status: !a.issue && b.issue === "duplicateIdentity" ? "different" : "inconclusive",
      outputs: {}, getCounterexample: () => undefined };
  }
  const { tolerance, ...options } = policy;
  const data = { ...options, keys: a.keys };
  const left: Record<string, LogicalTable> = { baseline: a.baseline, highlighted: a.highlighted };
  const right: Record<string, LogicalTable> = { baseline: b.baseline, highlighted: b.highlighted };
  const outputs: Record<string, OutputPolicy> = { baseline: data, highlighted: data };
  const before = membership(a), after = membership(b);
  if (before && after) {
    left.membership = before;
    right.membership = after;
    outputs.membership = { keys: a.keys.map(name => `key:${name}`),
      numericCompatibility: options.numericCompatibility?.filter(name => a.keys.includes(name)).map(name => `key:${name}`) };
  }
  const comparison = compareLogicalOutputs(left, right, { outputs, tolerance });
  if (comparison.outputs.highlighted.reason === "rowMismatch" && (a.missingMembership || b.missingMembership) &&
      contract.highlightOutputs.some(o => o.missing === 0)) {
    const alternative = compareLogicalOutputs({ highlighted: possibleAbsence(a, b, contract) },
      { highlighted: possibleAbsence(b, a, contract) }, { outputs: { highlighted: data }, tolerance });
    if (alternative.status !== "different") {
      return { ...report, ...comparison, status: comparison.outputs.baseline.status === "different" ? "different" : "inconclusive",
        outputs: { ...comparison.outputs, highlighted: { status: "inconclusive" } } };
    }
  }
  const incomplete = report.issues.reference.length || report.issues.candidate.length;
  return { ...report, ...comparison, status: incomplete && comparison.status === "match" ? "inconclusive" : comparison.status };
}
