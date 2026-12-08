import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { all, one, openDb, run } from '../src/db/connection';
import { getVersionMeta } from '../src/repos/versions';
import { ingest, sha256 } from '../src/services/ingest';
import { uploadMigration } from '../src/services/migration-service';
import { openBundle } from '../src/services/transfer/bundle';
import { exportDatabases } from '../src/services/transfer/export';
import type { MappingRef } from '../src/services/transfer/format';
import { importBundle } from '../src/services/transfer/import';
import { LONE_SURROGATE_MESSAGE } from '../src/well-formed';
import { dmsFixture, seedUser } from './helpers';

let dirs: string[] = [];
let bundles: { db: DatabaseSync }[] = [];
afterEach(() => {
  bundles.forEach((b) => b.db.close());
  dirs.forEach((d) => rmSync(d, { recursive: true, force: true }));
  bundles = [];
  dirs = [];
});

function tmpFile(data: Buffer | string): string {
  const dir = mkdtempSync(join(tmpdir(), 'tdm-bundle-test-'));
  dirs = [...dirs, dir];
  const path = join(dir, 'in.tdm');
  writeFileSync(path, data);
  return path;
}

// A 의 uid 를 고정한다 — 고쳐 넣은 ref 가 파일 속 Database 에 닿아야 ref 불변식 테스트가 그 불변식만 본다
const A_UID = 'a'.repeat(32);

// Database A(legacy)·C(newapp) 와 둘 사이의 DMS 매핑 하나. A 와 C 를 내보낸 파일을 돌려준다
async function exported() {
  const db = openDb(':memory:');
  await seedUser(db, 'admin', 'admin');
  const put = (databaseName: string, schemaName: string, file: 'as-is.sql' | 'to-be.sql') =>
    getVersionMeta(db, ingest(db, { databaseName, schemaName, filename: file, text: dmsFixture(file), userId: 1 }).versionId);
  const a = put('A', 'legacy', 'as-is.sql');
  const c = put('C', 'newapp', 'to-be.sql');
  run(db, 'UPDATE databases SET uid = ? WHERE id = ?', A_UID, a.databaseId);
  uploadMigration(db, { fromSchemaId: a.schemaId, toSchemaId: c.schemaId, filename: 'mapping.json', source: dmsFixture('mapping.json'), userId: 1 });
  return exportDatabases(db, [a.databaseId, c.databaseId]).data;
}

// 내보낸 파일을 (선택적으로 고쳐서) 임시 파일로 쓰고 경로를 돌려준다
async function tweaked(edit: (file: DatabaseSync) => void): Promise<string> {
  const path = tmpFile(await exported());
  const file = new DatabaseSync(path);
  try {
    edit(file);
  } finally {
    file.close();
  }
  return path;
}

// 표를 DDL 원문의 from 을 to 로 바꿔 다시 만든다: 새 표로 행을 옮기고 이름을 바꾼 뒤, 표와 함께 지워진 이름 있는 인덱스를 다시 만든다
const rebuilt = (table: string, from: string, to: string) => (file: DatabaseSync) => {
  const { sql } = one<{ sql: string }>(file, "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?", table)!;
  if (!sql.includes(from)) throw new Error(`${table} 의 DDL 에 \`${from}\` 이 없습니다`);
  const indexes = all<{ sql: string }>(file, "SELECT sql FROM sqlite_schema WHERE type = 'index' AND tbl_name = ? AND sql IS NOT NULL", table);
  file.exec('PRAGMA foreign_keys = OFF');
  file.exec(sql.replace(from, to).replace(`CREATE TABLE ${table}`, `CREATE TABLE ${table}_new`));
  file.exec(`INSERT INTO ${table}_new SELECT * FROM ${table}; DROP TABLE ${table}; ALTER TABLE ${table}_new RENAME TO ${table}`);
  for (const index of indexes) file.exec(index.sql);
};

const open = (path: string) => {
  const b = openBundle(path);
  bundles = [...bundles, b];
  return b;
};

const pairRef = (): Extract<MappingRef, { kind: 'migration_pair' }> => ({
  kind: 'migration_pair',
  from: { dbUid: A_UID, dbName: 'A', schemaName: 'legacy' },
  to: { dbUid: 'b'.repeat(32), dbName: 'B', schemaName: 'newapp' },
  nextRevision: 2,
  revisions: [{ revision: 1, filename: 'm.json', ruleCount: 1, note: null, uploadedBy: 'admin', uploadedAt: '2026-01-01T00:00:00.000Z', source: '{}' }],
});
const setRef = (ref: unknown) => (file: DatabaseSync) => run(file, 'UPDATE transfer_refs SET payload = ? WHERE id = (SELECT min(id) FROM transfer_refs)', JSON.stringify(ref));
const BAD_REF = '내보내기 파일의 매핑 정보가 올바르지 않습니다';

