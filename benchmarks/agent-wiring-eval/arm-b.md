# API quickstart | dax-interact

**State.** Construct `new InteractionManager({ semanticModelId, fields, components,
rules })` from `@microsoft/fabric-interaction-manager`. Map field IDs to
`{ table, column, dataType }`. Components declare `kind`, `selectableFields`
and capabilities. Rules specify `sourceId`, `targetId` and `targetEffect`.

**Selection.** Call `manager.replaceSourceSelection(id, selections)` with
semantic selections, e.g. `[{ predicates: [{ type: "set", fieldId: "Region",
values: [{ kind: "value", value: "West" }] }] }]`. Use `clearSource(id)` or
`clearAll()` to remove selections. Read `manager.getTargetState(id)` or
subscribe with `manager.subscribeTarget(id, listener)`.

**Queries.** Import `DaxClient` and `fromFabric` from `dax-interact`. Given a
target's resolved state, `fromFabric(manager.configuration.fields, state)`
produces a request. Reuse a client and call `await client.rewrite(dax, request)`.
Reject `refused` results; send `result.dax` to the connector otherwise.

**Integration.** Construct `new DaxClient({ runtimeUrl })`. In Vite the runtime
is supplied at `new URL("/dax/_framework/dotnet.js", location.origin).href`;
omit the URL under Vitest. Use `DaxClient.fromCachedSchema(json, options)`
with cached metadata or `hydrateInBackground()` with a live connector.
Without metadata expect degraded syntax-only rewrites. Run `dax-interact check
src/queries` to check compatibility. For cross-highlights, `highlightMode: "auto"`
selects a supported strategy based on query shape and schema. Dispose the client when finished.
