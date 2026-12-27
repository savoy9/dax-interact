import { compileDaxFilters, createHighlightData, type ResolvedInteractionConfiguration,
  type ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import { executeQuery, type Series } from "./chartModel";

export async function loadChart(dax: string, config: ResolvedInteractionConfiguration,
  state: ResolvedTargetInteractions): Promise<Series> {
  const filters = compileDaxFilters(config, state);
  const afterTable = dax.includes("/*__AFTER_TABLE__*/");
  const marker = afterTable ? "/*__AFTER_TABLE__*/" : "/*__FILTER_ARGUMENTS__*/";
  if (dax.split(marker).length !== 2) throw new Error("Missing or duplicate chart marker.");
  const run = (mode: "baseline" | "highlight") => {
    const args = filters.getFilters(mode).join(", ");
    const query = dax.replace(marker, () => !args ? "" : afterTable ? `, ${args}` : `${args}, `);
    return executeQuery({ query, highlight: mode === "highlight" });
  };
  if (!state.highlight) return { all: await run("baseline") };
  const [all, subset] = await Promise.all([run("baseline"), run("highlight")]);
  return createHighlightData(all, subset, ["Group"], { Sales: null }, ["Sales"]);
}
