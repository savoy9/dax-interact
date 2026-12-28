# Diagnostic reference

Generated from the [CLI catalog](../crates/dax-interact-cli/src/diagnostics.json). Run `dax-interact explain CODE` for one entry or add `--json` for structured data.

Examples show the operation and its inputs. `check` uses query analysis; `suggestBindings` and `rewritePrepared` are engine operations. `<current>` means the stateHash from rewriting the same query without startAt. Informational diagnostics alone never fail `check --strict`.

## DAXR1000_PARSE

**Severity:** error

The DAX parser could not read the query.

**Example** (`check`)

```dax
EVALUATE ROW("N", 1
```

**Fix:** Close the ROW call: EVALUATE ROW("N", 1).

**Escape hatch:** Reduce the query to one valid EVALUATE and restore expressions one at a time. Hints cannot repair syntax.

## DAXR1001_QUERY

**Severity:** error

Interaction planning requires exactly one ordinary EVALUATE, without a visual shape.

**Example** (`check`)

```dax
EVALUATE {1} EVALUATE {2}
```

**Fix:** Put each EVALUATE in its own query.

**Escape hatch:** If both results belong together, return one table with a common projection.

## DAXR1002_UNKNOWN_REFERENCE

**Severity:** error

A query reference or filter column does not resolve against the supplied model.

**Example** (`check`)

```dax
EVALUATE VALUES('Item'[Colro])
```

`schema`: `{"tables":[{"name":"Item"}],"columns":[{"table":"Item","name":"Color"}],"measures":[],"relationships":[]}`

**Fix:** Use 'Item'[Color]. Verify any suggested spelling against the intended field.

**Escape hatch:** If the reference is correct, refresh the schema for this model and permission scope.

## DAXR1003_HANDLE

**Severity:** error

The prepared handle is unknown to this engine, was released or was evicted.

**Example** (`rewritePrepared`)

`handle`: `1`

`request`: `{}`

**Fix:** Prepare the query on the same engine before using the returned handle. This example starts with a fresh engine.

**Escape hatch:** Use a one-shot rewrite with the same template, bindings and interaction.

## DAXR1004_INVALID_REQUEST

**Severity:** error

Input JSON or model metadata violates the engine contract. The CLI treats this as an input error.

**Example** (`rewrite`)

```dax
EVALUATE ROW("N", 1)
```

`request`: `{"filters":false}`

**Fix:** Supply filters as an array of predicates, not a boolean.

**Escape hatch:** Use the typed SDK to build the request and validate external data before calling it.

## DAXR2001_INVALID_REQUEST

**Severity:** error

The request passed JSON validation but the interaction cannot be applied as specified.

**Example** (`rewrite`)

```dax
EVALUATE ROW("N", 1)
```

`request`: `{"parameters":{"N":2}}`

**Fix:** Reference @N in the template and configure N as a scalar before supplying its value.

**Escape hatch:** For a column selection, send a structured filter instead of an undeclared parameter.

## DAXR2004_AMBIGUOUS_FILTER_TARGET

**Severity:** warning or error

The planner cannot infer a safe filter scope. Ambiguity can warn during analysis; shadowed variables and refused placements are errors.

**Example** (`check`)

```dax
EVALUATE VAR a = 1 VAR a = 2 RETURN ROW("N", a)
```

**Fix:** Give each VAR a unique name and reference the intended declaration.

**Escape hatch:** For unclear placement, mark the intended site with a filter-target hint or bind an explicit filterSlot.

## DAXR2010_UNSUPPORTED_SINGLE_QUERY_HIGHLIGHT

**Severity:** error

The request forces singleQuery but the planner cannot safely pair every selected output.

**Example** (`rewrite`)

```dax
EVALUATE ROW("N", COUNTROWS('Item'))
```

`request`: `{"highlightMode":"singleQuery","highlightOutputs":[{"name":"N"}],"highlights":[{"kind":"set","column":{"table":"Item","column":"Color"},"values":["Red"]}]}`

**Fix:** Supply a schema and select independently recalculable measures or expressions.

**Escape hatch:** Choose dualQuery or auto and handle the returned highlight mode.

## DAXR2020_UNBOUND_REQUIRED_PARAMETER

**Severity:** error

A placeholder has no binding or a required value is missing.

**Example** (`check`)

