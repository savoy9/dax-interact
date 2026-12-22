import type { SemanticModelQueryResult } from "@microsoft/rayfin-connector-fabric-semanticmodel";

export type Cursor = { values: [number]; stateHash: string };
export type Request =
  | { target: "accounts"; filter?: "blank" }
  | { target: "accounts"; filter: "contains" | "startsWith"; term: string }
  | { target: "accounts"; filter: "topN"; month: string; count: number }
  | { target: "detail"; direction: "asc" | "desc"; cursor?: Cursor }
  | { target: "packet"; month: string };
export type Result =
  | { status: "ok"; rows: Extract<SemanticModelQueryResult, { status: "success" }>["table"]["rows"]; next?: Cursor }
  | { status: "refused" | "degraded"; diagnostics: { code: string; message: string }[] };
