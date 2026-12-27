import type { Charts } from "./chartModel";
import { loadChart } from "./highlight";
import { highlightManager } from "./manager";
import { queries, type Bar, type Controls } from "./report";

export async function load(bar?: Bar, slicers?: Controls): Promise<Charts> {
  if (!slicers) throw new Error("Missing report controls.");
  const manager = highlightManager({ ...slicers, bar });
  const [accounts, types, trend] = await Promise.all((["accounts", "types", "trend"] as const)
    .map(id => loadChart(queries[id], manager.configuration, manager.getTargetState(id))));
  return { accounts, types, trend };
}
