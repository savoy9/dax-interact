import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { registerFabricTarget, type FabricTargetOptions, type FabricTargetState } from "./target.js";

const useCommitEffect = typeof window === "undefined" ? useEffect : useLayoutEffect;

export function useFabricTarget<T>(
  { manager, targetId, client, query, execute }: FabricTargetOptions<T>,
): FabricTargetState<T> {
  const executor = useRef(execute);
  useCommitEffect(() => { executor.current = execute; }, [execute]);
  const queryKey = JSON.stringify(query);
  const options = useMemo(() => ({
    manager, targetId, client, query, execute: (dax: string) => executor.current(dax),
  }), [manager, targetId, client, queryKey]);
  const [current, setCurrent] = useState<{ options: FabricTargetOptions<T>; state: FabricTargetState<T> }>();
  useCommitEffect(() => registerFabricTarget(options, state => setCurrent({ options, state })), [options]);
  return current?.options === options ? current.state : { status: "loading" };
}
