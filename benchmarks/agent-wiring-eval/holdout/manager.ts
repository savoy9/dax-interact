import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { queries, type Controls, type Target } from "./report";
import { rewrite } from "./rewrite";

const visual = { kind: "visual", selectableFields: [], canHighlight: false } as const;
const manager = new InteractionManager({
  semanticModelId: "spaceparts",
  fields: {
    Month: { table: "Date", column: "Year Month", dataType: "string" },
    KeyAccount: { table: "Customers", column: "Key Account Name", dataType: "string" },
  },
  components: {
    months: { kind: "slicer", selectableFields: ["Month"], receivesInteractionsByDefault: false },
    accounts: { ...visual, selectableFields: ["KeyAccount"] },
    kpis: visual, types: visual, trend: visual,
  },
  rules: [{ sourceId: "months", targetId: "trend", targetEffect: "none" }],
});

function select(id: string, fieldId: string, value: string) {
  if (!value) return manager.clearSource(id);
  manager.replaceSourceSelection(id, [{
    predicates: [{ type: "set", fieldId, values: [{ kind: "value", value }] }],
  }]);
}

export async function resolveQueries({ month, account }: Controls) {
  select("months", "Month", month);
  select("accounts", "KeyAccount", account);
  const targets = Object.keys(queries) as Target[];
  const configuration = structuredClone(manager.configuration);
  const states = Object.fromEntries(targets.map(id => [id, structuredClone(manager.getTargetState(id))])) as
    Record<Target, ReturnType<typeof manager.getTargetState>>;
  const result = { ...queries };
  for (const id of targets) {
    result[id] = await rewrite(id, queries[id], configuration, states[id]);
  }
  return result;
}
