import { InteractionManager, type InteractionConfiguration } from "@microsoft/fabric-interaction-manager";
import { createVerificationPlan, type InteractionSource, type TargetEffect, type VerificationCase } from "./verification.js";

/** Use isolated v1.5 managers: never read or change a page's current selections. */
export function createFabricVerification(configuration: InteractionConfiguration) {
  const manager = new InteractionManager(configuration);
  const { components, fields } = manager.configuration;
  const targets = Object.keys(components).sort();
  const columns = Object.keys(fields).filter(id => fields[id].kind !== "measure");
  const sources = new Map<string, InteractionSource>();
  for (const sourceId of targets) {
    const { selectableFields = columns, sourceEffect } = components[sourceId];
    if (!selectableFields.length) continue;
    // An active empty set exercises routing without inventing or sampling a model value.
    manager.replaceSourceSelection(sourceId, [{ predicates: [{ type: "set", fieldId: selectableFields[0], values: [] }] }]);
    const effects = new Map<string, TargetEffect>();
    for (const target of targets) {
      const { filters, highlight } = manager.getTargetState(target);
      effects.set(target, highlight ? "highlight" : filters.length ? "filter" : "none");
    }
    sources.set(sourceId, { fields: selectableFields, sourceEffect, effects: Object.fromEntries(effects) });
    manager.clearSource(sourceId);
  }
  const plan = createVerificationPlan({ targets, sources: Object.fromEntries(sources) });
  function resolve(testCase: VerificationCase) {
    const replay = new InteractionManager(manager.configuration);
    for (const { sourceId, selections } of testCase.steps) replay.replaceSourceSelection(sourceId, selections);
    return Object.fromEntries(targets.map(target => [target, replay.getTargetState(target)]));
  }
  return { plan, resolve };
}
