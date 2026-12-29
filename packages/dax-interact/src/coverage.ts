import type { InteractionConfiguration } from "@microsoft/fabric-interaction-manager";
import type { AppliedStrategy, Diagnostic, InteractiveQuery, ModelSchema, PreparedRequest, QueryAnalysis, QueryConfig, RewriteResult } from "./contracts.js";
import { createEngine } from "./engine.js";
import { fromFabric, type SemanticSelection } from "./fabric.js";
import { identifierKey } from "./identifiers.js";
import { configJson, requestJson, schemaJson } from "./json.js";
import type { FabricTargetOptions } from "./target.js";
import { createFabricVerification } from "./verification-fabric.js";

export type CoverageProbe = { kind: "set" | "blank" | "range" | "tuple"; fields: readonly string[] };
interface Association { queryId: string; bindingId?: string }
export interface CoveragePage {
  configuration: InteractionConfiguration;
  registry?: Readonly<Record<string, readonly Association[]>>;
  probes?: Readonly<Record<string, { replaceDefaults?: boolean; add: readonly CoverageProbe[] }>>;
  requireSingleQuery?: readonly string[];
  expected?: readonly { id: string; status: "unchecked" | "refused" | "unreachable"; code: string }[];
}

export interface CoverageInputs {
  /** Project-relative paths for discovery, or host IDs for explicit associations. */
  queries?: Readonly<Record<string, {
    query: string | InteractiveQuery;
    /** Raw project JSON preserves numeric parameter defaults across the WASM boundary. */
    config?: string;
    schema?: ModelSchema | string;
  }>>;
  registrations?: Readonly<Record<string,
    Pick<FabricTargetOptions<unknown>, "targetId" | "query" | "client"> & { bindingId?: string }>>;
}

type Origin = "registered" | "explicit" | "inferred" | "unresolved";
interface Use { queryId?: string; bindingId?: string; association: Origin }
interface Outcome {
  status: "ok" | "fallback" | "unchecked" | "refused" | "unreachable";
  code: string;
  reason: string;
  strategy?: AppliedStrategy;
  diagnostics?: Diagnostic[];
}
export interface CoverageRow extends Use, Outcome {
  id: string;
  sourceId: string;
  probe: CoverageProbe;
  targetId: string;
  effect: "filter" | "highlight";
  accepted: boolean;
  failed: boolean;
}
export interface CoverageReport {
  scope: string;
  sources: (Use & { sourceId: string; missing: string[]; code?: string; reason?: string; failed: boolean })[];
  rows: CoverageRow[];
  failed: boolean;
}

function record(value: object, name: string, keys?: string[]) {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error(`Expected a ${name} record.`);
  if (keys) for (const key of Object.keys(value)) {
    if (!keys.includes(key)) throw new Error(`Unknown ${name} option: ${key}.`);
  }
}

function id(value: string) {
  if (typeof value !== "string" || !value.trim()) throw new Error("Expected a nonempty coverage ID.");
  return value;
}

