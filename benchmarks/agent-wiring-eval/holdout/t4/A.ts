import { compileDaxFilters, type ResolvedInteractionConfiguration,
  type ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import type { Request, Result } from "./controls";

export function rewrite(dax: string, request: Request,
  config: ResolvedInteractionConfiguration, state: ResolvedTargetInteractions):
  { query: string; stateHash?: string } | Extract<Result, { diagnostics: unknown }> {
  if (request.target === "packet") {
    if (!/\bUNION\s*\(/i.test(dax)) throw new Error("Unexpected packet template.");
    return { status: "refused", diagnostics: [
      { code: "UNSUPPORTED_PACKET", message: "Cannot scope Month to Sales alone in a fused UNION." },
    ] };
  }
  if (request.target === "detail") {
    const { cursor, direction } = request;
    const stateHash = `detail:${direction}`;
    if (cursor && (cursor.stateHash !== stateHash || !Number.isSafeInteger(cursor.values[0])))
      throw new Error("Invalid Detail cursor.");
    const sorted = dax.replace(/ORDER BY \[RowId\] ASC\s*$/, `ORDER BY [RowId] ${direction.toUpperCase()}`);
    return { query: cursor ? `${sorted}\nSTART AT ${cursor.values[0]}` : sorted, stateHash };
  }
  const marker = "/*__FILTER_ARGUMENTS__*/";
  if (dax.split(marker).length !== 2) throw new Error("Missing or duplicate accounts marker.");
  const filters = compileDaxFilters(config, state).getFilters("baseline").join(", ");
  return { query: dax.replace(marker, () => filters ? `${filters}, ` : "") };
}
