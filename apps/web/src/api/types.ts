// API 서버(crates/tdm-server) 응답과 같은 모양을 유지한다 (서버가 Rust 라 타입을 import 할 수 없다)
import type { DmsWarning, MigrationFlow, ParseWarning, PgSchemaDiff, PgSchemaModel, RenameMapping, SchemaDiff, SchemaModel, SourceFormat, Statement } from '@tdm/core';

// admin: 전부 + 계정 관리, dba: 데이터 변경 전부, viewer: 읽기 전용
export type Role = 'admin' | 'dba' | 'viewer';

export interface Me {
  id: number;
  username: string;
  role: Role;
  desktop?: { lanOn: boolean }; // 데스크톱 앱 창(로컬 리스너)에서만 온다. 서버판에는 없다
}

// 데스크톱 앱의 LAN 서버 상태 (GET·PUT /api/desktop/server)
export interface DesktopServer {
  on: boolean;
  port: number;
  addresses: { name: string; url: string }[];
}

export interface User extends Me {
  disabled: boolean;
  createdAt: string;
}

export interface TreeSchema {
  id: number;
  name: string;
  latestVersion: { id: number; versionNo: number; uploadedAt: string } | null;
}

export interface TreeDatabase {
  id: number;
  name: string;
  description: string | null;
  createdAt: string;
  dialect?: 'postgresql'; // PostgreSQL 일 때만 있다 (없으면 MySQL)
  schemas: TreeSchema[];
}

export interface SchemaInfo {
  id: number;
  name: string;
  databaseId: number;
  databaseName: string;
}

export interface VersionMeta {
  id: number;
  schemaId: number;
  databaseId: number;
  databaseName: string;
  schemaName: string;
  versionNo: number;
  sourceFormat: SourceFormat;
  sourceFilename: string;
  note: string | null;
  uploadedBy: string;
  uploadedAt: string;
  derivedFrom?: DerivedFrom; // ALTER 적용으로 만든 버전에만 있다
  dialect?: 'postgresql'; // PostgreSQL 일 때만 있다 (없으면 MySQL)
}

export interface VersionSummary extends VersionMeta {
  changedObjects: number;
}

// objects.kind (루틴: td-export 0.1.52+ SQL)
export type ObjectKind = 'table' | 'view' | 'function' | 'procedure' | 'materialized_view' | 'sequence' | 'type' | 'extension';

export interface VersionObject {
  objectId: number;
  kind: ObjectKind;
  name: string;
  revisionNo: number;
}

export interface VersionDetail {
  version: VersionMeta;
  model: SchemaModel;
  objects: VersionObject[];
}

export interface DiffResponse {
  base: VersionMeta;
  target: VersionMeta;
  baseModel: SchemaModel;
  targetModel: SchemaModel;
  diff: SchemaDiff;
  statements: Statement[];
  ddl: string;
  renames: SourcedRename[];
  staleModels?: StaleModel[]; // 예전 파서로 저장된 BASE·TARGET 버전 (16회차 2). 옛 응답에는 없다
}

// PostgreSQL 비교 응답: 키는 같고 모델·diff 만 PG 모양이다 (dialect: 'postgresql')
export type PgDiffResponse = Omit<DiffResponse, 'baseModel' | 'targetModel' | 'diff'> & { baseModel: PgSchemaModel; targetModel: PgSchemaModel; diff: PgSchemaDiff };
export type AnyDiffResponse = DiffResponse | PgDiffResponse;

// 저장 모델이 원문을 지금 파서로 다시 읽은 모델과 다른 버전 — 이 버전이 낀 diff 는 실행 문장이 없다
export interface StaleModel {
  side: 'base' | 'target';
  versionId: number;
  versionNo: number;
  reason: string;
}

// diff 에 적용된 rename 의 출처: DMS 전환 매핑 또는 화면에서 넣은 수동 매핑. 출처가 없으면 수동으로 본다
export type RenameSource = 'dms' | 'manual';
// reversed: 역쌍(target, base)에 저장된 수동 매핑을 뒤집어 적용한 것 (이 쌍에는 저장되어 있지 않다)
export type SourcedRename = RenameMapping & { source?: RenameSource; reversed?: boolean };

export interface UploadMeta {
  filename: string;
  databaseName: string;
  schemaName: string;
  note?: string;
}

export interface UploadResult {
  filename: string;
  status: 'ok' | 'duplicate' | 'error';
  versionId?: number;
  versionNo?: number;
  warnings: ParseWarning[];
  message?: string;
}

export interface ObjectHistory {
  object: { id: number; kind: ObjectKind; name: string; schemaId: number };
  revisions: { revisionNo: number; fidelity: string; parseError: string | null; firstVersion: { id: number; versionNo: number; uploadedAt: string } }[];
}

