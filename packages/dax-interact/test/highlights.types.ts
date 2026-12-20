import { normalizeHighlightResult } from "dax-interact";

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
