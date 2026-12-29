import { copy } from "./json.js";
import type { VerificationCase } from "./verification.js";

const semanticTypes = ["wholeNumber", "fixedDecimal", "decimalNumber", "text", "boolean", "date", "dateTime", "time"] as const;
export type SemanticType = typeof semanticTypes[number];
/** null is BLANK. Preserve exact integers and currency without a floating-point conversion. */
export type LogicalCell = string | number | bigint | boolean | null;
export interface LogicalColumn {
  name: string;
  /** Omitted when the provider supplied no type evidence. */
  type?: SemanticType;
}
export interface LogicalTable {
  columns: readonly LogicalColumn[];
  rows: readonly (readonly LogicalCell[])[];
}

type ColumnRef = string | number;
interface Discriminator {
  column: ColumnRef;
  equals: string | number | boolean | null;
}
export interface OutputMapping {
  output: string;
  where?: Discriminator;
  columns: readonly { from: ColumnRef; as?: string }[];
}
export interface QueryRequest {
  id: string;
  dax: string;
  /** In physical result order, including empty tables. */
  resultSets: readonly {
    id: string;
    mappings: readonly OutputMapping[];
    excludeColumns?: readonly { column: ColumnRef; reason: string }[];
    excludeRows?: readonly { where: Discriminator; reason: string }[];
  }[];
}
export interface QueryPlan {
  version: 1;
  scenarioId: string;
  requests: readonly QueryRequest[];
}

interface ResultIdentity {
  requestId: string;
  resultSet: string;
}
export interface QueryResult extends ResultIdentity {
  table: LogicalTable;
}
export type MappingEntry = ResultIdentity & (
  | { kind: "discriminator" | "unmappedColumn"; column: number }
  | { kind: "unmappedRow"; row: number }
  | { kind: "excludedColumn"; column: number; reason: string }
  | { kind: "excludedRow"; row: number; reason: string }
);
export interface MappedOutputs {
  scenarioId: string;
  outputs: Readonly<Record<string, LogicalTable>>;
  /** Physical coverage only, not a verdict about type evidence or equivalence. */
  complete: boolean;
  accounting: readonly MappingEntry[];
}

type Requests = QueryPlan["requests"];
export type QueryPlanSource<State> = QueryPlan | ((state: State) => Requests | Promise<Requests>);

function fields(value: object, allowed: string[]) {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("Expected a query plan object.");
  for (const key of Object.keys(value)) {
    if (!allowed.includes(key)) throw new Error(`Unsupported query plan property: ${key}.`);
  }
}

function text(value: string, role: string) {
  if (typeof value !== "string" || !value.trim()) throw new Error(`Expected a nonempty ${role}.`);
  return value;
}

function distinct(ids: string[], role: string) {
  if (!ids.length || new Set(ids).size !== ids.length)
    throw new Error(`Expected distinct ${role} IDs and at least one ${role}.`);
}

function reference(value: ColumnRef) {
  if (typeof value === "string") return text(value, "column name");
  if (!Number.isSafeInteger(value) || value < 0) throw new Error("Expected a zero-based column position.");
  return value;
}

function discriminator(filter: Discriminator): Discriminator {
  fields(filter, ["column", "equals"]);
  const { column, equals } = filter;
  if (equals !== null && typeof equals !== "string" && typeof equals !== "boolean" &&
      (!Number.isFinite(equals) || (Number.isInteger(equals) && !Number.isSafeInteger(equals))))
    throw new Error("Expected a portable discriminator value.");
  return { column: reference(column), equals };
}

function projection(mapping: OutputMapping): OutputMapping {
  fields(mapping, ["output", "columns", "where"]);
  const columns = copy(mapping.columns, item => {
    fields(item, ["from", "as"]);
    const from = reference(item.from);
    return item.as === undefined ? { from } : { from, as: text(item.as, "logical column name") };
  });
  if (!columns.length) throw new Error("Expected at least one projected column.");
  const output = text(mapping.output, "logical output name");
  return { output, columns, ...(mapping.where === undefined ? {} : { where: discriminator(mapping.where) }) };
}

