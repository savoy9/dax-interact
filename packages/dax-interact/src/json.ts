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

// map/slice can preserve Array subclasses whose toJSON hides the actual selection.
function values(input: Values): Values {
  if (!Array.isArray(input)) throw new TypeError("Expected an array of binding values.");
  return Array.from(input, row => Array.isArray(row) ? Array.from(row) : row);
}

function predicate(p: Predicate): Predicate {
  const common = { mode: p.mode, parameter: p.parameter, groupOnKeys: p.groupOnKeys && Array.from(p.groupOnKeys, field) };
  const kind = p.kind;
  switch (kind) {
    case "set": return { ...common, kind, operator: p.operator, values: values(p.values),
      ...(p.columns !== undefined ? { columns: Array.from(p.columns, field) } : { column: field(p.column) }) };
    case "range": return { ...common, kind, column: field(p.column), lower: p.lower, upper: p.upper,
      includeLower: p.includeLower, includeUpper: p.includeUpper };
    case "blank": return { ...common, kind, column: field(p.column), operator: p.operator };
    case "text": return { ...common, kind, column: field(p.column), operator: p.operator, caseSensitive: p.caseSensitive,
      ...(p.terms !== undefined ? { terms: Array.from(p.terms), match: p.match, negated: p.negated } : { value: p.value }) };
    case "datePart": return { ...common, kind, column: field(p.column), part: p.part,
      ...(p.values !== undefined ? { values: Array.from(p.values) } : { value: p.value }) };
    case "topN":
      if (!Number.isSafeInteger(p.count) || p.count <= 0) throw new TypeError("Top N count must be a positive safe integer.");
      return { ...common, kind, count: p.count, orderBy: p.orderBy, direction: p.direction,
        rankingFields: Array.from(p.rankingFields, field), incomingFilters: p.incomingFilters && Array.from(p.incomingFilters, predicate), breakTies: p.breakTies };
    case "anyOf": return { ...common, kind, columns: Array.from(p.columns, field),
      alternatives: Array.from(p.alternatives, row => Array.from(row, predicate)) };
    default: throw new TypeError("Unknown predicate kind.");
  }
}

function value(input: Scalar | Values | Predicate | undefined) {
  if (!input || typeof input !== "object") return input;
  return "kind" in input ? predicate(input) : values(input);
}

function binding(b: Binding) {
  return { kind: b.kind, onEmpty: b.onEmpty, default: value(b.default),
    column: "column" in b && b.column ? field(b.column) : undefined,
    columns: "columns" in b && b.columns ? Array.from(b.columns, field) : undefined };
}

export function configJson({ parameters }: QueryConfig) {
  return JSON.stringify({ parameters: parameters &&
    Object.fromEntries(Object.entries(parameters).map(([name, b]) => [name, binding(b)])) }, finiteNumbers);
}

export function requestJson(r: InteractionRequest) {
  return JSON.stringify({
    explain: r.explain || undefined,
    filters: r.filters && Array.from(r.filters, predicate), highlights: r.highlights && Array.from(r.highlights, predicate),
    highlightMode: r.highlightMode, baselineCached: r.baselineCached,
    orderBy: r.orderBy?.map(key => ({ direction: key.direction,
      ...(key.alias !== undefined ? { alias: key.alias } : { column: field(key.column) }) })),
    startAt: r.startAt && { values: r.startAt.values, stateHash: r.startAt.stateHash },
    parameters: r.parameters && Object.fromEntries(Object.entries(r.parameters).map(([name, v]) => [name, value(v)])),
  }, finiteNumbers);
}
