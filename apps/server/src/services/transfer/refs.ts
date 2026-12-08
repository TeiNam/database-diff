// 매핑(rename·DMS)을 id 가 아닌 논리 키 (Database uid·이름, Schema 이름, 버전 번호) ref 로 바꾼다
import { all, type Db } from '../../db/connection';
import type { MappingRef, MigrationRevision, RenameRow, SchemaKey, VersionKey } from './format';

// 저장한 적이 있는 버전 쌍 (빈 목록 저장은 set 행만 있다) 중 한쪽이라도 고른 Database 에 속한 쌍. 양쪽 키는 SQL 에서 JSON 으로 만든다
const RENAME_PAIRS = `
  SELECT p.base_id, p.target_id,
         json_object('dbUid', bd.uid, 'dbName', bd.name, 'schemaName', bs.name, 'versionNo', bv.version_no) AS base,
         json_object('dbUid', td.uid, 'dbName', td.name, 'schemaName', ts.name, 'versionNo', tv.version_no) AS target
    FROM (SELECT base_version_id AS base_id, target_version_id AS target_id FROM rename_mapping_sets
          UNION SELECT base_version_id, target_version_id FROM rename_mappings) p
    JOIN schema_versions bv ON bv.id = p.base_id
    JOIN schemas bs ON bs.id = bv.schema_id
    JOIN databases bd ON bd.id = bs.database_id
    JOIN schema_versions tv ON tv.id = p.target_id
    JOIN schemas ts ON ts.id = tv.schema_id
    JOIN databases td ON td.id = ts.database_id
   WHERE bd.id IN (SELECT value FROM json_each(?1)) OR td.id IN (SELECT value FROM json_each(?1))
   ORDER BY p.base_id, p.target_id`;

const RENAME_ROWS = `
  SELECT r.kind, r.table_name, r.old_name, r.new_name, u.username AS created_by
    FROM rename_mappings r JOIN users u ON u.id = r.created_by
   WHERE r.base_version_id = ? AND r.target_version_id = ?
   ORDER BY r.id`;

// (As-Is, To-Be) Schema 쌍. 리비전을 모두 지운 쌍도 pair 행이 다음 번호를 기억하므로 담는다. pair 행이 없으면 max(revision)+1
const MIGRATION_PAIRS = `
  SELECT p.from_id, p.to_id,
         json_object('dbUid', fd.uid, 'dbName', fd.name, 'schemaName', fs.name) AS from_key,
         json_object('dbUid', td.uid, 'dbName', td.name, 'schemaName', ts.name) AS to_key,
         coalesce(mp.next_revision, (SELECT max(m.revision) + 1 FROM migration_mappings m
                                      WHERE m.from_schema_id = p.from_id AND m.to_schema_id = p.to_id)) AS next_revision
    FROM (SELECT from_schema_id AS from_id, to_schema_id AS to_id FROM migration_pairs
          UNION SELECT from_schema_id, to_schema_id FROM migration_mappings) p
    JOIN schemas fs ON fs.id = p.from_id
    JOIN databases fd ON fd.id = fs.database_id
    JOIN schemas ts ON ts.id = p.to_id
    JOIN databases td ON td.id = ts.database_id
    LEFT JOIN migration_pairs mp ON mp.from_schema_id = p.from_id AND mp.to_schema_id = p.to_id
   WHERE fd.id IN (SELECT value FROM json_each(?1)) OR td.id IN (SELECT value FROM json_each(?1))
   ORDER BY p.from_id, p.to_id`;

const MIGRATION_REVISIONS = `
  SELECT m.revision, m.filename, m.rule_count, m.note, u.username AS uploaded_by, m.uploaded_at, src.source
    FROM migration_mappings m
    JOIN users u ON u.id = m.uploaded_by
    JOIN migration_mapping_sources src ON src.migration_id = m.id
   WHERE m.from_schema_id = ? AND m.to_schema_id = ?
   ORDER BY m.revision`;

interface RenamePairRecord { base_id: number; target_id: number; base: string; target: string }
interface RenameRecord { kind: RenameRow['kind']; table_name: string | null; old_name: string; new_name: string; created_by: string }
interface MigrationPairRecord { from_id: number; to_id: number; from_key: string; to_key: string; next_revision: number }
interface RevisionRecord {
  revision: number; filename: string; rule_count: number; note: string | null; uploaded_by: string; uploaded_at: string; source: string;
}

const toRenameRow = (r: RenameRecord): RenameRow => ({ kind: r.kind, tableName: r.table_name, oldName: r.old_name, newName: r.new_name, createdBy: r.created_by });

const toRevision = (r: RevisionRecord): MigrationRevision => ({
  revision: Number(r.revision), filename: r.filename, ruleCount: Number(r.rule_count), note: r.note,
  uploadedBy: r.uploaded_by, uploadedAt: r.uploaded_at, source: r.source,
});

// 한쪽이라도 databaseIds 에 속한 매핑을 모두 담는다. 사용자는 id 대신 username 으로 담는다
export function collectMappingRefs(db: Db, databaseIds: readonly number[]): MappingRef[] {
  const ids = JSON.stringify(databaseIds);
  const renames = all<RenamePairRecord>(db, RENAME_PAIRS, ids).map((p): MappingRef => ({
    kind: 'rename_set',
    base: JSON.parse(p.base) as VersionKey,
    target: JSON.parse(p.target) as VersionKey,
    mappings: all<RenameRecord>(db, RENAME_ROWS, p.base_id, p.target_id).map(toRenameRow),
  }));
  const migrations = all<MigrationPairRecord>(db, MIGRATION_PAIRS, ids).map((p): MappingRef => ({
    kind: 'migration_pair',
    from: JSON.parse(p.from_key) as SchemaKey,
    to: JSON.parse(p.to_key) as SchemaKey,
    nextRevision: Number(p.next_revision),
    revisions: all<RevisionRecord>(db, MIGRATION_REVISIONS, p.from_id, p.to_id).map(toRevision),
  }));
  return [...renames, ...migrations];
}
