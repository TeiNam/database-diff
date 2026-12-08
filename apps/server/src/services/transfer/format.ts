// Database 내보내기 파일(.tdm) 형식: 앱 DB 와 같은 스키마의 SQLite 파일 + 파일 전용 표 transfer_meta·transfer_refs
import { z } from 'zod';

// PRAGMA application_id ('TDM1'). 이 값이 아닌 SQLite 파일은 받지 않는다
export const TRANSFER_APP_ID = 0x54444d31;
// transfer_meta.format. 파일 전용 표의 구성이 바뀌면 올린다 (앱 스키마 버전은 user_version 이 따로 나타낸다)
export const TRANSFER_FORMAT = 1;

// 인스턴스마다 다른 id 대신 쓰는 논리 키
export interface SchemaKey { dbUid: string; dbName: string; schemaName: string }
export interface VersionKey extends SchemaKey { versionNo: number }
export interface RenameRow { kind: 'table' | 'column' | 'index'; tableName: string | null; oldName: string; newName: string; createdBy: string }
export interface MigrationRevision { revision: number; filename: string; ruleCount: number; note: string | null; uploadedBy: string; uploadedAt: string; source: string }
export type MappingRef =
  | { kind: 'rename_set'; base: VersionKey; target: VersionKey; mappings: RenameRow[] }
  | { kind: 'migration_pair'; from: SchemaKey; to: SchemaKey; nextRevision: number; revisions: MigrationRevision[] };

// Database uid: 소문자 hex 32자 (catalog.newDatabaseUid 와 같은 형식)
export const DatabaseUidSchema = z.string().regex(/^[0-9a-f]{32}$/);
const SchemaKeySchema = z.object({ dbUid: DatabaseUidSchema, dbName: z.string(), schemaName: z.string() });
const VersionKeySchema = SchemaKeySchema.extend({ versionNo: z.number().int().positive() });
// table 매핑에는 table_name 이 없고 column·index 매핑에는 있다 (rename_mappings 의 CHECK 와 같다)
const RenameRowSchema = z
  .object({ kind: z.enum(['table', 'column', 'index']), tableName: z.string().nullable(), oldName: z.string(), newName: z.string(), createdBy: z.string() })
  .refine((r) => (r.kind === 'table') === (r.tableName === null));
const MigrationRevisionSchema = z.object({
  revision: z.number().int().positive(),
  filename: z.string(),
  ruleCount: z.number().int().nonnegative(),
  note: z.string().nullable(),
  uploadedBy: z.string(),
  uploadedAt: z.string(),
  source: z.string(),
});

export const sameSchema = (a: SchemaKey, b: SchemaKey): boolean => a.dbUid === b.dbUid && a.schemaName === b.schemaName;

// 받은 파일의 transfer_refs.payload 검증용. 가져올 때 SQLite 제약 오류로 터지지 않도록 불변식도 여기서 거른다
export const MappingRefSchema: z.ZodType<MappingRef> = z.discriminatedUnion('kind', [
  z
    .object({ kind: z.literal('rename_set'), base: VersionKeySchema, target: VersionKeySchema, mappings: z.array(RenameRowSchema) })
    .refine((r) => !(sameSchema(r.base, r.target) && r.base.versionNo === r.target.versionNo))
    // 한 쌍 안에서 ux_renames 와 같은 키 (kind, coalesce(table_name, ''), old_name) 가 겹치면 넣을 때 UNIQUE 위반이 난다
    .refine((r) => new Set(r.mappings.map((m) => JSON.stringify([m.kind, m.tableName ?? '', m.oldName]))).size === r.mappings.length),
  z
    .object({ kind: z.literal('migration_pair'), from: SchemaKeySchema, to: SchemaKeySchema, nextRevision: z.number().int().positive(), revisions: z.array(MigrationRevisionSchema) })
    .refine((r) => !sameSchema(r.from, r.to))
    .refine((r) => new Set(r.revisions.map((v) => v.revision)).size === r.revisions.length)
    .refine((r) => r.revisions.every((v) => r.nextRevision > v.revision)),
]);

// ref 가 잇는 두 Database 의 uid
export const refDbUids = (ref: MappingRef): string[] => (ref.kind === 'rename_set' ? [ref.base.dbUid, ref.target.dbUid] : [ref.from.dbUid, ref.to.dbUid]);

// 앱 DB 테이블 분류. 마이그레이션이 테이블을 추가하면 표류 방지 테스트가 실패해 여기와 내보내기·가져오기 코드를 함께 고치게 한다
// 행을 그대로 옮기는 표
export const COPIED_TABLES: readonly string[] = [
  'databases', 'schemas', 'schema_versions', 'schema_version_sources', 'schema_version_evidence', 'schema_version_derivations',
  'objects', 'object_revisions', 'version_objects',
];
// 파일에서는 비우고 논리 키 ref(transfer_refs)로 옮기는 매핑 표
export const REF_TABLES: readonly string[] = ['rename_mappings', 'rename_mapping_sets', 'migration_mappings', 'migration_mapping_sources', 'migration_pairs'];
// 옮기지 않는 표 (users 는 업로더 이름만 남기고 해시·권한을 지운다)
export const EXCLUDED_TABLES: readonly string[] = ['users', 'sessions'];
