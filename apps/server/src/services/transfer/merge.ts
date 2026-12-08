// 받은 파일의 Database 를 대상의 같은 uid Database 에 이어 붙인다 (설계 6.2·6.3). Schema 는 이름으로 짝짓고, 대상 이력이 파일 이력의
// 앞부분일 때만 그 뒤의 버전을 같은 version_no 로 옮기고, 파일이 대상 이력의 앞부분이면(뒤처진 파일) 최신으로 본다.
// 트랜잭션은 호출자(가져오기)가 연다 — 한 Schema 라도 거부되면 아무것도 쓰지 않는다
import { routineNameKey } from '@tdm/core';
import { all, one, run, type Db } from '../../db/connection';
import { routineObjectIds } from '../ingest';

export interface SchemaMergeReport { schemaName: string; status: 'created' | 'appended' | 'up-to-date' | 'rejected'; addedVersions: number[]; reason?: string }

interface MergeIds { bundleDbId: number; targetDbId: number }
type UserIdFor = (username: string) => number;

interface SchemaRecord { id: number; name: string; next_version_no: number }
interface HistoryRecord { version_no: number; source_sha256: string; model_hash: string }
interface SchemaPlan { report: SchemaMergeReport; source: SchemaRecord; targetId: number | undefined }
interface VersionRecord {
  id: number; version_no: number; source_format: string; source_filename: string; source_sha256: string; model_hash: string;
  note: string | null; uploaded_at: string; username: string;
}
interface EvidenceRecord { level: string; evidence_json: string; judged_by: string; judge_rev: number; stale_reason: string | null }
interface DerivationRecord {
  base_version_id: number | null; base_version_no: number; script: string; statement_count: number; default_charset: string; default_collation: string;
}
interface ObjectRecord { kind: string; name: string; next_revision_no: number }
interface RevisionRecord { revision_no: number; content_hash: string; fidelity: string; parse_error: string | null; model_json: string }
interface TargetObject { id: number; created: boolean } // created: 이 파일 객체로 대상에 새로 만든 객체
type Linker = (bundleObjectId: number, bundleRevisionId: number) => { objectId: number; revisionId: number };

// 다음 번호는 파일에 든 가장 큰 번호보다 크게 읽는다 — 받은 파일의 카운터가 어긋나도 대상의 다음 업로드 번호가 겹치지 않게 한다
const BUNDLE_SCHEMAS = `
  SELECT id, name, max(next_version_no, (SELECT coalesce(max(v.version_no), 0) + 1 FROM schema_versions v WHERE v.schema_id = schemas.id)) AS next_version_no
    FROM schemas WHERE database_id = ? ORDER BY name`;
const BUNDLE_OBJECT = `
  SELECT kind, name, max(next_revision_no, (SELECT coalesce(max(r.revision_no), 0) + 1 FROM object_revisions r WHERE r.object_id = objects.id)) AS next_revision_no
    FROM objects WHERE id = ?`;
const TARGET_SCHEMA = 'SELECT id, name, next_version_no FROM schemas WHERE database_id = ? AND name = ?';
const HISTORY = 'SELECT version_no, source_sha256, model_hash FROM schema_versions WHERE schema_id = ? ORDER BY version_no';
const BUNDLE_VERSIONS = `
  SELECT v.id, v.version_no, v.source_format, v.source_filename, v.source_sha256, v.model_hash, v.note, v.uploaded_at, u.username
    FROM schema_versions v JOIN users u ON u.id = v.uploaded_by
   WHERE v.schema_id = ? AND v.version_no IN (SELECT value FROM json_each(?)) ORDER BY v.version_no`;
