export const baseline = {
  accounts: [["Macrohard Systems", 980], ["Orbit", 670]],
  "product-types": [["Engine", 1050], ["Other", 600]],
  trend: [["2022-06", 800], ["2022-07", 850]],
};

// Independent display data. Omitted keys are absent, not filtered out of the baseline.
const orbit = { account: "Orbit", subset: { "product-types": { Other: 390 }, trend: { "2022-06": 410 } } };
const engine = { type: "Engine", subset: { accounts: { Orbit: 150 }, trend: { "2022-07": 300 } } };
export const cases = [
  { name: "initial" },
  { name: "account", account: "Macrohard Systems", subset: {
    "product-types": { Other: 220, Engine: 730 }, trend: { "2022-07": 600, "2022-06": 350 },
  } },
  { name: "switch account", ...orbit },
  { name: "switch to product", ...engine },
  { name: "switch product", type: "Other", subset: {
    accounts: { Orbit: 210, "Macrohard Systems": 340 }, trend: {},
  } },
  { name: "clear product", click: "Other" },
  { name: "reselect", ...orbit },
  { name: "clear account", click: "Orbit" },
  { name: "product", ...engine },
  { name: "reset", click: "Reset" },
];

// T3 visits Highlight twice, returning with an active account and then after Reset.
export const slicers = { month: "2022-06", systems: ["West"], productTypes: ["Engine", "Other"] };
export const narrowed = { ...slicers, productTypes: ["Engine"] };
export const retainedHighlights = [
  cases[0], cases[1], { name: "overlapping product", ...engine }, { ...cases[1], name: "back to account" },
].map(spec => ({ ...spec, ...slicers }));
export const resetHighlights = [
  { name: "narrowed highlight", ...narrowed },
  { name: "disjoint product", ...narrowed, type: "Other", subset: { accounts: {}, trend: {} } },
  { name: "reset populated highlight", click: "Reset" },
];
