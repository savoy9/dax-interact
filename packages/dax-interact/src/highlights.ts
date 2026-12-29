import type { AddedOutputColumn, AppliedStrategy, HighlightSelection, OutputIdentity, OutputReference, QueryAnalysis } from "./contracts.js";
import { identifierKey } from "./identifiers.js";

type Column = { name: string };
export interface HighlightTable<C extends Column = Column> {
  columns: readonly C[];
  rows: readonly (readonly unknown[])[];
}

type VisualTable<T> = T extends HighlightTable ? Omit<T, "columns" | "rows"> & {
  columns: T["columns"][number][];
  rows: unknown[][];
} : never;
export interface HighlightResult<T extends HighlightTable = HighlightTable> {
  all: VisualTable<T>;
  highlighted: VisualTable<T>;
  /** Baseline-ordered membership, or null if no highlight is active. */
  matched: boolean[] | null;
}

type Mode = AppliedStrategy["highlightMode"];
interface Tables<T extends HighlightTable, B extends HighlightTable, H extends HighlightTable, M extends Mode> {
  appliedStrategy: { highlightMode?: M };
  /** Result of dax (the subset, not the baseline, for highlightOnly). */
  table: T;
  /** Result of highlightDax for dualQuery. */
  highlightTable?: H;
  cachedBaseline?: { id: string; table: B };
  expectedBaselineId?: string;
  /** Independent membership evidence in paired result order. */
  pairedPresence?: readonly boolean[];
}

/** Legacy connector-name mappings for callers without prepared output metadata. */
export interface HighlightOptions<
  T extends HighlightTable = HighlightTable, B extends HighlightTable = T,
  H extends HighlightTable = HighlightTable, M extends Mode = Mode,
> extends Tables<T, B, H, M> {
  groupingKeys: readonly string[];
  measures: readonly { name: string; paired?: string; highlight?: string; missing?: 0 | null }[];
}

type Header = string | number;
export interface SelectedHighlightOptions<
  T extends HighlightTable = HighlightTable, B extends HighlightTable = T,
  H extends HighlightTable = HighlightTable, M extends Mode = Mode,
> extends Tables<T, B, H, M> {
  analysis: Pick<QueryAnalysis, "outputColumns" | "outputColumnsComplete" | "groupingKeysComplete">;
  /** Pass result.addedOutputColumns from the rewrite, including for separate queries. */
  addedOutputColumns?: readonly AddedOutputColumn[];
  /** For scoped pairs, identify the logical target after unpacking rows. Keep the full projection. */
  targetId?: string;
  /** The unpacked logical output (e.g. a header) has no active selection, even if its target does. */
  inactive?: boolean;
  /** Prepared references from the request, optionally annotated with exact connector headers or positions. */
  highlightOutputs?: readonly (HighlightSelection & { baseline?: Header; highlight?: Header })[];
  /** Use final DAX positions only if the connector preserves projection order. */
  connectorMapping?: "name" | "ordinal";
  /** Include every prepared key and flag. Only connector overrides must also list added keys. Use [] only for a single-row KPI. */
  groupingKeys?: readonly (OutputReference | Header | { baseline: Header; highlight: Header })[];
}

export interface SelectedHighlightResult<T extends HighlightTable = HighlightTable> {
  all: VisualTable<T>;
  highlighted: VisualTable<T>;
  /** null for a clear or inactive output; a null entry means paired membership is unknown. */
  matched: (boolean | null)[] | null;
  /** Indices in the subset with no baseline group. Never appended to the visual tables. */
  extraSubsetRows: number[];
}

export class MissingHighlightColumn extends Error {}
export class MissingHighlightPair extends Error {}
export class InvalidHighlightRow extends Error {}

