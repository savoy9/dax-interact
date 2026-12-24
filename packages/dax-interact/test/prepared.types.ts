import { DaxClient, type PreparedRequest, type PreparedQuery, type QueryAnalysis, type RewriteInspection, type RewriteResult } from "dax-interact";

const client = new DaxClient({ onInspect(event) {
  const { query, request, result }: RewriteInspection = event;
  query.dax.toUpperCase();
  request.filters?.map(filter => filter.kind);
  if (result.status !== "refused") result.dax.toUpperCase();
} });
const prepared: PreparedQuery = await client.prepare('EVALUATE ROW("Count", 1)');
const analysis: QueryAnalysis = prepared.analysis;
const request: PreparedRequest = { explain: true };
const result: RewriteResult = await prepared.rewrite(request);
if (result.status !== "refused") result.dax.toUpperCase();
const configured = { ...request, config: { parameters: {} } };
await client.rewrite('EVALUATE ROW("Count", 1)', configured);
// @ts-expect-error Prepared queries already have a fixed binding configuration.
await prepared.rewrite(configured);
// @ts-expect-error Numeric engine handles are not part of the SDK.
await client.rewrite(prepared.handle);
prepared.release();
client.dispose();
