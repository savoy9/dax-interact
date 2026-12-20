import { compileDaxFilters, type ResolvedInteractionConfiguration,
  type ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import type { Target } from "./report";

export function rewrite(id: Target, dax: string, config: ResolvedInteractionConfiguration,
  state: ResolvedTargetInteractions) {
  if (id === "months") return dax;
  const marker = "/*__FILTER_ARGUMENTS__*/";
  if (dax.split(marker).length !== 2) throw new Error(`Missing or duplicate marker: ${id}`);
  const filters = compileDaxFilters(config, state).getFilters("baseline").join(", ");
  return dax.replace(marker, () => !filters ? "" : id === "kpis" ? `, ${filters}` : `${filters}, `);
}
