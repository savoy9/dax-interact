import { useEffect, useMemo, useState } from "react";
import { registerFabricTarget, type FabricTargetOptions, type FabricTargetState } from "./target.js";

export function useFabricTarget<T>(
  { manager, targetId, client, query, execute }: FabricTargetOptions<T>,
): FabricTargetState<T> {
  const options = useMemo(() => ({ manager, targetId, client, query, execute }),
    [manager, targetId, client, query, execute]);
  const [current, setCurrent] = useState<{ options: FabricTargetOptions<T>; state: FabricTargetState<T> }>();
  useEffect(() => registerFabricTarget(options, state => setCurrent({ options, state })), [options]);
  return current?.options === options ? current.state : { status: "loading" };
}
