import type { ExecuteQueryInput, SemanticModelQueryResult } from "@microsoft/rayfin-connector-fabric-semanticmodel";

// A deterministic Rayfin connector substitute. These small display tables are not a DAX evaluator.
export async function executeQuery({ query }: ExecuteQueryInput): Promise<SemanticModelQueryResult> {
  function table(group: string, rows: [string, number][]): SemanticModelQueryResult {
    return {
      status: "success", requestId: group,
      table: { columns: [{ name: group, dataType: "String" }, { name: "Value", dataType: "Double" }], rows },
    };
  }
  if (query.includes("[Is Complete Billing Month]")) return table("Month", [["2022-06", 18], ["2022-07", 24]]);
  if (query.includes("[Trend Net sales EUR]")) return table("Trend", [["2022-06", 750], ["2022-07", 900]]);
  if (query.includes('"BillingDocument"')) return table("Invoice", [["INV-101", 250], ["INV-102", 700]]);
  if (query.includes('"SourceLastDate"')) return query.includes('"Budget"')
    ? table("KPI", [["Sales", 1650], ["Budget", 1800]])
    : table("Total", [["Sales", 950]]);
  // Filter arguments can name other dimensions; identify each chart by its ordering.
  if (/\[Key Account Name\]\s+ASC/.test(query))
    return table("Key Account", [["Macrohard Systems", 950], ["Orbit", 700]]);
  if (/\[Type\]\s+ASC/.test(query)) return query.includes('"Sales"')
    ? table("Product Type", [["Engine", 1100], ["Other", 550]])
    : table("Type", [["Engine", 20], ["Other", 22]]);
  if (/\[System\]\s+ASC/.test(query)) return table("System", [["East", 18], ["West", 24]]);
  if (query.includes("[Ingestion Row Id]")) {
    const rows = [[101, 6], [205, 1], [309, 4], [418, 2]];
    if (/ORDER\s+BY\s+\[RowId\]\s+DESC/i.test(query)) rows.reverse();
    const start = /START\s+AT\s+(\d+)/i.exec(query);
    const offset = start ? rows.findIndex(([id]) => id === Number(start[1])) : 0;
    if (offset < 0) throw new Error("Unknown Detail cursor.");
    return {
      status: "success", requestId: "detail",
      table: { columns: [{ name: "RowId", dataType: "Double" }, { name: "Quantity", dataType: "Double" }],
        rows: rows.slice(offset) },
    };
  }
  throw new Error(`Unknown SpaceParts query: ${query}`);
}
