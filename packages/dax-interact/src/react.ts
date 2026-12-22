import { useLayoutEffect, useRef, useState } from "react";
import { canBypass } from "./bypass.js";
import { configJson } from "./json.js";
import { registerFabricTarget, type FabricTargetOptions, type FabricTargetState } from "./target.js";

// Inline templates and field maps should not resubscribe on every state update.
function queryKey(query: FabricTargetOptions<unknown>["query"]) {
  if (typeof query === "string") return JSON.stringify(query);
  try { return JSON.stringify([query.dax, query.defaultDax, configJson(query)]); }
  catch (error) {
    // Let the client report invalid defaults through the normal refusal path.
    if (!(error instanceof TypeError)) throw error;
    return JSON.stringify([query.dax, query.defaultDax, canBypass(query), error.message]);
  }
}

export function useFabricTarget<T>(options: FabricTargetOptions<T>): FabricTargetState<T> {
  const { manager, client, targetId, query, fields } = options;
  const template = queryKey(query);
  const mapping = JSON.stringify(Object.entries(fields).map(([id, field]) => field.kind === "measure"
    ? [id, field.table, field.measure]
    : [id, field.table, field.column, field.dataType, field.groupOnKeys && Array.from(field.groupOnKeys)]));
  const latest = useRef(options);
  const [state, setState] = useState<FabricTargetState<T>>({ status: "loading" });
  useLayoutEffect(() => { latest.current = options; });
  useLayoutEffect(() => registerFabricTarget({
    manager, client, targetId, query, fields,
    execute: dax => latest.current.execute(dax),
    onState: next => {
      setState(next);
      return latest.current.onState?.(next);
    },
  }), [manager, client, targetId, template, mapping]);
  return state;
}