describe('받은 .tdm 파일 열기', () => {
  it('내보낸 파일을 열고 ref 를 읽는다', async () => {
    const b = open(await tweaked(() => {}));
    expect(b.refs).toHaveLength(1);
    expect(one<{ n: number }>(b.db, 'SELECT count(*) AS n FROM databases')!.n).toBe(2);
  });

  it('application_id 가 다른 SQLite 파일은 거부한다', () => {
    const dir = mkdtempSync(join(tmpdir(), 'tdm-bundle-test-'));
    dirs = [...dirs, dir];
    const path = join(dir, 'app.db');
    openDb(path).close();
    expect(() => openBundle(path)).toThrow('내보내기 파일(.tdm)이 아닙니다');
  });

  it('SQLite 가 아닌 파일은 거부한다', () => {
    expect(() => openBundle(tmpFile('hello'))).toThrow('내보내기 파일(.tdm)이 아닙니다');
  });

  it('없는 경로는 파일을 만들지 않고 거부한다', () => {
    const path = join(tmpdir(), `tdm-missing-${Date.now()}.tdm`);
    expect(() => openBundle(path)).toThrow('내보내기 파일(.tdm)이 아닙니다');
    expect(existsSync(path)).toBe(false);
  });

  it('앱보다 새 버전 파일은 거부한다', async () => {
    const path = await tweaked((f) => f.exec('PRAGMA user_version = 99'));
    expect(() => openBundle(path)).toThrow('앱을 새 버전으로 올리세요');
  });

  it('형식 번호가 다르면 거부한다', async () => {
    const path = await tweaked((f) => run(f, "UPDATE transfer_meta SET value = '2' WHERE key = 'format'"));
    expect(() => openBundle(path)).toThrow('지원하지 않는 내보내기 형식');
  });

  it('ref JSON 이 스키마와 다르면 거부한다', async () => {
    const path = await tweaked((f) => run(f, "UPDATE transfer_refs SET payload = '{\"kind\":\"x\"}'"));
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });

  it('JSON 이 아닌 ref 도 거부한다', async () => {
    const path = await tweaked((f) => run(f, "UPDATE transfer_refs SET payload = 'not json'"));
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });

  // 파일 속 JSON 은 가져온 뒤 core 에 들어간다. \ud800 같은 이스케이프는 JSON 을 읽으면 짝 없는 서로게이트가 된다
  it('모델·근거·ref·매핑 원문 JSON 에 짝 없는 서로게이트가 있으면 거부한다', async () => {
    const model = await tweaked((f) => {
      const r = one<{ id: number; model_json: string }>(f, 'SELECT id, model_json FROM object_revisions LIMIT 1')!;
      const json = r.model_json.replace('"name":"', '"name":"\\ud800');
      expect(json).not.toBe(r.model_json);
      run(f, 'UPDATE object_revisions SET model_json = ?, content_hash = ? WHERE id = ?', json, sha256(json), r.id); // 해시를 맞춰도 거부한다
    });
    expect(() => openBundle(model)).toThrow(LONE_SURROGATE_MESSAGE);
    const evidence = await tweaked((f) => {
      expect(run(f, `UPDATE schema_version_evidence SET evidence_json = '{"x":"\\udc00",' || substr(evidence_json, 2)`).changes).toBeGreaterThan(0);
    });
    expect(() => openBundle(evidence)).toThrow(LONE_SURROGATE_MESSAGE);
    const ref = pairRef();
    const withRevision = (edit: Partial<(typeof ref.revisions)[number]>) => setRef({ ...ref, revisions: [{ ...ref.revisions[0]!, ...edit }] });
    const note = await tweaked(withRevision({ note: 'n\ud800' }));
    expect(() => openBundle(note)).toThrow(LONE_SURROGATE_MESSAGE);
    const source = await tweaked(withRevision({ source: '{"x":"\\ud800"}' }));
    expect(() => openBundle(source)).toThrow(LONE_SURROGATE_MESSAGE);
    // 매핑 원문은 parseDmsMapping 처럼 BOM 을 떼고 읽는다 (BOM 이 붙은 정상 원문은 받는다)
    expect(open(await tweaked(withRevision({ source: '\uFEFF{"x":"😀"}' }))).refs).toHaveLength(1);
  });

  it('Database 식별값 형식이 틀리면 거부한다', async () => {
    const path = await tweaked((f) => run(f, "UPDATE databases SET uid = 'not-a-uid' WHERE name = 'C'"));
    expect(() => openBundle(path)).toThrow('내보내기 파일의 Database 식별값이 올바르지 않습니다');
  });

  it('파일 속 Database 와 무관한 매핑이 있으면 거부한다', async () => {
    const ref = pairRef();
    const path = await tweaked(setRef({ ...ref, from: { ...ref.from, dbUid: 'd'.repeat(32) } })); // to(B) 도 파일에 없다
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });

  it('Database 가 없으면 거부한다', async () => {
    const path = await tweaked((f) => {
      f.exec('PRAGMA foreign_keys = OFF');
      f.exec('DELETE FROM databases');
    });
    expect(() => openBundle(path)).toThrow('Database');
  });

  it('뷰가 있는 파일은 거부한다', async () => {
    const path = await tweaked((f) => f.exec('CREATE VIEW v AS SELECT 1'));
    expect(() => openBundle(path)).toThrow('허용되지 않는 스키마 객체(뷰·트리거·가상 테이블)');
  });

  it('트리거가 있는 파일은 거부한다', async () => {
    const path = await tweaked((f) => f.exec('CREATE TRIGGER t AFTER INSERT ON transfer_meta BEGIN SELECT 1; END'));
    expect(() => openBundle(path)).toThrow('허용되지 않는 스키마 객체(뷰·트리거·가상 테이블)');
  });

  it('표 구조가 다른 파일은 거부한다', async () => {
    const path = await tweaked((f) => f.exec('ALTER TABLE databases ADD COLUMN extra TEXT'));
    expect(() => openBundle(path)).toThrow('내보내기 파일의 표 구조가 이 앱과 다릅니다');
  });

  // 열은 같고 제약만 뺀 표 — 가져오기(merge)가 기대는 UNIQUE·FK 가 없으면 받지 않는다
  it.each([
    ['UNIQUE 를 뺀 databases', 'databases', 'name TEXT NOT NULL UNIQUE', 'name TEXT NOT NULL'],
    ['외래 키를 뺀 schemas', 'schemas', 'database_id INTEGER NOT NULL REFERENCES databases(id) ON DELETE CASCADE', 'database_id INTEGER NOT NULL'],
  ])('%s 로 다시 만든 파일은 거부한다', async (_label, table, from, to) => {
    const path = await tweaked(rebuilt(table, from, to));
    expect(() => openBundle(path)).toThrow(expect.objectContaining({ status: 400, message: '내보내기 파일의 표 구조가 이 앱과 다릅니다' }));
  });

  it('예전 user_version 파일은 마이그레이션해서 받고, uid 가 없던 Database 는 새 uid 를 받는다', async () => {
    // 010 이전 모습: uid 열이 없다. ref 는 uid 로 Database 를 가리키므로 비운다
    const path = await tweaked((f) => f.exec('DELETE FROM transfer_refs; DROP INDEX ux_databases_uid; ALTER TABLE databases DROP COLUMN uid; PRAGMA user_version = 9'));
    const target = openDb(':memory:');
    const importer = await seedUser(target, 'root', 'admin');
    const report = importBundle(target, path, { choices: {}, importerId: importer.id, dryRun: false });
    expect(report.databases.map((d) => [d.name, d.mode, d.status])).toEqual([['A', 'create', 'ok'], ['C', 'create', 'ok']]);
    const uids = all<{ uid: string }>(target, 'SELECT uid FROM databases ORDER BY name').map((d) => d.uid);
    expect(uids).toHaveLength(2);
    expect(uids.every((uid) => /^[0-9a-f]{32}$/.test(uid))).toBe(true);
    expect(uids).not.toContain(A_UID); // 원본 A 의 uid 가 아니라 마이그레이션이 새로 매긴 값이다
    expect(new Set(uids).size).toBe(2);
  });

  it('페이지가 깨진 파일은 무결성 검사로 거부한다', async () => {
    const path = tmpFile(await exported());
    const file = new DatabaseSync(path);
    const pageSize = one<{ page_size: number }>(file, 'PRAGMA page_size')!.page_size;
    const middle = Math.floor(one<{ page_count: number }>(file, 'PRAGMA page_count')!.page_count / 2); // 0부터 센 페이지 — 첫 페이지(머리글)가 아니다
    file.close();
    // 머리글은 그대로 두고 가운데 페이지 하나를 덮어쓴다 — application_id 검사는 통과하고 integrity_check 가 잡는다
    const data = readFileSync(path);
    data.fill(0xff, middle * pageSize, (middle + 1) * pageSize);
    writeFileSync(path, data);
    expect(() => openBundle(path)).toThrow(expect.objectContaining({ status: 400, message: '내보내기 파일이 손상되었습니다' }));
  });

  // 가져오기는 이 해시로 이력을 맞대고 리비전을 재사용하므로 파일이 준 값을 내용과 대조한다
  const TAMPERED = '내보내기 파일의 내용이 해시와 맞지 않습니다 — 손상되었거나 수정된 파일입니다';
  const FAKE_HASH = '0'.repeat(64);

  it('원문 해시가 맞지 않으면 거부한다', async () => {
    const path = await tweaked((f) => run(f, 'UPDATE schema_versions SET source_sha256 = ? WHERE id = (SELECT min(id) FROM schema_versions)', FAKE_HASH));
    expect(() => openBundle(path)).toThrow(TAMPERED);
  });

  it('리비전 해시가 맞지 않으면 거부한다', async () => {
    const path = await tweaked((f) => run(f, 'UPDATE object_revisions SET content_hash = ? WHERE id = (SELECT min(id) FROM object_revisions)', FAKE_HASH));
    expect(() => openBundle(path)).toThrow(TAMPERED);
  });

  it('원문이 없는 버전은 거부한다', async () => {
    const path = await tweaked((f) => f.exec('DELETE FROM schema_version_sources WHERE version_id = (SELECT min(id) FROM schema_versions)'));
    expect(() => openBundle(path)).toThrow(TAMPERED);
  });

  it('일관성이 깨진 파일은 외래 키 검사로 거부한다', async () => {
    const path = await tweaked((f) => {
      f.exec('PRAGMA foreign_keys = OFF');
      f.exec('DELETE FROM databases WHERE id = (SELECT min(id) FROM databases)');
    });
    expect(() => openBundle(path)).toThrow();
    expect(all(new DatabaseSync(path), 'PRAGMA foreign_key_check').length).toBeGreaterThan(0);
  });
});

