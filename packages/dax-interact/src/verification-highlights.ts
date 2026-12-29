import type { QueryBinding } from "./contracts.js";
import { identifierKey } from "./identifiers.js";
import { alignHighlights, DuplicateHighlightKey, InvalidHighlightRow, MissingHighlightColumn, MissingHighlightPair,
  type SelectedHighlightOptions } from "./highlights.js";
import { compareLogicalOutputs, type ComparisonResult, type NumericTolerance, type OutputPolicy } from "./verification-comparison.js";
import type { LogicalCell, LogicalTable } from "./verification-mapping.js";
import { cell, signature } from "./verification-values.js";

/** One author binding and resolved interaction state for both observations. */
export interface HighlightContract extends Pick<QueryBinding, "groupingKeys" | "highlightOutputs"> {
  analysis: SelectedHighlightOptions["analysis"];
  /** The unpacked logical target for scoped highlight pairs. */
  targetId?: string;
  /** Packet-level interaction state, independent of this output's participation. */
  active: boolean;
  inactive?: false;
  /** Host-supplied identity, independent of the observed cache entry and of replay freshness. */
  expectedBaselineId?: string;
}

/** An unpacked header or other unaffected output has no selected values. */
export interface InactiveHighlightContract extends Omit<HighlightContract, "inactive" | "highlightOutputs"> {
  inactive: true;
  highlightOutputs?: never;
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
  if (!Array.isArray(rows)) return false;
  for (const row of rows) {
    if (!Array.isArray(row) || row.length !== width) return false;
    for (const value of row) {
      if (value !== null && typeof value !== "string" && typeof value !== "boolean" &&
          typeof value !== "bigint" && !Number.isFinite(value)) return false;
    }
  }
  return true;
}

function validAdditions(added: HighlightObservation["addedOutputColumns"], width: number,
  analysis: HighlightContract["analysis"]) {
  if (added === undefined) return true;
  if (!Array.isArray(added)) return false;
  const positions = new Set<number>();
  const aliases = new Set<string>();
  const prepared = new Set(analysis.outputColumns.map(c => identifierKey(c.name)));
  // CROSSJOIN pairs follow their own operands. Grouping helpers still lead
  // and unqualified sort aliases still trail the entire projection.
  const leading = added.filter(c => c?.role === "sortHelper" && c.table !== undefined).length;
  const pairs = added.filter(c => c?.role === "highlight");
  const firstSortAlias = width - added.length + leading + pairs.length;
  for (const column of added) {
    if (typeof column?.name !== "string" || !column.name.trim()) return false;
    if (column.table !== undefined && (typeof column.table !== "string" || !column.table.trim())) return false;
    const name = identifierKey(column.name);
    if (column.role === "highlight") {
      if (typeof column.baseline?.name !== "string" || !column.baseline.name.trim()) return false;
      const ids = column.targetIds;
      if (ids !== undefined) {
        if (!Array.isArray(ids) || !ids.length || new Set(ids).size !== ids.length) return false;
        for (const id of ids) if (typeof id !== "string" || !id.trim()) return false;
      }
      if (column.table !== undefined || prepared.has(name) || aliases.has(name)) return false;
      aliases.add(name);
    } else if (column.role !== "sortHelper" ||
        (column.dataType !== undefined && typeof column.dataType !== "string")) return false;
    const { ordinal } = column;
    if (ordinal === null) continue;
    if (!Number.isInteger(ordinal) || ordinal < 0 || ordinal >= width || positions.has(ordinal)) return false;
    if (column.role === "highlight") {
      const preceding = ordinal - leading - pairs.filter(p => p.ordinal !== null && p.ordinal < ordinal).length;
      if (preceding <= (column.baseline.ordinal ?? 0) || ordinal >= firstSortAlias) return false;
    } else if (column.table !== undefined ? ordinal >= leading : ordinal < firstSortAlias) return false;
    positions.add(ordinal);
  }
  return !added.some(c => c.role === "sortHelper" && aliases.has(identifierKey(c.name)));
}

