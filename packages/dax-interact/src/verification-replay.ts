import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { copy } from "./json.js";
import { mapQueryResults, validateQueryPlan, type LogicalTable, type MappedOutputs, type QueryPlan, type QueryRequest,
  type QueryResult } from "./verification.js";
import { compareLogicalOutputs, countExclusions, type ComparisonPolicy as Policy } from "./verification-comparison.js";

type Approval = "approved" | "synthetic";
const contextKeys = ["model", "effectiveIdentity", "securityContext"] as const;
type ContextKey = typeof contextKeys[number];

export interface ExecutionScope {
  model: string;
  effectiveIdentity: string;
  securityContext: string;
  dataVersion?: string;
}

export interface VerificationRun {
  plan: QueryPlan;
  /** Resolved JSON state (including probes), or its stable content identifier. */
  interaction: unknown;
  scope: ExecutionScope;
  /** One call per physical request. Throw on transport or engine errors, including errors inside HTTP 200. */
  runner(request: QueryRequest, scope: Readonly<ExecutionScope>): Promise<{
    resultSets: readonly LogicalTable[];
    clientElapsedMs?: number | null;
    complete?: boolean;
  }>;
}

interface Metrics {
  physicalQueryCount: number;
  clientElapsedMs: number | null;
}
interface Capture extends MappedOutputs {
  status: "captured";
  interaction: unknown;
  scope: ExecutionScope;
  capturedAt: string;
  mappings: readonly Omit<QueryRequest, "dax">[];
  approval?: Approval;
  policy?: Policy;
}
type LocalEvidence = Capture | { status: "executionFailed" | "inconclusive"; error: unknown };

export interface VerificationEvidence {
  metrics: Metrics | null;
  getLocal(): LocalEvidence;
}

function evidence(metrics: Metrics | null, local: LocalEvidence): VerificationEvidence {
  return { metrics, getLocal: () => local };
}

function nonempty(value: unknown): value is string {
  return typeof value === "string" && !!value.trim();
}

function checkScope(scope: ExecutionScope) {
  if (!scope || !contextKeys.every(key => nonempty(scope[key])) ||
      (scope.dataVersion !== undefined && !nonempty(scope.dataVersion)))
    throw new Error("Execution scope needs explicit model, effective identity and security context.");
}

function interactionState(value: unknown): unknown {
  if (value == null || (typeof value === "string" && !nonempty(value)))
    throw new Error("Expected declared interaction state.");
  // Fabric may include absent optional fields (e.g. highlight: undefined).
  // Omit these, but never turn an unsupported selection into a JSON null.
  return JSON.parse(JSON.stringify(value, function (_key, item) {
    if (item === undefined && !Array.isArray(this)) return undefined;
    if (item === null || typeof item === "boolean" || typeof item === "string" || Number.isFinite(item) ||
        Array.isArray(item) || (typeof item === "object" && Object.getPrototypeOf(item) === Object.prototype))
      return item;
    throw new Error("Expected portable interaction values.");
  }));
}