function columnsOf(table: HighlightTable, role: string, legacy: boolean) {
  if (!Array.isArray(table?.columns) || !Array.isArray(table.rows))
    throw new Error(`Expected a ${role} table with columns and rows.`);
  const columns = new Map<string, number>();
  for (const [index, column] of table.columns.entries()) {
    const name = column?.name;
    if (typeof name !== "string" || !name.trim()) throw new Error(`Missing ${role} column name at index ${index}.`);
    if (legacy && columns.has(name)) throw new Error(`Ambiguous ${role} column: ${name}.`);
    columns.set(name, columns.has(name) ? -1 : index);
  }
  return (ref: Header | OutputIdentity, optional = false) => {
    if (typeof ref === "number") {
      if (!Number.isInteger(ref) || ref < 0 || ref >= table.columns.length)
        throw new Error(`Invalid ${role} column position: ${ref}.`);
      return ref;
    }
    if (typeof ref !== "string" && typeof ref?.name !== "string")
      throw new Error(`Missing ${role} column reference. Supply a column name or position.`);
    const names = typeof ref === "string" ? [ref] : [ref.name, `[${ref.name}]`];
    if (typeof ref !== "string" && ref.table) names.push(`${ref.table}[${ref.name}]`);
    const matches = names.map(name => columns.get(name)).filter(i => i !== undefined);
    if (optional && (matches.length !== 1 || matches[0] < 0)) return -1;
    if (!matches.length) throw new MissingHighlightColumn(`Missing ${role} column: ${names[0]}.`);
    const index = matches[0];
    if (matches.length > 1 || index < 0) throw new MissingHighlightColumn(`Ambiguous ${role} column: ${names[0]}.`);
    return index;
  };
}

type ColumnLookup = ReturnType<typeof columnsOf>;

function validateMissing(missing: unknown) {
  if (missing !== undefined && missing !== null && missing !== 0)
    throw new Error("Missing replacement must be null or 0.");
}

function legacyMapping({ groupingKeys, measures }: HighlightOptions, column: ColumnLookup, source: ColumnLookup, mode: Mode) {
  if (!Array.isArray(groupingKeys) || !Array.isArray(measures) || !measures.length)
    throw new Error("Supply groupingKeys and at least one measure mapping.");
  const keys = groupingKeys.map(key => column(key));
  const targets = measures.map(m => {
    if (typeof m?.name !== "string") throw new Error("Missing baseline column reference. Supply a measure name.");
    return column(m.name);
  });
  const sources = measures.map(m => {
    validateMissing(m.missing);
    if (mode === "singleQuery") {
      const bracketed = m.name.startsWith("[") && m.name.endsWith("]");
      return source(m.paired ?? (bracketed ? `[__hl_${m.name.slice(1)}` : `__hl_${m.name}`));
    }
    return source(mode ? m.highlight ?? m.name : m.name);
  });
  return { keys, sourceKeys: groupingKeys.map(key => source(key)), targets, sources, measures, currencyKeys: undefined };
}

function connectorHeader({ analysis, addedOutputColumns: added = [], connectorMapping = "name" }: SelectedHighlightOptions,
  baseline: HighlightTable, subset?: HighlightTable) {
  const outputs = analysis.outputColumns;
  const width = outputs.length + added.length;
  if (analysis.outputColumnsComplete &&
      (baseline.columns.length !== width || (subset && subset.columns.length !== width)))
    throw new MissingHighlightColumn(`Expected ${width} columns in each result table. Pass result.addedOutputColumns and the full rewritten tables.`);
  if (connectorMapping === "name") return (output: OutputIdentity) => output;
  if (connectorMapping !== "ordinal")
    throw new Error("Expected name or ordinal connectorMapping.");
  if (!analysis.outputColumnsComplete || outputs.some((o, i) => o.ordinal !== i))
    throw new Error("Ordinal mapping requires complete analysis with consecutive prepared ordinals.");
  // Prepared ordinals skip every inserted column; added ordinals are already final.
  const positions = new Map<OutputIdentity, number>();
  const inserted = new Set<number>();
  for (const a of added) {
    const i = a.ordinal;
    if (i === null || !Number.isInteger(i) || i < 0 || i >= width || inserted.has(i))
      throw new MissingHighlightPair("Invalid or duplicate final ordinal in addedOutputColumns.");
    inserted.add(i);
    positions.set(a, i);
  }
  let next = 0;
  for (const output of outputs) {
    while (inserted.has(next)) next++;
    positions.set(output, next++);
  }
  return (output: OutputIdentity) => {
    const position = positions.get(output);
    if (position === undefined) throw new Error(`Missing final position for ${output.name}.`);
    return position;
  };
}

function isGroupingAddition(output: AddedOutputColumn): output is AddedOutputColumn & { role: "sortHelper"; table: string } {
  return output.role === "sortHelper" && output.table !== undefined;
}