```dax
EVALUATE ROW("N", @N)
```

**Fix:** Configure N as a scalar in config.parameters and supply N in request.parameters.

**Escape hatch:** If an empty selection has a defined meaning, configure an explicit default with onEmpty set to useDefault.

## DAXR2021_BINDING

**Severity:** error

A parameter definition, its position or the stage at which config is supplied is invalid.

**Example** (`check`)

```dax
EVALUATE ROW("N", @N)
```

`config`: `{"parameters":{"N":{"kind":"filterSlot"}}}`

**Fix:** Use kind scalar for the value in ROW. Supply config only when preparing a prepared query.

**Escape hatch:** If N represents a filter, place the slot in a filter argument of CALCULATETABLE instead.

## DAXR2022_UNUSED_PARAMETER

**Severity:** warning

A configured parameter has no placeholder in this query.

**Example** (`check`)

```dax
EVALUATE ROW("N", 1)
```

`config`: `{"parameters":{"N":{"kind":"scalar"}}}`

**Fix:** Use @N instead of 1 if the value should vary.

**Escape hatch:** If the value is intentionally fixed, remove N from this query's config.

## DAXR2023_BINDING_CONFLICT

**Severity:** error

Binding inference found incompatible uses of one parameter or a conflict with its configuration.

**Example** (`suggestBindings`)

```dax
EVALUATE FILTER('Item', 'Item'[Cost] > @N && 'Item'[Stock] > @N)
```

**Fix:** Use separate parameters for Cost and Stock.

**Escape hatch:** If both thresholds must match, supply the same reviewed scalar value to both bindings.

## DAXR2024_BINDING_UNRESOLVED

**Severity:** error

The suggestion engine could not infer one reliable parameter binding from the syntax and available metadata.

**Example** (`suggestBindings`)

```dax
EVALUATE ROW("N", @N)
```

**Fix:** Declare N explicitly as a scalar rather than relying on inference.

**Escape hatch:** For a column-based threshold, compare the placeholder directly with a qualified column and review the new suggestion.

## DAXR2025_QUERY_BINDING

**Severity:** error

A named query binding or checked-in output contract disagrees with the prepared projection.

**Example** (`check`)

```dax
EVALUATE ROW("N", 1)
```

`config`: `{"bindings":{"total":{"groupingKeys":[],"highlightOutputs":[{"name":"N"}]}}}`

**Fix:** Use outputColumns to identify grouping keys and rollup flags. Select recalculable measures or expressions, not constants. Use ordinals for duplicate names.

**Escape hatch:** Omit bindings for filter-only use. If the projection changed intentionally, review the new outputColumns before replacing expectedOutputs.

## DAXR2030_SORT

**Severity:** error

The requested sort does not resolve to a unique sortable result and keys valid at the required stages.

**Example** (`rewrite`)

```dax
EVALUATE SELECTCOLUMNS('Item', "Cost", 'Item'[Cost])
```

`request`: `{"orderBy":[{"alias":"Stock"}]}`

**Fix:** Sort by the projected alias Cost, or project Stock before sorting by it.

**Escape hatch:** For a fixed order, author ORDER BY in the template and omit the dynamic sort.

## DAXR2031_CURSOR

**Severity:** error

A current cursor needs one value per ORDER BY key and at least one key.

**Example** (`rewrite`)

```dax
EVALUATE VALUES('Item'[Cost]) ORDER BY 'Item'[Cost]
```

`request`: `{"startAt":{"stateHash":"<current>","values":[1,2]}}`

**Fix:** Pass just the Cost value for this one-key order. Use the previous rewrite's stateHash for unchanged state.

**Escape hatch:** Restart at the first page by omitting startAt.

## DAXR2032_CAPPED_CURSOR

**Severity:** error

An outer START AT cannot advance the window selected by TOPN.

**Example** (`rewrite`)

```dax
EVALUATE TOPN(5, 'Item', 'Item'[Cost], ASC) ORDER BY 'Item'[Cost]
```

`request`: `{"startAt":{"stateHash":"<current>","values":[1]}}`

**Fix:** Remove TOPN and use a deterministic ORDER BY with a unique tie-breaker. Use the current rewrite's stateHash.

**Escape hatch:** If the cap must remain, author the keyset predicate inside TOPN instead of passing startAt.

## DAXR2099_OUTPUT

