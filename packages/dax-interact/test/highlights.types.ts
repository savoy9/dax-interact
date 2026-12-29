import { defineInteractiveQuery, normalizeHighlightResult, type HighlightOptions, type HighlightResult, type HighlightTable,
  type PreparedQuery, type RewriteResult } from "dax-interact";
import { highlightEvidence, type HighlightContract, type HighlightObservation, type InactiveHighlightContract } from "dax-interact/verification/highlights";

const options = { groupingKeys: [], measures: [{ name: "Sales" }] };
const result = normalizeHighlightResult({
  ...options, appliedStrategy: { highlightMode: "singleQuery" },
  table: {
    caption: "Sales", columns: [{ name: "Sales", format: "$" }, { name: "__hl_Sales", format: "$" }],
    rows: [[20, 5]],
  },
});
const caption: string = result.all.caption;
const format: string = result.highlighted.columns[0].format;
// @ts-expect-error A preserved caption keeps its original type.
const invalid: number = result.highlighted.caption;

const cached = normalizeHighlightResult({
  ...options, appliedStrategy: { highlightMode: "highlightOnly" },
  table: { columns: [{ name: "Sales" }], rows: [[5]], subsetOnly: true },
  cachedBaseline: { id: "page", table: { caption, columns: [{ name: "Sales", format }], rows: [[20]] } },
  expectedBaselineId: "page",
});
const cachedCaption: string = cached.highlighted.caption;
// @ts-expect-error The subset is not the source of visual table metadata.
cached.all.subsetOnly;

const cleared = normalizeHighlightResult({
  ...options, appliedStrategy: {},
  table: { caption, columns: [{ name: "Sales" }], rows: [[20]] },
  cachedBaseline: { id: "other", table: { columns: [{ name: "Sales" }], rows: [] } },
});
const currentCaption: string = cleared.all.caption;

function normalize<T extends HighlightTable>(input: HighlightOptions<T>): HighlightResult<T> {
  return normalizeHighlightResult(input);
}
const table = { caption, columns: [{ name: "Sales", format }], rows: [[5]] };
const typed: HighlightOptions<typeof table> = { ...options, appliedStrategy: {}, table };
const typedCaption: string = normalizeHighlightResult(typed).all.caption;
const typedFormat: string = normalize(typed).highlighted.columns[0].format;

const dual = { ...options, appliedStrategy: { highlightMode: "dualQuery" }, table, highlightTable: table } as const;
const subset = {
  ...options, appliedStrategy: { highlightMode: "highlightOnly" }, table,
  cachedBaseline: { id: "page", table: { columns: table.columns, rows: [[20]] } }, expectedBaselineId: "page",
} as const;
declare const useCache: boolean;
const mixed = normalizeHighlightResult(useCache ? subset : dual);
// @ts-expect-error A cached baseline need not have the subset's caption.
mixed.all.caption.toUpperCase();
if ("caption" in mixed.all) mixed.all.caption.toUpperCase();

const captioned = {
  ...subset, table: { columns: table.columns, rows: [[5]] },
  cachedBaseline: { id: "page", table },
};
const shared = normalizeHighlightResult(useCache ? captioned : dual);
const sharedCaption: string = shared.all.caption;

// @ts-expect-error Literal highlightOnly calls require a cache and expected ID.
normalizeHighlightResult({ ...options, appliedStrategy: { highlightMode: "highlightOnly" }, table });
// @ts-expect-error Measure mapping typos must not silently change replacement behavior.
normalizeHighlightResult({ ...typed, measures: [{ name: "Sales", missingValue: 0 }] });

declare const prepared: PreparedQuery, rewrite: RewriteResult;
declare const observation: HighlightObservation, body: HighlightContract;
const header: InactiveHighlightContract = { active: true, inactive: true, targetId: "geo", analysis: prepared.analysis, groupingKeys: [] };
highlightEvidence(header, observation);
highlightEvidence(body, observation);
// @ts-expect-error An inactive output cannot select the body's measures.
highlightEvidence({ ...header, highlightOutputs: body.highlightOutputs }, observation);
const named = defineInteractiveQuery({
  dax: "EVALUATE ROW(\"Sales\", [Sales])",
  bindings: {
    total: { componentIds: ["summary"], groupingKeys: [], highlightOutputs: [{ ordinal: 0, missing: 0 }] },
  },
  expectedOutputs: prepared.analysis.outputColumns,
});
prepared.rewrite({ highlightOutputs: named.bindings.total.highlightOutputs });
normalizeHighlightResult({ ...named.bindings.total, analysis: prepared.analysis, appliedStrategy: rewrite.appliedStrategy, table });
// @ts-expect-error A named use must select at least one output.
defineInteractiveQuery({ dax: named.dax, bindings: { total: { groupingKeys: [], highlightOutputs: [] } } });
// @ts-expect-error A replacement is either BLANK or zero.
defineInteractiveQuery({ dax: named.dax, bindings: { total: { groupingKeys: [], highlightOutputs: [{ name: "Sales", missing: 1 }] } } });
const selected = {
  analysis: prepared.analysis, addedOutputColumns: rewrite.addedOutputColumns,
  highlightOutputs: [{ ordinal: 0, missing: 0 }], connectorMapping: "ordinal",
} as const;
const aligned = normalizeHighlightResult({ ...selected, appliedStrategy: rewrite.appliedStrategy, table });
const extras: number[] = aligned.extraSubsetRows;
// @ts-expect-error Membership may be unknown even during an active highlight.
const present: boolean = aligned.matched![0];
const fromCache = normalizeHighlightResult({
  ...selected, appliedStrategy: { highlightMode: "highlightOnly" },
  table: { columns: table.columns, rows: [[1]], subsetOnly: true },
  cachedBaseline: { id: "v1", table }, expectedBaselineId: "v1",
});
const fromCacheCaption: string = fromCache.all.caption;

const subsetTable = { columns: table.columns, rows: [[1]] };
const selectedTables = useCache
  ? { appliedStrategy: subset.appliedStrategy, table: subsetTable,
      cachedBaseline: { id: "page", table }, expectedBaselineId: "page" }
  : { appliedStrategy: dual.appliedStrategy, table, highlightTable: subsetTable };
const selectedShared = normalizeHighlightResult({ ...selected, ...selectedTables });
const selectedCaption: string = selectedShared.all.caption;
// @ts-expect-error Mixed calls must still check connector option names.
normalizeHighlightResult({ ...selected, ...selectedTables, connectorMaping: "ordinal" });
// @ts-expect-error A misspelled replacement would silently use BLANK instead of zero.
normalizeHighlightResult({ ...selected, ...selectedTables, highlightOutputs: [{ ordinal: 0, missingValue: 0 }] });

// @ts-expect-error A selected highlightOnly call still requires a cache and independent expected ID.
normalizeHighlightResult({ ...selected, appliedStrategy: { highlightMode: "highlightOnly" }, table });
