export * from "./contracts.js";
export * from "./fabric.js";
export {
  normalizeHighlightResult, type HighlightOptions, type HighlightResult, type HighlightTable,
  type SelectedHighlightOptions, type SelectedHighlightResult,
} from "./highlights.js";
export * from "./runtime.js";

import type { CheckResult, InteractiveQuery } from "./contracts.js";
import { DaxClient } from "./runtime.js";

const client = new DaxClient();
export const preload = () => client.preload();
export const fromCachedSchema = DaxClient.fromCachedSchema;
export const analyzeQuery = (query: string | InteractiveQuery, engine = client) => engine.analyzeQuery(query);
export const suggestBindings = (query: string | InteractiveQuery, engine = client) => engine.suggestBindings(query);

export async function checkQueries(queries: Record<string, string | InteractiveQuery>, engine = client): Promise<CheckResult[]> {
  return Promise.all(Object.entries(queries).map(async ([path, query]) => ({ path, analysis: await engine.analyzeQuery(query) })));
}
