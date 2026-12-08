import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { all, one, openDb, run } from '../src/db/connection';
import { getVersionMeta } from '../src/repos/versions';
import { ingest } from '../src/services/ingest';
import { uploadMigration } from '../src/services/migration-service';
import { openBundle } from '../src/services/transfer/bundle';
import { exportDatabases } from '../src/services/transfer/export';
import type { MappingRef } from '../src/services/transfer/format';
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
