import type { QueryBinding } from "./contracts.js";
import { alignHighlights, DuplicateHighlightKey, MissingHighlightColumn, type SelectedHighlightOptions } from "./highlights.js";
import { compareLogicalOutputs, type ComparisonResult, type NumericTolerance, type OutputPolicy } from "./verification-comparison.js";
import type { LogicalCell, LogicalTable } from "./verification-mapping.js";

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
function connectorTable(table: LogicalTable) {
  if (!table.rows.some(row => row.some(cell => typeof cell === "bigint"))) return table;
  return { ...table, rows: table.rows.map(row => row.map((cell, i) =>
    typeof cell === "bigint" && (table.columns[i]?.type === "wholeNumber" || table.columns[i]?.type === "fixedDecimal")
      ? String(cell) : cell)) };
}

function logicalRows(rows: unknown[][]): rows is LogicalCell[][] {
  return rows.every(row => row.every(cell => cell === null || typeof cell === "string" || typeof cell === "boolean" ||
    typeof cell === "bigint" || typeof cell === "number"));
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
  if (mode === "singleQuery" && (!addedOutputColumns ||
      addedOutputColumns.filter(c => c.role === "highlight").length !== highlightOutputs.length))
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
    if (error instanceof MissingHighlightColumn) return { issue: "missingColumns" };
    throw error;
  }
  const { result, keep, keys, sourceKeys, output, sources, extraSubsetRows } = aligned;
  if (!logicalRows(result.all.rows) || !logicalRows(result.highlighted.rows)) return { issue: "invalidRow" };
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
  const incomplete = report.issues.reference.length || report.issues.candidate.length;
  return { ...report, ...comparison, status: incomplete && comparison.status === "match" ? "inconclusive" : comparison.status };
}