function selectedMapping(options: SelectedHighlightOptions, baseline: HighlightTable, subset: HighlightTable | undefined,
  column: ColumnLookup, source: ColumnLookup, mode: Mode) {
  const { analysis, highlightOutputs, groupingKeys, addedOutputColumns: added = [] } = options;
  const { outputColumns: outputs, outputColumnsComplete: complete } = analysis;
  const allPairs = added.filter(a => a.role === "highlight");
  const scoped = allPairs.some(pair => pair.targetIds !== undefined);
  if (scoped && !options.targetId?.trim())
    throw new Error("Supply targetId after unpacking target-scoped highlight rows.");
  if (options.inactive !== undefined && typeof options.inactive !== "boolean")
    throw new Error("Expected a boolean inactive flag.");
  if (options.inactive && highlightOutputs !== undefined && (!Array.isArray(highlightOutputs) || highlightOutputs.length))
    throw new Error("An inactive logical output cannot select highlightOutputs.");
  const pairs = options.inactive ? [] : allPairs.filter(pair => !pair.targetIds || pair.targetIds.some(id => id === options.targetId));
  const paired = mode === "singleQuery";
  const inactive = options.inactive === true || (paired && scoped && !pairs.length);
  const measures = mode ? highlightOutputs ?? [] : [];
  if (mode && (!Array.isArray(measures) || (!inactive && !measures.length)))
    throw new Error("Supply the explicit highlightOutputs from the active request.");
  if ((!paired && allPairs.length) || pairs.length !== (paired ? measures.length : 0))
    throw new MissingHighlightPair("Expected exactly the selected highlight pairs in result.addedOutputColumns for singleQuery only.");
  const header = connectorHeader(options, baseline, subset);
  const padding = allPairs.filter(pair => !pairs.includes(pair)).map(pair => column(header(pair)));
  function resolve(ref: OutputReference, role: "grouping key" | "highlight output") {
    const name = ref.name === undefined ? undefined : identifierKey(ref.name);
    const matches = outputs.filter(o =>
      (name === undefined || name === identifierKey(o.name)) &&
      (ref.ordinal === undefined || (complete && ref.ordinal === o.ordinal)));
    if (role === "grouping key" && !matches.length && name !== undefined && ref.ordinal === undefined) {
      const additions = added.filter(a => identifierKey(a.name) === name);
      if (additions.length === 1 && isGroupingAddition(additions[0]))
        throw new Error(`${JSON.stringify(additions[0].name)} is a rewrite-added sort helper, not a prepared grouping key. ` +
          "Nonempty prepared-only groupingKeys include it automatically. For mixed or connector keys, " +
          "use its exact header string, position or { baseline, highlight } mapping instead of { name }.");
    }
    if ((ref.name === undefined && ref.ordinal === undefined) || matches.length !== 1)
      throw new Error(`Missing or ambiguous prepared ${role}. Supply a unique name or prepared ordinal.`);
    return matches[0];
  }
  const keys: number[] = [], sourceKeys: number[] = [];
  function addKey(ref: Header | OutputIdentity) {
    keys.push(column(ref));
    if (subset) sourceKeys.push(source(ref));
  }
  // Older analysis lost the original role of sort helpers. Require those keys unless ruled out.
  const proven: OutputIdentity[] = outputs.filter(o => o.role === "groupingKey" || o.role === "rollupFlag" ||
    (o.role === "sortHelper" && o.isGroupingKey !== false));
  const currency = new Set<OutputIdentity>(outputs.filter(o => o.dataType?.toLowerCase() === "currency"));
  let preparedOnly = false;
  if (groupingKeys !== undefined) {
    if (!Array.isArray(groupingKeys)) throw new Error("Supply groupingKeys as an array.");
    preparedOnly = groupingKeys.length > 0;
    for (const key of groupingKeys) {
      const mapped = key !== null && typeof key === "object";
      const connectorKey = mapped && key.name === undefined && key.ordinal === undefined ? key.baseline : undefined;
      if (!mapped || connectorKey !== undefined) preparedOnly = false;
      if (connectorKey !== undefined) {
        keys.push(column(connectorKey));
        if (subset) sourceKeys.push(source(key.highlight));
      } else {
        addKey(mapped ? header(resolve(key, "grouping key")) : key);
      }
    }
  }
  // A prepared binding cannot name a later grouping addition. Connector overrides
  // address the final tables, and unqualified SELECTCOLUMNS aliases are not keys.
  for (const output of added) {
    if (!isGroupingAddition(output)) continue;
    proven.push(output);
    if (output.dataType?.toLowerCase() === "currency") currency.add(output);
    if (preparedOnly) addKey(header(output));
  }
  if (groupingKeys === undefined && (!complete || analysis.groupingKeysComplete !== true || !proven.length)) {
    throw new Error("Supply explicit groupingKeys when row identity is not proven.");
  }
  const insufficient = "Insufficient groupingKeys. Include all grouping keys (even hidden IDs and sort keys) and rollup flags.";
  if (groupingKeys && keys.length < proven.length) throw new Error(insufficient);
  // Key tuple positions are shared even when the connector reorders the subset.
  const covered = new Set<number>(), currencyKeys = new Set<number>();
  for (const key of proven) {
    const ref = header(key);
    const position = column(ref);
    const index = groupingKeys ? keys.indexOf(position) : keys.length;
    if (groupingKeys) {
      if (index < 0 || covered.has(index) || (subset && sourceKeys[index] !== source(ref))) throw new Error(insufficient);
      covered.add(index);
    } else {
      keys.push(position);
      if (subset) sourceKeys.push(source(ref));
    }
    if (currency.has(key)) currencyKeys.add(index);
  }
  function outputPosition(lookup: ColumnLookup, output: OutputIdentity, override?: Header) {
    const expected = header(output);
    const position = lookup(override ?? expected);
    if (typeof expected === "number" && position !== expected)
      throw new Error(`Connector mapping for ${output.name} conflicts with its final ordinal ${expected}.`);
    return position;
  }
  const targets: number[] = [], sources: number[] = [];
  const selected = new Set<OutputIdentity>();
  for (const ref of measures) {
    validateMissing(ref.missing);
    const output = resolve(ref, "highlight output");
    if (selected.has(output)) throw new Error(`Repeated highlight output: ${output.name}.`);
    selected.add(output);
    targets.push(outputPosition(column, output, ref.baseline));
    if (paired) {
      const aliases = pairs.filter(({ baseline: b }) =>
        b.ordinal === output.ordinal && b.name === output.name && b.table === output.table);
      if (aliases.length !== 1) throw new MissingHighlightPair(`Missing or ambiguous highlight pair for ${output.name}.`);
      sources.push(outputPosition(source, aliases[0], ref.highlight));
    } else {
      sources.push(outputPosition(source, output, ref.highlight));
    }
  }
  // Explicit keys can also name projections. Only use unambiguous metadata for
  // these extra keys; never let another output override a proven key's type.
  if (currency.size && keys.length > proven.length) {
    const projections = new Map<number, OutputIdentity | null>();
    for (const output of outputs) {
      if (selected.has(output)) continue;
      const ref = header(output);
      const matches = [keys.indexOf(column(ref, true))];
      if (subset) matches.push(sourceKeys.indexOf(source(ref, true)));
      const [k, other] = matches.filter(i => i >= 0 && !covered.has(i));
      if (k === undefined || (other !== undefined && k !== other)) continue;
      projections.set(k, projections.has(k) ? null : output);
    }
    for (const [k, output] of projections) if (output && currency.has(output)) currencyKeys.add(k);
  }
  return { keys, sourceKeys, targets, sources, measures, currencyKeys, padding, inactive };
}

