import { DaxClient, type InteractionRequest, type PreparedQuery, type QueryAnalysis, type RewriteResult } from "dax-interact";

const client = new DaxClient();
const prepared: PreparedQuery = await client.prepare('EVALUATE ROW("Count", 1)');
const analysis: QueryAnalysis = prepared.analysis;
const request: InteractionRequest = { explain: true };
const result: RewriteResult = await prepared.rewrite(request);
if (result.status !== "refused") result.dax.toUpperCase();
// @ts-expect-error Numeric engine handles are not part of the SDK.
await client.rewrite(prepared.handle);
prepared.release();
client.dispose();
