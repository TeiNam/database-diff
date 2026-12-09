// PostgreSQL 모델·비교 결과 타입 (구현은 Rust core: crates/tdm-core/src/pg/). Rust serde 모양과 1:1 이다 —
// 없으면 키를 쓰지 않는 값은 `?:`, 기본값 표시 bool 은 false 면 키가 없다. 정의·식·옵션 글은 td-export 원문이고 이름은 인용을 푼 값이다
import type { Change, Op, RenameMapping } from './diff';
import type { Fidelity, SchemaEvidence } from './model';
import type { ParseWarning } from './parse-dump';
import type { IgnoredRename } from './rename-check';

export interface PgSchemaModel {
  dialect: 'postgresql';
  name: string; // 스키마 이름
  extensions: PgExtension[];
  types: PgType[];
  sequences: PgSequence[];
  routines: PgRoutine[];
  tables: PgTable[];
  views: PgView[]; // 뷰와 MV (td-export 출력 순서)
  evidence?: SchemaEvidence;
}

export interface PgParsedDump {
  model: PgSchemaModel;
  warnings: ParseWarning[];
}

export type PgRelkind = 'ordinary' | 'partitioned' | 'foreign';

export interface PgTable {
  kind: 'table';
  name: string;
  relkind: PgRelkind;
  columns: PgColumn[];
  constraints: PgConstraint[];
  indexes: PgIndex[]; // 하위 파티션 것까지 블록에 나온 순서
  partitionBy?: string; // PARTITION BY 뒤 원문
  partitions: PgPartition[];
  server?: string; // 외부 테이블
  options?: string;
  comment?: string;
  fidelity: Fidelity;
  parseError?: string;
  rawDdl?: string;
}

export interface PgColumn {
  name: string;
  type: string;
  collation?: string;
  notNull: boolean;
  notNullName?: string;
  notNullNoInherit?: boolean; // false 면 키 없음
  identity?: PgIdentity;
  generated?: PgGenerated;
  default?: string;
  defaultDeferred?: boolean; // false 면 키 없음
  comment?: string;
  fdwOptions?: string;
}

export interface PgIdentity {
  always: boolean;
  sequenceName?: string;
  options?: string;
}

export interface PgGenerated {
  expr: string;
  stored: boolean; // false 는 PG18 VIRTUAL
}

export type PgConstraintKind = 'primary' | 'unique' | 'check' | 'exclude' | 'foreign' | 'notnull';

export interface PgConstraint {
  name: string;
  kind: PgConstraintKind;
  def: string;
  deferred?: boolean; // false 면 키 없음
}

export interface PgIndex {
  name: string;
  table: string; // ON 대상 (자기 또는 하위 파티션)
  def: string;
}

export interface PgColumnOptions {
  column: string;
  options: string;
}

export interface PgPartition {
  name: string;
  of: string;
  bound: string;
  partitionBy?: string;
  server?: string;
  options?: string;
  columnOptions: PgColumnOptions[];
  constraints: PgConstraint[];
  comment?: string;
}

export interface PgColumnComment {
  column: string;
  comment: string;
}

export interface PgView {
  kind: 'view' | 'materialized_view';
  name: string;
  options?: string;
  checkOption?: string; // 'LOCAL' | 'CASCADED' (뷰만)
  body: string;
  indexes: PgIndex[];
  comment?: string;
  columnComments: PgColumnComment[];
  fidelity: Fidelity;
  parseError?: string;
  rawDdl?: string;
}

export interface PgRoutine {
  kind: 'function' | 'procedure';
  name: string; // fname(identity 인자 타입, …)
  fname: string;
  args: string;
  returns?: string;
  def: string;
  afterTables?: boolean; // false 면 키 없음
  fidelity: Fidelity;
  parseError?: string;
  rawDdl?: string;
}

export interface PgOwnedBy {
  table: string;
  column: string;
}

export interface PgSequence {
  kind: 'sequence';
  name: string;
  dataType?: string;
  start: string;
  increment: string;
  min: string;
  max: string;
  cache: string;
  cycle: boolean;
  ownedBy?: PgOwnedBy;
  fidelity: Fidelity;
  parseError?: string;
  rawDdl?: string;
}

export type PgTypeVariant = 'enum' | 'domain' | 'composite' | 'range';

export interface PgType {
  kind: 'type';
  name: string;
  typeKind: PgTypeVariant;
  labels?: string[]; // enum 만
  def: string;
  extra: string[];
  fidelity: Fidelity;
  parseError?: string;
  rawDdl?: string;
}

export interface PgExtension {
  kind: 'extension';
  name: string;
  schema: string;
  fidelity: Fidelity;
}

export interface PgTableDiff {
  op: Op;
  name: string;
  oldName?: string;
  from?: PgTable;
  to?: PgTable;
  fields: string[];
  columns: Change<PgColumn>[];
  constraints: Change<PgConstraint>[];
  indexes: Change<PgIndex>[];
  partitions: Change<PgPartition>[];
}

/** 그대로인(diff 에 없는) 테이블의 FK 가운데 바뀌는 테이블을 참조하는 것 (DDL 문맥, 변경이 아니다) */
export interface PgReferencingForeignKey {
  table: string; // FK 가 있는 테이블 (TARGET 이름 — diff 에 없는 테이블이라 BASE 이름과 같다)
  constraint: PgConstraint; // TARGET 정의
}

export interface PgSchemaDiff {
  dialect: 'postgresql';
  schema: string; // TARGET 스키마 이름
  tables: PgTableDiff[];
  views: Change<PgView>[];
  unchangedViews?: PgView[]; // 비어 있으면 키 없음
  referencingForeignKeys?: PgReferencingForeignKey[]; // 비어 있으면 키 없음
  routines: Change<PgRoutine>[];
  sequences: Change<PgSequence>[];
  types: Change<PgType>[];
  extensions: Change<PgExtension>[];
  renameCandidates: RenameMapping[];
  ignoredRenames: IgnoredRename[];
  targetEvidence: SchemaEvidence;
}