function safeCurrency(value: number) {
  // Match Core's safe_js_currency: adjacent four-decimal ticks must remain distinct.
  const scaled = value * 10_000;
  return Math.abs(scaled) <= Number.MAX_SAFE_INTEGER &&
    (scaled - 1) / 10_000 !== value && (scaled + 1) / 10_000 !== value;
}

export class DuplicateHighlightKey extends Error {}

function indexRows(table: HighlightTable, role: string, keys: number[], measures: number[], legacy: boolean,
  currencyKeys?: ReadonlySet<number>) {
  const rows = new Map<string, readonly unknown[]>();
  for (const [index, row] of table.rows.entries()) {
    if (!Array.isArray(row) || row.length !== table.columns.length)
      throw new InvalidHighlightRow(`Expected ${table.columns.length} cells in ${role} row ${index}.`);
    const tuple = keys.map((i, k) => {
      const value = row[i];
      if (value !== null && typeof value !== "string" && typeof value !== "boolean" && !Number.isFinite(value))
        throw new InvalidHighlightRow(`Expected a scalar key in ${role} row ${index}, column ${table.columns[i].name}.`);
      if (Number.isInteger(value) && !Number.isSafeInteger(value))
        throw new InvalidHighlightRow(`Unsafe integer grouping key in ${role} row ${index}, column ${table.columns[i].name}. Supply exact IDs as strings.`);
      if (typeof value === "number" && currencyKeys?.has(k) && !safeCurrency(value))
        throw new InvalidHighlightRow(`Unsafe Currency grouping key in ${role} row ${index}, column ${table.columns[i].name}. Supply exact values as strings.`);
      return value;
    });
    const key = JSON.stringify(tuple);
    if (rows.has(key)) throw new DuplicateHighlightKey(`Duplicate ${role} grouping key at row ${index}. Include all identity columns.`);
    for (const i of measures) {
      if (!legacy && (typeof row[i] === "boolean" || typeof row[i] === "string")) continue;
      if (row[i] !== null && !Number.isFinite(row[i])) {
        const expected = legacy ? "a finite number or null" : "a scalar output";
        throw new InvalidHighlightRow(`Expected ${expected} in ${role} row ${index}, column ${table.columns[i].name}.`);
      }
    }
    rows.set(key, row);
  }
  return rows;
}

