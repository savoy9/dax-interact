import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { fromFabric, normalizeHighlightResult } from "dax-interact";
import { registerFabricTarget } from "dax-interact/target";

export function createManager() {
  return new InteractionManager({
    semanticModelId: "demo",
    fields: {
      region: { table: "Orders", column: "Region", dataType: "string" },
      channel: { table: "Orders", column: "Channel", dataType: "string" },
    },
    components: {
      regions: { kind: "slicer" }, channels: { kind: "visual" },
      grid: { kind: "grid" }, chart: { canHighlight: true },
    },
    rules: [
      { sourceId: "regions", targetId: "grid", targetEffect: "filter" },
      { sourceId: "regions", targetId: "chart", targetEffect: "filter" },
      { sourceId: "channels", targetId: "grid", targetEffect: "none" },
      { sourceId: "channels", targetId: "chart", targetEffect: "highlight" },
    ],
  });
}

export function watchGrid(manager, client, query, connector, onState) {
  return registerFabricTarget({
    manager, targetId: "grid", fields: manager.configuration.fields, client, query, onState,
    execute: async dax => (await connector.executeQuery({ query: dax })).table,
  });
}

export const chartBinding = {
  groupingKeys: [{ name: "Product" }],
  highlightOutputs: [{ name: "Sales" }],
};

export async function loadChart(manager, prepared, connector, binding) {
  const state = manager.getTargetState("chart");
  const request = fromFabric(manager.configuration.fields, state);
  const { groupingKeys, highlightOutputs } = binding;
  const rewrite = await prepared.rewrite(state.highlight
    ? { ...request, highlightOutputs, highlightMode: "dualQuery" }
    : request);
  if (rewrite.status !== "ok") return { rewrite };

  const execute = async query => (await connector.executeQuery({ query })).table;
  const data = normalizeHighlightResult({
    analysis: prepared.analysis, groupingKeys, highlightOutputs,
    appliedStrategy: rewrite.appliedStrategy, addedOutputColumns: rewrite.addedOutputColumns,
    table: await execute(rewrite.dax),
    highlightTable: rewrite.highlightDax === undefined ? undefined : await execute(rewrite.highlightDax),
  });
  return { rewrite, data };
}
