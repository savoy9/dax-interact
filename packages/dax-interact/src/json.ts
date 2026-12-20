import type { Binding, Field, InteractionRequest, ModelSchema, Predicate, QueryConfig, Scalar, Values } from "./contracts.js";

// JSON.stringify would otherwise silently turn non-finite numbers into DAX blanks.
function finiteNumbers(_key: string, value: unknown) {
  if (typeof value === "number" && !Number.isFinite(value)) throw new TypeError("Expected a finite number.");
  return value;
}

// TS structural types allow extra properties; Core deliberately rejects unknown JSON members.
function field({ table, column, dataType }: Field): Field {
  return { table, column, dataType };
}

export function schemaJson(s: ModelSchema) {
  return JSON.stringify({
    caseSensitive: s.caseSensitive, collation: s.collation,
    tables: s.tables?.map(({ name, isHidden, isCalculationGroup }) => ({ name, isHidden, isCalculationGroup })),
    columns: s.columns?.map(({ table, name, dataType, sortByColumn, isKey, isHidden }) =>
      ({ table, name, dataType, sortByColumn, isKey, isHidden })),
    measures: s.measures?.map(({ table, name }) => ({ table, name })),
    relationships: s.relationships?.map(({ fromTable, fromColumn, toTable, toColumn, fromCardinality, toCardinality,
      crossFilterBehavior, isActive }) =>
      ({ fromTable, fromColumn, toTable, toColumn, fromCardinality, toCardinality, crossFilterBehavior, isActive })),
  });
}

function values(input: Values): Values {
  if (!Array.isArray(input)) throw new TypeError("Expected an array of values.");
  return Array.from(input, item => Array.isArray(item) ? [...item] : item);
}

function predicate(p: Predicate, validate = true): Predicate {
  const common = { mode: p.mode, parameter: p.parameter, groupOnKeys: p.groupOnKeys?.map(field) };
  const kind = p.kind;
  switch (kind) {
    case "set": return { ...common, kind, operator: p.operator, values: values(p.values),
      ...(p.columns !== undefined ? { columns: p.columns.map(field) } : { column: field(p.column) }) };
    case "range": return { ...common, kind, column: field(p.column), lower: p.lower, upper: p.upper,
      includeLower: p.includeLower, includeUpper: p.includeUpper };
    case "blank": return { ...common, kind, column: field(p.column), operator: p.operator };
    case "text": return { ...common, kind, column: field(p.column), operator: p.operator, caseSensitive: p.caseSensitive,
      ...(p.terms !== undefined ? { terms: p.terms.slice(), match: p.match, negated: p.negated } : { value: p.value }) };
    case "datePart": return { ...common, kind, column: field(p.column), part: p.part,
      ...(p.values !== undefined ? { values: p.values.slice() } : { value: p.value }) };
    case "topN":
      if (validate && (!Number.isSafeInteger(p.count) || p.count <= 0)) throw new TypeError("Top N count must be a positive safe integer.");
      return { ...common, kind, count: p.count, orderBy: p.orderBy, direction: p.direction,
        rankingFields: p.rankingFields.map(field), incomingFilters: p.incomingFilters?.map(f => predicate(f, validate)), breakTies: p.breakTies };
    case "anyOf": return { ...common, kind, columns: p.columns.map(field),
      alternatives: p.alternatives.map(row => row.map(f => predicate(f, validate))) };
    default: throw new TypeError("Unknown predicate kind.");
  }
}

function value(input: Scalar | Values | Predicate | undefined, validate = true) {
  if (!input || typeof input !== "object") return input;
  return "kind" in input ? predicate(input, validate) : values(input);
}

export function hasDefault(binding: Binding) {
  if (binding?.onEmpty === "error" || !binding) return false;
  if (binding.kind !== "scalar" && binding.onEmpty !== "useDefault") return true;
  const v = binding.default;
  if (binding.onEmpty === "elide" || v == null) return false;
  if (typeof v !== "object") return true;
  return "kind" in v ? v.kind !== "set" || v.values?.length > 0 : v.length > 0;
}

function binding(b: Binding, validate: boolean) {
  return { kind: b.kind, onEmpty: b.onEmpty, default: value(b.default, validate),
    column: "column" in b && b.column ? field(b.column) : undefined,
    columns: "columns" in b ? b.columns?.map(field) : undefined };
}

export function projectConfig({ parameters }: QueryConfig, validate = true) {
  return { parameters: parameters &&
    Object.fromEntries(Object.entries(parameters).map(([name, b]) => [name, binding(b, validate)])) };
}

export function configJson(config: QueryConfig) {
  return JSON.stringify(projectConfig(config), finiteNumbers);
}

export function requestJson(r: InteractionRequest) {
  return JSON.stringify({
    explain: r.explain || undefined,
    filters: r.filters?.map(p => predicate(p)), highlights: r.highlights?.map(p => predicate(p)),
    highlightMode: r.highlightMode, baselineCached: r.baselineCached,
    orderBy: r.orderBy?.map(key => ({ direction: key.direction,
      ...(key.alias !== undefined ? { alias: key.alias } : { column: field(key.column) }) })),
    startAt: r.startAt && { values: r.startAt.values, stateHash: r.startAt.stateHash },
    parameters: r.parameters && Object.fromEntries(Object.entries(r.parameters).map(([name, v]) => [name, value(v)])),
  }, finiteNumbers);
}