type CacheInputs<B extends HighlightTable> = Required<Pick<HighlightOptions<B>, "cachedBaseline" | "expectedBaselineId">>;
type Cached = { appliedStrategy: { highlightMode: "highlightOnly" } } & CacheInputs<HighlightTable>;
type Direct = { appliedStrategy: { highlightMode?: "singleQuery" | "dualQuery" } };
// Distribute a union of complete calls before selecting each strategy's baseline.
type MixedCalls<O> = O & ([O] extends [Cached] | [Direct] ? never : unknown);
type Baseline<O extends { table: HighlightTable }> = O extends Cached ? O["cachedBaseline"]["table"] : O["table"];
// Inferring the whole call must not absorb misspelled options or output mappings.
type CheckedSelection<O> = SelectedHighlightOptions & Record<Exclude<keyof O, keyof SelectedHighlightOptions>, never>;

/** Align host-executed results without loading WASM, executing queries or managing a cache. */
export function normalizeHighlightResult<O extends SelectedHighlightOptions & (Cached | Direct)>(
  options: MixedCalls<O> & CheckedSelection<O>,
): SelectedHighlightResult<Baseline<O>>;
export function normalizeHighlightResult<
  T extends HighlightTable, B extends HighlightTable = T,
  H extends HighlightTable = HighlightTable, M extends Mode = undefined,
>(options: SelectedHighlightOptions<T, B, H, M> & ([M] extends ["highlightOnly"] ? CacheInputs<B> : unknown)):
  SelectedHighlightResult<[M] extends ["highlightOnly"] ? B : "highlightOnly" extends M ? T | B : T>;
export function normalizeHighlightResult<O extends HighlightOptions & (Cached | Direct)>(
  options: MixedCalls<O>,
): HighlightResult<Baseline<O>>;
export function normalizeHighlightResult<T extends HighlightTable, B extends HighlightTable>(
  options: HighlightOptions<T, B> & CacheInputs<B> & { appliedStrategy: { highlightMode: "highlightOnly" } },
): HighlightResult<B>;
export function normalizeHighlightResult<
  T extends HighlightTable, B extends HighlightTable = T,
  H extends HighlightTable = HighlightTable, M extends Mode = undefined,
>(options: HighlightOptions<T, B, H, M> & ([M] extends ["highlightOnly"] ? CacheInputs<B> : unknown)):
  HighlightResult<"highlightOnly" extends M ? T | B : T>;
export function normalizeHighlightResult(options: HighlightOptions | SelectedHighlightOptions):
  Omit<SelectedHighlightResult, "extraSubsetRows"> & { extraSubsetRows?: number[] } {
  const { result, extraSubsetRows } = alignHighlights(options);
  return "analysis" in options ? { ...result, extraSubsetRows } : result;
}

