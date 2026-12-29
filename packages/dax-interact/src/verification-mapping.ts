export type SemanticType = "wholeNumber" | "fixedDecimal" | "decimalNumber" | "text" | "boolean" | "date" | "dateTime" | "time";
/** null is BLANK. Preserve exact integers and currency without a floating-point conversion. */
export type LogicalCell = string | number | bigint | boolean | null;
export interface LogicalColumn {
  name: string;
  /** Omitted when the provider supplied no type evidence. */
  type?: SemanticType;
}
export interface LogicalTable {
  columns: readonly LogicalColumn[];
  rows: readonly (readonly LogicalCell[])[];
}

type ColumnRef = string | number;
interface Discriminator {
  column: ColumnRef;
  equals: string | number | boolean | null;
}
export interface OutputMapping {
  output: string;
  where?: Discriminator;
  columns: readonly { from: ColumnRef; as?: string }[];
}
export interface QueryRequest {
  id: string;
  dax: string;
  /** In physical result order, including empty tables. */
  resultSets: readonly {
    id: string;
    mappings: readonly OutputMapping[];
    excludeColumns?: readonly { column: ColumnRef; reason: string }[];
    excludeRows?: readonly { where: Discriminator; reason: string }[];
  }[];
}
export interface QueryPlan {
  version: 1;
  scenarioId: string;
  requests: readonly QueryRequest[];
}

interface ResultIdentity {
  requestId: string;
  resultSet: string;
}
export interface QueryResult extends ResultIdentity {
  table: LogicalTable;
}
export type MappingEntry = ResultIdentity & (
  | { kind: "discriminator" | "unmappedColumn"; column: number }
  | { kind: "unmappedRow"; row: number }
  | { kind: "excludedColumn"; column: number; reason: string }
  | { kind: "excludedRow"; row: number; reason: string }
);
export interface MappedOutputs {
  scenarioId: string;
  outputs: Readonly<Record<string, LogicalTable>>;
  /** Physical coverage only, not a verdict about type evidence or equivalence. */
  complete: boolean;
  accounting: readonly MappingEntry[];
}