describe('ref 불변식', () => {
  const versionKey = { dbUid: A_UID, dbName: 'A', schemaName: 'legacy', versionNo: 1 };

  it('rename_set 의 base 와 target 이 같은 버전이면 거부한다', async () => {
    const path = await tweaked(setRef({ kind: 'rename_set', base: versionKey, target: { ...versionKey, dbName: 'renamed' }, mappings: [] }));
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });

  const tableRename = { kind: 'table', tableName: null, oldName: 'tb_cust', newName: 'customer', createdBy: 'admin' } as const;
  const renameSet = (mappings: unknown[]) => ({ kind: 'rename_set', base: versionKey, target: { ...versionKey, versionNo: 2 }, mappings });

  it('rename_set 안에 같은 매핑이 두 번 있으면 거부한다', async () => {
    // ux_renames 처럼 (kind, tableName, oldName) 으로 본다 — newName 만 달라도 같은 매핑이다
    const path = await tweaked(setRef(renameSet([tableRename, { ...tableRename, newName: 'client' }])));
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });

  it('서로 다른 매핑 두 개인 rename_set 은 받는다', async () => {
    const ref = renameSet([tableRename, { kind: 'column', tableName: 'customer', oldName: 'cust_nm', newName: 'name', createdBy: 'admin' }]);
    expect(open(await tweaked(setRef(ref))).refs).toEqual([ref]);
  });

  it('migration_pair 의 from 과 to 가 같은 스키마면 거부한다', async () => {
    const ref = pairRef();
    const path = await tweaked(setRef({ ...ref, to: ref.from }));
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });

  it('migration_pair 의 revision 번호가 겹치면 거부한다', async () => {
    const ref = pairRef();
    const path = await tweaked(setRef({ ...ref, revisions: [ref.revisions[0], ref.revisions[0]], nextRevision: 3 }));
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });

  it('nextRevision 이 revision 번호보다 크지 않으면 거부한다', async () => {
    const ref = pairRef();
    const path = await tweaked(setRef({ ...ref, nextRevision: 1 }));
    expect(() => openBundle(path)).toThrow(BAD_REF);
  });
});
