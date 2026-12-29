export interface ModelTable { name: string; isHidden?: boolean; isCalculationGroup?: boolean }
export interface ModelColumn {
  table: string; name: string; dataType?: string; sortByColumn?: string; isKey?: boolean; isHidden?: boolean;
}
export interface ModelMeasure { table: string; name: string; dataType?: string }
export interface Relationship {
  fromTable: string; fromColumn: string; toTable: string; toColumn: string;
  fromCardinality?: string; toCardinality?: string; crossFilterBehavior?: string; isActive?: boolean;
}
export interface ModelSchema {
  tables: ModelTable[]; columns: ModelColumn[]; relationships: Relationship[]; measures: ModelMeasure[];
  caseSensitive?: boolean; collation?: string;
}

export interface Field { table: string; column: string; dataType?: string }
export type Scalar = string | number | boolean | null;
export type Values = readonly (Scalar | readonly Scalar[])[];
type Direction = "asc" | "desc";
type Target = { column: Field; columns?: never } | { columns: readonly Field[]; column?: never };
type DatePart = "year" | "semester" | "quarter" | "month" | "day" | "weekday" | "hour" | "minute" | "second";
export type Predicate = {
  mode?: "keepFilters" | "replace" | "nonVisual";
  parameter?: string;
  groupOnKeys?: readonly Field[];
} & (
  | ({ kind: "set"; operator?: "in" | "notIn" | "tupleSet"; values: Values } & Target)
  | { kind: "range"; column: Field; lower?: Scalar; upper?: Scalar; includeLower?: boolean; includeUpper?: boolean }
  | { kind: "blank"; column: Field; operator: "isBlank" | "isNotBlank" }
  | ({ kind: "text"; column: Field; operator: "equals" | "contains" | "startsWith"; caseSensitive?: boolean }
      & ({ value: string; terms?: never } | { terms: readonly string[]; match: "any" | "all"; negated?: boolean; value?: never }))
  | ({ kind: "datePart"; column: Field; part: DatePart } & ({ value: number; values?: never } | { values: readonly number[]; value?: never }))
  | { kind: "topN"; rankingFields: readonly Field[]; count: number; direction?: Direction; orderBy: string;
      incomingFilters?: readonly Predicate[]; breakTies?: boolean }
  | { kind: "anyOf"; columns: readonly Field[]; alternatives: readonly (readonly Predicate[])[] }
);

export type Binding = { onEmpty?: "elide" | "useDefault" | "error" } & (
  | ({ kind: "filterValues"; default?: Values } & Target)
  | { kind: "filterTable" | "filterSlot"; column?: Field; columns?: readonly Field[]; default?: Predicate | Values }
  | { kind: "scalar"; column?: Field; default?: Scalar }
);
/** A named use of prepared outputs, independent of parameter bindings and interaction routing. */
export interface QueryBinding {
  componentIds?: readonly string[];
  groupingKeys: readonly OutputReference[];
  highlightOutputs: readonly [HighlightSelection, ...HighlightSelection[]];
}
export type HighlightSelection = OutputReference & { missing?: 0 | null };
/** Match all authored literal projections in one selector, or a named table VAR. */
export type TargetSelector =
  | { discriminators: Record<string, Scalar>; tableVar?: never }
  | { tableVar: string; discriminators?: never };
