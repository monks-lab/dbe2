/**
 * Centralized Type Definitions for DBE₂ (Multi-CSV & AI Pipeline Enhanced)
 * Author: miskatul-anwar
 */

import type { OperationDefinition, Phase } from './generated';

export type PhaseType = Phase;
export type { OperationDefinition };
export type {
  AddFilesPlan,
  AnchorDto,
  CandidateScore,
  ChatMessage,
  EdgeValidationResult,
  FileMeta,
  GraphLog,
  MobileGoal,
  NlOptions,
  PlanConflict,
  PlanResult,
  Position,
  PreparedInput,
  PrerequisitesResult,
  RenameValidation,
  Thresholds,
  ToggleResult,
  TopologicalSortOptions,
  WeakAliasDto,
} from './generated';

export interface ProcessingPhase {
  name: string;
  operations: string[];
  completed: boolean;
}

export interface ForeignKey {
  attributes: string[];
  references: string;
  referencedKey: string[];
  cardinality: string;
}

export interface RelationSchema {
  name: string;
  attributes: string[];
  primaryKey: string[];
  foreignKeys: ForeignKey[];
  rows: any[];
  /** Row count when the rows are left out of the result (large inputs). */
  rowCount?: number;
  sourceType?: string;
  sourceTable?: string;
  /** Text people read; absent for an unnamed relation (`name` is then an engine id). */
  displayName?: string;
  /** Where the name came from: the file, the user, the on-device model, or nothing yet. */
  nameSource?: 'source' | 'user' | 'model' | 'rule' | 'placeholder';
  metadata: {
    rowCount: number;
    attributeTypes: { [key: string]: string };
  };
  originalFD?: {
    lhs: string[];
    rhs: string;
    confidence: number;
  };
}

export type FdConfidenceTier = 'high' | 'medium' | 'low';

export interface FdAssessmentSummary {
  smallTableRowsThreshold: number;
  counts: { high: number; medium: number; low: number };
  smallTables: Array<{ table: string; rowCount: number }>;
  smallTableFdCount: number;
}

export interface FunctionalDependency {
  lhs: string[];
  rhs: string;
  confidence: number;
  coverage: number;
  violations: number;
  uniqueGroups?: number;
  sourceTable?: string;
  isAiEnriched?: boolean;
  /** Assigned by the Rust engine (`result_views::assess_fds`). */
  confidenceTier?: FdConfidenceTier;
  /** Plausibility warning assigned by the Rust engine (`result_views::spurious_risk_reason`). */
  spuriousRiskReason?: string | null;
  /** Interpretation text assigned by the Rust engine (`result_views::fd_interpretation`). */
  interpretation?: string;
}

export interface CandidateKey {
  attributes: string[];
  isMinimal: boolean;
  sourceTable?: string;
}

export interface Relationship {
  source: string;
  target: string;
  sourceKey: string[];
  targetKey: string[];
  cardinality: string;
  type: 'identifying' | 'non-identifying';
  strength: number;
}

export type EntityType = 
  | 'PRIMARY_KEY_ID'
  | 'FOREIGN_KEY_REF'
  | 'PERSON_NAME'
  | 'EMAIL'
  | 'URL'
  | 'UUID'
  | 'PHONE_NUMBER'
  | 'LOCATION_ADDRESS'
  | 'DATE_TIMESTAMP'
  | 'CURRENCY_PRICE'
  | 'ORGANIZATION_COMPANY'
  | 'PRODUCT_ITEM'
  | 'CATEGORY_TYPE'
  | 'NUMERIC_METRIC'
  | 'BOOLEAN_FLAG'
  | 'GENERAL_TEXT';

export interface EntityTag {
  columnName: string;
  tableName: string;
  entityType: EntityType;
  confidence: number;
  sampleValues: string[];
  description: string;
}

export interface CrossTableRelationship {
  sourceTable: string;
  sourceColumn: string;
  targetTable: string;
  targetColumn: string;
  /** Composite foreign key: all referencing columns, in key order (first equals `sourceColumn`). */
  sourceColumns?: string[];
  /** Composite foreign key: all referenced key columns, aligned with `sourceColumns`. */
  targetColumns?: string[];
  cardinality: '1:1' | '1:N' | 'N:M';
  confidence: number;
  matchRatio: number;
  detectedBy: 'NER_PATTERN' | 'VALUE_OVERLAP' | 'HEURISTIC';
  /** True when some referencing cells are missing (the FK column is nullable). */
  optional?: boolean;
  /** Share of the referenced key's values that are actually referenced. */
  coverage?: number;
  /** 0..1 name similarity between the two columns (a scoring feature). */
  nameScore?: number;
}

