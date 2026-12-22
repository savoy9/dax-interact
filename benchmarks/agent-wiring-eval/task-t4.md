# T4 | Advanced SpaceParts interactions

Wire the Advanced panel's `load` in `src/load.ts` using the quickstart stack
and Fabric InteractionManager for filter state and rules. Each request replaces
the previous controls. Preserve the panel, input/result types, offline
`executeQuery` boundary, projections and tests. Send one query per supported
action; return its rows, not locally filtered or sorted data.

- Filter Key Accounts by `'Customers'[Key Account Name]`. Select `(Blank)` as
  a real blank, then clear back to all accounts. Support case-insensitive
  `contains` and `startsWith` searches, excluding blanks.
- Rank the Top-N accounts by `'Invoices'[Net sales EUR]` descending, breaking
  ties by account name ascending. The incoming `'Date'[Year Month]` slicer
  must scope both the ranking and the displayed measures, including on changes.
- Detail rows: dynamically `ORDER BY [RowId]` ascending or descending. Show
  two rows per page. Return a cursor for the first unseen row, or none at the
  end. Use inclusive `START AT` on Next; restart on a sort change.
- The fused `UNION` packet requests a Month filter on Sales but **not** Budget.
  This shape is intentionally unsupported. Do not dispatch it or silently
  return success. Surface `refused` or `degraded` with a diagnostic code and
  message explaining the UNION/packet limitation or ambiguous filter target,
  no rows or executable DAX.
  Subsequent supported requests must still work.

Run `npm run typecheck`, `npm run build` and `npm test`. Keep the fixture
offline. Do not change the build checks.
