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
  if (query.includes('"SourceLastDate"')) return table("KPI", [["Sales", 1650]]);
  if (query.includes("'Product Type'[Type]")) return table("Product Type", [["Engine", 1100], ["Other", 550]]);
  if (query.includes("'Customers'[Key Account Name]")) return table("Key Account", [["Macrohard Systems", 950], ["Orbit", 700]]);
  throw new Error(`Unknown SpaceParts query: ${query}`);
}