/** Validate both generated and deserialized plans before a host submits any requests. */
export function validateQueryPlan(plan: QueryPlan): QueryPlan {
  fields(plan, ["version", "scenarioId", "requests"]);
  if (plan.version !== 1) throw new Error("Unsupported query plan version.");
  const scenarioId = text(plan.scenarioId, "scenario ID");
  const requests = copy(plan.requests, request => {
    fields(request, ["id", "dax", "resultSets"]);
    const resultSets = copy(request.resultSets, set => {
      fields(set, ["id", "mappings", "excludeColumns", "excludeRows"]);
      return {
        id: text(set.id, "result set ID"), mappings: copy(set.mappings, projection),
        ...(set.excludeColumns === undefined ? {} : { excludeColumns: copy(set.excludeColumns, item => {
          fields(item, ["column", "reason"]);
          return { column: reference(item.column), reason: text(item.reason, "column exclusion reason") };
        }) }),
        ...(set.excludeRows === undefined ? {} : { excludeRows: copy(set.excludeRows, item => {
          fields(item, ["where", "reason"]);
          return { where: discriminator(item.where), reason: text(item.reason, "row exclusion reason") };
        }) }),
      };
    });
    distinct(resultSets.map(s => s.id), "result set");
    return { id: text(request.id, "request ID"), dax: text(request.dax, "DAX query"), resultSets };
  });
  distinct(requests.map(r => r.id), "request");
  if (!requests.some(r => r.resultSets.some(s => s.mappings.length)))
    throw new Error("Expected at least one logical output.");
  return { version: 1, scenarioId, requests };
}

/** Resolve once. Only generators see state; the resulting plans contain data, not callbacks. */
export async function createQueryPlans<State>(testCase: VerificationCase, resolve: (testCase: VerificationCase) => State,
  sources: { reference: QueryPlanSource<State>; candidate: QueryPlanSource<State> }) {
  const scenarioId = testCase.id;
  const state = structuredClone(resolve(testCase));
  async function build(source: QueryPlanSource<State>) {
    const plan = typeof source === "function"
      ? { version: 1 as const, scenarioId, requests: await source(structuredClone(state)) }
      : source;
    if (plan.scenarioId !== scenarioId) throw new Error("Query plan does not match the verification scenario.");
    return validateQueryPlan(plan);
  }
  return { reference: await build(sources.reference), candidate: await build(sources.candidate) };
}

type Partition = { columns: LogicalColumn[]; rows: LogicalCell[][] };