const VERSION_KEY = 'SELECT s.name, v.version_no FROM schema_versions v JOIN schemas s ON s.id = v.schema_id WHERE v.id = ? AND s.database_id = ?';
const FIND_VERSION = 'SELECT v.id FROM schema_versions v JOIN schemas s ON s.id = v.schema_id WHERE s.database_id = ? AND s.name = ? AND v.version_no = ?';
const FIND_OBJECT = 'SELECT id FROM objects WHERE schema_id = ? AND kind = ? AND name = ?';
const LAST_REVISION = 'SELECT id, content_hash FROM object_revisions WHERE object_id = ? ORDER BY revision_no DESC LIMIT 1';
const TAKE_REVISION_NO = 'UPDATE objects SET next_revision_no = next_revision_no + 1 WHERE id = ? RETURNING next_revision_no - 1 AS n';

const diverged = (schema: string, n: number) => `\`${schema}\` 의 v${n} 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요`;
const resurrected = (schema: string, n: number) => `\`${schema}\` 에서 지운 버전 v${n} 을 되살리지 않습니다 — 덮어쓰기로 가져오세요`;

const sameVersion = (a: HistoryRecord, b: HistoryRecord) =>
  a.version_no === b.version_no && a.source_sha256 === b.source_sha256 && a.model_hash === b.model_hash;
// head 가 of 의 앞부분인지 (같은 자리끼리 same 으로 비교). DMS 리비전 판정(refs.ts)도 같은 규칙을 쓴다
export const isPrefix = <T>(head: readonly T[], of: readonly T[], same: (a: T, b: T) => boolean) =>
  head.length <= of.length && head.every((v, i) => same(v, of[i]));
const numbers = (history: HistoryRecord[]) => history.map((v) => Number(v.version_no));
const isRoutineKind = (kind: string) => kind === 'function' || kind === 'procedure';

// 대상 이력(T)과 파일 이력(B)을 맞댄다. 대상에 Schema 가 없으면 통째로 만든다
function judge(schemaName: string, b: HistoryRecord[], target: { next: number; history: HistoryRecord[] } | undefined): SchemaMergeReport {
  const rejected = (reason: string): SchemaMergeReport => ({ schemaName, status: 'rejected', addedVersions: [], reason });
  if (!target) return { schemaName, status: 'created', addedVersions: numbers(b) };
  const t = target.history;
  // 파일이 대상 이력의 앞부분이면(같은 파일, 대상에만 새 버전이 있는 오래된 파일, 빈 Schema) 붙일 것도 잃을 것도 없다
  if (isPrefix(b, t, sameVersion)) return { schemaName, status: 'up-to-date', addedVersions: [] };
  if (!isPrefix(t, b, sameVersion)) {
    // 어느 쪽도 상대의 앞부분이 아니면 두 목록에 모두 있는 자리에서 처음 어긋난다. 번호가 작은 쪽이 처음 갈라진 버전이다
    const split = t.findIndex((v, i) => !sameVersion(v, b[i]));
    return rejected(diverged(schemaName, Math.min(Number(t[split].version_no), Number(b[split].version_no))));
  }
  const added = b.slice(t.length); // 비어 있지 않다 (같은 이력은 위에서 up-to-date)
  // 대상에서 맨 뒤 버전을 지웠다 — 지운 번호를 파일에서 되살리지 않는다
  if (added[0].version_no < target.next) return rejected(resurrected(schemaName, Number(added[0].version_no)));
  return { schemaName, status: 'appended', addedVersions: numbers(added) };
}

function planDatabase(target: Db, bundle: Db, ids: MergeIds): SchemaPlan[] {
  return all<SchemaRecord>(bundle, BUNDLE_SCHEMAS, ids.bundleDbId).map((source) => {
    const found = one<SchemaRecord>(target, TARGET_SCHEMA, ids.targetDbId, source.name);
    const history = found && { next: Number(found.next_version_no), history: all<HistoryRecord>(target, HISTORY, found.id) };
    return { report: judge(source.name, all<HistoryRecord>(bundle, HISTORY, source.id), history), source, targetId: found && Number(found.id) };
  });
}

// 쓰지 않고 판정만 한다 (미리보기)
export function checkDatabase(target: Db, bundle: Db, ids: MergeIds): SchemaMergeReport[] {
  return planDatabase(target, bundle, ids).map((p) => p.report);
}

