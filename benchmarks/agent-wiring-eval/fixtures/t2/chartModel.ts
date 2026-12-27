import type { DataTable } from "@microsoft/fabric-visuals-core";
import { executeQuery as displayQuery } from "./salesModel";

export type Series = { all: DataTable; highlighted?: DataTable };
export type Charts = Record<"accounts" | "types" | "trend", Series>;

// Small display projection for local development, not a DAX evaluator.
export async function executeQuery({ query, highlight }: { query: string; highlight?: boolean }): Promise<DataTable> {
  const result = await displayQuery({ query });
  if (result.status === "error") throw new Error(result.error.message);
  const columns = [{ name: "Group" }, { name: "Sales" }];
  const rows = result.table.rows;
  const subset = new Map(rows.slice(1).map(([label, value]) => [label, Number(value) / 2]));
  if (query.includes('"__hl_Sales"')) return {
    columns: [...columns, { name: "__hl_Sales" }],
    rows: rows.map(([label, value]) => [label, value, subset.get(label) ?? null]),
  };
  return { columns, rows: (highlight ?? /TREATAS\s*\(/i.test(query)) ? [...subset] : rows };
}
