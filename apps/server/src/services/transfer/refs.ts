// 매핑(rename·DMS)을 id 가 아닌 논리 키 (Database uid·이름, Schema 이름, 버전 번호) ref 로 바꾸고(내보내기), 받은 ref 를 대상 id 로 다시 잇는다(가져오기)
import { all, one, run, type Db } from '../../db/connection';
import { hasSavedRenames } from '../../repos/renames';
import { sha256 } from '../ingest';
import type { MappingRef, MigrationRevision, RenameRow, SchemaKey, VersionKey } from './format';
import { isPrefix } from './merge';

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

export interface RefReport { added: number; dropped: string[]; warnings: string[]; rejections: string[] }

type UserIdFor = (username: string) => number;
type RenameSetRef = Extract<MappingRef, { kind: 'rename_set' }>;
type MigrationPairRef = Extract<MappingRef, { kind: 'migration_pair' }>;
// ref 하나의 결과. 빈 객체는 대상에 이미 같은 내용이 있어 쓰지 않은 것이다
interface Outcome { added?: true; dropped?: string; warning?: string; rejection?: string }

// 대상에서 Database 는 uid 로, Schema 는 이름으로, 버전은 version_no 로 찾는다
const SCHEMA_ID = 'SELECT s.id FROM schemas s JOIN databases d ON d.id = s.database_id WHERE d.uid = ? AND s.name = ?';
const VERSION_ID = `
  SELECT v.id FROM schema_versions v JOIN schemas s ON s.id = v.schema_id JOIN databases d ON d.id = s.database_id
   WHERE d.uid = ? AND s.name = ? AND v.version_no = ?`;

const schemaIdOf = (db: Db, k: SchemaKey) => one<{ id: number }>(db, SCHEMA_ID, k.dbUid, k.schemaName)?.id;
const versionIdOf = (db: Db, k: VersionKey) => one<{ id: number }>(db, VERSION_ID, k.dbUid, k.schemaName, k.versionNo)?.id;
const schemaLabel = (k: SchemaKey) => `\`${k.dbName} › ${k.schemaName}\``;
const versionLabel = (k: VersionKey) => `\`${k.dbName} › ${k.schemaName} v${k.versionNo}\``;
// DMS 매핑 쌍 표시. 가져오기가 거부 대신 남기는 경고(import.ts)도 같은 형식을 쓴다
export const migrationPairLabel = (ref: { from: SchemaKey; to: SchemaKey }) => `${schemaLabel(ref.from)} → ${schemaLabel(ref.to)}`;

// 순서와 만든 사람은 보지 않는다
const renameSetKey = (rows: readonly RenameRow[]) => rows.map((r) => JSON.stringify([r.kind, r.tableName, r.oldName, r.newName])).toSorted().join('\n');
// 리비전 비교 키: (번호, 원문 sha256)
const revisionKeys = (revisions: readonly MigrationRevision[]) => revisions.map((r) => `${r.revision}:${sha256(r.source)}`);
const sameKey = (a: string, b: string) => a === b;

// 받은 ref 를 대상 id 로 다시 잇는다. 한쪽이라도 대상에서 찾지 못하면 그 매핑만 빼고(dropped), 거부한 ref 는 아무것도 쓰지 않는다.
// 트랜잭션은 호출자(가져오기)가 연다. userIdFor: 파일 속 사용자 이름 → 대상 계정 id
export function applyMappingRefs(db: Db, refs: readonly MappingRef[], userIdFor: UserIdFor): RefReport {
  const outcomes = refs.map((ref) => (ref.kind === 'rename_set' ? applyRenameSet(db, ref, userIdFor) : applyMigrationPair(db, ref, userIdFor)));
  return {
    added: outcomes.filter((o) => o.added).length,
    dropped: outcomes.flatMap((o) => o.dropped ?? []),
    warnings: outcomes.flatMap((o) => o.warning ?? []),
    rejections: outcomes.flatMap((o) => o.rejection ?? []),
  };
}

