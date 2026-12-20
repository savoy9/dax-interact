import type { InteractionConfiguration, InteractionContribution, ResolvedTargetInteractions } from "@microsoft/fabric-interaction-manager";
import type { Field, InteractionRequest, Predicate, Scalar } from "./contracts.js";

export type SemanticSelection = InteractionContribution["selections"][number];
type Term = SemanticSelection["predicates"][number];
type Fields = InteractionConfiguration["fields"];
type SetTerm = Extract<Term, { type: "set" }>;

function scalar(value: SetTerm["values"][number]): Scalar {
  if (value.kind === "blank") return null;
  return value.value instanceof Date ? value.value.toISOString().slice(0, -1) : value.value;
}

const exact = (p: Term): p is SetTerm => p.type === "set" && !p.excluded && p.values.length === 1;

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

  function convert(p: Term, incoming?: readonly InteractionContribution[]): Predicate {
    const field = column(p.fieldId);
    switch (p.type) {
      case "set": return { kind: "set", column: field, operator: p.excluded ? "notIn" : "in", values: p.values.map(scalar) };
      case "range":
        if (!p.min && !p.max) return { kind: "blank", column: field, operator: "isNotBlank" };
        return { kind: "range", column: field, lower: p.min && scalar(p.min), upper: p.max && scalar(p.max),
          includeLower: p.min?.inclusive, includeUpper: p.max?.inclusive };
      case "blank": return { kind: "blank", column: field, operator: p.operator };
      case "text": return { kind: "text", column: field, operator: p.operator, terms: p.terms, match: p.match,
        caseSensitive: p.caseSensitive, negated: p.negated };
      case "datePart": return { kind: "datePart", column: field, part: p.part, values: p.values };
      case "topN": {
        const rank = lookup(p.orderByFieldId);
        const name = rank.kind === "measure" ? rank.measure : rank.column;
        const reference = `'${rank.table.replaceAll("'", "''")}'[${name.replaceAll("]", "]]")}]`;
        const functions = { sum: "SUM", min: "MIN", max: "MAX", count: "COUNT", average: "AVERAGE", distinctCount: "DISTINCTCOUNT" };
        if (rank.kind !== "measure" && (!p.aggregation || !Object.hasOwn(functions, p.aggregation)))
          throw new Error("Ranking a column requires a supported aggregation.");
        return { kind: "topN", count: p.count, rankingFields: [field], direction: p.direction === "bottom" ? "asc" : "desc",
          orderBy: rank.kind === "measure" ? reference : `${functions[p.aggregation!]}(${reference})`,
          breakTies: true, incomingFilters: incoming?.map(contribution) };
      }
    }
  }

  function contribution({ selections, incomingFilters }: Pick<InteractionContribution, "selections" | "incomingFilters">): Predicate {
    const ids = new Set<string>();
    const rows = selections.map(({ predicates }) => {
      const row = predicates.filter(p => {
        const keys = lookup(p.fieldId).groupOnKeys;
        if (keys?.length && exact(p)) {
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
    const order = [...ids];
    const columns = order.map(column);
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
      return convert(first, incomingFilters);
    return { kind: "anyOf", columns, alternatives: rows.map(row => row.map(p => convert(p))) };
  }

  if ("predicates" in input) return { filters: [contribution({ selections: [input] })] };
  return { filters: input.filters.map(contribution), highlights: input.highlight ? [contribution(input.highlight)] : [] };
}