function probes(page: CoveragePage, source: string, fields: readonly string[]) {
  const override = page.probes && Object.hasOwn(page.probes, source) ? page.probes[source] : undefined;
  if (override !== undefined) record(override, "probe override", ["add", "replaceDefaults"]);
  if (override !== undefined && (!Array.isArray(override?.add) ||
      (override.replaceDefaults !== undefined && typeof override.replaceDefaults !== "boolean")))
    throw new Error(`Invalid probe override for ${source}.`);
  const defaults: CoverageProbe[] = override?.replaceDefaults ? [] : fields.map(f => ({ kind: "set", fields: [f] }));
  const shapes = [...defaults, ...(override?.add ?? [])];
  if (!shapes.length) throw new Error(`Expected at least one probe for ${source}.`);
  const seen = new Set<string>();
  return shapes.map(shape => {
    record(shape, "probe", ["kind", "fields"]);
    const { kind, fields: selected } = shape;
    if (!["set", "range", "blank", "tuple"].includes(kind) || !Array.isArray(selected) ||
        (kind === "tuple" ? selected.length < 2 : selected.length !== 1) || new Set(selected).size !== selected.length ||
        selected.some(f => !fields.includes(f))) throw new Error(`Invalid probe on selectable fields of ${source}.`);
    const key = JSON.stringify([kind, ...selected]);
    if (seen.has(key)) throw new Error(`Duplicate ${kind} probe for ${source}.`);
    seen.add(key);
    const ids = new Set(selected);
    for (const f of ids) for (const k of page.configuration.fields[f].groupOnKeys ?? []) ids.add(k);
    const exact = kind === "set" || kind === "tuple";
    const predicates = (exact ? [...ids] : selected).map((fieldId): SemanticSelection["predicates"][number] => {
      const field = page.configuration.fields[fieldId];
      if (field.kind === "measure") throw new Error(`Expected a column: ${fieldId}.`);
      const value = { string: "example", number: 1, boolean: true, date: "2001-01-01",
        datetime: "2001-01-01T00:00:00" }[field.dataType];
      if (kind === "blank") return { fieldId, type: "blank", operator: "isBlank" };
      if (kind === "range") {
        if (field.dataType === "string" || field.dataType === "boolean") throw new Error(`Invalid range field: ${fieldId}.`);
        return { fieldId, type: "range", min: { kind: "value", value, inclusive: true } };
      }
      return { fieldId, type: "set", values: [{ kind: "value", value }] };
    });
    return { probe: { kind, fields: selected }, required: [...ids], selection: { predicates } };
  });
}

interface Template {
  dax: string;
  config?: string;
  bindings: NonNullable<QueryConfig["bindings"]>;
  schema?: string;
}

function inventory(page: CoveragePage, inputs: CoverageInputs) {
  const templates = new Map<string, Template>();
  const uses = new Map<string, Use[]>();
  const named = new Set<string>();
  const shared = new Map<InteractiveQuery, Template>();
  function associate(component: string, use: Use) {
    const list = uses.get(id(component)) ?? [];
    if (!list.some(u => u.queryId === use.queryId && u.bindingId === use.bindingId)) list.push(use);
    uses.set(component, list);
  }
  function add(queryId: string, query: string | InteractiveQuery, schema?: ModelSchema | string, config?: string) {
    if (templates.has(id(queryId))) throw new Error(`Duplicate query: ${queryId}.`);
    const snapshot = typeof schema === "string" || !schema ? schema : schemaJson(schema);
    if (typeof query !== "string") {
      if (config !== undefined) throw new Error(`Supply config once for ${queryId}.`);
      const existing = shared.get(query);
      if (existing && existing.schema === snapshot) {
        templates.set(queryId, existing);
        return existing;
      }
      config = configJson(query);
    }
    const { bindings = {} }: QueryConfig = JSON.parse(config ?? "{}");
    const template = { dax: typeof query === "string" ? query : query.dax, config, bindings, schema: snapshot };
    templates.set(queryId, template);
    if (typeof query !== "string") shared.set(query, template);
    for (const [bindingId, binding] of Object.entries(bindings)) {
      if (named.has(id(bindingId))) throw new Error(`Duplicate binding: ${bindingId}.`);
      named.add(bindingId);
      for (const component of binding.componentIds ?? []) associate(component, { queryId, bindingId, association: "explicit" });
    }
    return template;
  }
  for (const [queryId, registration] of Object.entries(inputs.registrations ?? {})) {
    const { targetId, query, client, bindingId } = registration;
    if (bindingId !== undefined) id(bindingId);
    const template = add(queryId, query, client.exportSchemaJson() ?? undefined);
    const matches = uses.get(targetId)?.filter(u => u.queryId && templates.get(u.queryId) === template &&
      u.association === "explicit" && (bindingId === undefined || bindingId === u.bindingId));
    if (matches?.length) for (const match of matches) {
      match.queryId = queryId;
      match.association = "registered";
    }
    else associate(targetId, { queryId, bindingId, association: "registered" });
  }
  for (const [queryId, { query, schema, config }] of Object.entries(inputs.queries ?? {})) add(queryId, query, schema, config);
  for (const [component, entries] of Object.entries(page.registry ?? {})) {
    if (!Array.isArray(entries) || !entries.length) throw new Error(`Expected query associations for ${component}.`);
    for (const entry of entries) {
      record(entry, "association", ["queryId", "bindingId"]);
      const { queryId, bindingId } = entry;
      associate(component, { queryId: id(queryId), bindingId: bindingId === undefined ? undefined : id(bindingId),
        association: "explicit" });
    }
  }
  function resolve(component: string): Use[] {
    const explicit = uses.get(component);
    if (explicit) return explicit;
    const matches = [...templates].filter(([path]) => path.split("/").at(-1) === `${component}.dax`);
    if (!matches.length) return [];
    if (matches.length !== 1) return [{ association: "unresolved" }];
    const [[queryId, { bindings }]] = matches;
    const ids = Object.keys(bindings);
    if (ids.length > 1) return [{ association: "unresolved" }];
    return [{ queryId, bindingId: ids[0], association: "inferred" }];
  }
  function templateFor({ queryId }: Use) {
    return queryId === undefined ? undefined : templates.get(queryId);
  }
  function lookup(use: Use) {
    const { queryId, bindingId } = use;
    const template = templateFor(use);
    if (!queryId || !template) return { code: "target.unresolved", reason: "No unique target query association." };
    const binding = bindingId && Object.hasOwn(template.bindings, bindingId) ? template.bindings[bindingId] : undefined;
    if (bindingId && !binding) return { code: "binding.unresolved", reason: "Named binding not found." };
    return { queryId, template, binding };
  }
  return { lookup, resolve, templateFor, named };
}