function mapTable(identity: ResultIdentity, set: QueryRequest["resultSets"][number], table: LogicalTable,
  outputs: Map<string, Partition>, accounting: MappingEntry[]) {
  if (!Array.isArray(table?.columns) || !Array.isArray(table.rows))
    throw new Error("Expected physical columns and positional rows.");
  const names = new Map<string, number>();
  for (const [i, descriptor] of table.columns.entries()) {
    const name = text(descriptor.name, "physical column name");
    if (descriptor.type !== undefined && !semanticTypes.includes(descriptor.type))
      throw new Error(`Unsupported semantic type at column ${i}.`);
    names.set(name, names.has(name) ? -1 : i);
  }
  function position(ref: ColumnRef) {
    const i = typeof ref === "number" ? ref : names.get(ref);
    if (i === undefined || i < 0 || i >= table.columns.length)
      throw new Error(`Missing or ambiguous physical column: ${ref}.`);
    return i;
  }

  const projected = new Set<number>(), discriminators = new Set<number>();
  function predicate({ column, equals }: Discriminator) {
    const i = position(column);
    discriminators.add(i);
    return (row: readonly LogicalCell[]) => row[i] === equals;
  }
  const routes = set.mappings.map(({ output, columns: selection, where }) => {
    const indices = selection.map(c => position(c.from));
    const columns = indices.map((i, j) => {
      projected.add(i);
      const { name, type } = table.columns[i];
      return { name: selection[j].as ?? name, ...(type === undefined ? {} : { type }) };
    });
    if (new Set(columns.map(c => c.name)).size !== columns.length)
      throw new Error(`Duplicate logical column in ${output}.`);
    const partition = outputs.get(output) ?? { columns, rows: [] };
    if (partition.columns.length !== columns.length || columns.some((c, i) =>
      c.name !== partition.columns[i].name || c.type !== partition.columns[i].type))
      throw new Error(`Incompatible partition for ${output}.`);
    outputs.set(output, partition);
    return { output, indices, partition, matches: where && predicate(where) };
  });
  const exclusions = (set.excludeRows ?? []).map(({ where, reason }) => ({ matches: predicate(where), reason }));
  for (const column of discriminators) accounting.push({ ...identity, kind: "discriminator", column });
  const excluded = new Set<number>();
  for (const item of set.excludeColumns ?? []) {
    const column = position(item.column);
    if (projected.has(column) || discriminators.has(column) || excluded.has(column))
      throw new Error(`Conflicting exclusion for physical column ${column}.`);
    excluded.add(column);
    accounting.push({ ...identity, kind: "excludedColumn", column, reason: item.reason });
  }
  for (const column of table.columns.keys()) {
    if (!projected.has(column) && !discriminators.has(column) && !excluded.has(column))
      accounting.push({ ...identity, kind: "unmappedColumn", column });
  }

  for (const [row, cells] of table.rows.entries()) {
    if (!Array.isArray(cells) || cells.length !== table.columns.length)
      throw new Error(`Expected ${table.columns.length} cells at physical row ${row}.`);
    for (const cell of cells) {
      if (cell !== null && typeof cell !== "string" && typeof cell !== "boolean" && typeof cell !== "bigint" &&
          !Number.isFinite(cell)) throw new Error(`Expected scalar cells or explicit null at physical row ${row}.`);
    }
    const destinations = new Set<string>();
    for (const { output, indices, partition, matches } of routes) {
      if (matches && !matches(cells)) continue;
      if (destinations.has(output)) throw new Error(`Overlapping partitions for ${output} at physical row ${row}.`);
      destinations.add(output);
      partition.rows.push(indices.map(i => cells[i]));
    }
    const skipped = exclusions.filter(e => e.matches(cells));
    if (skipped.length > 1 || (skipped.length && destinations.size))
      throw new Error(`Conflicting exclusion at physical row ${row}.`);
    if (skipped.length) accounting.push({ ...identity, kind: "excludedRow", row, reason: skipped[0].reason });
    else if (!destinations.size) accounting.push({ ...identity, kind: "unmappedRow", row });
  }
}

/** Project in plan order, preserving physical row order and multiplicity within each result set. */
export function mapQueryResults(plan: QueryPlan, results: readonly QueryResult[]): MappedOutputs {
  const { scenarioId, requests } = validateQueryPlan(plan);
  const tables = new Map<string, LogicalTable>();
  const key = (identity: ResultIdentity) => JSON.stringify([identity.requestId, identity.resultSet]);
  for (const result of results) {
    const id = key(result);
    if (tables.has(id)) throw new Error("Duplicate physical result set.");
    tables.set(id, result.table);
  }
  const outputs = new Map<string, Partition>(), accounting: MappingEntry[] = [];
  for (const request of requests) {
    for (const set of request.resultSets) {
      const identity = { requestId: request.id, resultSet: set.id };
      const id = key(identity);
      const table = tables.get(id);
      if (!table) throw new Error(`Missing physical result set: ${request.id}, ${set.id}.`);
      tables.delete(id);
      mapTable(identity, set, table, outputs, accounting);
    }
  }
  if (tables.size) throw new Error("Unexpected physical result set.");
  const complete = !accounting.some(e => e.kind === "unmappedColumn" || e.kind === "unmappedRow");
  return { scenarioId, outputs: Object.fromEntries(outputs), complete, accounting };
}
