import { executeQuery } from "./salesModel";
import months from "./queries/months.dax?raw";
import systems from "./queries/systems.dax?raw";
import productTypes from "./queries/types.dax?raw";
import accounts from "./queries/accounts.dax?raw";
import types from "./queries/product-types.dax?raw";
import kpis from "./queries/kpis-budget.dax?raw";
import trend from "./queries/trend.dax?raw";
import detailRows from "./queries/invoice-lines.dax?raw";
import detailTotals from "./queries/invoice-kpis.dax?raw";

export const queries = { months, systems, productTypes, accounts, types, kpis, trend, detailRows, detailTotals };
export type Target = keyof typeof queries;
export type Controls = {
  month: string;
  systems: string[];
  productTypes: string[];
  bar?: Bar;
  drill?: Bar;
};
export type Bar = { field: "KeyAccount" | "Type"; value: string };

async function load(query: string) {
  const result = await executeQuery({ query });
  if (result.status === "error") throw new Error(result.error.message);
  return result.table.rows.map(([label, value]) => ({ label: String(label), value: Number(value) }));
}

export async function loadReport(controls: Controls) {
  if (controls.drill) {
    const [detailRows, detailTotals] = await Promise.all([load(queries.detailRows), load(queries.detailTotals)]);
    return { page: "detail" as const, drill: controls.drill, detailRows, detailTotals };
  }
  const [months, systems, productTypes, accounts, types, kpis, trend] = await Promise.all([
    load(queries.months), load(queries.systems), load(queries.productTypes),
    load(queries.accounts), load(queries.types), load(queries.kpis), load(queries.trend),
  ]);
  return { page: "overview" as const, months, systems, productTypes, accounts, types, kpis, trend };
}
