import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { InteractiveQuery } from "./contracts.js";
import { hasDefault, projectConfig } from "./json.js";
import { registerFabricTarget, type FabricTargetOptions, type FabricTargetState } from "./target.js";

const useCommitEffect = typeof window === "undefined" ? useEffect : useLayoutEffect;

function registrationKey(query: string | InteractiveQuery) {
  if (typeof query === "string") return JSON.stringify(query);
  const { dax, defaultDax } = query;
  try {
    // JSON normally collapses invalid numeric bindings into valid DAX blanks.
    return JSON.stringify({ dax, defaultDax, ...projectConfig(query, false) }, (_, value) =>
      typeof value === "number" && !Number.isFinite(value) ? { nonFinite: String(value) } : value);
  } catch (error) {
    if (!(error instanceof TypeError)) throw error;
    // DaxClient can bypass projection for defaultDax even with a malformed binding.
    const defaults = Object.entries(query.parameters ?? {}).map(([name, b]) => [name, hasDefault(b)]);
    return JSON.stringify({ dax, defaultDax, defaults, invalid: error.message });
  }
}

export function useFabricTarget<T>(
  { manager, targetId, client, query, execute }: FabricTargetOptions<T>,
): FabricTargetState<T> {
  const executor = useRef(execute);
  useCommitEffect(() => { executor.current = execute; }, [execute]);
  const queryKey = registrationKey(query);
  const options = useMemo(() => ({
    manager, targetId, client, query, execute: (dax: string) => executor.current(dax),
  }), [manager, targetId, client, queryKey]);
  const [current, setCurrent] = useState<{ options: FabricTargetOptions<T>; state: FabricTargetState<T> }>();
  useCommitEffect(() => registerFabricTarget(options, state => setCurrent({ options, state })), [options]);
  return current?.options === options ? current.state : { status: "loading" };
}
