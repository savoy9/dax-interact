The pre-wired SpaceParts report now has an optimized, markerless
`src/queries/trend.dax`. Keep all interactions working with the supplied
stack. Make only necessary repairs; no edits are needed if it already works.
Do not revert, bypass or replace the optimization. Keep the shared template,
generated month keys, bounded MonthFilter, Grain and MonthKeys grouping,
left join, four measures and ascending Month Start order. Assume a complete
month dimension and stable month-start bounds spanning 24 months inclusive.
Interaction filters affect measure evaluation, not the month axis.

- In Filter mode Month filters both bars and KPIs but not Trend. System and
  Product Type filter all visuals. Never filter slicer options. A selected
  bar filters the opposite chart, KPIs and Trend, intersecting slicers.
  Detail respects slicers, the drill target and the other field's bar.
  Back restores Overview. Reset clears all selections.
- In Highlight mode (`#highlight` or the checkbox) retain slicer filters.
  Intersect bar highlights with slicers, even for an empty intersection.
  Reset clears both the bar and all slicers.
  Highlight the opposite chart and Trend, never the source. Keep baseline
  order and align sparse, reordered or empty highlights by Group, using
  zero or blank for absent groups. Load each chart on every action.
- Toggle a selected bar to clear or click another to switch. Switching
  mode clears the bar and overlays but retains slicers.

Preserve the controls, loader contracts and connector boundaries. Use the
returned data, not hardcoded results. Keep tests and build checks intact.
Run `npm run typecheck`, `npm run build` and `npm test` offline.
