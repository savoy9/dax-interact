import type { QueryBinding } from "./contracts.js";
import { alignHighlights, DuplicateHighlightKey, type HighlightTable, type SelectedHighlightOptions } from "./highlights.js";

type Table = HighlightTable<{ name: string; type?: string }>;

/** One author binding and resolved interaction state for both observations. */
export interface HighlightContract extends Pick<QueryBinding, "groupingKeys" | "highlightOutputs"> {
  analysis: SelectedHighlightOptions["analysis"];
  active: boolean;
  /** Host-supplied identity, independent of the observed cache entry and of replay freshness. */
  expectedBaselineId?: string;
}

export interface HighlightObservation extends Pick<SelectedHighlightOptions<Table>,
  "appliedStrategy" | "connectorMapping" | "addedOutputColumns" | "pairedPresence"> {
  table: Table;
  highlightTable?: Table;
  cachedBaseline?: { id: string; table: Table };
  physicalQueryCount: number;
}

export function highlightEvidence(contract: HighlightContract, observation: HighlightObservation) {
  const { appliedStrategy, addedOutputColumns, connectorMapping, table, highlightTable, cachedBaseline,
    pairedPresence, physicalQueryCount } = observation;
  if (!Number.isSafeInteger(physicalQueryCount) || physicalQueryCount < 0)
    throw new Error("Expected a nonnegative physical query count.");
  const mode = appliedStrategy?.highlightMode;
  if (!appliedStrategy || mode === "auto" || contract.active !== (mode != null))
    return { issue: "interactionState" } as const;
  const { analysis, groupingKeys, highlightOutputs, expectedBaselineId } = contract;
  if (mode === "highlightOnly" && (!expectedBaselineId?.trim() || expectedBaselineId !== cachedBaseline?.id))
    return { issue: "baselineIdentity" } as const;
  const baseline = mode === "highlightOnly" ? cachedBaseline?.table : table;
  const subset = mode === "dualQuery" ? highlightTable : mode === "highlightOnly" ? table : undefined;
  if (!baseline || !table || (mode === "dualQuery" && !subset)) return { issue: "missingTable" } as const;

  let aligned;
  try {
    aligned = alignHighlights({ analysis, groupingKeys, highlightOutputs, appliedStrategy, addedOutputColumns,
      connectorMapping, table, highlightTable, cachedBaseline, expectedBaselineId, pairedPresence });
  } catch (error) {
    if (error instanceof DuplicateHighlightKey) return { issue: "duplicateIdentity" } as const;
    throw error;
  }
  const { result, keep, keys, sourceKeys, output, sources, extraSubsetRows } = aligned;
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
    baseline: { columns, rows: result.all.rows },
    highlighted: { columns: selected, rows: result.highlighted.rows },
    matched: result.matched,
    extraSubsetRows,
  };
}
