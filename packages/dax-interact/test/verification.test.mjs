import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { InteractionManager } from "@microsoft/fabric-interaction-manager";
import { assessMeaningfulness, createVerificationPlan, expandVerificationPlan } from "dax-interact/verification";
import { createFabricVerification } from "dax-interact/verification/fabric";
import { fields, set } from "./fixtures.mjs";

const pick = (...values) => ({ predicates: [set("type", ...values)] });
const roundTrip = value => JSON.parse(JSON.stringify(value));
const choices = { first: pick("Private A"), second: pick("Private B") };
const filter = { sourceEffect: "filter", fields: ["type"], effects: { trend: "filter" } };
const plan = createVerificationPlan({ targets: ["trend"], sources: { slicer: filter } });

test("deterministic candidates respect exclusions, capabilities and shared targets", () => {
  const sources = {
    "a:b": { ...filter, multiSelect: false },
    muted: { ...filter, effects: { trend: "none" } },
    targetOnly: { ...filter, fields: [] },
    separate: { ...filter, effects: { grid: "filter" } },
    a: { ...filter, sourceEffect: "auto", effects: { trend: "highlight" } },
  };
  const a = createVerificationPlan({ targets: ["trend", "grid"], sources });
  const b = createVerificationPlan({ targets: ["grid", "trend"], sources: Object.fromEntries(Object.entries(sources).reverse()) });
  assert.equal(JSON.stringify(a), JSON.stringify(b));
  assert.deepEqual(a.scenarios.map(s => s.id), [
    "baseline", "select:a", "clear:a", "switch:a", "multiSelect:a", "combine:a:a%3Ab",
    "select:a%3Ab", "clear:a%3Ab", "switch:a%3Ab",
    "select:separate", "clear:separate", "switch:separate", "multiSelect:separate",
  ]);
  assert.throws(() => createVerificationPlan({ targets: ["grid"], sources: { a: filter } }), /Invalid interaction/);
});

test("v1.5 resolves real transitions, overrides, exclusions and exclusive highlights in isolation", () => {
  const visual = { selectableFields: ["type"] };
  const host = new InteractionManager({
    semanticModelId: "demo", fields,
    components: {
      bars: visual, pie: visual, slicer: { ...visual, kind: "slicer" },
      trend: { selectableFields: [] }, grid: { kind: "grid", selectableFields: [] },
    },
    rules: [
      { sourceId: "bars", targetId: "grid", targetEffect: "none" },
      { sourceId: "pie", targetId: "trend", targetEffect: "filter" },
    ],
  });
  host.replaceSourceSelection("bars", [pick("Host selection")]);
  const before = host.getTargetState("trend");
  const { plan, resolve } = createFabricVerification(host.configuration);
  assert.deepEqual(plan.interactions.sources.bars.effects,
    { bars: "none", pie: "highlight", slicer: "none", trend: "highlight", grid: "none" });
  assert.equal(plan.interactions.sources.pie.effects.trend, "filter");
  assert.ok(!plan.scenarios.some(s => s.id === "combine:bars:pie"));
  const { getCase } = expandVerificationPlan(plan, {
    sources: { bars: choices, pie: choices, slicer: choices },
    scenarios: {
      "select:slicer": { sources: { slicer: { first: pick(null) } } },
      "combine:bars:slicer": { sources: { slicer: { first: pick() } } },
    },
  }, { strict: true });
  const run = id => roundTrip(resolve(getCase(id)));
  const combined = run("combine:bars:slicer");
  assert.deepEqual(combined.trend.filters[0].selections, [pick()]);
  assert.equal(combined.trend.highlight.sourceId, "bars");
  assert.equal(combined.grid.highlight, undefined);
  assert.deepEqual(combined.grid.filters.map(f => f.sourceId), ["slicer"]);
  assert.deepEqual(run("baseline").trend, { revision: 0, filters: [] });
  assert.deepEqual(run("select:slicer").trend.filters[0].selections, [pick(null)]);
  const cleared = run("clear:slicer").trend;
  assert.equal(cleared.revision, 2);
  assert.deepEqual(cleared.filters, []);
  const switched = run("switch:slicer").trend;
  assert.equal(switched.revision, 2);
  assert.deepEqual(switched.filters[0].selections, [choices.second]);
  assert.deepEqual(run("multiSelect:bars").trend.highlight.selections, [choices.first, choices.second]);
  assert.deepEqual(run("switchSource:bars:pie").trend.filters.map(f => f.sourceId), ["pie"]);
  assert.equal(run("switchSource:bars:pie").trend.highlight, undefined);
  assert.equal(run("switchSource:pie:bars").trend.highlight.sourceId, "bars");
  assert.equal(host.getTargetState("trend"), before);
});

test("replay preserves manager ranking scope even for a slicer receiving no default interactions", () => {
  const { plan, resolve } = createFabricVerification({
    semanticModelId: "demo", fields,
    components: {
      slicer: { kind: "slicer" }, rank: { kind: "slicer", selectableFields: ["key"], rankingFields: ["sales"] },
      trend: { selectableFields: [] },
    },
  });
  const top = { predicates: [{ type: "topN", fieldId: "key", orderByFieldId: "sales", count: 5 }] };
  const { getCase } = expandVerificationPlan(plan, { sources: { slicer: choices, rank: { first: top } } });
  const state = roundTrip(resolve(getCase("combine:rank:slicer")));
  assert.deepEqual(state.rank.filters, []);
  assert.deepEqual(state.trend.filters.find(f => f.sourceId === "rank").incomingFilters,
    [{ sourceId: "slicer", selections: [choices.first] }]);
});