function elapsed(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

// Hosts can reuse buffers and expose non-data properties on their tables.
function snapshot({ columns, rows }: LogicalTable): LogicalTable {
  return {
    columns: copy(columns, ({ name, type }) => ({ name, type })),
    rows: copy(rows, row => copy(row, cell => cell)),
  };
}

export async function runVerification(input: VerificationRun): Promise<VerificationEvidence> {
  const plan = validateQueryPlan(input.plan);
  const interaction = interactionState(input.interaction);
  const { model, effectiveIdentity, securityContext, dataVersion } = input.scope;
  const scope = Object.freeze({ model, effectiveIdentity, securityContext, dataVersion });
  checkScope(scope);
  const results: QueryResult[] = [];
  const metrics: Metrics = { physicalQueryCount: 0, clientElapsedMs: 0 };
  for (const request of plan.requests) {
    metrics.physicalQueryCount++;
    let response;
    try {
      response = await input.runner(structuredClone(request), scope);
    } catch (error) {
      return evidence({ ...metrics, clientElapsedMs: null }, { status: "executionFailed", error });
    }
    const ms = response?.clientElapsedMs;
    metrics.clientElapsedMs = elapsed(ms) && metrics.clientElapsedMs !== null ? metrics.clientElapsedMs + ms : null;
    if (response && "error" in response && response.error != null)
      return evidence(metrics, { status: "executionFailed", error: response.error });
    if (!response || (response.complete !== undefined && response.complete !== true) ||
        !Array.isArray(response.resultSets) || response.resultSets.length !== request.resultSets.length)
      return evidence(metrics, { status: "inconclusive", error: new Error("Incomplete physical result sets.") });
    try {
      for (const [index, { id }] of request.resultSets.entries()) {
        results.push({ requestId: request.id, resultSet: id, table: snapshot(response.resultSets[index]) });
      }
    } catch (error) {
      return evidence(metrics, { status: "inconclusive", error });
    }
  }
  try {
    const mapped = mapQueryResults(plan, results);
    return evidence(metrics, {
      ...mapped, status: "captured", interaction, scope, capturedAt: new Date().toISOString(),
      mappings: plan.requests.map(({ id, resultSets }) => ({ id, resultSets })),
    });
  } catch (error) {
    return evidence(metrics, { status: "inconclusive", error });
  }
}

function requested(capture: Capture) {
  const names = capture.mappings.flatMap(request =>
    request.resultSets.flatMap(set => set.mappings.map(mapping => mapping.output)));
  return [...new Set(names)].sort();
}

function complete(capture: Capture) {
  const outputs = requested(capture);
  return capture.complete === true && !capture.accounting.some(entry =>
    entry.kind === "unmappedColumn" || entry.kind === "unmappedRow") &&
    outputs.length > 0 && outputs.every(nonempty) &&
    isDeepStrictEqual(outputs, Object.keys(capture.outputs).sort());
}

export function compareEvidence(reference: VerificationEvidence, candidate: VerificationEvidence,
  options: { policy?: Policy; acknowledge?: readonly ContextKey[] } = {}) {
  const a = reference.getLocal(), b = candidate.getLocal();
  const left = a.status === "captured" && a.scope.dataVersion;
  const right = b.status === "captured" && b.scope.dataVersion;
  const metrics = { reference: reference.metrics, candidate: candidate.metrics,
    exclusions: { reference: a.status === "captured" ? countExclusions(a) : null,
      candidate: b.status === "captured" ? countExclusions(b) : null },
    freshness: !left || !right ? "unknown" : left === right ? "same" : "different" } as const;
  function unavailable(reason: "executionFailed" | "incomplete" | "interaction" | "outputs" | "scope") {
    return {
      summary: { ...metrics, status: reason === "executionFailed" ? "executionFailed" : "inconclusive", reason } as const,
      getLocal: () => ({ reference: a, candidate: b }),
    };
  }
  if (a.status === "executionFailed" || b.status === "executionFailed") return unavailable("executionFailed");
  if (a.status !== "captured" || b.status !== "captured" || !complete(a) || !complete(b))
    return unavailable("incomplete");
  if (a.scenarioId !== b.scenarioId || !isDeepStrictEqual(a.interaction, b.interaction)) return unavailable("interaction");
  if (!isDeepStrictEqual(requested(a), requested(b))) return unavailable("outputs");
  if (contextKeys.some(key => a.scope[key] !== b.scope[key] && !options.acknowledge?.includes(key)))
    return unavailable("scope");
  const comparison = compareLogicalOutputs(a.outputs, b.outputs, options.policy ?? a.policy);
  return {
    summary: { ...metrics, status: comparison.status },
    getLocal: () => ({ reference: a, candidate: b, comparison }),
  };
}

interface Manifest extends Omit<Capture, "outputs" | "status"> {
  version: 1;
  approval: Approval;
  policy: Policy;
  metrics: Metrics;
  outputs: { name: string; columns: LogicalTable["columns"]; rowCount: number; sha256: string }[];
}

function checkApproval(approval: Approval) {
  if (approval !== "approved" && approval !== "synthetic") throw new Error("Explicit baseline approval required.");
}

function digest(bytes: Uint8Array) {
  return createHash("sha256").update(bytes).digest("hex");
}

function checkBaseline(capture: Capture, policy: Policy) {
  if (!complete(capture) || !policy || typeof policy !== "object" || Array.isArray(policy) ||
      compareLogicalOutputs(capture.outputs, capture.outputs, policy).status !== "match")
    throw new Error("Incomplete or invalid reference evidence.");
  for (const request of capture.mappings) {
    for (const set of request.resultSets) {
      for (const mapping of set.mappings) {
        const { columns } = capture.outputs[mapping.output];
        if (columns.length !== mapping.columns.length || mapping.columns.some(({ from, as }, i) => {
          const name = as ?? (typeof from === "string" ? from : undefined);
          return name !== undefined && name !== columns[i].name;
        })) throw new Error("Saved projection differs from its logical schema.");
      }
    }
  }
}

export async function saveBaseline(directory: string, source: VerificationEvidence,
  { approval, policy }: { approval: Approval; policy?: Policy }) {
  checkApproval(approval);
  const local = source.getLocal();
  if (local.status !== "captured" || !source.metrics) throw new Error("Cannot save failed evidence.");
  policy ??= local.policy ?? {};
  checkBaseline(local, policy);
  const { encodeOutput } = await import("./verification-arrow.js");
  const { outputs, status, ...provenance } = local;
  const manifest: Manifest = { ...provenance, version: 1, approval, policy, metrics: source.metrics, outputs: [] };
  const files = Object.entries(outputs).map(([name, table]) => {
    const bytes = encodeOutput(table);
    manifest.outputs.push({ name, columns: table.columns, rowCount: table.rows.length, sha256: digest(bytes) });
    return bytes;
  });
  const json = JSON.stringify(manifest, (_key, value) => {
    if (typeof value === "number" && !Number.isFinite(value)) throw new Error("Expected finite manifest numbers.");
    return value;
  });
  const write = (file: string, data: string | Uint8Array) =>
    writeFile(join(directory, file), data, { flag: "wx", mode: 0o600 });
  await mkdir(dirname(directory), { recursive: true, mode: 0o700 });
  await mkdir(directory, { mode: 0o700 });
  await write(".gitignore", "*\n");
  for (const [index, bytes] of files.entries()) await write(`${index}.arrow`, bytes);
  // Publish the manifest last. A partial write cannot be replayed as an empty table.
  await write("manifest.json", json);
}

export async function loadBaseline(directory: string): Promise<VerificationEvidence> {
  const { decodeOutput } = await import("./verification-arrow.js");
  try {
    const manifest: Manifest = JSON.parse(await readFile(join(directory, "manifest.json"), "utf8"));
    const { version, approval, metrics, scenarioId, scope, interaction, capturedAt, policy,
      mappings, accounting, complete, outputs } = manifest;
    checkApproval(approval);
    checkScope(scope);
    interactionState(interaction);
    if (version !== 1 || !nonempty(scenarioId) || !nonempty(capturedAt) ||
        !Number.isFinite(Date.parse(capturedAt)) || !Array.isArray(accounting) || !Array.isArray(mappings) ||
        !Array.isArray(outputs) || metrics.physicalQueryCount !== mappings.length ||
        !(metrics.clientElapsedMs === null || elapsed(metrics.clientElapsedMs)))
      throw new Error("Unsupported or incomplete verification manifest.");
    // Validate the same projection contract without storing or executing the physical query.
    validateQueryPlan({ version, scenarioId, requests: mappings.map(request => ({ ...request, dax: "omitted" })) });
    const tables = new Map<string, LogicalTable>();
    for (const [index, { name, columns, rowCount, sha256 }] of outputs.entries()) {
      const bytes = await readFile(join(directory, `${index}.arrow`));
      if (tables.has(name) || digest(bytes) !== sha256) throw new Error("Duplicate or corrupt Arrow output.");
      tables.set(name, decodeOutput(bytes, columns, rowCount));
    }
    const capture: Capture = { status: "captured", scenarioId, scope, interaction, capturedAt, policy, approval,
      mappings, accounting, complete, outputs: Object.fromEntries(tables) };
    checkBaseline(capture, policy);
    return evidence({ physicalQueryCount: metrics.physicalQueryCount, clientElapsedMs: metrics.clientElapsedMs }, capture);
  } catch (error) {
    return evidence(null, { status: "inconclusive", error });
  }
}