// userIdFor: 파일 속 업로더 이름 → 대상 계정 id. 한 Schema 라도 rejected 면 아무것도 쓰지 않고 판정을 돌려준다
export function mergeDatabase(target: Db, bundle: Db, ids: MergeIds, userIdFor: UserIdFor): SchemaMergeReport[] {
  const plans = planDatabase(target, bundle, ids);
  const reports = plans.map((p) => p.report);
  if (reports.some((r) => r.status === 'rejected')) return reports;
  for (const plan of plans) mergeSchema(target, bundle, ids, plan, userIdFor);
  return reports;
}

function mergeSchema(target: Db, bundle: Db, ids: MergeIds, { report, source, targetId }: SchemaPlan, userIdFor: UserIdFor): void {
  const schemaId = targetId
    ?? run(target, 'INSERT INTO schemas (database_id, name, next_version_no) VALUES (?, ?, ?)', ids.targetDbId, source.name, source.next_version_no).lastInsertRowid;
  const link = objectLinker(target, bundle, schemaId);
  // 번호 순서로 옮겨야 객체마다 '마지막 리비전' 비교가 원본 업로드 순서와 같아진다
  for (const v of all<VersionRecord>(bundle, BUNDLE_VERSIONS, source.id, JSON.stringify(report.addedVersions))) {
    copyVersion(target, bundle, ids, schemaId, v, userIdFor(v.username), link);
  }
  // 다음 번호는 양쪽 중 큰 값 — 어느 쪽에서 지운 번호도 다시 쓰지 않는다
  run(target, 'UPDATE schemas SET next_version_no = max(next_version_no, ?) WHERE id = ?', source.next_version_no, schemaId);
}

