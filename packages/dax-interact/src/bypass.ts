import type { Binding, InteractiveQuery } from "./contracts.js";
import { configJson } from "./json.js";

function hasDefault(binding: Binding) {
  if (binding?.onEmpty === "error" || !binding) return false;
  if (binding.kind !== "scalar" && binding.onEmpty !== "useDefault") return true;
  const v = binding.default;
  if (binding.onEmpty === "elide" || v == null) return false;
  if (typeof v !== "object") return true;
  return "kind" in v ? v.kind !== "set" || v.values.length > 0 : v.length > 0;
}

// Skip quoted text, bracketed identifiers and DAX comments (including @dax-interact hints).
function needsBinding(dax: string) {
  if (!dax.includes("@")) return false;
  return dax.replace(/"(?:""|[^"])*"|'(?:''|[^'])*'|\[(?:\]\]|[^\]])*\]|(?:--|\/\/)[^\r\n]*|\/\*[\s\S]*?\*\//g, "").includes("@");
}

export function canBypass(base: InteractiveQuery) {
  if (base.defaultDax === undefined) return !needsBinding(base.dax) && !Object.keys(base.parameters ?? {}).length;
  if (needsBinding(base.defaultDax)) return false;
  if (!base.parameters) return true;
  // Route invalid defaults through normal preparation for a structured refusal.
  try { configJson(base); }
  catch (error) {
    if (error instanceof TypeError) return false;
    throw error;
  }
  return Object.values(base.parameters).every(hasDefault);
}
