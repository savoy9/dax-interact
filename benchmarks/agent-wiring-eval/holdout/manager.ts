import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { queries, type Controls, type Target } from "./report";
import { rewrite } from "./rewrite";

const visual = { kind: "visual", selectableFields: [], canHighlight: false } as const;
const slicer = { kind: "slicer", receivesInteractionsByDefault: false } as const;
const manager = new InteractionManager({
  semanticModelId: "spaceparts",
  fields: {
    Month: { table: "Date", column: "Year Month", dataType: "string" },
    System: { table: "Regions", column: "System", dataType: "string" },
    Type: { table: "Product Type", column: "Type", dataType: "string" },
    KeyAccount: { table: "Customers", column: "Key Account Name", dataType: "string" },
  },
  components: {
    months: { ...slicer, selectableFields: ["Month"] },
    systems: { ...slicer, selectableFields: ["System"] },
    productTypes: { ...slicer, selectableFields: ["Type"] },
    accounts: { ...visual, selectableFields: ["KeyAccount"] },
    types: { ...visual, selectableFields: ["Type"] },
    kpis: visual, trend: visual, detailRows: visual, detailTotals: visual,
    drill: { ...slicer, selectableFields: ["KeyAccount", "Type"] },
  },
  rules: [
    { sourceId: "months", targetId: "trend", targetEffect: "none" },
    ...["accounts", "types", "kpis", "trend"].map(targetId =>
      ({ sourceId: "drill", targetId, targetEffect: "none" as const })),
  ],
});

function select(id: string, fieldId: string, values: string[]) {
  if (!values.length) return manager.clearSource(id);
  manager.replaceSourceSelection(id, [{
    predicates: [{ type: "set", fieldId, values: values.map(value => ({ kind: "value", value })) }],
  }]);
}

export async function resolveQueries({ month, systems, productTypes, bar, drill }: Controls) {
  select("months", "Month", month ? [month] : []);
  select("systems", "System", systems);
  select("productTypes", "Type", productTypes);
  const active = bar?.field === drill?.field ? undefined : bar;
  select("accounts", "KeyAccount", active?.field === "KeyAccount" ? [active.value] : []);
  select("types", "Type", active?.field === "Type" ? [active.value] : []);
  if (drill) select("drill", drill.field, [drill.value]);
  else manager.clearSource("drill");
  const targets: Target[] = drill ? ["detailRows", "detailTotals"]
    : ["months", "systems", "productTypes", "accounts", "types", "kpis", "trend"];
  const configuration = structuredClone(manager.configuration);
  const states = targets.map(id => ({ id, state: structuredClone(manager.getTargetState(id)) }));
  const result = { ...queries };
  for (const { id, state } of states) {
    result[id] = await rewrite(id, queries[id], configuration, state);
  }
  return result;
}