export interface MigrationMeta {
  id: number;
  fromSchemaId: number;
  toSchemaId: number;
  revision: number;
  filename: string;
  ruleCount: number;
  note: string | null;
  uploadedBy: string;
  uploadedAt: string;
}

export type MigrationFlowResponse =
  | { mapping: null }
  | { mapping: MigrationMeta; flow: MigrationFlow; warnings: DmsWarning[] };

export interface MigrationUploadInput {
  fromSchemaId: number;
  toSchemaId: number;
  filename: string;
  source: string;
  note?: string;
}

export interface MigrationUploadResult {
  migration: MigrationMeta;
  warnings: DmsWarning[];
}

// ALTER 적용으로 만든 버전 (서버 009)
export interface DerivedFrom {
  baseVersionNo: number;
  statementCount: number;
  defaults: { charset: string; collation: string };
}

export interface AlterChange {
  kind: 'table' | 'view' | 'function' | 'procedure';
  name: string;
  op: 'add' | 'drop' | 'modify' | 'rename';
}

// 버전을 가리키는 지문 (서버 VersionFingerprint). 행 ID 는 가장 큰 ID 의 버전을 지우면 다른 업로드가 다시 쓰므로 ID 만으로는 같은 버전이라 할 수 없다 —
// 스키마 ID·버전 번호·저장된 모델 해시·버전을 만든 시각·데이터베이스와 스키마 이름을 함께 본다. 모델 해시는 목록에 없어 서버가 저장할 때 확인한다 (어긋나면 409)
export interface VersionFingerprint {
  schemaId: number;
  versionNo: number;
  modelHash: string;
  uploadedAt: string;
  databaseName: string;
  schemaName: string;
}

// 미리보기가 돌려주는 기준 버전 (서버 PreviewBase): 지문과, 미리보기 때 이 스키마의 최신 SQL 버전 번호. 저장할 때 그대로 되돌려 보낸다.
// 최신 버전 번호가 기준 버전 번호보다 크면 미리보기 때 이미 더 새 버전이 있었다. 저장할 때 기준 버전이 최신 SQL 버전이 아니면 서버가 409 와 함께
// 그 버전(details.latestVersion)을 알려 준다 (allowHistoricalBase 를 보낸 저장은 빼고)
export interface PreviewBase extends VersionFingerprint {
  latestVersionNo: number;
}

export interface AlterRequest {
  script: string;
  filename?: string;
  note?: string;
  dryRun?: boolean;
  defaults?: { charset?: string; collation?: string };
  expectedBase?: PreviewBase; // 저장에는 꼭 있어야 한다 — 미리보기가 돌려준 base 를 그대로 보낸다
  // 기준 버전이 스키마의 최신 SQL 버전이 아니어도 저장한다. 사용자가 기준 버전 선택에서 최신이 아닌 버전을 직접 고른 저장만 보낸다 —
  // 없으면 서버가 최신이 아닌 기준 버전의 저장을 409 로 거절한다 (리뷰 6회차)
  allowHistoricalBase?: boolean;
}

export type AlterResponse =
  | { status: 'preview'; applied: number; changes: AlterChange[]; renames: RenameMapping[]; base: PreviewBase }
  | { status: 'ok' | 'duplicate'; versionId: number; versionNo: number; applied: number; changes: AlterChange[] };

// 기준 버전 테이블의 DEFAULT CHARSET·COLLATE 최빈값 (서버 GET /versions/:id/alter-defaults). 알 수 있는 테이블이 없으면 null
export interface AlterDefaultsSuggestion {
  defaults: { charset: string; collation: string } | null;
}

export interface Derivation {
  baseVersionId: number | null;
  baseVersionNo: number;
  script: string;
  statementCount: number;
  defaults: { charset: string; collation: string };
}

// 서버 services/transfer/import.ts·merge.ts 와 같은 모양 (Database 가져오기)
export type ImportMode = 'create' | 'append' | 'overwrite';

export interface ImportChoice {
  mode: ImportMode;
  name?: string;
  confirmName?: string;
}

export interface SchemaMergeReport {
  schemaName: string;
  status: 'created' | 'appended' | 'up-to-date' | 'rejected';
  addedVersions: number[];
  reason?: string;
}

export interface DatabaseImportReport {
  uid: string;
  name: string;
  targetName: string | null;
  mode: ImportMode;
  status: 'ok' | 'up-to-date' | 'rejected' | 'needs-name';
  schemas: SchemaMergeReport[];
  removed?: { schemas: number; versions: number };
  reason?: string;
}

export interface ImportReport {
  databases: DatabaseImportReport[];
  dropped: string[];
  warnings: string[];
  addedRefs: number; // 새로 이어진 매핑 수
  applied: boolean;
}
