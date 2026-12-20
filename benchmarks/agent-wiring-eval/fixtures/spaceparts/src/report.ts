import { executeQuery } from "./salesModel";
import months from "./queries/months.dax?raw";
import accounts from "./queries/accounts.dax?raw";
import types from "./queries/product-types.dax?raw";
import kpis from "./queries/kpis-budget.dax?raw";
import trend from "./queries/trend.dax?raw";

export const queries = { months, accounts, types, kpis, trend };
export type Target = keyof typeof queries;
export type Controls = { month: string; account: string };

async function load(query: string) {
  const result = await executeQuery({ query });
  if (result.status === "error") throw new Error(result.error.message);
  return result.table.rows.map(([label, value]) => ({ label: String(label), value: Number(value) }));
}

export async function loadReport(_controls: Controls) {
  const [months, accounts, types, kpis, trend] = await Promise.all([
    load(queries.months), load(queries.accounts), load(queries.types), load(queries.kpis), load(queries.trend),
  ]);
  return { months, accounts, types, kpis, trend };
}
