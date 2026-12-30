import type { Binding, Field, HighlightSelection, InteractionRequest, ModelSchema, OutputColumn, OutputLineage, OutputReference,
  OutputSource, Predicate, QueryBinding, QueryConfig, Scalar, SlicerOptions, TargetInteraction, TargetSelector, Values } from "./contracts.js";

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
    measures: s.measures?.map(({ table, name, dataType }) => ({ table, name, dataType })),
    relationships: s.relationships?.map(({ fromTable, fromColumn, toTable, toColumn, fromCardinality, toCardinality,
      crossFilterBehavior, isActive }) =>
      ({ fromTable, fromColumn, toTable, toColumn, fromCardinality, toCardinality, crossFilterBehavior, isActive })),
  });
}

// Read by index into a plain array: subclasses can override both iteration and toJSON.
export function copy<T, U>(input: readonly [T, ...T[]], project: (item: T) => U): [U, ...U[]];
export function copy<T, U>(input: readonly T[], project: (item: T) => U): U[];
export function copy<T, U>(input: readonly T[], project: (item: T) => U): U[] {
  if (!Array.isArray(input)) throw new TypeError("Expected an array.");
  const result: U[] = [];
  for (let i = 0; i < input.length; i++) result.push(project(input[i]));
  return result;
}

function optional<T, U>(input: readonly T[] | undefined, project: (item: T) => U) {
  return input == null ? undefined : copy(input, project);
}

function values(input: Values): Values {
  return copy(input, row => row !== null && typeof row === "object" ? copy(row, v => v) : row);
}

function predicate(p: Predicate, validate = true): Predicate {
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
      if (validate && (!Number.isSafeInteger(p.count) || p.count <= 0)) throw new TypeError("Top N count must be a positive safe integer.");
      return { ...common, kind, count: p.count, orderBy: p.orderBy, direction: p.direction,
        rankingFields: copy(p.rankingFields, field), incomingFilters: optional(p.incomingFilters, child => predicate(child, validate)), breakTies: p.breakTies };
    case "anyOf": return { ...common, kind, columns: copy(p.columns, field),
      alternatives: copy(p.alternatives, row => copy(row, child => predicate(child, validate))) };
    default: throw new TypeError("Unknown predicate kind.");
  }
}

function value(input: Scalar | Values | Predicate, validate = true) {
  if (!input || typeof input !== "object") return input;
  return !Array.isArray(input) && "kind" in input ? predicate(input, validate) : values(input);
}

function checkWidth(rows: Values, width: number) {
  if (rows.some(row => (Array.isArray(row) ? row.length : 1) !== width))
    throw new TypeError("Default tuple width must match the number of columns.");
}

function checkField(f: Field) {
  if (typeof f.table !== "string" || !f.table.trim() || typeof f.column !== "string" || !f.column.trim())
    throw new TypeError("Binding fields require non-empty table and column names.");
}

function checkDefaultPredicate(p: Predicate, boundWidth = 0) {
  p.groupOnKeys?.forEach(checkField);
  const columns = p.kind === "topN" ? p.rankingFields : "columns" in p ? p.columns : undefined;
  columns?.forEach(checkField);
  if ("column" in p && p.column) checkField(p.column);
  const width = p.groupOnKeys?.length || columns?.length || ("column" in p && p.column ? 1 : 0);
  if (!width) throw new TypeError("A predicate default requires fields.");
  // Empty sets are absent for binding purposes, even when the slot has a different width.
  if (p.kind === "set" && !p.values.length) return;
  if (boundWidth && width !== boundWidth) throw new TypeError("Default predicate width must match the binding.");
  if (p.kind === "set") checkWidth(p.values, width);
  if (p.kind === "topN") p.incomingFilters?.forEach(child => checkDefaultPredicate(child));
  if (p.kind === "anyOf") p.alternatives.forEach(row => row.forEach(child => checkDefaultPredicate(child)));
}

function bindingDefault(b: Binding, width: number) {
  const input = b.default;
  if (b.kind === "filterValues" && !width) throw new TypeError("filterValues requires bound columns.");
  if (input == null) return input;
  if (b.kind === "scalar") {
    if (typeof input === "string" || typeof input === "number" || typeof input === "boolean")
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
    checkDefaultPredicate(projected, width);
    return projected;
  }
  throw new TypeError("Expected a filter default compatible with the binding.");
}

