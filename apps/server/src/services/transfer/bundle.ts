// 받은 .tdm 파일을 연다. 파일은 신뢰할 수 없는 입력이므로 열 때 형식·버전·일관성·ref 를 모두 검증한다
import { existsSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { all, latestMigrationVersion, migrate, one, type Db } from '../../db/connection';
import { AppError } from '../../errors';
import { hasLoneSurrogate, LONE_SURROGATE_MESSAGE } from '../../well-formed';
import { sha256 } from '../ingest';
import { DatabaseUidSchema, MappingRefSchema, refDbUids, TRANSFER_APP_ID, TRANSFER_FORMAT, type MappingRef } from './format';

export interface Bundle { db: Db; refs: MappingRef[] }

const NOT_TDM = '내보내기 파일(.tdm)이 아닙니다';
const TAMPERED = '내보내기 파일의 내용이 해시와 맞지 않습니다 — 손상되었거나 수정된 파일입니다';
const BAD_REFS = '내보내기 파일의 매핑 정보가 올바르지 않습니다';
const bad = (message: string) => new AppError(400, message);
// 원문·모델이 클 수 있어 한 행씩 읽는다
const rows = <T>(db: Db, sql: string) => db.prepare(sql).iterate() as unknown as Iterable<T>;

// 호출자가 bundle.db.close() 한다. 실패하면 여기서 닫고 AppError(400) 를 던진다
export function openBundle(path: string): Bundle {
  // DatabaseSync 는 없는 경로를 새 파일로 만들어 버리므로 먼저 확인한다
  if (!existsSync(path)) throw bad(NOT_TDM);
  let db: Db | undefined;
  try {
    db = new DatabaseSync(path);
    return { db, refs: verify(db) };
  } catch (e) {
    db?.close();
    throw e instanceof AppError ? e : bad(`${NOT_TDM} (${e instanceof Error ? e.message : String(e)})`);
  }
}

function verify(db: Db): MappingRef[] {
  // trusted_schema=OFF 는 스키마 객체(뷰·트리거·생성 열 등) 안에서 안전하지 않은 함수·가상 테이블을 못 쓰게 할 뿐이다. 뷰·트리거 자체는 아래에서 따로 거부한다
  db.exec('PRAGMA trusted_schema = OFF');
  // Node 에 따라 없을 수 있다 (feature-detect)
  (db as { enableDefensive?: (on: boolean) => void }).enableDefensive?.(true);

  if (one<{ application_id: number }>(db, 'PRAGMA application_id')?.application_id !== TRANSFER_APP_ID) throw bad(NOT_TDM);
  if (one<{ integrity_check: string }>(db, 'PRAGMA integrity_check')?.integrity_check !== 'ok') throw bad('내보내기 파일이 손상되었습니다');

  const forbidden = one<{ n: number }>(db, "SELECT count(*) AS n FROM sqlite_schema WHERE type IN ('view', 'trigger') OR sql LIKE 'CREATE VIRTUAL TABLE%'")!.n;
  if (forbidden > 0) throw bad('내보내기 파일에 허용되지 않는 스키마 객체(뷰·트리거·가상 테이블)가 있습니다');

  const version = one<{ user_version: number }>(db, 'PRAGMA user_version')?.user_version ?? 0;
  if (version > latestMigrationVersion()) throw bad('이 파일은 더 새 버전의 앱에서 내보냈습니다 — 앱을 새 버전으로 올리세요');

  // 형식 번호는 스키마 버전과 무관하므로 모르는 형식은 마이그레이션 전에 거른다
  const format = one<{ value: string }>(db, "SELECT value FROM transfer_meta WHERE key = 'format'")?.value;
  if (format !== String(TRANSFER_FORMAT)) throw bad(`지원하지 않는 내보내기 형식입니다 (${format ?? '없음'})`);

  db.exec('PRAGMA foreign_keys = ON');
  migrate(db);
  if (!sameStructure(db)) throw bad('내보내기 파일의 표 구조가 이 앱과 다릅니다'); // 옛 버전 파일은 앱 스키마로 올린다 (backfillEvidence 는 대상에 붙인 뒤 가져오기에서)
  verifyHashes(db);

  // uid 는 가져올 때 대상과 짝짓는 키라 이 앱이 만드는 형식만 받는다
  const uids = all<{ uid: string }>(db, 'SELECT uid FROM databases').map((d) => d.uid);
  if (uids.length === 0) throw bad('내보내기 파일에 Database 가 없습니다');
  if (!uids.every((uid) => DatabaseUidSchema.safeParse(uid).success)) throw bad('내보내기 파일의 Database 식별값이 올바르지 않습니다');
  if (all(db, 'PRAGMA foreign_key_check').length > 0) throw bad('내보내기 파일의 데이터 관계가 올바르지 않습니다');

  const refs = all<{ payload: string }>(db, 'SELECT payload FROM transfer_refs ORDER BY id').map(({ payload }) => {
    try {
      return MappingRefSchema.parse(JSON.parse(payload));
    } catch {
      throw bad(BAD_REFS);
    }
  });
  // 내보내기는 고른 Database 에 걸린 매핑만 담는다 — 파일 속 Database 와 닿지 않는 ref 는 받지 않는다
  const inFile = new Set(uids);
  if (!refs.every((ref) => refDbUids(ref).some((uid) => inFile.has(uid)))) throw bad(BAD_REFS);
  verifyWellFormed(db, refs);
  return refs;
}

// 가져오기는 원문 해시로 이력을 맞대고 리비전 해시로 리비전을 재사용하므로, 파일이 준 해시를 내용으로 다시 계산해 대조한다 (model_hash 는 보지 않는다).
// 원문이 없는 버전도 대조할 수 없어 거부한다
function verifyHashes(db: Db): void {
  for (const v of rows<{ source_sha256: string; source_text: unknown }>(db, 'SELECT v.source_sha256, s.source_text FROM schema_versions v LEFT JOIN schema_version_sources s ON s.version_id = v.id')) {
    if (typeof v.source_text !== 'string' || sha256(v.source_text) !== v.source_sha256) throw bad(TAMPERED);
  }
  for (const r of rows<{ content_hash: string; model_json: string }>(db, 'SELECT content_hash, model_json FROM object_revisions')) {
    if (sha256(r.model_json) !== r.content_hash) throw bad(TAMPERED);
  }
}

// 가져온 모델·근거·매핑 원문은 뒤에 JSON 으로 읽혀 core 에 들어간다. 그 JSON 이 짝 없는 서로게이트(\ud800 같은 이스케이프)를 담고 있으면 받지 않는다.
// JSON 이 아닌 값은 SyntaxError 로 끝나 openBundle 이 '내보내기 파일이 아닙니다'로 거부한다. 매핑 원문은 parseDmsMapping 처럼 앞의 BOM 을 떼고 읽는다
function verifyWellFormed(db: Db, refs: MappingRef[]): void {
  const isLone = (json: string) => hasLoneSurrogate(JSON.parse(json));
  const dmsSources = refs.flatMap((ref) => (ref.kind === 'migration_pair' ? ref.revisions.map((r) => r.source.replace(/^\uFEFF/, '')) : []));
  if (hasLoneSurrogate(refs) || dmsSources.some(isLone)) throw bad(LONE_SURROGATE_MESSAGE);
  for (const sql of ['SELECT model_json AS json FROM object_revisions', 'SELECT evidence_json AS json FROM schema_version_evidence']) {
    for (const { json } of rows<{ json: string }>(db, sql)) if (isLone(json)) throw bad(LONE_SURROGATE_MESSAGE);
  }
}

const FILE_ONLY = new Set(['transfer_meta', 'transfer_refs']);

// 표·인덱스 이름과 표마다 열(이름·타입·NOT NULL·PK)·인덱스(자동 인덱스 포함: UNIQUE·출처·부분 여부, 키 열·순서·콜레이션)·외래 키를 비교한다.
// 가져오기(merge)는 UNIQUE·FK 를 믿고 쓰므로 제약을 뺀 파일도 거른다. SQLite 빌드마다 다른 DDL 원문은 비교하지 않고 PRAGMA 가 정규화한 값만 본다.
// 이름은 파일에서 온 값이라 SQL 에 끼우지 않고 pragma 함수에 바인딩한다
function structureOf(db: Db): unknown {
  const objects = all<{ type: string; name: string }>(db, "SELECT type, name FROM sqlite_schema WHERE type IN ('table', 'index') AND name NOT LIKE 'sqlite_%' ORDER BY type, name").filter((o) => !FILE_ONLY.has(o.name));
  const tables = objects
    .filter((o) => o.type === 'table')
    .map(({ name: table }) => ({
      table,
      cols: all(db, 'SELECT name, type, "notnull", pk FROM pragma_table_xinfo(?)', table),
      indexes: all<{ name: string }>(db, 'SELECT name, "unique", origin, partial FROM pragma_index_list(?) ORDER BY name', table)
        .map((index) => ({ ...index, keys: all(db, 'SELECT seqno, cid, name, "desc", coll, "key" FROM pragma_index_xinfo(?) ORDER BY seqno', index.name) })),
      foreignKeys: all(db, 'SELECT id, seq, "table", "from", "to", on_update, on_delete, "match" FROM pragma_foreign_key_list(?) ORDER BY id, seq', table),
    }));
  return { objects, tables };
}

function sameStructure(db: Db): boolean {
  const ref = new DatabaseSync(':memory:');
  try {
    migrate(ref);
    return JSON.stringify(structureOf(ref)) === JSON.stringify(structureOf(db));
  } finally {
    ref.close();
  }
}
