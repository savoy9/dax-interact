import type { Binding, InteractiveQuery } from "./contracts.js";
import { configJson, copy } from "./json.js";

function hasDefault(binding: Binding) {
  if (binding?.onEmpty === "error" || !binding) return false;
  const v = binding.default;
  if (binding.onEmpty === "elide") return binding.kind !== "scalar";
  const optional = binding.kind !== "scalar" && binding.onEmpty !== "useDefault";
  if (v == null) return optional;
  if (typeof v !== "object") return true;
  if (Array.isArray(v) || !("kind" in v)) return optional || v.length > 0;
  // Leave complex predicate semantics and non-exact name matching to Core.
  if (v.kind !== "set") return false;
  if (!v.values.length) return optional;
  const bound = "columns" in binding && binding.columns?.length ? binding.columns : binding.column ? [binding.column] : [];
  if (!bound.length) return true;
  const actual = v.groupOnKeys?.length ? v.groupOnKeys : v.columns?.length ? v.columns : v.column ? [v.column] : [];
  const remaining = copy(actual, field => field);
  for (let i = 0; i < bound.length; i++) {
    const index = remaining.findIndex(f => f.table === bound[i].table && f.column === bound[i].column);
    if (index < 0) return false;
    remaining.splice(index, 1);
  }
  return remaining.length === 0;
}

// Skip quoted text, bracketed identifiers and DAX comments (including @dax-interact hints).
function needsBinding(dax: string) {
  if (!dax.includes("@")) return false;
  return dax.replace(/"(?:""|[^"])*"|'(?:''|[^'])*'|\[(?:\]\]|[^\]])*\]|(?:--|\/\/)[^\r\n]*|\/\*[\s\S]*?\*\//g, "").includes("@");
}

export function canBypass(base: InteractiveQuery) {
  if (base.bindings !== undefined || base.expectedOutputs !== undefined || base.targets !== undefined) return false;
  if (base.defaultDax === undefined) return !needsBinding(base.dax) && !Object.keys(base.parameters ?? {}).length;
  if (needsBinding(base.defaultDax)) return false;
  if (!base.parameters) return true;
  // Route invalid defaults through normal preparation for a structured refusal.
  try { configJson(base, true); }
  catch (error) {
    if (error instanceof TypeError) return false;
    throw error;
  }
  return Object.values(base.parameters).every(hasDefault);
}