type ConfigMode = "runtime" | "analysis" | "inspection";
function binding(b: Binding, mode: "runtime" | "analysis") {
  const column = b.column == null ? undefined : field(b.column);
  const columns = "columns" in b ? optional(b.columns, field) : undefined;
  const common = { kind: b.kind, onEmpty: b.onEmpty, column, columns };
  // Analysis must see incomplete bindings so Core can locate diagnostics in the DAX.
  if (mode !== "runtime") {
    const input = b.default;
    return { ...common, default: input === undefined ? undefined : value(input) };
  }
  if (column) checkField(column);
  columns?.forEach(checkField);
  const width = columns?.length || (column ? 1 : 0);
  return { ...common, default: bindingDefault(b, width) };
}

function outputReference({ name, ordinal }: OutputReference, context: "binding" | "request"): OutputReference {
  if (name !== undefined && typeof name !== "string") throw new TypeError("Expected an output name string.");
  if (ordinal !== undefined && !Number.isSafeInteger(ordinal))
    throw new TypeError(context === "binding"
      ? "Invalid binding ordinal. Use a zero-based safe integer from prepared outputColumns or omit ordinal and supply a unique name."
      : "Expected an integer output ordinal.");
  if (name !== undefined) return { name, ordinal };
  if (ordinal !== undefined) return { ordinal };
  throw new TypeError("Expected an output name or ordinal.");
}

// A malformed object in a scalar slot has no contract fields to expose to inspection.
function inspectedScalar<T>(input: T) {
  return input !== null && typeof input === "object" ? {} : input;
}

function inspectedReference(ref: OutputReference) {
  if (!ref || typeof ref !== "object") return ref;
  return { name: inspectedScalar(ref.name), ordinal: inspectedScalar(ref.ordinal) };
}

function targetRecord(input: object) {
  if (!input || typeof input !== "object") return false;
  if (Reflect.ownKeys(input).length !== Object.keys(input).length) return false;
  const proto = Object.getPrototypeOf(input);
  if (proto === null || proto === Object.prototype) return true;
  // A plain record from another realm has that realm's Object.prototype.
  const constructor = Object.getOwnPropertyDescriptor(proto, "constructor")?.value;
  return Object.getPrototypeOf(proto) === null && Object.keys(proto).length === 0 &&
    typeof constructor === "function" && constructor.prototype === proto &&
    Function.prototype.toString.call(constructor) === Function.prototype.toString.call(Object);
}

function targetMap<T, U>(input: Record<string, T>, convert: (item: T) => U, validate: boolean) {
  if (!targetRecord(input)) {
    if (!validate) return inspectedScalar(input);
    throw new TypeError("Expected a target map.");
  }
  return Object.fromEntries(Object.entries(input).map(([id, item]) => [id, convert(item)]));
}

function targetFields(input: object, keys: string[]) {
  if (!targetRecord(input) || Object.keys(input).some(k => !keys.includes(k)))
    throw new TypeError(`Expected a target object with only ${keys.join(", ")}.`);
}