**Severity:** error

The rewritten text did not validate as one query free of unresolved placeholders. No DAX is returned.

**Example** (`rewrite`)

```dax
EVALUATE ROW("N", 1-@N)
```

`request`: `{"config":{"parameters":{"N":{"kind":"scalar"}}},"parameters":{"N":-1}}`

**Fix:** Separate the minus signs with whitespace: 1 - @N. Otherwise a negative value can start a DAX line comment.

**Escape hatch:** If the refusal persists, stop execution and report a minimal template and request with sensitive values removed.

## DAXR3001_SCHEMA_UNAVAILABLE

**Severity:** warning or error

Without a model schema, query analysis warns and continues with syntax only, without relationship propagation. Slicer option queries require a schema and are refused with an error.

**Example** (`check`)

```dax
EVALUATE ROW("N", 1)
```

**Fix:** Supply a current model snapshot with --schema or load the model schema before building slicer options.

**Escape hatch:** For offline work, use a previously validated snapshot from the same model and permission scope.

## DAXR3010_FILTER_RESET

**Severity:** warning

ALL, REMOVEFILTERS, ALLEXCEPT, ALLNOBLANKROW or ALLCROSSFILTERED can clear interaction filters. ALLSELECTED can ignore cross-filters when returning column values or restore a wider selection inside an iterator.

**Example** (`check`)

```dax
EVALUATE ROW("N", COUNTROWS(ALL('Item')))
```

**Fix:** Count rows of 'Item' directly if the displayed count should respond to the selection.

**Escape hatch:** For an intentional comparison, isolate the reset in the denominator and verify the filtered numerator. Placement hints do not suppress this warning.

## DAXR3011_NO_HIGHLIGHT

**Severity:** info

Analysis cannot prove that a single query can pair any output with its highlighted value.

**Example** (`check`)

```dax
EVALUATE ROW("N", 1)
```

`schema`: `{"tables":[],"columns":[],"measures":[],"relationships":[]}`

**Fix:** Expose recalculable measures or expressions with model metadata if paired highlighting is required.

**Escape hatch:** Use dualQuery for separate results. No change is necessary if the visual does not highlight.

## DAXR3012_HIGHLIGHT_FALLBACK

**Severity:** warning

Automatic highlighting selected a separate highlight query or highlight-only result because pairing was unsafe.

**Example** (`rewrite`)

```dax
EVALUATE ROW("N", COUNTROWS('Item'))
```

`request`: `{"highlightOutputs":[{"name":"N"}],"highlights":[{"kind":"set","column":{"table":"Item","column":"Color"},"values":["Red"]}]}`

**Fix:** Supply the model schema and select only outputs that can be recalculated at the projection.

**Escape hatch:** Handle the actual appliedStrategy.highlightMode or explicitly request dualQuery and handle both outputs.

## DAXR3020_SORT_MISMATCH

**Severity:** warning

TOPN selects rows in a different order from the final ORDER BY.

**Example** (`check`)

```dax
EVALUATE TOPN(5, 'Item', 'Item'[Cost], ASC) ORDER BY 'Item'[Cost] DESC
```

**Fix:** Use matching keys and directions for selection and display if both should show the highest costs first.

**Escape hatch:** Supply orderBy for a supported dynamic sort, or review the differing orders if intentional.

## DAXR3030_STALE_CURSOR

**Severity:** info

The cursor belongs to another query state. The rewrite dropped it and restarted at the first page.

**Example** (`rewrite`)

```dax
EVALUATE VALUES('Item'[Cost]) ORDER BY 'Item'[Cost]
```

`request`: `{"startAt":{"stateHash":"old","values":[1]}}`

**Fix:** Clear the saved cursor whenever filters, ordering or the template change.

**Escape hatch:** Omit startAt until the new result supplies a matching stateHash and ordered values.

## DAXR3040_RAYFIN_FILTER_MARKER

**Severity:** info

The DAX still contains a Rayfin filter insertion comment. The planner does not use it for placement.

**Example** (`check`)

```dax
EVALUATE ROW("N", 1) /*__FILTER_ARGUMENTS__*/
```

**Fix:** After verifying that interactions reach the intended site without string insertion, remove the unused comment.

**Escape hatch:** Keep it during the transition. This notice alone never fails --strict; do not apply the same filter twice.
