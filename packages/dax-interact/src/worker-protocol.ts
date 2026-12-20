import type { InteractionRequest, InteractiveQuery, ModelSchema, PreparedQuery, RewriteResult } from "./contracts.js";

export type Command =
  | { kind: "preload"; runtimeUrl: string; schema?: ModelSchema }
  | { kind: "prepare"; query: string | InteractiveQuery }
  | { kind: "rewrite"; handle: number; request: InteractionRequest }
  | { kind: "release"; handle: number };

export type Reply =
  | { kind: "preload" }
  | { kind: "prepare"; value: PreparedQuery }
  | { kind: "rewrite"; value: RewriteResult }
  | { kind: "release"; value: boolean }
  | { kind: "error"; message: string; refusal?: Extract<RewriteResult, { status: "refused" }> };