export interface QueryConfig {
  parameters?: Record<string, Binding>;
  bindings?: Record<string, QueryBinding>;
  /** A target owns the union of its selectors, independent of output bindings. */
  targets?: Record<string, readonly [TargetSelector, ...TargetSelector[]]>;
  /** Reviewed snapshot of a complete analysis.outputColumns, in order. */
  expectedOutputs?: readonly OutputColumn[];
}
export interface BindingSuggestion {
  name: string;
  binding: { kind: "filterValues" | "scalar"; column: Field };
  evidence: "syntaxOnly" | "schemaConfirmed";
  spans: SourceSpan[];
  reason: string;
}
export interface BindingSuggestions { suggestions: BindingSuggestion[]; diagnostics: Diagnostic[] }
export interface InteractiveQuery extends QueryConfig { dax: string; defaultDax?: string }
export function defineInteractiveQuery<const Q extends InteractiveQuery>(query: Q): Q { return query; }
export type SortKey = ({ alias: string; column?: never } | { column: Field; alias?: never }) & { direction?: Direction };
export interface Cursor { values: readonly Scalar[]; stateHash: string }
export interface SlicerOptions {
  field: Field;
  key?: Field;
  includeSelf?: boolean;
  nonEmptyMeasure?: ModelMeasure;
  search?: string;
  includeBlank?: boolean;
  pageSize?: number;
  /** Exclusive cursor from the last row of the previous page. */
  after?: Cursor;
}
export interface SlicerQuery {
  dax: string;
  stateHash: string;
  /** Returned columns in order; use their values as the next cursor. */
  cursorFields: Field[];
}
/** Identity in the prepared output, before any sort helpers or pairs are added. */
export type OutputReference = { name: string; ordinal?: number } | { name?: string; ordinal: number };
export interface TargetInteraction {
  filters?: readonly Predicate[]; highlights?: readonly Predicate[];
  /** Required and nonempty for active highlights, including separate-query modes. */
  highlightOutputs?: readonly OutputReference[];
}
export interface InteractionRequest extends TargetInteraction {
  /** Collect shareable planner decisions for this rewrite only. */
  explain?: boolean;
  /** Host-resolved interactions in addition to global filters. Omitted targets inherit globals. */
  targets?: Record<string, TargetInteraction>;
  highlightMode?: "auto" | "singleQuery" | "dualQuery" | "highlightOnly"; baselineCached?: boolean;
  orderBy?: readonly SortKey[]; startAt?: Cursor;
  parameters?: Record<string, Scalar | Values | Predicate>; config?: QueryConfig;
}
export interface SourceSpan { line: number; col: number; length: number }
export interface Diagnostic {
  code: string; severity: "error" | "warning" | "info"; span: SourceSpan; message: string; fixHint: string;
}
export interface Capabilities {
  crossFilter: boolean; singleQueryHighlight: boolean; dynamicSort: boolean; topNPaging: boolean;
}
export interface VariableAnalysis { name: string; classification: string; tables: string[] }
export interface OutputSource { kind: "column" | "measure"; table: string; name: string }
export type OutputLineage =
  | { kind: "direct"; source: OutputSource }
  | { kind: "derived"; dependencies: OutputSource[] }
  | { kind: "unknown" };
export interface OutputIdentity {
  /** Zero-based position, or null when an inherited prefix has unknown width. */
  ordinal: number | null;
  /** Unescaped name and optional output qualifier, independent of model lineage. */
  name: string; table?: string;
}
export interface OutputColumn extends OutputIdentity {
  role: "column" | "groupingKey" | "measure" | "expression" | "sortHelper" | "rollupFlag" | "unknown";
  /** For sortHelper outputs, whether the original projection was a grouping key. */
  isGroupingKey?: boolean;
  lineage: OutputLineage; dataType?: string;
}
export type AddedOutputColumn = OutputIdentity & (
  /** A grouping addition carries the backing model type when known. */
  | { role: "sortHelper"; dataType?: string }
  | { role: "highlight"; baseline: OutputIdentity; targetIds?: string[] }
);
export interface QueryAnalysis {
  tier: "Canonical" | "Hybrid" | "Parameterized" | "Incompatible";
  capabilities: Capabilities; variables: VariableAnalysis[]; diagnostics: Diagnostic[];
  outputColumns: OutputColumn[];
  /** All output positions are known; individual lineages may still be unknown. */
  outputColumnsComplete: boolean;
  /** True only when grouping keys and rollup flags establish the full row identity. */
  groupingKeysComplete?: boolean;
}
export interface TimingMetrics {
  wasmBootMs: number; schemaWaitMs: number; prepareMs: number; rewriteMs: number; totalMs: number;
}
export type PreparedRequest = InteractionRequest & { config?: never };
export interface PreparedQuery {
  readonly analysis: QueryAnalysis;
  readonly metrics: TimingMetrics;
  rewrite(request?: PreparedRequest): Promise<RewriteResult>;
  release(): boolean;
}
export interface AppliedStrategy {
  highlightMode?: InteractionRequest["highlightMode"]; usedSchema: boolean; boundParameters: string[]; injectedSites: number;
}
export interface RewriteDecision {
  code: string; role: string; span: SourceSpan; reason: string;
  output?: "dax" | "highlightDax";
  highlightMode?: Exclude<InteractionRequest["highlightMode"], "auto">;
}
export interface RewriteExplanation { decisions: RewriteDecision[]; summary: string }
export type RewriteResult = {
  appliedStrategy: AppliedStrategy; diagnostics: Diagnostic[]; metrics: TimingMetrics;
  explanation?: RewriteExplanation;
} & (
  | { status: "refused"; dax?: never; highlightDax?: never; stateHash?: never; addedOutputColumns?: never }
  | { status: "ok" | "degraded"; dax: string; highlightDax?: string; stateHash?: string;
      addedOutputColumns?: AddedOutputColumn[] }
);
export interface CheckResult { path: string; analysis: QueryAnalysis }
