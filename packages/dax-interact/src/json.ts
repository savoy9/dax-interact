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

// Read by index into a plain array: subclasses can override both iteration and toJSON.
export function copy<T, U>(input: readonly T[], project: (item: T) => U): U[] {
  if (!Array.isArray(input)) throw new TypeError("Expected an array.");
  const result: U[] = [];
  for (let i = 0; i < input.length; i++) result.push(project(input[i]));
  return result;
}

function optional<T, U>(input: readonly T[] | undefined, project: (item: T) => U) {
  return input === undefined ? undefined : copy(input, project);
}

function values(input: Values): Values {
  return copy(input, row => row !== null && typeof row === "object" ? copy(row, v => v) : row);
}

function predicate(p: Predicate): Predicate {
  const common = { mode: p.mode, parameter: p.parameter, groupOnKeys: optional(p.groupOnKeys, field) };
  const kind = p.kind;
  switch (kind) {
    case "set": return { ...common, kind, operator: p.operator, values: values(p.values),
      ...(p.columns !== undefined ? { columns: copy(p.columns, field) } : { column: field(p.column) }) };
    case "range": return { ...common, kind, column: field(p.column), lower: p.lower, upper: p.upper,
      includeLower: p.includeLower, includeUpper: p.includeUpper };
    case "blank": return { ...common, kind, column: field(p.column), operator: p.operator };
    case "text": return { ...common, kind, column: field(p.column), operator: p.operator, caseSensitive: p.caseSensitive,
      ...(p.terms !== undefined ? { terms: copy(p.terms, term => term), match: p.match, negated: p.negated } : { value: p.value }) };
    case "datePart": return { ...common, kind, column: field(p.column), part: p.part,
      ...(p.values !== undefined ? { values: copy(p.values, v => v) } : { value: p.value }) };
    case "topN":
      if (!Number.isSafeInteger(p.count) || p.count <= 0) throw new TypeError("Top N count must be a positive safe integer.");
      return { ...common, kind, count: p.count, orderBy: p.orderBy, direction: p.direction,
        rankingFields: copy(p.rankingFields, field), incomingFilters: optional(p.incomingFilters, predicate), breakTies: p.breakTies };
    case "anyOf": return { ...common, kind, columns: copy(p.columns, field),
      alternatives: copy(p.alternatives, row => copy(row, predicate)) };
    default: throw new TypeError("Unknown predicate kind.");
  }
}

function value(input: Scalar | Values | Predicate | undefined) {
  if (!input || typeof input !== "object") return input;
  return "kind" in input ? predicate(input) : values(input);
}

function checkWidth(rows: Values, width: number) {
  if (rows.some(row => (Array.isArray(row) ? row.length : 1) !== width))
    throw new TypeError("Default tuple width must match the number of columns.");
}

function bindingDefault(b: Binding) {
  const input = b.default;
  const width = ("columns" in b && b.columns?.length) || (b.column ? 1 : 0);
  if (b.kind === "filterValues" && !width) throw new TypeError("filterValues requires bound columns.");
  if (input === undefined) return undefined;
  if (b.kind === "scalar") {
    if (input === null || typeof input === "string" || typeof input === "number" || typeof input === "boolean")
      return input;
    throw new TypeError("Expected a scalar default.");
  }
  if (Array.isArray(input)) {
    const rows = values(input);
    if (rows.length && !width) throw new TypeError("A list default requires bound columns.");
    checkWidth(rows, width);
    return rows;
  }
  if ((b.kind === "filterSlot" || b.kind === "filterTable") && input && typeof input === "object" && "kind" in input) {
    const projected = predicate(input);
    if (projected.kind === "set") {
      const fields = projected.groupOnKeys?.length || projected.columns?.length || (projected.column ? 1 : 0);
      if (!fields || (width && fields !== width)) throw new TypeError("Default set columns must match the binding width.");
      checkWidth(projected.values, fields);
    }
    return projected;
  }
  throw new TypeError("Expected a filter default compatible with the binding.");
}

function binding(b: Binding) {
  return { kind: b.kind, onEmpty: b.onEmpty, default: bindingDefault(b),
    column: "column" in b && b.column ? field(b.column) : undefined,
    columns: "columns" in b ? optional(b.columns, field) : undefined };
}

export function configJson({ parameters }: QueryConfig) {
  return JSON.stringify({ parameters: parameters &&
    Object.fromEntries(Object.entries(parameters).map(([name, b]) => [name, binding(b)])) }, finiteNumbers);
}

export function requestJson(r: InteractionRequest) {
  return JSON.stringify({
    explain: r.explain || undefined,
    filters: optional(r.filters, predicate), highlights: optional(r.highlights, predicate),
    highlightMode: r.highlightMode, baselineCached: r.baselineCached,
    orderBy: optional(r.orderBy, key => ({ direction: key.direction,
      ...(key.alias !== undefined ? { alias: key.alias } : { column: field(key.column) }) })),
    startAt: r.startAt && { values: r.startAt.values, stateHash: r.startAt.stateHash },
    parameters: r.parameters && Object.fromEntries(Object.entries(r.parameters).map(([name, v]) => [name, value(v)])),
  }, finiteNumbers);
}