/** Local, value-bearing evidence. Share the comparison report instead. */
export function highlightEvidence(contract: HighlightContract | InactiveHighlightContract, observation: HighlightObservation): Evidence {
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
    if (!Array.isArray(observed.columns)) return { issue: "missingColumns" };
    for (const c of observed.columns)
      if (typeof c?.name !== "string" || !c.name.trim()) return { issue: "missingColumns" };
  }
  if (!validAdditions(addedOutputColumns, baseline.columns.length, analysis)) return { issue: "missingPairs" };

  let aligned;
  try {
    aligned = alignHighlights({ analysis, groupingKeys, highlightOutputs, targetId: contract.targetId, inactive: contract.inactive,
      appliedStrategy, addedOutputColumns,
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
    missingMembership: mode === "singleQuery" && result.matched !== null && pairedPresence === undefined,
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

// A paired BLANK may stand for an absent group. Try that interpretation for
// the whole group, never overwriting an independently different selected value.
function possibleAbsence(side: Aligned, other: Aligned, contract: HighlightContract): LogicalTable {
  if (!side.missingMembership) return side.highlighted;
  if (side.selectedPositions.some((p, i) =>
    cell(contract.highlightOutputs[i].missing ?? null, side.highlighted.columns[p].type!) === undefined))
    return side.highlighted;
  const key = (e: Aligned, row: readonly LogicalCell[]) => signature(
    e.keyPositions.map(i => cell(row[i], e.highlighted.columns[i].type!)!), e.keyPositions.map((_, i) => i));
  const replaceable = (e: Aligned, row: readonly LogicalCell[]) => e.selectedPositions.every((position, i) => {
    if (row[position] === null) return true;
    const value = cell(row[position], e.highlighted.columns[position].type!);
    return contract.highlightOutputs[i].missing === 0 && typeof value === "object" && value?.n === 0n;
  });
  const possibleKeys = new Set(other.highlighted.rows.filter(row =>
    (other.missingMembership && replaceable(other, row)) ||
    other.selectedPositions.every((p, i) => contract.highlightOutputs[i].missing !== 0 || row[p] !== null))
    .map(row => key(other, row)));
  const rows = side.highlighted.rows.map(row => {
    if (!replaceable(side, row) || !possibleKeys.has(key(side, row))) return row;
    const alternative = row.slice();
    side.selectedPositions.forEach((position, i) => alternative[position] = contract.highlightOutputs[i].missing ?? null);
    return alternative;
  });
  return { ...side.highlighted, rows };
}

/** Compare one resolved interaction. Physical counts and host refresh metadata are not value evidence. */
export function compareHighlightOutputs(contract: HighlightContract | InactiveHighlightContract, reference: HighlightObservation,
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
  if (!contract.inactive && comparison.outputs.highlighted.reason === "rowMismatch" && (a.missingMembership || b.missingMembership) &&
      contract.highlightOutputs.some(o => o.missing === 0)) {
    const alternative = compareLogicalOutputs({ highlighted: possibleAbsence(a, b, contract) },
      { highlighted: possibleAbsence(b, a, contract) }, { outputs: { highlighted: data }, tolerance });
    const different = alternative.status === "different";
    return { ...report,
      status: different || comparison.outputs.baseline.status === "different" ? "different" : "inconclusive",
      outputs: { ...comparison.outputs, highlighted: different ? alternative.outputs.highlighted : { status: "inconclusive" } },
      getCounterexample(name) {
        if (name !== "highlighted") return comparison.getCounterexample(name);
        const example = alternative.getCounterexample(name);
        // Use the independent mismatch's indices, but show the actual observations.
        if (example?.reference?.index !== undefined) example.reference.row = a.highlighted.rows[example.reference.index];
        if (example?.candidate?.index !== undefined) example.candidate.row = b.highlighted.rows[example.candidate.index];
        return example;
      } };
  }
  const incomplete = report.issues.reference.length || report.issues.candidate.length;
  return { ...report, ...comparison, status: incomplete && comparison.status === "match" ? "inconclusive" : comparison.status };
}
