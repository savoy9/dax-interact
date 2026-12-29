import type { ResolvedInteractionConfiguration, ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import { DaxClient, fromFabric, normalizeHighlightResult } from "dax-interact";
import { executeQuery, type Series } from "./chartModel";
import schema from "./schema.json?raw";

const client = DaxClient.fromCachedSchema(schema);
const metrics = new Set(["Sales", "Budget", "Attainment", "BudgetGap", "OTD", "ReturnsPct", "Lines"]);

export async function loadChart(dax: string, config: ResolvedInteractionConfiguration,
  state: ResolvedTargetInteractions): Promise<Series> {
  const highlightOutputs = state.highlight ? (await client.analyzeQuery(dax)).outputColumns
    .filter(column => metrics.has(column.name)).map(({ name }) => ({ name })) : undefined;
  const result = await client.rewrite(dax, { ...fromFabric(config.fields, state), highlightMode: "auto", highlightOutputs });
  if (result.status === "refused") throw new Error(JSON.stringify(result.diagnostics));
  const table = await executeQuery({ query: result.dax, highlight: false });
  if (!state.highlight) return { all: table };
  const highlightTable = result.highlightDax === undefined ? undefined
    : await executeQuery({ query: result.highlightDax, highlight: true });
  const { all, highlighted } = normalizeHighlightResult({
    appliedStrategy: result.appliedStrategy, table, highlightTable,
    groupingKeys: ["Group"], measures: [{ name: "Sales" }],
  });
  return { all, highlighted };
}