// set 행은 '이 쌍에 명시적으로 저장했다'(빈 목록 포함)는 뜻이다. 대상이 저장한 적이 없을 때만 받고, 저장했으면 대상 것을 유지한다
function applyRenameSet(db: Db, ref: RenameSetRef, userIdFor: UserIdFor): Outcome {
  const label = `${versionLabel(ref.base)} ↔ ${versionLabel(ref.target)}`;
  const baseId = versionIdOf(db, ref.base);
  const targetId = versionIdOf(db, ref.target);
  if (baseId === undefined || targetId === undefined) return { dropped: `${label} rename 매핑` };
  if (hasSavedRenames(db, baseId, targetId)) {
    const kept = all<RenameRecord>(db, RENAME_ROWS, baseId, targetId).map(toRenameRow);
    return renameSetKey(kept) === renameSetKey(ref.mappings) ? {} : { warning: `${label} 의 rename 매핑이 서로 달라 이 서버의 것을 유지했습니다` };
  }
  run(db, 'INSERT INTO rename_mapping_sets (base_version_id, target_version_id) VALUES (?, ?)', baseId, targetId);
  for (const m of ref.mappings) {
    run(db, `INSERT INTO rename_mappings (base_version_id, target_version_id, kind, table_name, old_name, new_name, created_by)
             VALUES (?, ?, ?, ?, ?, ?, ?)`, baseId, targetId, m.kind, m.tableName, m.oldName, m.newName, userIdFor(m.createdBy));
  }
  return { added: true };
}

// 버전 이어 붙이기(merge.ts)와 같은 규칙: 파일 리비전이 대상의 앞부분이면(뒤처진 파일·빈 파일·같은 파일) 붙일 것이 없고,
// 대상이 파일의 앞부분이면 그 뒤를 같은 번호로 붙이되 대상에서 지운 번호는 되살리지 않는다. 어느 쪽도 아니면 갈라졌다
function applyMigrationPair(db: Db, ref: MigrationPairRef, userIdFor: UserIdFor): Outcome {
  const label = migrationPairLabel(ref);
  const fromId = schemaIdOf(db, ref.from);
  const toId = schemaIdOf(db, ref.to);
  if (fromId === undefined || toId === undefined) return { dropped: `${label} DMS 매핑` };
  const t = revisionKeys(all<RevisionRecord>(db, MIGRATION_REVISIONS, fromId, toId).map(toRevision));
  // 받은 파일의 배열 순서는 믿지 않는다 — 번호 순이 아니면 아래 '지운 번호' 검사가 첫 리비전만 보고 지나친다
  const revisions = ref.revisions.toSorted((x, y) => x.revision - y.revision);
  const b = revisionKeys(revisions);
  const behind = isPrefix(b, t, sameKey);
  if (!behind && !isPrefix(t, b, sameKey)) return { rejection: `${label} DMS 매핑 이력이 갈라졌습니다` };
  const pair = one<{ next_revision: number }>(db, 'SELECT next_revision FROM migration_pairs WHERE from_schema_id = ? AND to_schema_id = ?', fromId, toId);
  const added = behind ? [] : revisions.slice(t.length);
  if (added.length > 0 && added[0].revision < (pair?.next_revision ?? 1)) {
    return { rejection: `${label} DMS 매핑에서 지운 리비전 r${added[0].revision} 을 되살리지 않습니다` };
  }
  for (const r of added) {
    const migrationId = run(db, `
      INSERT INTO migration_mappings (from_schema_id, to_schema_id, revision, filename, rule_count, note, uploaded_by, uploaded_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?)`, fromId, toId, r.revision, r.filename, r.ruleCount, r.note, userIdFor(r.uploadedBy), r.uploadedAt).lastInsertRowid;
    run(db, 'INSERT INTO migration_mapping_sources (migration_id, source) VALUES (?, ?)', migrationId, r.source);
  }
  // 다음 번호는 양쪽 중 큰 값 — 어느 쪽에서 지운 번호도 다시 쓰지 않는다. 리비전을 모두 지운 쌍도 이 행으로 번호를 옮긴다
  run(db, `
    INSERT INTO migration_pairs (from_schema_id, to_schema_id, next_revision) VALUES (?, ?, ?)
    ON CONFLICT (from_schema_id, to_schema_id) DO UPDATE SET next_revision = max(next_revision, excluded.next_revision)`, fromId, toId, ref.nextRevision);
  return added.length > 0 || pair === undefined ? { added: true } : {};
}