/** Internal: verification also needs the physical positions that supplied the aligned cells. */
export function alignHighlights(options: HighlightOptions | SelectedHighlightOptions) {
  const { appliedStrategy, table, highlightTable, cachedBaseline, expectedBaselineId, pairedPresence } = options;
  const mode = appliedStrategy?.highlightMode;
  if (!appliedStrategy || (mode != null && mode !== "singleQuery" && mode !== "dualQuery" && mode !== "highlightOnly"))
    throw new Error("Supply the applied highlight strategy from a successful rewrite, not the requested mode.");
  if (!table) throw new Error("Supply the result table returned by dax.");
  const paired = mode === "singleQuery";
  let baseline = table;
  let subset: HighlightTable | undefined;
  if (mode === "highlightOnly") {
    if (!cachedBaseline?.table || typeof expectedBaselineId !== "string" || !expectedBaselineId.trim() ||
        cachedBaseline.id !== expectedBaselineId)
      throw new Error("highlightOnly requires a cached baseline with a matching nonempty expectedBaselineId.");
    baseline = cachedBaseline.table;
    subset = table;
  } else if (mode === "dualQuery") {
    if (!highlightTable) throw new Error("dualQuery requires the highlightTable returned by highlightDax.");
    subset = highlightTable;
  }
  if (mode !== "dualQuery" && highlightTable !== undefined) throw new Error("Only dualQuery accepts highlightTable.");
  const legacy = !("analysis" in options);
  const column = columnsOf(baseline, "baseline", legacy);
  const source = subset ? columnsOf(subset, "highlight", legacy) : column;
  const { keys, sourceKeys, targets, sources, measures, currencyKeys, padding, inactive } = legacy
    ? { ...legacyMapping(options, column, source, mode), padding: [], inactive: false }
    : selectedMapping(options, baseline, subset, column, source, mode);
  const baselineFields = [...keys, ...targets];
  const highlightFields = [...(paired ? baselineFields : sourceKeys), ...sources, ...padding];
  const declared = new Set(baselineFields);
  const ambiguousSources = new Set(highlightFields).size !== highlightFields.length;
  if (!legacy && paired && declared.size === baselineFields.length && ambiguousSources)
    throw new MissingHighlightPair("Ambiguous mapping: highlight pairs must have distinct source columns.");
  if (declared.size !== baselineFields.length || ambiguousSources)
    throw new Error("Ambiguous mapping: grouping keys and measure columns must be distinct in each table.");
  if (pairedPresence !== undefined && (!paired || inactive || !Array.isArray(pairedPresence) || pairedPresence.length !== baseline.rows.length))
    throw new MissingHighlightPair("pairedPresence requires one boolean per singleQuery row.");

  const rows = indexRows(baseline, "baseline", keys, paired ? [...targets, ...sources] : targets, legacy, currencyKeys);
  const highlights = subset ? indexRows(subset, "highlight", sourceKeys, sources, legacy, currencyKeys) : rows;
  const aliases = new Set(paired ? [...sources, ...padding] : []);
  const keep = baseline.columns.map((_, i) => i).filter(i => !aliases.has(i));
  if (paired && legacy) {
    const unmapped = keep.find(i => !declared.has(i) && /^\[?__hl_/i.test(baseline.columns[i].name));
    if (unmapped !== undefined) throw new Error(`Unmapped paired column: ${baseline.columns[unmapped].name}.`);
  }
  const all: VisualTable<HighlightTable> = { ...baseline, columns: keep.map(i => baseline.columns[i]), rows: [] };
  const highlighted: VisualTable<HighlightTable> = { ...all, rows: [] };
  const matched: (boolean | null)[] = [];
  const output = targets.map(i => keep.indexOf(i));
  for (const [key, row] of rows) {
    const index = all.rows.length;
    const values = keep.map(i => row[i]);
    all.rows.push(values);
    if (mode == null || inactive) continue;
    if (pairedPresence && typeof pairedPresence[index] !== "boolean")
      throw new MissingHighlightPair(`Expected a boolean in pairedPresence at row ${index}.`);
    const match = pairedPresence?.[index] === false ? undefined : highlights.get(key);
    const unknown = !legacy && paired && !pairedPresence;
    matched.push(unknown ? null : match !== undefined);
    const overlay = values.slice();
    measures.forEach((m, i) => {
      overlay[output[i]] = match ? match[sources[i]] : m.missing ?? null;
    });
    highlighted.rows.push(overlay);
  }
  const result = mode == null || inactive ? { all, highlighted: all, matched: null } : { all, highlighted, matched };
  const extraSubsetRows: number[] = [];
  if (!legacy && subset) {
    let index = 0;
    for (const key of highlights.keys()) {
      if (!rows.has(key)) extraSubsetRows.push(index);
      index++;
    }
  }
  return { result, extraSubsetRows, keep, keys, sourceKeys, output, sources };
}
