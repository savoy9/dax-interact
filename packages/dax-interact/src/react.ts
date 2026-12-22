import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { configJson, copy } from "./json.js";
import { registerFabricTarget, type FabricTargetOptions, type FabricTargetState } from "./target.js";

// Inline templates and field maps should not resubscribe on every state update.
function queryKey(query: FabricTargetOptions<unknown>["query"]) {
  if (typeof query === "string") return JSON.stringify(query);
  try { return JSON.stringify([query.dax, query.defaultDax, configJson(query)]); }
  catch (error) {
    // Let the client report invalid defaults through the normal refusal path.
    if (!(error instanceof TypeError)) throw error;
    return JSON.stringify([query.dax, query.defaultDax, null, error.message]);
  }
}

export function useFabricTarget<T>(options: FabricTargetOptions<T>): FabricTargetState<T> {
  const { manager, client, targetId, query, fields } = options;
  const template = queryKey(query);
  const mapping = JSON.stringify(Object.entries(fields).map(([id, field]) => field.kind === "measure"
    ? [id, field.table, field.measure]
    : [id, field.table, field.column, field.dataType, field.groupOnKeys && copy(field.groupOnKeys, key => key)]));
  const latest = useRef(options);
  const registration = useMemo(() => ({ manager, client, targetId, query, fields }),
    [manager, client, targetId, template, mapping]);
  const [published, setPublished] = useState<{ registration: typeof registration; state: FabricTargetState<T> }>();
  useLayoutEffect(() => { latest.current = options; });
  useLayoutEffect(() => registerFabricTarget({
    ...registration,
    execute: dax => latest.current.execute(dax),
    onState: next => {
      setPublished({ registration, state: next });
      return latest.current.onState?.(next);
    },
  }), [registration]);
  return published?.registration === registration ? published.state : { status: "loading" };
}
