# dax-interact examples: filter a grid and cross-highlight a chart

Use [sales.dax](sales.dax) unchanged for both targets. Copy it and [targets.mjs](targets.mjs) together into the app. With Vite's [configured imports](../../README.md#configured-vite-imports), `?interact` loads the checked query; the app supplies `schema` separately. The sample Interaction Manager v1.5 configuration routes region filters to both targets and channel highlights only to the chart. In an existing app, reuse its manager and adapt the IDs.

```js
import { DaxClient } from "dax-interact";
import query from "./sales.dax?interact";
import { createManager, watchGrid, chartBinding, loadChart } from "./targets.mjs";

const client = new DaxClient({ schema });
const manager = createManager();
```

## Filter only

```js
const stopGrid = watchGrid(manager, client, query, connector, renderGridState);
manager.replaceSourceSelection("regions", [{ predicates: [
  { type: "set", fieldId: "region", values: [{ kind: "value", value: "West" }] },
] }]);
```

`registerFabricTarget` handles the initial load, changes and clears. Render from `onState`, including `error`, `refused` and `success` with rewrite diagnostics. This helper executes degraded rewrites; use it only if that policy is acceptable. It rejects active highlights. Call `stopGrid()` on teardown.

## Explicit cross-highlight

```js
const binding = query.bindings?.salesChart ?? chartBinding;
const prepared = await client.prepare({ ...query, bindings: { ...query.bindings, salesChart: binding } });
manager.replaceSourceSelection("channels", [{ predicates: [
  { type: "set", fieldId: "channel", values: [{ kind: "value", value: "Web" }] },
] }]);
const { rewrite, data } = await loadChart(manager, prepared, connector, binding);
```

`loadChart` handles one load. Invoke it initially and on chart changes; publish only the latest result and surface thrown errors. This path requires `ok`. Otherwise show `rewrite.diagnostics` without executing. The binding selects the prepared `Sales` output, not the connector's `[Sales]` header. For a project binding, reuse the checked binding from `query.bindings` instead of declaring it again.

With both selections active, expect West sales in `data.all` and West web sales in `data.highlighted`, aligned by product even if the connector returns rows out of order. The connector supplies positional `table.columns` and `table.rows`. Inspect `data.extraSubsetRows` for unmatched subset groups. `manager.clearSource("channels")` leaves West active and restores the baseline in one call. After the last load, unsubscribe, `prepared.release()` and `client.dispose()` when no targets remain.
