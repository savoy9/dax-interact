import type { SemanticSelection } from "./fabric.js";
export * from "./verification-mapping.js";

export type TargetEffect = "filter" | "highlight" | "none";
export interface InteractionSource {
  fields: readonly string[];
  sourceEffect: "filter" | "auto";
  effects: Readonly<Record<string, TargetEffect>>;
  multiSelect?: boolean;
}
export interface InteractionDescription {
  targets: readonly string[];
  sources: Readonly<Record<string, InteractionSource>>;
}

type Slot = "first" | "second";
type Step = { sourceId: string; probes: readonly Slot[] };
export interface VerificationScenario {
  id: string;
  kind: "baseline" | "select" | "clear" | "switch" | "multiSelect" | "combine" | "switchSource";
  steps: readonly Step[];
}
export interface VerificationPlan {
  version: 1;
  interactions: InteractionDescription;
  scenarios: readonly VerificationScenario[];
}

function ids(values: readonly string[], role: string) {
  if (!Array.isArray(values) || values.some(v => typeof v !== "string" || !v.trim()) ||
      new Set(values).size !== values.length) throw new Error(`Expected distinct nonempty ${role} IDs.`);
  return [...values].sort();
}

function checkRecord(value: object, role: string) {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error(`Expected a ${role} record.`);
}

/** Project the description, never copying probe values or other host metadata into the plan. */
export function createVerificationPlan(description: InteractionDescription): VerificationPlan {
  const targets = ids(description.targets, "target");
  if (!targets.length) throw new Error("Expected at least one verification target.");
  checkRecord(description.sources, "source");
  const sourceIds = ids(Object.keys(description.sources), "source");
  const sources = Object.fromEntries(sourceIds.map(id => {
    const source = description.sources[id];
    const fields = ids(source.fields, "field");
    const { sourceEffect, multiSelect = true } = source;
    if ((sourceEffect !== "filter" && sourceEffect !== "auto") || typeof multiSelect !== "boolean")
      throw new Error(`Invalid capabilities for source ${id}.`);
    checkRecord(source.effects, "target effect");
    for (const [target, effect] of Object.entries(source.effects)) {
      if (!targets.includes(target) || !["filter", "highlight", "none"].includes(effect) ||
          (effect === "highlight" && sourceEffect !== "auto"))
        throw new Error(`Invalid interaction from ${id} to ${target}.`);
    }
    const effects = Object.fromEntries(targets.map(target =>
      [target, Object.hasOwn(source.effects, target) ? source.effects[target] : "none"] as const));
    return [id, { fields, sourceEffect, effects, multiSelect }] as const;
  }));

  const enabled = sourceIds.filter(id => sources[id].fields.length &&
    targets.some(target => sources[id].effects[target] !== "none"));
  const scenarios: VerificationScenario[] = [];
  function add(kind: VerificationScenario["kind"], ...steps: Step[]) {
    const names = [...new Set(steps.map(step => step.sourceId))];
    const id = [kind, ...names.map(encodeURIComponent)].join(":");
    scenarios.push({ id, kind, steps });
  }
  const select = (sourceId: string): Step => ({ sourceId, probes: ["first"] });
  add("baseline");
  for (const [i, sourceId] of enabled.entries()) {
    add("select", select(sourceId));
    add("clear", select(sourceId), { sourceId, probes: [] });
    add("switch", select(sourceId), { sourceId, probes: ["second"] });
    if (sources[sourceId].multiSelect) add("multiSelect", { sourceId, probes: ["first", "second"] });
    for (const other of enabled.slice(i + 1)) {
      const a = sources[sourceId], b = sources[other];
      if (a.sourceEffect === "auto" && b.sourceEffect === "auto") {
        add("switchSource", select(sourceId), select(other));
        add("switchSource", select(other), select(sourceId));
      } else if (targets.some(target => a.effects[target] !== "none" && b.effects[target] !== "none")) {
        add("combine", select(sourceId), select(other));
      }
    }
  }
  return { version: 1, interactions: { targets, sources }, scenarios };
}

export interface VerificationCase {
  id: string;
  steps: readonly { sourceId: string; selections: readonly SemanticSelection[] }[];
  assertions: readonly MeaningfulnessAssertion[];
}

type SourceProbes = Readonly<Record<string, Partial<Record<Slot, SemanticSelection>>>>;
export interface VerificationProbes {
  sources?: SourceProbes;
  scenarios?: Readonly<Record<string,
    | { notApplicable: string; sources?: never; assertions?: never }
    | { sources?: SourceProbes; assertions?: readonly MeaningfulnessAssertion[]; notApplicable?: never }
  >>;
}
export type ScenarioCoverage = { id: string } & (
  | { status: "covered" }
  | { status: "notCovered"; missing: { sourceId: string; slot: Slot }[] }
  | { status: "notApplicable"; reason: string }
);

function validateScenarios(plan: VerificationPlan) {
  if (plan.version !== 1) throw new Error("Unsupported verification plan version.");
  // A truncated or edited JSON file must not silently shrink the strict coverage denominator.
  const expected = createVerificationPlan(plan.interactions).scenarios;
  const signature = (s: VerificationScenario) =>
    JSON.stringify([s.id, s.kind, s.steps.map(step => [step.sourceId, step.probes])]);
  const remaining = new Set(expected.map(signature));
  for (const scenario of plan.scenarios) {
    if (!remaining.delete(signature(scenario))) throw new Error(`Unexpected verification scenario: ${scenario.id}.`);
  }
  if (remaining.size) throw new Error("Incomplete verification plan.");
}

