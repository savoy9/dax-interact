import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import type { Charts } from "./chartModel";
import { queries, type Bar, type Controls } from "./report";
import { loadChart } from "./rewrite";

const manager = new InteractionManager({
  semanticModelId: "spaceparts",
  fields: {
    KeyAccount: { table: "Customers", column: "Key Account Name", dataType: "string" },
    Type: { table: "Product Type", column: "Type", dataType: "string" },
  },
  components: {
    accounts: { kind: "visual", selectableFields: ["KeyAccount"], canHighlight: true },
    types: { kind: "visual", selectableFields: ["Type"], canHighlight: true },
    trend: { kind: "visual", selectableFields: [], canHighlight: true },
  },
});

export async function load(bar?: Bar, _slicers?: Controls): Promise<Charts> {
  manager.clearAll();
  if (bar) manager.replaceSourceSelection(bar.field === "Type" ? "types" : "accounts", [{
    predicates: [{ type: "set", fieldId: bar.field, values: [{ kind: "value", value: bar.value }] }],
  }]);
  const [accounts, types, trend] = await Promise.all((["accounts", "types", "trend"] as const)
    .map(id => loadChart(queries[id], manager.configuration, manager.getTargetState(id))));
  return { accounts, types, trend };
}
