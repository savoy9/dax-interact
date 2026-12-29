import { Bool, Field, Int64, Schema, Table, Utf8, tableFromIPC, tableToIPC, vectorFromArray } from "apache-arrow";
import type { LogicalTable, SemanticType } from "./verification.js";

function storage(type?: SemanticType) {
  switch (type) {
    case "wholeNumber": return new Int64();
    case "boolean": return new Bool();
    // Do not round exact decimal strings or apply a timezone to local model dates.
    case "decimalNumber": case "fixedDecimal": case "date": case "time": case "dateTime": case "text":
      return new Utf8();
    default: throw new Error("Missing or unsupported semantic type.");
  }
}

export function encodeOutput({ columns, rows }: LogicalTable) {
  const schema = new Schema(columns.map(({ name, type }) => {
    if (!type) throw new Error("Missing semantic type.");
    return new Field(name, storage(type), true, new Map([["semanticType", type]]));
  }));
  if (!rows.length) return tableToIPC(new Table(schema), "file");
  const vectors = columns.map(({ type }, index) => {
    const values = rows.map(row => {
      const value = row[index];
      if (value === null) return null;
      if (type === "wholeNumber") {
        if (typeof value === "boolean" || (typeof value === "number" && !Number.isSafeInteger(value)))
          throw new Error("Expected an exact integer.");
        const integer = BigInt(value);
        if (BigInt.asIntN(64, integer) !== integer) throw new Error("Whole Number outside Int64 range.");
        return integer;
      }
      return type === "decimalNumber" || type === "fixedDecimal" ? String(value) : value;
    });
    return vectorFromArray(values, schema.fields[index].type);
  });
  // Positional vector keys keep integer-like column names in descriptor order.
  const table = new Table(schema, Object.fromEntries(vectors.map((v, i) => [`c${i}`, v])));
  return tableToIPC(table, "file");
}

export function decodeOutput(bytes: Uint8Array, columns: LogicalTable["columns"], rowCount: number): LogicalTable {
  const table = tableFromIPC(bytes);
  if (!Array.isArray(columns) || !columns.length || table.numCols !== columns.length || table.numRows !== rowCount)
    throw new Error("Incomplete Arrow output.");
  const vectors = columns.map(({ name, type }, index) => {
    const field = table.schema.fields[index];
    if (field.name !== name || field.metadata.get("semanticType") !== type || String(field.type) !== String(storage(type)))
      throw new Error("Arrow schema differs from the declared logical schema.");
    return table.getChildAt(index)!;
  });
  return { columns, rows: Array.from({ length: rowCount }, (_, i) => vectors.map(v => v.get(i))) };
}
