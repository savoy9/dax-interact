import { Bool, Field, Int64, Schema, Table, Utf8, tableFromIPC, tableToIPC, vectorFromArray } from "apache-arrow";
import { toUSVString } from "node:util";
import type { LogicalTable, SemanticType } from "./verification.js";
import { exactNumber } from "./verification-numeric.js";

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
    if (name.startsWith("\uFEFF") || toUSVString(name) !== name)
      throw new Error("Column name cannot round-trip through Arrow UTF-8. Supply a logical alias.");
    return new Field(name, storage(type), true, new Map([["semanticType", type]]));
  }));
  if (!rows.length) return tableToIPC(new Table(schema), "file");
  const vectors = columns.map(({ type }, index) => {
    const values = rows.map(row => {
      const value = row[index];
      if (value === null) return null;
      if (typeof value === "string" && toUSVString(value) !== value)
        throw new Error("Invalid Unicode cannot round-trip through Arrow UTF-8.");
      if (type === "wholeNumber") {
        const integer = exactNumber(value, type);
        if (!integer) throw new Error("Expected an exact Int64.");
        return integer.n;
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
  columns.forEach(({ name, type }, index) => {
    const field = table.schema.fields[index];
    if (field.name !== name || field.metadata.get("semanticType") !== type || String(field.type) !== String(storage(type)))
      throw new Error("Arrow schema differs from the declared logical schema.");
  });
  // Arrow JS's default string decoder consumes a leading U+FEFF as a byte-order mark.
  // Each cell is a value, not a file: preserve that character as part of the text.
  const utf8 = new TextDecoder("utf-8", { ignoreBOM: true, fatal: true });
  const rows = table.batches.flatMap(batch => {
    const vectors = columns.map((_, i) => batch.getChildAt(i)!);
    return Array.from({ length: batch.numRows }, (_, i) => vectors.map(vector => {
      if (!(vector.type instanceof Utf8) || !vector.isValid(i)) return vector.get(i);
      const { values, valueOffsets } = vector.data[0];
      return utf8.decode(values.subarray(valueOffsets[i], valueOffsets[i + 1]));
    }));
  });
  return { columns, rows };
}