// 버전과 딸린 원문·증거·파생(모든 컬럼)을 옮기고 스냅샷을 대상 객체·리비전 id 로 다시 잇는다. 증거는 다시 판정하지 않는다 (가져오기가 끝난 뒤 backfill)
function copyVersion(target: Db, bundle: Db, ids: MergeIds, schemaId: number, v: VersionRecord, uploadedBy: number, link: Linker): void {
  const versionId = run(target, `
    INSERT INTO schema_versions (schema_id, version_no, source_format, source_filename, source_sha256, model_hash, note, uploaded_by, uploaded_at)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    schemaId, v.version_no, v.source_format, v.source_filename, v.source_sha256, v.model_hash, v.note, uploadedBy, v.uploaded_at).lastInsertRowid;
  const src = one<{ source_text: string }>(bundle, 'SELECT source_text FROM schema_version_sources WHERE version_id = ?', v.id);
  if (src) run(target, 'INSERT INTO schema_version_sources (version_id, source_text) VALUES (?, ?)', versionId, src.source_text);
  const e = one<EvidenceRecord>(bundle, 'SELECT level, evidence_json, judged_by, judge_rev, stale_reason FROM schema_version_evidence WHERE version_id = ?', v.id);
  if (e) {
    run(target, 'INSERT INTO schema_version_evidence (version_id, level, evidence_json, judged_by, judge_rev, stale_reason) VALUES (?, ?, ?, ?, ?, ?)',
      versionId, e.level, e.evidence_json, e.judged_by, e.judge_rev, e.stale_reason);
  }
  const d = one<DerivationRecord>(bundle, `
    SELECT base_version_id, base_version_no, script, statement_count, default_charset, default_collation FROM schema_version_derivations WHERE version_id = ?`, v.id);
  if (d) {
    run(target, `INSERT INTO schema_version_derivations (version_id, base_version_id, base_version_no, script, statement_count, default_charset, default_collation)
                 VALUES (?, ?, ?, ?, ?, ?, ?)`,
      versionId, targetBaseId(target, bundle, ids, d.base_version_id), d.base_version_no, d.script, d.statement_count, d.default_charset, d.default_collation);
  }
  for (const vo of all<{ object_id: number; revision_id: number }>(bundle, 'SELECT object_id, revision_id FROM version_objects WHERE version_id = ? ORDER BY object_id', v.id)) {
    const { objectId, revisionId } = link(vo.object_id, vo.revision_id);
    run(target, 'INSERT INTO version_objects (version_id, schema_id, object_id, revision_id) VALUES (?, ?, ?, ?)', versionId, schemaId, objectId, revisionId);
  }
}

// 파생의 기준 버전: 파일 기준 버전의 (Schema 이름, version_no) 로 대상 같은 Database 에서 찾는다. 없으면 NULL (기준 버전을 지운 것과 같다)
function targetBaseId(target: Db, bundle: Db, ids: MergeIds, bundleBaseId: number | null): number | null {
  if (bundleBaseId === null) return null;
  const key = one<{ name: string; version_no: number }>(bundle, VERSION_KEY, bundleBaseId, ids.bundleDbId);
  const found = key && one<{ id: number }>(target, FIND_VERSION, ids.targetDbId, key.name, key.version_no);
  return found ? Number(found.id) : null;
}

// 파일 객체·리비전 id → 대상 id (Schema 하나 안에서 메모한다). 객체는 (kind, name), 루틴은 routineNameKey 로 짝짓는다 (ingest 와 같은 규칙).
// 새로 만든 객체는 파일의 리비전 번호·다음 번호를 그대로 쓰고, 기존 객체는 ingest 처럼 대상의 마지막 리비전과 내용이 같을 때만 재사용한다 —
// 예전 리비전과 같다고 되돌려 쓰지 않아야 A→B→A 이력이 원본처럼 리비전 3개로 남는다
function objectLinker(target: Db, bundle: Db, schemaId: number): Linker {
  const routineIds = routineObjectIds(target, schemaId);
  const objects = new Map<number, TargetObject>();
  const revisions = new Map<number, number>();

  const objectOf = (bundleObjectId: number): TargetObject => {
    const known = objects.get(bundleObjectId);
    if (known) return known;
    const o = one<ObjectRecord>(bundle, BUNDLE_OBJECT, bundleObjectId)!; // 파일은 foreign_key_check 를 통과했다
    const key = `${o.kind}:${routineNameKey(o.name)}`; // routineObjectIds 의 키
    const found = isRoutineKind(o.kind) ? routineIds.get(key) : one<{ id: number }>(target, FIND_OBJECT, schemaId, o.kind, o.name)?.id;
    const resolved = found === undefined
      ? { id: run(target, 'INSERT INTO objects (schema_id, kind, name, next_revision_no) VALUES (?, ?, ?, ?)', schemaId, o.kind, o.name, o.next_revision_no).lastInsertRowid, created: true }
      : { id: Number(found), created: false };
    if (resolved.created && isRoutineKind(o.kind)) routineIds.set(key, resolved.id);
    objects.set(bundleObjectId, resolved);
    return resolved;
  };

  const revisionOf = (object: TargetObject, bundleRevisionId: number): number => {
    const known = revisions.get(bundleRevisionId);
    if (known !== undefined) return known;
    const r = one<RevisionRecord>(bundle, 'SELECT revision_no, content_hash, fidelity, parse_error, model_json FROM object_revisions WHERE id = ?', bundleRevisionId)!;
    const last = object.created ? undefined : one<{ id: number; content_hash: string }>(target, LAST_REVISION, object.id);
    const id = last?.content_hash === r.content_hash
      ? Number(last.id)
      : run(target, 'INSERT INTO object_revisions (object_id, revision_no, content_hash, fidelity, parse_error, model_json) VALUES (?, ?, ?, ?, ?, ?)',
          object.id, object.created ? r.revision_no : Number(one<{ n: number }>(target, TAKE_REVISION_NO, object.id)!.n),
          r.content_hash, r.fidelity, r.parse_error, r.model_json).lastInsertRowid;
    revisions.set(bundleRevisionId, id);
    return id;
  };

  return (bundleObjectId, bundleRevisionId) => {
    const object = objectOf(bundleObjectId);
    return { objectId: object.id, revisionId: revisionOf(object, bundleRevisionId) };
  };
}
