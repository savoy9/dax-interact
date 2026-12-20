import type * as Fabric from "@microsoft/fabric-interaction-manager";
import type { Field, InteractionRequest, Predicate, Scalar } from "./contracts.js";

// Public types stay self-contained when the optional manager is absent.
type Fields = Readonly<Record<string,
  | { kind?: "column"; table: string; column: string; dataType: "number" | "string" | "boolean" | "date" | "datetime";
      groupOnKeys?: readonly string[] }
  | { kind: "measure"; table: string; measure: string; groupOnKeys?: never }
>>;
type Boundary = { kind: "value"; value: string | number | boolean | Date; inclusive?: boolean };
type Term = { fieldId: string } & (
  | { type: "set"; values: readonly (Boundary | { kind: "blank" })[]; excluded?: boolean }
  | { type: "range"; min?: Boundary; max?: Boundary }
  | { type: "blank"; operator: "isBlank" | "isNotBlank" }
  | { type: "text"; operator: "equals" | "startsWith" | "contains"; terms: readonly string[];
      match: "all" | "any"; caseSensitive?: boolean; negated?: boolean }
  | { type: "datePart"; part: "year" | "semester" | "quarter" | "month"; values: readonly number[] }
  | { type: "topN"; orderByFieldId: string; count: number; direction?: "top" | "bottom";
      aggregation?: "sum" | "min" | "max" | "count" | "average" | "distinctCount" }
);
export interface SemanticSelection { readonly predicates: readonly Term[] }
interface InteractionContribution {
  sourceId: string; selections: readonly SemanticSelection[]; incomingFilters?: readonly InteractionContribution[];
}
interface ResolvedTargetInteractions {
  revision: number; filters: readonly InteractionContribution[]; highlight?: InteractionContribution;
}
type Compatible<T extends Parameters<typeof fromFabric>> = T;
type CheckFabricInputs = Compatible<[Fabric.InteractionConfiguration["fields"],
  Fabric.ResolvedTargetInteractions | Fabric.InteractionContribution["selections"][number]]>;
type SetTerm = Extract<Term, { type: "set" }>;

function scalar(value: SetTerm["values"][number]): Scalar {
  if (value.kind === "blank") return null;
  if (value.value instanceof Date) throw new Error("Use a timezone-free ISO string instead of a Date.");
  if (typeof value.value === "number" && !Number.isFinite(value.value)) throw new Error("Expected a finite number.");
  return value.value;
}

const exact = (p: Term): p is SetTerm => p.type === "set" && !p.excluded && p.values.length === 1;

function validateScalar(input: SetTerm["values"][number], field: Field) {
  const v = scalar(input);
  if (v === null) return;
  const type = field.dataType;
  if (type !== "date" && type !== "datetime") {
    if (typeof v !== type) throw new Error(`Expected a ${type} value for ${field.column}.`);
    return;
  }
  if (typeof v !== "string" || !/^\d{4}-\d\d-\d\d(?:T\d\d:\d\d:\d\d(?:\.\d{1,3})?)?$/.test(v) ||
      Number(v.slice(0, 4)) < 100 || (type === "datetime" && v.length === 10))
    throw new Error(`Expected a timezone-free ISO ${type}.`);
  const date = new Date(v.length === 10 ? v : `${v}Z`);
  if (!Number.isFinite(date.getTime()) || date.toISOString().slice(0, 10) !== v.slice(0, 10) ||
      (type === "date" && date.getTime() % 86400000 !== 0)) throw new Error(`Invalid ${type} value.`);
}