test("a known empty intersection overrides just one source without changing its other cases", () => {
  const slicer = { kind: "slicer", selectableFields: ["type"] };
  const { plan, resolve } = createFabricVerification({
    semanticModelId: "demo", fields, components: { left: slicer, right: slicer, trend: { selectableFields: [] } },
  });
  const { getCase } = expandVerificationPlan(plan, {
    sources: { left: choices, right: choices },
    scenarios: { "combine:left:right": { sources: { right: { first: choices.second } } } },
  }, { strict: true });
  const selections = id => roundTrip(resolve(getCase(id)).trend.filters.map(f => f.selections));
  assert.deepEqual(selections("combine:left:right"), [[choices.first], [choices.second]]);
  assert.deepEqual(selections("select:right"), [[choices.first]]);
});

test("missing slots are coverage gaps, never clear selections or unreasoned skips", () => {
  const sources = { slicer: { first: choices.first } };
  const { coverage, getCase } = expandVerificationPlan(plan, { sources });
  assert.deepEqual(coverage.filter(c => c.status === "notCovered"), ["switch:slicer", "multiSelect:slicer"].map(id =>
    ({ id, status: "notCovered", missing: [{ sourceId: "slicer", slot: "second" }] })));
  assert.throws(() => getCase("switch:slicer"), /No covered/);
  assert.throws(() => expandVerificationPlan(plan, { sources }, { strict: true }), /switch:slicer.*multiSelect:slicer/);
  const scenarios = {
    "switch:slicer": { sources: { slicer: { second: pick(null) } } },
    "multiSelect:slicer": { notApplicable: "Single-select control" },
  };
  const result = expandVerificationPlan(plan, { sources, scenarios }, { strict: true });
  assert.deepEqual(result.coverage.at(-1), {
    id: "multiSelect:slicer", status: "notApplicable", reason: "Single-select control",
  });
  assert.deepEqual(result.getCase("switch:slicer").steps.map(s => s.selections), [[choices.first], [pick(null)]]);
  assert.throws(() => result.getCase("multiSelect:slicer"), /No covered/);
  for (const notApplicable of [" ", true, null]) {
    assert.throws(() => expandVerificationPlan(plan, { scenarios: { baseline: { notApplicable } } }), /reason/);
  }
  assert.throws(() => expandVerificationPlan(plan, { scenarios: { stale: {} } }), /Unknown verification scenario/);
  assert.throws(() => expandVerificationPlan(plan, { scenarios: { baseline: { status: "notApplicable" } } }),
    /Unknown verification override/);
  assert.throws(() => expandVerificationPlan(plan, { sources: { slicer: { first: pick(NaN) } } }), /portable/);
  assert.throws(() => expandVerificationPlan(plan, { sources: { slicer: {
    first: { predicates: [set("key", 2)] },
  } } }), /selectable/);
});

test("strict coverage rejects numeric probes that serialize as null", () => {
  for (const predicate of [
    { type: "datePart", part: "month", values: [1, NaN] },
    { type: "topN", orderByFieldId: "sales", count: Infinity },
  ]) {
    const first = { predicates: [{ fieldId: "type", ...predicate }] };
    assert.throws(() => expandVerificationPlan(plan, {
      sources: { slicer: { ...choices, first } },
    }, { strict: true }), /portable/);
  }
});

test("synthetic meaningfulness failures invalidate the case without changing coverage or claiming equivalence", () => {
  const nonempty = { kind: "nonempty", output: "sales" }, changed = { kind: "changed", output: "sales" };
  const result = expandVerificationPlan(plan, {
    sources: { slicer: choices }, scenarios: { "select:slicer": { assertions: [nonempty, changed] } },
  }, { strict: true });
  const { assertions } = result.getCase("select:slicer");
  assert.deepEqual(assessMeaningfulness(assertions, { sales: { rowCount: 0, changed: false } }),
    { status: "invalidTestCase", failed: [nonempty, changed], missing: [] });
  assert.deepEqual(assessMeaningfulness(assertions, { sales: { rowCount: 2 } }),
    { status: "notObserved", failed: [], missing: [changed] });
  assert.equal(assessMeaningfulness(assertions, { sales: { rowCount: 1, changed: true } }).status, "satisfied");
  assert.equal(assessMeaningfulness([], {}).status, "notRequested");
  assert.throws(() => assessMeaningfulness(assertions, { sales: { rowCount: -1 } }), /Invalid nonempty/);
  assert.ok(result.coverage.every(c => c.status === "covered"));
});

test("split and bundled JSON round-trip offline; plan and coverage omit probe values and captures", t => {
  const root = mkdtempSync(join(tmpdir(), "verification "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const save = (name, data) => writeFileSync(join(root, name), JSON.stringify(data));
  const load = name => JSON.parse(readFileSync(join(root, name), "utf8"));
  const probes = { sources: { slicer: choices } };
  const { scenarios, ...header } = createVerificationPlan({
    targets: ["trend"], sources: { slicer: { ...filter, probes, capture: "Private rows" } },
  });
  save("header.json", header);
  save("cases.json", scenarios);
  save("private.json", probes);
  const restored = { ...load("header.json"), scenarios: load("cases.json") };
  assert.deepEqual(restored, plan);
  const split = expandVerificationPlan(restored, load("private.json"), { strict: true });
  save("bundle.json", { plan, probes });
  const bundle = load("bundle.json");
  const bundled = expandVerificationPlan(bundle.plan, bundle.probes);
  assert.deepEqual(split.getCase("multiSelect:slicer"), bundled.getCase("multiSelect:slicer"));
  assert.doesNotMatch(JSON.stringify({ restored, split }), /Private/);
  assert.throws(() => expandVerificationPlan({ ...plan, scenarios: [] }, probes, { strict: true }), /Incomplete/);
  assert.throws(() => expandVerificationPlan({ ...plan, version: 2 }), /version/);
});
