import type { AppliedStrategy } from "./contracts.js";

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
export interface HighlightOptions<
  T extends HighlightTable = HighlightTable, B extends HighlightTable = T,
  H extends HighlightTable = HighlightTable, M extends Mode = Mode,
> {
  appliedStrategy: { highlightMode?: M };
  /** Result of dax (the subset, not the baseline, for highlightOnly). */
  table: T;
  /** Result of highlightDax for dualQuery. */
  highlightTable?: H;
  cachedBaseline?: { id: string; table: B };
  expectedBaselineId?: string;
  groupingKeys: readonly string[];
  measures: readonly { name: string; paired?: string; highlight?: string; missing?: 0 | null }[];
  /** Optional membership information when paired BLANKs alone cannot identify absent groups. */
  pairedPresence?: readonly boolean[];
}

function columnsOf(table: HighlightTable, role: string) {
  if (!Array.isArray(table?.columns) || !Array.isArray(table.rows))
    throw new Error(`Expected a ${role} table with columns and rows.`);
  const columns = new Map<string, number>();
  for (const [index, column] of table.columns.entries()) {
    const name = column?.name;
    if (typeof name !== "string" || !name.trim()) throw new Error(`Missing ${role} column name at index ${index}.`);
    if (columns.has(name)) throw new Error(`Ambiguous ${role} column: ${name}.`);
    columns.set(name, index);
  }
  return (name: string) => {
    const index = columns.get(name);
    if (index === undefined) throw new Error(`Missing ${role} column: ${name}.`);
    return index;
  };
}

function indexRows(table: HighlightTable, role: string, keys: number[], measures: number[]) {
  const rows = new Map<string, readonly unknown[]>();
  for (const [index, row] of table.rows.entries()) {
    if (!Array.isArray(row) || row.length !== table.columns.length)
      throw new Error(`Expected ${table.columns.length} cells in ${role} row ${index}.`);
    const tuple = keys.map(i => {
      const value = row[i];
      if (value !== null && typeof value !== "string" && typeof value !== "boolean" && !Number.isFinite(value))
        throw new Error(`Expected a scalar key in ${role} row ${index}, column ${table.columns[i].name}.`);
      return value;
    });
    const key = JSON.stringify(tuple);
    if (rows.has(key)) throw new Error(`Duplicate ${role} grouping key at row ${index}. Include all identity columns.`);
    for (const i of measures) {
      if (row[i] !== null && !Number.isFinite(row[i]))
        throw new Error(`Expected a finite number or null in ${role} row ${index}, column ${table.columns[i].name}.`);
    }
    rows.set(key, row);
  }
  return rows;
}

type CacheInputs<B extends HighlightTable> = Required<Pick<HighlightOptions<B>, "cachedBaseline" | "expectedBaselineId">>;
type Cached = { appliedStrategy: { highlightMode: "highlightOnly" } } & CacheInputs<HighlightTable>;
type Direct = { appliedStrategy: { highlightMode?: "singleQuery" | "dualQuery" } };

/** Align host-executed results without loading WASM, executing queries or managing a cache. */
// Distribute a union of complete calls before selecting each strategy's baseline.
export function normalizeHighlightResult<O extends HighlightOptions & (Cached | Direct)>(
  options: O & ([O] extends [Cached] | [Direct] ? never : unknown),
): HighlightResult<O extends Cached ? O["cachedBaseline"]["table"] : O["table"]>;
export function normalizeHighlightResult<T extends HighlightTable, B extends HighlightTable>(
  options: HighlightOptions<T, B> & CacheInputs<B> & { appliedStrategy: { highlightMode: "highlightOnly" } },
): HighlightResult<B>;
export function normalizeHighlightResult<
  T extends HighlightTable, B extends HighlightTable = T,
  H extends HighlightTable = HighlightTable, M extends Mode = undefined,
>(options: HighlightOptions<T, B, H, M> & ([M] extends ["highlightOnly"] ? CacheInputs<B> : unknown)):
  HighlightResult<"highlightOnly" extends M ? T | B : T>;
export function normalizeHighlightResult(options: HighlightOptions): HighlightResult {
  const { appliedStrategy, table, highlightTable, cachedBaseline, expectedBaselineId, groupingKeys, measures, pairedPresence } = options;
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
  if (!Array.isArray(groupingKeys) || !Array.isArray(measures) || !measures.length)
    throw new Error("Supply groupingKeys and at least one measure mapping.");

  const column = columnsOf(baseline, "baseline");
  const source = subset ? columnsOf(subset, "highlight") : column;
  const keys = groupingKeys.map(column);
  const sourceKeys = subset ? groupingKeys.map(source) : keys;
  const targets = measures.map(m => column(m?.name));
  const sources = measures.map(m => {
    if (m.missing !== undefined && m.missing !== null && m.missing !== 0)
      throw new Error(`Missing replacement for ${m.name} must be null or 0.`);
    if (paired) {
      const bracketed = m.name.startsWith("[") && m.name.endsWith("]");
      return source(m.paired ?? (bracketed ? `[__hl_${m.name.slice(1)}` : `__hl_${m.name}`));
    }
    return source(subset ? m.highlight ?? m.name : m.name);
  });
  const baselineFields = [...keys, ...targets];
  const highlightFields = [...(paired ? baselineFields : sourceKeys), ...sources];
  const declared = new Set(baselineFields);
  if (declared.size !== baselineFields.length || new Set(highlightFields).size !== highlightFields.length)
    throw new Error("Ambiguous mapping: grouping keys and measure columns must be distinct in each table.");
  if (pairedPresence !== undefined && (!paired || !Array.isArray(pairedPresence) || pairedPresence.length !== baseline.rows.length))
    throw new Error("pairedPresence requires one boolean per singleQuery row.");

  const rows = indexRows(baseline, "baseline", keys, paired ? [...targets, ...sources] : targets);
  const highlights = subset ? indexRows(subset, "highlight", sourceKeys, sources) : rows;
  const aliases = new Set(paired ? sources : []);
  const keep = baseline.columns.map((_, i) => i).filter(i => !aliases.has(i));
  if (paired) {
    const unmapped = keep.find(i => !declared.has(i) && /^\[?__hl_/i.test(baseline.columns[i].name));
    if (unmapped !== undefined) throw new Error(`Unmapped paired column: ${baseline.columns[unmapped].name}.`);
  }
  const all: VisualTable<HighlightTable> = { ...baseline, columns: keep.map(i => baseline.columns[i]), rows: [] };
  const highlighted: VisualTable<HighlightTable> = { ...all, rows: [] };
  const matched: boolean[] = [];
  const output = targets.map(i => keep.indexOf(i));
  for (const [key, row] of rows) {
    const index = all.rows.length;
    const values = keep.map(i => row[i]);
    all.rows.push(values);
    if (mode == null) continue;
    if (pairedPresence && typeof pairedPresence[index] !== "boolean")
      throw new Error(`Expected a boolean in pairedPresence at row ${index}.`);
    const match = pairedPresence?.[index] === false ? undefined : highlights.get(key);
    matched.push(match !== undefined);
    const overlay = values.slice();
    measures.forEach((m, i) => {
      overlay[output[i]] = match ? match[sources[i]] : m.missing ?? null;
    });
    highlighted.rows.push(overlay);
  }
  return mode == null ? { all, highlighted: all, matched: null } : { all, highlighted, matched };
}
