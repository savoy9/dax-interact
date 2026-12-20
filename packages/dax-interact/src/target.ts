import type { InteractionManager } from "@microsoft/fabric-interaction-manager";
import type { InteractiveQuery, RewriteResult } from "./contracts.js";
import { fromFabric } from "./fabric.js";
import type { DaxClient } from "./runtime.js";

export interface FabricTargetOptions<T> {
  manager: InteractionManager;
  targetId: string;
  client: DaxClient;
  query: string | InteractiveQuery;
  execute: (dax: string) => Promise<T>;
}

type Executable = Exclude<RewriteResult, { status: "refused" }>;
export type FabricTargetState<T> =
  | { status: "loading" }
  | { status: "ready"; data: T; rewrite: Executable }
  | { status: "refused"; rewrite: Extract<RewriteResult, { status: "refused" }> }
  | { status: "error"; error: unknown; rewrite?: Executable };

/** Load immediately and on each resolved target change. The caller owns the manager and client. */
export function registerFabricTarget<T>(
  { manager, targetId, client, query, execute }: FabricTargetOptions<T>,
  onState: (state: FabricTargetState<T>) => void,
): () => void {
  let generation = 0;

  async function load(id: number): Promise<void> {
    onState({ status: "loading" });
    let executed: Executable | undefined;
    let result: FabricTargetState<T>;
    try {
      const state = manager.getTargetState(targetId);
      if (state.highlight) throw new Error("Fabric DAX targets support filtering, not cross-highlighting.");
      // Passing the template preserves the cold bypass and uses the client's shared prepared-plan cache.
      const rewrite = await client.rewrite(query, fromFabric(manager.configuration.fields, state));
      if (id !== generation) return;
      if (rewrite.status === "refused") {
        result = { status: "refused", rewrite };
      } else {
        executed = rewrite;
        result = { status: "ready", rewrite, data: await execute(rewrite.dax) };
      }
    } catch (error) {
      result = { status: "error", error, rewrite: executed };
    }
    if (id === generation) onState(result);
  }

  function refresh() {
    void load(++generation).catch(error => console.error("dax-interact observer failed", error));
  }

  const unsubscribe = manager.subscribeTarget(targetId, refresh);
  refresh();
  return () => {
    generation++;
    unsubscribe();
  };
}
