# API quickstart | Rayfin query factories

**State.** Construct `new InteractionManager({ semanticModelId, fields, components,
rules })` from `@microsoft/fabric-interaction-manager`. Map field IDs to
`{ table, column, dataType }`. Components declare `kind`, `selectableFields`
and capabilities. Rules specify `sourceId`, `targetId` and `targetEffect`.

**Selection.** Call `manager.replaceSourceSelection(id, selections)` with
semantic selections, e.g. `[{ predicates: [{ type: "set", fieldId: "Region",
values: [{ kind: "value", value: "West" }] }] }]`. Use `clearSource(id)` or
`clearAll()` to remove selections. Read `manager.getTargetState(id)` or
subscribe with `manager.subscribeTarget(id, listener)`.

**Queries.** Import `compileDaxFilters` from the same package. Given a target's
resolved state, `compileDaxFilters(manager.configuration, state)` produces
`compiledFilters`. In a managed loader the context already provides this object.
Pass `compiledFilters.getFilters("baseline")` to the query factory.

**Integration.** The app owns `insertInteractionFilters`, not the package.
Replace a unique authored marker with comma-separated filter arguments.
Before measure pairs include a trailing comma; after a table expression
include a leading comma. Remove the marker without a comma when empty.
Reject missing or duplicate insertion points. Send the resulting DAX to
the connector. For cross-highlights request `"highlight"` separately and
align the tables with `createHighlightData`.