function indexProbes(sources: InteractionDescription["sources"], probes: SourceProbes, steps?: readonly Step[]) {
  checkRecord(probes, "source probe");
  const index = new Map(Object.entries(probes));
  for (const [sourceId, slots] of index) {
    if (!Object.hasOwn(sources, sourceId)) throw new Error(`Unknown probe source: ${sourceId}.`);
    checkRecord(slots, "probe slot");
    for (const [slot, selection] of Object.entries(slots)) {
      if ((slot !== "first" && slot !== "second") ||
          (steps && !steps.some(s => s.sourceId === sourceId && s.probes.includes(slot))))
        throw new Error(`Unexpected probe slot ${slot} for ${sourceId}.`);
      if (!Array.isArray(selection?.predicates) || !selection.predicates.length ||
          selection.predicates.some(p => !sources[sourceId].fields.includes(p.fieldId) ||
            !["set", "range", "blank", "text", "datePart", "topN"].includes(p.type)))
        throw new Error(`Expected predicates on selectable fields for ${sourceId}.${slot}.`);
      for (const predicate of selection.predicates) {
        if ((predicate.type === "datePart" && !predicate.values.every(Number.isFinite)) ||
            (predicate.type === "topN" && !Number.isFinite(predicate.count)))
          throw new Error(`Expected portable probe values for ${sourceId}.${slot}.`);
        const bounds = predicate.type === "set" ? predicate.values :
          predicate.type === "range" ? [predicate.min, predicate.max] : [];
        for (const bound of bounds) {
          if (bound === undefined || bound.kind === "blank") continue;
          const value = bound.value;
          if (bound.kind !== "value" ||
              (typeof value !== "string" && typeof value !== "boolean" && !Number.isFinite(value)))
            throw new Error(`Expected portable probe values for ${sourceId}.${slot}.`);
        }
      }
    }
  }
  return index;
}

/** Coverage is serializable. Access probe-bearing cases explicitly, not via the report. */
export function expandVerificationPlan(plan: VerificationPlan, probes: VerificationProbes = {},
  options: { strict?: boolean } = {}) {
  validateScenarios(plan);
  const { sources } = plan.interactions;
  const defaults = indexProbes(sources, probes.sources ?? {});
  checkRecord(probes.scenarios ?? {}, "scenario override");
  const overrides = new Map(Object.entries(probes.scenarios ?? {}));
  const cases = new Map<string, VerificationCase>();
  const coverage = plan.scenarios.map(({ id, steps }): ScenarioCoverage => {
    const override = overrides.get(id);
    overrides.delete(id);
    if (override !== undefined) {
      checkRecord(override, "scenario override");
      if (Object.keys(override).some(key => !["sources", "assertions", "notApplicable"].includes(key)))
        throw new Error(`Unknown verification override for ${id}.`);
    }
    if (override && "notApplicable" in override) {
      const reason = override.notApplicable;
      if (typeof reason !== "string" || !reason.trim() || override.sources || override.assertions)
        throw new Error(`Expected only a nonempty notApplicable reason for ${id}.`);
      return { id, status: "notApplicable", reason };
    }
    const local = indexProbes(sources, override?.sources ?? {}, steps);
    const assertions = override?.assertions ?? [];
    assertions.forEach(validateAssertion);
    const missing: { sourceId: string; slot: Slot }[] = [];
    const resolved = steps.map(({ sourceId, probes }) => {
      const selections: SemanticSelection[] = [];
      for (const slot of probes) {
        const selection = local.get(sourceId)?.[slot] ?? defaults.get(sourceId)?.[slot];
        if (selection) selections.push(selection);
        else missing.push({ sourceId, slot });
      }
      return { sourceId, selections };
    });
    if (missing.length) return { id, status: "notCovered", missing };
    cases.set(id, { id, steps: resolved, assertions });
    return { id, status: "covered" };
  });
  if (overrides.size) throw new Error(`Unknown verification scenario: ${overrides.keys().next().value}.`);
  const gaps = coverage.filter(c => c.status === "notCovered");
  if (options.strict && gaps.length) throw new Error(`Missing probes for: ${gaps.map(c => c.id).join(", ")}.`);
  function getCase(id: string) {
    const testCase = cases.get(id);
    if (!testCase) throw new Error(`No covered verification case: ${id}.`);
    return testCase;
  }
  return { coverage, getCase };
}

export interface MeaningfulnessAssertion {
  output: string;
  kind: "nonempty" | "changed";
}
export interface OutputObservation {
  rowCount?: number;
  /** Host-observed change against the declared reference, not agreement between implementations. */
  changed?: boolean;
}

function validateAssertion({ output, kind }: MeaningfulnessAssertion) {
  if (typeof output !== "string" || !output.trim() || (kind !== "nonempty" && kind !== "changed"))
    throw new Error("Expected a named output and a nonempty or changed assertion.");
}

export function assessMeaningfulness(assertions: readonly MeaningfulnessAssertion[],
  observations: Readonly<Record<string, OutputObservation>>) {
  const failed: MeaningfulnessAssertion[] = [], missing: MeaningfulnessAssertion[] = [];
  for (const assertion of assertions) {
    validateAssertion(assertion);
    const { output, kind } = assertion;
    const observation = Object.hasOwn(observations, output) ? observations[output] : undefined;
    const value = kind === "nonempty" ? observation?.rowCount : observation?.changed;
    if (value === undefined) missing.push({ output, kind });
    else if (kind === "nonempty" ? !Number.isSafeInteger(value) || Number(value) < 0 : typeof value !== "boolean")
      throw new Error(`Invalid ${kind} observation for ${output}.`);
    else if (!value) failed.push({ output, kind });
  }
  const status = failed.length ? "invalidTestCase" : missing.length ? "notObserved" :
    assertions.length ? "satisfied" : "notRequested";
  return { status, failed, missing } as const;
}
