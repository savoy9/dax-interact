import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { fromFabric } from "dax-interact";

const root = new URL("../../../crates/dax-interact-core/tests/fixtures/", import.meta.url);
export const path = name => fileURLToPath(new URL(name, root));
export const read = name => readFileSync(path(name), "utf8");
export const schema = JSON.parse(read("schema.json"));
export const queries = Object.fromEntries(readdirSync(root).filter(f => f.endsWith(".dax")).map(f => [f, read(f)]));
export const fields = {
  type: { table: "Account", column: "Account Type", dataType: "string" },
  key: { table: "Account", column: "Key", dataType: "number" },
  month: { table: "Trend Date", column: "Month Start", dataType: "datetime" },
  sales: { table: "Invoices", kind: "measure", measure: "Net sales EUR" },
};
export const set = (fieldId, ...values) => ({
  type: "set", fieldId, values: values.map(value => value === null ? { kind: "blank" } : { kind: "value", value }),
});
export const source = (...predicates) => ({ sourceId: "slicer", selections: [{ predicates }] });
export const account = source(set("type", "Key Account"));
export const request = fromFabric(fields, { revision: 1, filters: [account] });
