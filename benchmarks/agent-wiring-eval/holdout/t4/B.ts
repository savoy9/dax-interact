import type { ResolvedInteractionConfiguration, ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import { DaxClient, fromFabric } from "dax-interact";
import type { Request } from "./controls";

const client = new DaxClient();

export async function rewrite(dax: string, request: Request,
  config: ResolvedInteractionConfiguration, state: ResolvedTargetInteractions) {
  const result = await client.rewrite(dax, request.target === "detail"
    ? { orderBy: [{ alias: "RowId", direction: request.direction }], startAt: request.cursor }
    : fromFabric(config.fields, state));
  if (result.status === "refused") return result;
  if (request.target === "packet") throw new Error("Expected refusal for ambiguous UNION.");
  return { query: result.dax, stateHash: result.stateHash };
}