function projectConfig({ parameters, bindings, targets, expectedOutputs }: QueryConfig, mode: ConfigMode) {
  const validate = mode !== "inspection";
  // Retain malformed values at their own position, never fall back to enclosing host objects.
  function project<T, U>(input: T, convert: (value: T) => U) {
    if (!validate && (input === null || typeof input !== "object")) return input;
    return convert(input);
  }
  function list<T, U>(input: readonly T[], convert: (value: T) => U) {
    if (!validate && !Array.isArray(input)) return inspectedScalar(input);
    return copy(input, item => project(item, convert));
  }
  function text(value: string | undefined) {
    if (validate && value !== undefined && typeof value !== "string") throw new TypeError("Expected a string.");
    return validate ? value : inspectedScalar(value);
  }
  const reference = (ref: OutputReference) => validate ? outputReference(ref, "binding") : inspectedReference(ref);
  function selection(ref: HighlightSelection) {
    const { missing } = ref;
    if (validate && missing !== undefined && missing !== null && missing !== 0)
      throw new TypeError("Missing replacement must be null or 0.");
    return { ...reference(ref), missing: validate ? missing : inspectedScalar(missing) };
  }
  function queryBinding({ componentIds, groupingKeys, highlightOutputs }: QueryBinding) {
    return {
      componentIds: componentIds === undefined ? undefined : list(componentIds, text),
      groupingKeys: list(groupingKeys, reference),
      highlightOutputs: list(highlightOutputs, selection),
    };
  }
  function selector(item: TargetSelector) {
    if (validate) targetFields(item, ["tableVar", "discriminators"]);
    const { tableVar, discriminators } = item;
    return {
      tableVar: text(tableVar),
      discriminators: discriminators === undefined ? undefined : targetMap(discriminators, literal => {
        if (!validate) return inspectedScalar(literal);
        if (literal !== null && !["string", "number", "boolean"].includes(typeof literal) ||
            Number.isInteger(literal) && !Number.isSafeInteger(literal))
          throw new TypeError("Expected a scalar discriminator with safe integer precision.");
        return literal;
      }, validate),
    };
  }
  function outputSource({ kind, table, name }: OutputSource) {
    return { kind: text(kind), table: text(table), name: text(name) };
  }
  function outputLineage(lineage: OutputLineage) {
    const { kind } = lineage;
    switch (kind) {
      case "direct": return { kind, source: project(lineage.source, outputSource) };
      case "derived": return { kind, dependencies: list(lineage.dependencies, outputSource) };
      case "unknown": return { kind };
      default:
        if (!validate) return { kind: inspectedScalar(kind) };
        throw new TypeError("Unknown output lineage kind.");
    }
  }
  function expectedOutput({ ordinal, name, table, role, isGroupingKey, dataType, lineage }: OutputColumn) {
    if (validate && ordinal === null)
      throw new TypeError("expectedOutputs cannot contain a null ordinal. Copy outputColumns from a complete analysis (outputColumnsComplete: true).");
    if (validate && !Number.isSafeInteger(ordinal)) throw new TypeError("Expected an integer output ordinal.");
    if (validate && isGroupingKey !== undefined && typeof isGroupingKey !== "boolean")
      throw new TypeError("Expected a boolean isGroupingKey.");
    return { ordinal: validate ? ordinal : inspectedScalar(ordinal), name: text(name), table: text(table),
      role: text(role), isGroupingKey: validate ? isGroupingKey : inspectedScalar(isGroupingKey),
      dataType: text(dataType), lineage: project(lineage, outputLineage) };
  }
  function parameter(b: Binding) {
    if (mode !== "inspection") return binding(b, mode);
    const { kind, onEmpty, column, default: input } = b;
    const columns = "columns" in b ? b.columns : undefined;
    const common = { kind: inspectedScalar(kind), onEmpty: inspectedScalar(onEmpty),
      column: column === undefined ? undefined : project(column, field),
      columns: columns === undefined ? undefined : list(columns, field) };
    try { return { ...common, default: input === undefined ? undefined : value(input, false) }; }
    catch (error) {
      if (!(error instanceof TypeError)) throw error;
      return { ...common, default: input };
    }
  }
  return {
    targets: targets === undefined ? undefined : targetMap(targets, items => list(items, selector), validate),
    bindings: bindings === undefined ? undefined : project(bindings, entries => {
      if (!entries || typeof entries !== "object" || Array.isArray(entries)) {
        if (!validate) return inspectedScalar(entries);
        throw new TypeError("Expected a bindings object.");
      }
      return Object.fromEntries(Object.entries(entries).map(([id, b]) => [id, project(b, queryBinding)]));
    }),
    expectedOutputs: expectedOutputs === undefined ? undefined : list(expectedOutputs, expectedOutput),
    parameters: parameters && Object.fromEntries(Object.entries(parameters).map(([name, b]) =>
      [name, project(b, parameter)])),
  };
}

export function configJson(config: QueryConfig, runtime = false) {
  return JSON.stringify(projectConfig(config, runtime ? "runtime" : "analysis"), finiteNumbers);
}

function cursorScalar(v: Scalar) {
  if (v !== null && typeof v !== "string" && typeof v !== "number" && typeof v !== "boolean")
    throw new TypeError("Expected a scalar cursor value or explicit null for BLANK.");
  if (Number.isInteger(v) && !Number.isSafeInteger(v))
    throw new TypeError("Slicer cursor integers must be safe integers.");
  return v;
}

