import { compileDaxFilters, type ResolvedInteractionConfiguration,
  type ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import type { Target } from "./report";

export function rewrite(id: Target, dax: string, config: ResolvedInteractionConfiguration,
  state: ResolvedTargetInteractions) {
  if (id === "months" || id === "systems" || id === "productTypes") return dax;
  const marker = dax.includes("/*__AFTER_TABLE__*/") ? "/*__AFTER_TABLE__*/" : "/*__FILTER_ARGUMENTS__*/";
  if (dax.split(marker).length !== 2) throw new Error(`Missing or duplicate marker: ${id}`);
  const filters = compileDaxFilters(config, state).getFilters("baseline").join(", ");
  const afterTable = marker === "/*__AFTER_TABLE__*/" || id === "kpis" || id === "detailRows" || id === "detailTotals";
  return dax.replace(marker, () => !filters ? "" : afterTable ? `, ${filters}` : `${filters}, `);
}
