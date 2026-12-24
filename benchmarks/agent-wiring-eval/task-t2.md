Wire the SpaceParts Highlights view using the supplied quickstart's stack and
Fabric InteractionManager. This slice replaces bar cross-filtering with
cross-highlighting. Only the two bar charts and Trend are in scope.

- Start with baseline Sales only. A Key Account (`'Customers'[Key Account Name]`)
  highlights Product Types and Trend. A Product Type (`'Product Type'[Type]`)
  highlights Key Accounts and Trend. Never highlight or filter the source.
- Clicking another bar replaces the selection, including across charts.
  Clicking the selected bar again or Reset clears it. Remove stale overlays.
- Return `all` and, only for active recipients, `highlighted` from `load`.
  Preserve every baseline group, value and position. Align by Group, not row
  number: a subset may be reordered, sparse or empty. Use zero or blank for
  absent groups. Display both series in the supplied view.
- Load each chart on each action. Request one baseline only for an inactive
  chart, including on clear. For active targets use the quickstart's dual
  baseline/subset alignment or automatic single-query highlighting as
  appropriate to your stack. Do not cache or duplicate requests in this trial.
  `src/schema.json` supplies offline model metadata for these templates.

Keep the existing controls, `load` contract, `chartModel.executeQuery` boundary,
query projections, Trend window and ordering. The offline connector projects
only Group and Sales (plus paired Sales when present) for display. Use the
returned tables; don't compute highlights from baseline values yourself.
Run `npm run typecheck`, `npm run build` and `npm test`. Keep the app usable
in Vite and Vitest without credentials. Do not change tests or build checks.
