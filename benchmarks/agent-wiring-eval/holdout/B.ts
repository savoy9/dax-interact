import type { ResolvedInteractionConfiguration, ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import { DaxClient, fromFabric } from "dax-interact";

const client = new DaxClient({
  runtimeUrl: import.meta.env.VITEST ? undefined : new URL("/dax/_framework/dotnet.js", location.origin).href,
});

export async function rewrite(_id: string, dax: string, config: ResolvedInteractionConfiguration,
  state: ResolvedTargetInteractions) {
  const result = await client.rewrite(dax, fromFabric(config.fields, state));
  if (result.status === "refused") throw new Error(JSON.stringify(result.diagnostics));
  return result.dax;
}