export function slicerJson(o: SlicerOptions, request: InteractionRequest) {
  if (request.targets !== undefined)
    throw new TypeError("Slicer queries accept global filters only. Resolve target filters before building a slicer.");
  if (o.pageSize !== undefined && (!Number.isSafeInteger(o.pageSize) || o.pageSize <= 0))
    throw new TypeError("Expected a positive safe integer page size.");
  const { nonEmptyMeasure, after } = o;
  return JSON.stringify({
    field: field(o.field), key: o.key && field(o.key), filters: optional(request.filters, predicate),
    includeSelf: o.includeSelf, includeBlank: o.includeBlank, search: o.search, pageSize: o.pageSize,
    nonEmptyMeasure: nonEmptyMeasure && { table: nonEmptyMeasure.table, name: nonEmptyMeasure.name },
    after: after && { values: copy(after.values, cursorScalar), stateHash: after.stateHash },
  }, finiteNumbers);
}

function projectRequest(r: InteractionRequest, explain: boolean | undefined, validate = true) {
  const filter = validate ? predicate : (p: Predicate) => predicate(p, false);
  const reference = (ref: OutputReference) => validate ? outputReference(ref, "request") : inspectedReference(ref);
  function interaction(item: TargetInteraction) {
    if (validate) targetFields(item, ["filters", "highlights", "highlightOutputs"]);
    const { filters, highlights, highlightOutputs } = item;
    return {
      filters: filters === undefined ? undefined : copy(filters, filter),
      highlights: highlights === undefined ? undefined : copy(highlights, filter),
      highlightOutputs: highlightOutputs === undefined ? undefined : copy(highlightOutputs, reference),
    };
  }
  return {
    explain,
    targets: r.targets === undefined ? undefined : targetMap(r.targets, interaction, validate),
    filters: optional(r.filters, filter), highlights: optional(r.highlights, filter),
    highlightOutputs: optional(r.highlightOutputs, reference),
    highlightMode: r.highlightMode, baselineCached: r.baselineCached,
    orderBy: optional(r.orderBy, key => ({ direction: key.direction,
      ...(key.alias !== undefined ? { alias: key.alias } : { column: field(key.column) }) })),
    startAt: r.startAt && { values: r.startAt.values, stateHash: r.startAt.stateHash },
    parameters: r.parameters && Object.fromEntries(Object.entries(r.parameters).map(([name, v]) => [name, value(v, validate)])),
  };
}

export function requestJson(r: InteractionRequest, inspect = false) {
  return JSON.stringify(projectRequest(r, r.explain || inspect || undefined), finiteNumbers);
}

// Even malformed requests may contain nested proxies. Copy data, not host methods,
// without JSON's conversion of non-finite numbers to null.
function plainData(value: unknown, seen = new WeakMap<object, object>()): unknown {
  if (typeof value === "function" || typeof value === "symbol") return undefined;
  if (!value || typeof value !== "object") return value;
  if (seen.has(value)) return seen.get(value);
  if (Array.isArray(value)) {
    const items: unknown[] = [];
    seen.set(value, items);
    for (let i = 0; i < value.length; i++) items.push(plainData(value[i], seen));
    return items;
  }
  const fields: Record<string, unknown> = Object.create(null);
  seen.set(value, fields);
  for (const [key, item] of Object.entries(value)) {
    const data = plainData(item, seen);
    if (data !== undefined) fields[key] = data;
  }
  return fields;
}

export function refusedInput(request: InteractionRequest, query: QueryConfig): { input: InteractionRequest } & QueryConfig {
  let input: InteractionRequest | ReturnType<typeof projectRequest>;
  try {
    input = projectRequest(request, request.explain, false);
  } catch (error) {
    if (!(error instanceof TypeError)) throw error;
    // Malformed JavaScript inputs (e.g. an unknown predicate) can fail projection itself.
    const { explain, targets, filters, highlights, highlightOutputs, highlightMode, baselineCached, orderBy, startAt, parameters } = request;
    input = { explain, targets, filters, highlights, highlightOutputs, highlightMode, baselineCached, orderBy, startAt, parameters };
  }
  const config = request.config && projectConfig(request.config, "inspection");
  const snapshot = plainData({ input: { ...input, config }, ...projectConfig(query, "inspection") });
  return structuredClone(snapshot) as { input: InteractionRequest } & QueryConfig;
}