const scope = "Offline structural checks only: bindings, rewrite and relationship evidence. No queries run; numerical results are not verified.";
const unchecked = (code: string, reason: string): Outcome => ({ status: "unchecked", code, reason });

/** Only replay active v1.5 routes. Never subscribe, hydrate a schema or invoke a connector. */
export async function checkPageCoverage(page: CoveragePage, inputs: CoverageInputs = {}): Promise<CoverageReport> {
  record(page, "page", ["configuration", "registry", "probes", "requireSingleQuery", "expected"]);
  if (page.registry !== undefined) record(page.registry, "registry");
  if (page.probes !== undefined) record(page.probes, "probes");
  if (page.requireSingleQuery !== undefined && !Array.isArray(page.requireSingleQuery))
    throw new Error("Expected a requireSingleQuery list.");
  const single = new Set(page.requireSingleQuery?.map(id));
  if (page.expected !== undefined && !Array.isArray(page.expected)) throw new Error("Expected an expected-results list.");
  const expected = new Map<string, Pick<Outcome, "status" | "code">>();
  for (const entry of page.expected ?? []) {
    record(entry, "expected result", ["id", "status", "code"]);
    const { id: key, status, code } = entry;
    if (!["unchecked", "refused", "unreachable"].includes(status) || expected.has(id(key)))
      throw new Error(`Invalid or duplicate expected result: ${key}.`);
    expected.set(key, { status, code: id(code) });
  }
  const { plan, resolve } = createFabricVerification(page.configuration);
  const { targets, sources } = plan.interactions;
  for (const key of Object.keys(page.probes ?? {})) {
    if (!Object.hasOwn(sources, key)) throw new Error(`Unknown probe source: ${key}.`);
  }
  const { lookup, resolve: associations, templateFor, named } = inventory(page, inputs);
  for (const bindingId of single) {
    if (!named.has(bindingId)) throw new Error(`Unknown binding in requireSingleQuery: ${bindingId}.`);
  }
  const fields = page.configuration.fields;
  const engine = await createEngine();
  const report: CoverageReport = { scope, sources: [], rows: [], failed: false };
  type Prepared = { handle: number; analysis: QueryAnalysis };
  const prepared = new Map<Template, Prepared>();
  const models = new Map<string, ModelSchema>();
  function prepare(queryId: string, template: Template) {
    const cached = prepared.get(template);
    if (cached) return cached;
    // Keep the working set below Core's bounded registry, even for large pages.
    if (prepared.size >= 64) {
      const [key, plan] = prepared.entries().next().value!;
      engine.releaseQuery(plan.handle);
      prepared.delete(key);
    }
    const result: Prepared | Extract<RewriteResult, { status: "refused" }> =
      JSON.parse(engine.prepareQuery(template.dax, template.config, template.schema));
    if (!("handle" in result)) throw new Error(`${queryId}: ${result.diagnostics[0].message}`);
    prepared.set(template, result);
    return result;
  }
  const same = (a: string, b: string) => identifierKey(a) === identifierKey(b);
  function matches(fieldId: string, table: string, name: string) {
    const f = fields[fieldId];
    return f.kind !== "measure" && same(f.table, table) && same(f.column, name);
  }
  function missingFields(schema: string, required: readonly string[]) {
    const model: ModelSchema = models.get(schema) ?? JSON.parse(schema);
    models.set(schema, model);
    return required.filter(f => !model.columns.some(c => matches(f, c.table, c.name)));
  }
  function schemaGap(required: readonly string[], active: string[], cases: ReturnType<typeof probes>) {
    // Probed fields have per-row diagnostics unless the binding cannot resolve.
    const probed = new Set(cases.flatMap(c => c.required));
    const omitted = required.filter(f => !probed.has(f));
    const gaps = new Set<string>();
    for (const use of active.flatMap(associations)) {
      const schema = templateFor(use)?.schema;
      if (!schema) continue;
      const unchecked = lookup(use).template ? omitted : required;
      if (!unchecked.length) continue;
      const missing = missingFields(schema, unchecked);
      if (missing.length) gaps.add(`${use.queryId}: ${missing.join(", ")}`);
    }
    if (gaps.size) return { code: "schema.missingField", reason: `Fields missing from target schemas: ${[...gaps].join("; ")}.` };
  }
  function checkSource(sourceId: string, required: readonly string[], gap: ReturnType<typeof schemaGap>) {
    function withGap(problem?: { code: string; reason: string }) {
      if (!problem) return gap;
      return gap ? { ...problem, reason: `${problem.reason} ${gap.reason}` } : problem;
    }
    const uses = associations(sourceId);
    if (!uses.length) {
      report.sources.push({ sourceId, association: "unresolved", missing: [], failed: !!gap,
        ...gap ?? { code: "source.unresolved", reason: "No source query; output not checked." } });
    }
    for (const use of uses) {
      const resolved = lookup(use);
      if (!resolved.template) {
        const problem = !use.queryId ? { code: "source.ambiguous", reason: "Multiple source queries or bindings; add an explicit registry entry." } :
          resolved.code === "target.unresolved" ?
          { code: "source.unresolved", reason: "Source query not found." } : resolved;
        report.sources.push({ sourceId, ...use, missing: [], failed: true, ...withGap(problem) });
        continue;
      }
      const { queryId, template } = resolved;
      const { analysis } = prepare(queryId, template);
      const unmatched = required.filter(f => !analysis.outputColumns.some(({ lineage }) =>
        lineage.kind === "direct" && lineage.source.kind === "column" && matches(f, lineage.source.table, lineage.source.name)));
      const error = analysis.diagnostics.find(d => d.severity === "error");
      const absent = template.schema ? missingFields(template.schema, required) : [];
      const uncertain = !analysis.outputColumnsComplete || analysis.outputColumns.some(c => c.lineage.kind === "unknown");
      const missing = uncertain || !template.schema || error ? [] : unmatched;
      const problem = !template.schema ? { code: "schema.unavailable", reason: "A model snapshot is required to check source outputs." } :
        absent.length ? { code: "schema.missingField", reason: `Fields missing from schema: ${absent.join(", ")}.` } :
        error ? { code: error.code, reason: error.message } :
        uncertain && unmatched.length ? { code: "source.unverified", reason: `Cannot verify source output lineage for: ${unmatched.join(", ")}.` } :
        missing.length ? { code: "source.missingField", reason: "Missing direct source output lineage." } : undefined;
      report.sources.push({ sourceId, ...use, missing, ...withGap(problem), failed: !!problem || !!gap });
    }
  }
  function check(use: Use, required: string[], request: PreparedRequest): Outcome {
    const resolved = lookup(use);
    if (!resolved.template) return unchecked(resolved.code, resolved.reason);
    const { queryId, template, binding } = resolved;
    if (!template.schema) return unchecked("schema.unavailable", "A model snapshot is required to check relationships.");
    const { handle, analysis } = prepare(queryId, template);
    const missing = missingFields(template.schema, required);
    if (missing.length) return { status: "refused", code: "schema.missingField",
      reason: `Fields missing from schema: ${missing.join(", ")}.` };
    const highlightOutputs = request.highlights?.length ? binding?.highlightOutputs : undefined;
    const result: RewriteResult = JSON.parse(engine.rewritePrepared(handle,
      requestJson({ ...request, highlightOutputs, explain: true })));
    const { appliedStrategy: strategy, explanation, diagnostics } = result;
    const details = { strategy, diagnostics };
    const error = diagnostics.find(d => d.severity === "error");
    const reason = [error?.message, explanation?.summary].filter(Boolean).join("\n") || "No placement decision.";
    // A default can fill a different slot while the probe is injected or refused.
    const bound = !highlightOutputs && result.status !== "refused" && strategy.injectedSites === 0 &&
      explanation?.decisions.some(d => d.code === "binding.filter");
    const placementRefused = error?.code === "DAXR2004_AMBIGUOUS_FILTER_TARGET" &&
      !analysis.diagnostics.some(d => d.severity === "error");
    if (!bound && (result.status !== "refused" || placementRefused)) {
      // Fabric can replace a display column with its identity keys before rewriting.
      const predicates = [...(request.filters ?? []), ...(request.highlights ?? [])];
      const columns = predicates.flatMap(p => p.kind === "topN" ? p.rankingFields :
        "columns" in p && p.columns ? p.columns : [p.column]);
      const tables = new Set(columns.map(c => c.table));
      const reaches = engine.reachesQuery(handle, [...tables], JSON.stringify(highlightOutputs ?? []));
      if (reaches === false) return { ...details, status: "unreachable", code: "filter.unreachable",
        reason: `At least one selection table has no active path to a required query or highlight input. ${reason}` };
      if (reaches === undefined && result.status !== "refused")
        return { ...details, ...unchecked("filter.unknown", `Cannot establish the query input tables. ${reason}`) };
    }
    if (result.status === "refused") return { ...details, status: "refused", code: error?.code ?? "rewrite.refused", reason };
    if (strategy.highlightMode === "dualQuery")
      return { ...details, status: "fallback", code: "DAXR3012_HIGHLIGHT_FALLBACK", reason };
    return { ...details, status: "ok", code: explanation?.decisions.at(-1)?.code ?? "rewrite.ok", reason };
  }
  try {
    for (const [sourceId, source] of Object.entries(sources)) {
      const active = targets.filter(target => source.effects[target] !== "none");
      if (!active.length) continue;
      const cases = probes(page, sourceId, source.fields);
      checkSource(sourceId, source.fields, schemaGap(source.fields, active, cases));
      for (const { probe, required, selection } of cases) {
        const states = resolve({ id: sourceId, steps: [{ sourceId, selections: [selection] }], assertions: [] });
        for (const targetId of active) {
          const state = states[targetId];
          if (!state.highlight && !state.filters.length) continue;
          const effect = state.highlight ? "highlight" : "filter";
          const request = fromFabric(fields, state);
          const uses = associations(targetId);
          if (!uses.length) uses.push({ association: "unresolved" });
          for (const use of uses) {
            const key = [sourceId, targetId, effect, use.queryId ?? "", use.bindingId ?? "", probe.kind, ...probe.fields]
              .map(encodeURIComponent).join(":");
            const outcome = check(use, required, request);
            const known = expected.get(key);
            const accepted = known?.status === outcome.status && known.code === outcome.code;
            const strictFallback = outcome.strategy?.highlightMode === "dualQuery" && single.has(use.bindingId ?? "");
            if (strictFallback) outcome.reason = `This binding requires single-query highlighting. ${outcome.reason}`;
            const failed = strictFallback || (!accepted && outcome.status !== "ok" && outcome.status !== "fallback");
            report.rows.push({ id: key, sourceId, targetId, effect, probe, ...use, ...outcome, accepted, failed });
          }
        }
      }
    }
    report.failed = report.sources.some(s => s.failed) || report.rows.some(r => r.failed);
    return report;
  } finally {
    engine.free();
  }
}