export function fromFabric(fields: Fields, input: SemanticSelection | ResolvedTargetInteractions): InteractionRequest {
  function lookup(id: string) {
    if (!Object.hasOwn(fields, id)) throw new Error(`Unknown Fabric field: ${id}`);
    return fields[id];
  }

  function column(id: string): Field {
    const field = lookup(id);
    if (field.kind === "measure") throw new Error(`Expected a column: ${id}`);
    return { table: field.table, column: field.column, dataType: field.dataType };
  }

  function distinctColumns(ids: Iterable<string>) {
    const columns = Array.from(ids, column);
    const identities = columns.map(f => JSON.stringify([f.table.toLowerCase(), f.column.toLowerCase()]));
    if (new Set(identities).size !== columns.length)
      throw new Error("Multi-field selections must reference distinct model columns.");
    return columns;
  }

  function convert(p: Term, incoming?: Predicate[]): Predicate {
    const field = column(p.fieldId);
    switch (p.type) {
      case "set": return { kind: "set", column: field, operator: p.excluded ? "notIn" : "in", values: p.values.map(scalar) };
      case "range":
        if (!["date", "datetime", "number"].includes(field.dataType!)) throw new Error("Invalid range field type.");
        if (p.min) validateScalar(p.min, field);
        if (p.max) validateScalar(p.max, field);
        if (!p.min && !p.max) return { kind: "blank", column: field, operator: "isNotBlank" };
        return { kind: "range", column: field, lower: p.min && scalar(p.min), upper: p.max && scalar(p.max),
          includeLower: p.min?.inclusive, includeUpper: p.max?.inclusive };
      case "blank": return { kind: "blank", column: field, operator: p.operator };
      case "text":
        if (field.dataType !== "string" || !p.terms.length || p.terms.some(t => typeof t !== "string" || !t.length))
          throw new Error("Text searches require a string field and nonempty terms.");
        return { kind: "text", column: field, operator: p.operator, terms: p.terms, match: p.match,
        caseSensitive: p.caseSensitive, negated: p.negated };
      case "datePart": {
        const max = { year: 9999, semester: 2, quarter: 4, month: 12 }[p.part];
        if ((field.dataType !== "date" && field.dataType !== "datetime") ||
            !p.values.every(n => Number.isInteger(n) && n >= (p.part === "year" ? 100 : 1) && n <= max))
          throw new Error("Invalid date-part field or values.");
        return { kind: "datePart", column: field, part: p.part, values: p.values };
      }
      case "topN": {
        if (lookup(p.fieldId).groupOnKeys) throw new Error("Rank the key column instead of a field with group-on keys.");
        if (!Number.isSafeInteger(p.count) || p.count < 1) throw new Error("Top N count must be a positive safe integer.");
        const rank = lookup(p.orderByFieldId);
        if (rank.kind === "measure" && p.aggregation !== undefined) throw new Error("Cannot aggregate a ranking measure.");
        if (rank.kind !== "measure" && rank.dataType !== "number") throw new Error("Ranking columns must be numeric.");
        const name = rank.kind === "measure" ? rank.measure : rank.column;
        const reference = `'${rank.table.replaceAll("'", "''")}'[${name.replaceAll("]", "]]")}]`;
        const functions = { sum: "SUM", min: "MIN", max: "MAX", count: "COUNT", average: "AVERAGE", distinctCount: "DISTINCTCOUNT" };
        if (rank.kind !== "measure" && (!p.aggregation || !Object.hasOwn(functions, p.aggregation)))
          throw new Error("Ranking a column requires a supported aggregation.");
        return { kind: "topN", count: p.count, rankingFields: [field], direction: p.direction === "bottom" ? "asc" : "desc",
          orderBy: rank.kind === "measure" ? reference : `${functions[p.aggregation!]}(${reference})`,
          breakTies: true, incomingFilters: incoming };
      }
    }
  }

  function contribution({ selections, incomingFilters, sourceId }: InteractionContribution,
    role: "filter" | "highlight" | "rankingScope", sources: Set<string>): Predicate {
    if (sources.has(sourceId)) throw new Error(`Duplicate interaction contribution from source ${sourceId}.`);
    sources.add(sourceId);
    if (selections.some(s => s.predicates.some(p => p.type === "topN"))) {
      if (role !== "filter") throw new Error(`Top N is not allowed in ${role}.`);
      if (selections.length !== 1 || selections[0].predicates.length !== 1)
        throw new Error("Top N must be a standalone filter.");
      const scope = new Set([sourceId]);
      return convert(selections[0].predicates[0], incomingFilters?.map(c => contribution(c, "rankingScope", scope)));
    }
    if (incomingFilters?.length) throw new Error("Incoming filters are only valid on Top N.");
    distinctColumns(new Set(selections.flatMap(s => s.predicates.map(p => p.fieldId))));
    const ids = new Set<string>();
    const rows = selections.map(({ predicates }) => {
      const grouped = new Set<string>();
      const row = predicates.filter(p => {
        const keys = lookup(p.fieldId).groupOnKeys;
        if (p.type === "set") {
          const field = column(p.fieldId);
          p.values.forEach(v => validateScalar(v, field));
        }
        if (keys?.length && p.type === "set" && !p.excluded && p.values.length > 1)
          throw new Error("Fields with group-on keys require one value per selection.");
        if (keys?.length && exact(p)) {
          if (grouped.has(p.fieldId)) throw new Error("Duplicate grouped selection.");
          grouped.add(p.fieldId);
          if (!keys.every(id => predicates.some(term => term.fieldId === id && exact(term))))
            throw new Error(`Missing group-on key for ${p.fieldId}`);
          if (!keys.includes(p.fieldId)) return false;
        }
        ids.add(p.fieldId);
        keys?.forEach(key => ids.add(key));
        return true;
      });
      if (!row.length) throw new Error("Empty Fabric selection.");
      return row;
    });
    if (!rows.length) throw new Error("Omit cleared Fabric sources.");
    const order = [...ids].sort();
    const columns = distinctColumns(order);
    if (ids.size === 1 && rows.every(row => row.length === 1 && row[0].type === "set" && !row[0].excluded)) {
      const values = rows.flatMap(row => row[0].type === "set" ? row[0].values.map(scalar) : []);
      if (values.length) return { kind: "set", operator: "in", column: columns[0], values };
    }
    if (ids.size > 1 && rows.every(row => row.length === ids.size && row.every(exact) && new Set(row.map(t => t.fieldId)).size === ids.size)) {
      return { kind: "set", operator: "tupleSet", columns,
        values: rows.map(row => order.map(id => scalar(row.find((p): p is SetTerm => p.fieldId === id && exact(p))!.values[0]))) };
    }
    const first = rows[0][0];
    // Fabric empty sets are active (match none/all), unlike a cleared Core set.
    if (rows.length === 1 && rows[0].length === 1 && ids.size === 1 && !(first.type === "set" && !first.values.length))
      return convert(first);
    if (new Set(columns.map(f => f.table.toLowerCase())).size > 1)
      throw new Error("Cross-table selections require exact tuples.");
    return { kind: "anyOf", columns, alternatives: rows.map(row => row.map(p => convert(p))) };
  }

  const sources = new Set<string>();
  if ("predicates" in input) return { filters: [contribution({ sourceId: "", selections: [input] }, "filter", sources)] };
  return { filters: input.filters.map(c => contribution(c, "filter", sources)),
    highlights: input.highlight ? [contribution(input.highlight, "highlight", sources)] : [] };
}
