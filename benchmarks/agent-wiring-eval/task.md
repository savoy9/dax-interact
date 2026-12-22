Wire the markerless SpaceParts Overview and Detail queries using the supplied
quickstart's stack. Use Fabric InteractionManager for selection state and rules.
Start on Overview with no filters.

- Month (`'Date'[Year Month]`) filters both bar charts and all KPIs, but never
  the rolling 24-month Trend. System (`'Regions'[System]`) and Product Type
  (`'Product Type'[Type]`) filter both charts, KPIs and Trend. Each multi-select
  accepts any of its selected values; clearing a slicer removes only its filter.
  The three option lists always remain unfiltered.
- A Key Account (`'Customers'[Key Account Name]`) or Product Type bar filters
  the opposite chart, KPIs and Trend, never itself. One bar is active at a time:
  click again to clear it or click another to switch. Intersect active filters,
  including a Product Type slicer and bar on the same field.
- Drill from either chart to Detail. Load only `detailRows` and `detailTotals`
  with all slicers (including Month), the drill target and any active bar on
  the *other* field. Back restores the previous Overview selections. Reset
  on either page clears everything and returns to unfiltered Overview.

Keep the existing controls, query projections, ordering and row cap. Preserve
the offline connector and its call boundary; render its results without filtering
the canned rows. Keep `aria-busy` true during loading. Request each visible
target once per page entry and at most once per change; unchanged targets on
the same page may reuse their last results.

Run `npm run typecheck`, `npm run build` and `npm test`. Keep the app usable
in Vite and Vitest without credentials. Do not change the tests or build checks.