export interface TableData {
  tableName: string;
  fileName: string;
  headers: string[];
  rows: any[];
  rowCount: number;
  nerTags: EntityTag[];
  functionalDependencies: FunctionalDependency[];
  candidateKeys: CandidateKey[];
  primaryKey: string[];
  firstNormalForm: RelationSchema[];
  secondNormalForm: RelationSchema[];
  thirdNormalForm: RelationSchema[];
  bcnf?: RelationSchema[];
  /** Why this primary key was chosen (or why a surrogate was added). */
  keyReason?: string;
  /** How the FD search went: counts, and whether it was cut short. */
  fdSearch?: {
    truncated: boolean;
    levelReached: number;
    maxLhsSize: number;
    exact: number;
    approximate: number;
    approximateUsed: boolean;
  };
  losslessCheck?: any;
  dependencyPreservation?: any;
  /** Warnings produced while analysing this table. */
  notes?: string[];
}

export interface ValidationResult {
  isValid: boolean;
  errors: string[];
  warnings: string[];
  confidence?: number;
  missingOperations?: string[];
  recommendations?: string[];
  requiredNormalForm?: string;
}

export interface ProcessingOptions {
  enableParallelProcessing?: boolean;
  chunkSize?: number;
  sampleSize?: number;
  strictValidation?: boolean;
  maxFdLhsSize?: number;
  enableNER?: boolean;
  enableRelationDetection?: boolean;
}

export interface ProcessingProgress {
  phase: string;
  operation: string;
  percentage: number;
  step: number;
  totalSteps: number;
  details?: string;
}

export interface OutputFile {
  name: string;
  content: string;
  type: 'sql' | 'markdown' | 'json' | 'mermaid' | 'text' | 'csv';
  category: string;
}

/** What the input checks found before analysis (see the engine's `input_check` module). */
export interface InputChecks {
  /** Files left out, with the reason (not a table, unreadable, a compression bomb, ...). */
  skipped?: Array<{ file: string; reason: string }>;
  /** Files with exactly the same contents as an earlier file; only the first was analysed. */
  duplicates?: Array<{ file: string; sameAs: string }>;
  /** Files with the same columns and mostly the same rows. */
  overlaps?: Array<{
    files: [string, string];
    rows: [number, number];
    sharedRows: number;
    onlyInFirst: number;
    onlyInSecond: number;
    key: string | null;
    sharedKeys: number;
    conflicts: number;
    conflictKeys: string[];
  }>;
  /** Files merged into one table at the user's request. */
  merged?: Array<{ into: string; from: string[]; rows: number; conflictsResolved: number }>;
}

export interface CleaningRepair {
  id: string;
  kind: string;
  column: string;
  from: string;
  to: string;
  cells: number;
  /** Settled by the data (`rule`) or by the language model's answer (`model`). */
  source: 'rule' | 'model';
  reason: string;
}

/** What the cleaning step did to the data (see the engine's `cleaning` and `review` modules). */
export interface DataCleaning {
  tables: Array<{
    table: string;
    cellsChanged: number;
    rowsRemoved: number;
    repairs: CleaningRepair[];
    issues: Array<{ kind: string; column: string; message: string; cells: number }>;
    ignoredDependencies: Array<{ determinant: string[]; dependent: string; real: boolean; reason: string }>;
  }>;
  /** How the cleaning agent's work went; null when it was off or had nothing to decide. */
  review?: {
    provider: string;
    model: string | null;
    connected: boolean;
    tables: number;
    asked: number;
    /** Questions the decision model rated. */
    rated?: number;
    log?: Array<{ table: string; steps: Array<{ tool: string; text: string; ok: boolean }> }>;
    error: string | null;
  } | null;
  /** Repairs the user undid for this run. */
  keptOriginals?: string[] | null;
}

export interface ProcessingResults {
  success: boolean;
  error?: string;
  isMultiTable?: boolean;
  tables?: TableData[];
  crossTableRelationships?: CrossTableRelationship[];
  nerResults?: { [tableName: string]: EntityTag[] };
  cleanedData?: any[];
  atomicityResult?: any;
  typeProfile?: any;
  functionalDependencies?: FunctionalDependency[];
  candidateKeys?: CandidateKey[];
  primaryKey?: string[];
  cardinalities?: any;
  firstNormalForm?: RelationSchema[];
  secondNormalForm?: RelationSchema[];
  thirdNormalForm?: RelationSchema[];
  bcnf?: RelationSchema[];
  losslessCheck?: any;
  dependencyPreservation?: any;
  erdDiagram?: string;
  relations?: RelationSchema[];
  sqlStatements?: string;
  reportMarkdown?: string;
  outputFiles?: OutputFile[];
  logs?: string[];
  inputChecks?: InputChecks;
  dataCleaning?: DataCleaning;
  resultId?: string;
  metrics?: {
    executionTimeMs: number;
    memoryUsedMB: number;
    rowCount: number;
    columnCount: number;
    tablesProcessedCount?: number;
  };
}