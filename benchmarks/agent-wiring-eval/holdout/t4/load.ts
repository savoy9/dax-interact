import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import type { Request, Result } from "./controls";
import { executeQuery } from "./salesModel";
import { rewrite } from "./rewrite";

const manager = new InteractionManager({
  semanticModelId: "spaceparts",
  fields: {
    month: { table: "Date", column: "Year Month", dataType: "string" },
    account: { table: "Customers", column: "Key Account Name", dataType: "string" },
    sales: { kind: "measure", table: "Invoices", measure: "Net sales EUR" },
  },
  components: {
    months: { kind: "slicer", selectableFields: ["month"], receivesInteractionsByDefault: false },
    selection: { kind: "slicer", selectableFields: ["account"], rankingFields: ["sales"],
      receivesInteractionsByDefault: true },
    accounts: { kind: "visual", selectableFields: [], canHighlight: false },
  },
});

export async function load(dax: string, request: Request): Promise<Result> {
  manager.clearAll();
  if ("month" in request) {
    manager.replaceSourceSelection("months", [{ predicates: [
      { type: "set", fieldId: "month", values: [{ kind: "value", value: request.month }] },
    ] }]);
  }
  if (request.target === "accounts" && request.filter) {
    manager.replaceSourceSelection("selection", [{ predicates: [
      request.filter === "topN"
        ? { type: "topN", fieldId: "account", count: request.count, direction: "top", orderByFieldId: "sales" }
        : "term" in request
          ? { type: "text", fieldId: "account", operator: request.filter, terms: [request.term],
              match: "any", caseSensitive: false }
          : { type: "set", fieldId: "account", values: [{ kind: "blank" }] },
    ] }]);
  }
  const plan = await rewrite(dax, request, manager.configuration, manager.getTargetState("accounts"));
  if ("status" in plan) return plan;
  const { query, stateHash } = plan;
  const result = await executeQuery({ query });
  if (result.status === "error") throw new Error(result.error.message);
  const { rows } = result.table;
  if (request.target === "accounts") return { status: "ok", rows };
  if (rows.length <= 2) return { status: "ok", rows };
  const key = rows[2][0];
  if (typeof key !== "number" || !stateHash) throw new Error("Missing Detail cursor.");
  return { status: "ok", rows: rows.slice(0, 2), next: { values: [key], stateHash } };
}
