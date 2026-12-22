import type { InteractionConfiguration, InteractionManager } from "@microsoft/fabric-interaction-manager";
import type { InteractiveQuery, PreparedQuery, RewriteResult } from "./contracts.js";
import { canBypass } from "./bypass.js";
import { fromFabric } from "./fabric.js";
import { configJson } from "./json.js";
import { DaxClient, DaxInputError } from "./runtime.js";

export type FabricTargetState<T> =
  | { status: "loading" }
  | { status: "success"; data: T; rewrite: RewriteResult }
  | { status: "refused"; rewrite: Extract<RewriteResult, { status: "refused" }> }
  | { status: "error"; error: unknown; rewrite?: RewriteResult };

export interface FabricTargetOptions<T> {
  manager: Pick<InteractionManager, "subscribeTarget" | "getTargetState">;
  targetId: string;
  fields: InteractionConfiguration["fields"];
  client: DaxClient;
  query: string | InteractiveQuery;
  execute: (dax: string) => Promise<T>;
  onState?: (state: FabricTargetState<T>) => void;
}

function observerError(error: unknown) {
  console.error("dax-interact target observer failed", error);
}

function eligible(template: InteractiveQuery) {
  if (template.defaultDax !== undefined && template.parameters) {
    // Invalid defaults must go through prepare for a structured refusal, not defaultDax.
    try { configJson(template); }
    catch (error) {
      if (error instanceof TypeError) return false;
      throw error;
    }
  }
  return canBypass(template);
}

export function registerFabricTarget<T>({ manager, targetId, fields, client, query, execute, onState }: FabricTargetOptions<T>) {
  const template = typeof query === "string" ? { dax: query } : query;
  let generation = 0;
  let closed = false;
  let plan: PreparedQuery | undefined;
  let preparing: Promise<PreparedQuery> | undefined;

  async function prepare() {
    try {
      const prepared = await client.prepare(template);
      if (closed) prepared.release();
      else plan = prepared;
      return prepared;
    } finally {
      preparing = undefined;
    }
  }

  async function refresh() {
    if (closed) return;
    const id = ++generation;
    const current = () => !closed && id === generation;
    function publish(state: FabricTargetState<T>) {
      if (!current()) return;
      try { Promise.resolve(onState?.(state)).catch(observerError); }
      catch (error) { observerError(error); }
    }

    publish({ status: "loading" });
    let rewrite: RewriteResult | undefined;
    try {
      if (!current()) return;
      const state = manager.getTargetState(targetId);
      if (state.highlight) throw new Error("Fabric target loading does not support highlights.");
      if (!state.filters.length && eligible(template)) {
        rewrite = await client.rewrite(template);
      } else {
        const request = fromFabric(fields, state);
        const prepared = plan ?? await (preparing ??= prepare());
        if (!current()) return;
        rewrite = await prepared.rewrite(request);
      }
    } catch (error) {
      if (!(error instanceof DaxInputError)) return publish({ status: "error", error });
      rewrite = error.result;
    }
    if (!current()) return;
    if (rewrite.status === "refused") return publish({ status: "refused", rewrite });
    try {
      const data = await execute(rewrite.dax);
      publish({ status: "success", data, rewrite });
    } catch (error) {
      publish({ status: "error", error, rewrite });
    }
  }

  const unsubscribe = manager.subscribeTarget(targetId, refresh);
  void refresh();
  return () => {
    if (closed) return;
    closed = true;
    unsubscribe();
    plan?.release();
  };
}
