import { queries, type Bar, type Controls } from "./report";
import { executeQuery, type Charts } from "./chartModel";

export async function load(_bar?: Bar, _slicers?: Controls): Promise<Charts> {
  const [accounts, types, trend] = await Promise.all(
    [queries.accounts, queries.types, queries.trend].map(query => executeQuery({ query })));
  return { accounts: { all: accounts }, types: { all: types }, trend: { all: trend } };
}
