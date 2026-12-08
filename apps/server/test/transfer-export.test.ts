import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { createSession } from '../src/auth/session';
import { all, one, openDb, run } from '../src/db/connection';
import { deleteMigration } from '../src/repos/migrations';
import { replaceRenames } from '../src/repos/renames';
import { getVersionMeta, type VersionMeta } from '../src/repos/versions';
import { ingest } from '../src/services/ingest';
import { uploadMigration } from '../src/services/migration-service';
import { exportDatabases } from '../src/services/transfer/export';
import { COPIED_TABLES, EXCLUDED_TABLES, MappingRefSchema, REF_TABLES } from '../src/services/transfer/format';
import { collectMappingRefs } from '../src/services/transfer/refs';
import { dmsFixture, seedUser } from './helpers';

// 내보낸 파일은 임시 파일로 써서 연다. 테스트가 끝나면 닫고 지운다
let opened: { file: DatabaseSync; dir: string }[] = [];
afterEach(() => {
  opened.forEach(({ file, dir }) => {
    file.close();
    rmSync(dir, { recursive: true, force: true });
  });
  opened = [];
});

function openExport(data: Buffer): DatabaseSync {
  const dir = mkdtempSync(join(tmpdir(), 'tdm-export-test-'));
  const path = join(dir, 'out.tdm');
  writeFileSync(path, data);
  const file = new DatabaseSync(path);
  opened = [...opened, { file, dir }];
  return file;
}

// 받는 쪽(openBundle)과 같은 검증 스키마로 읽는다
const refsOf = (file: DatabaseSync) =>
  all<{ payload: string }>(file, 'SELECT payload FROM transfer_refs ORDER BY id').map((r) => MappingRefSchema.parse(JSON.parse(r.payload)));
const count = (db: DatabaseSync, table: string) => one<{ n: number }>(db, `SELECT count(*) AS n FROM ${table}`)!.n;

// Database A·B(As-Is legacy), C(To-Be newapp). 버전은 모두 admin(id 1)이 올렸다. viewer 는 아무것도 올리지 않았고, 두 계정 모두 세션이 있다
async function setup() {
  const db = openDb(':memory:');
  await seedUser(db, 'admin', 'admin');
  const viewer = await seedUser(db, 'viewer', 'viewer');
  createSession(db, 1, 60_000);
  createSession(db, viewer.id, 60_000);
  const put = (databaseName: string, schemaName: string, file: 'as-is.sql' | 'to-be.sql') =>
    getVersionMeta(db, ingest(db, { databaseName, schemaName, filename: file, text: dmsFixture(file), userId: 1 }).versionId);
  const upload = (from: VersionMeta, to: VersionMeta) =>
    uploadMigration(db, { fromSchemaId: from.schemaId, toSchemaId: to.schemaId, filename: 'mapping.json', source: dmsFixture('mapping.json'), userId: 1 }).migration;
  const uid = (name: string) => one<{ uid: string }>(db, 'SELECT uid FROM databases WHERE name = ?', name)!.uid;
  return { db, put, upload, uid, a: put('A', 'legacy', 'as-is.sql'), b: put('B', 'legacy', 'as-is.sql'), c: put('C', 'newapp', 'to-be.sql') };
}

describe('Database 내보내기', () => {
  it('고른 Database 만 담고 application_id·형식 번호를 넣는다', async () => {
    const { db, a, b } = await setup();
    const now = new Date(2026, 11, 8, 9, 30);
    const file = openExport(exportDatabases(db, [a.databaseId, b.databaseId], now).data);
    expect(one<{ application_id: number }>(file, 'PRAGMA application_id')!.application_id).toBe(0x54444d31);
    expect(one(file, 'PRAGMA user_version')).toEqual(one(db, 'PRAGMA user_version'));
    expect(all(file, 'SELECT key, value FROM transfer_meta ORDER BY key')).toEqual([
      { key: 'exportedAt', value: now.toISOString() },
      { key: 'format', value: '1' },
    ]);
    const databases = all<{ name: string; uid: string }>(file, 'SELECT name, uid FROM databases ORDER BY name');
    expect(databases.map((r) => r.name)).toEqual(['A', 'B']);
    expect(databases).toEqual(all(db, "SELECT name, uid FROM databases WHERE name IN ('A', 'B') ORDER BY name"));
    expect(all(file, 'PRAGMA foreign_key_check')).toEqual([]);
  });

  it('세션과 비밀번호 해시를 담지 않는다', async () => {
    const { db, a } = await setup();
    const hashes = all<{ password_hash: string }>(db, 'SELECT password_hash FROM users').map((r) => r.password_hash);
    const { data } = exportDatabases(db, [a.databaseId]);
    const file = openExport(data);
    expect(count(file, 'sessions')).toBe(0);
    expect(all(file, 'SELECT username, password_hash, role FROM users')).toEqual([{ username: 'admin', password_hash: '', role: 'viewer' }]);
    expect(all(file, 'SELECT id FROM users WHERE id NOT IN (SELECT uploaded_by FROM schema_versions)')).toEqual([]);
    // 지운 값이 빈 페이지에도 남지 않는다 (VACUUM). 원본은 바뀌지 않는다
    expect(hashes.filter((h) => data.includes(h))).toEqual([]);
    expect(count(db, 'sessions')).toBe(2);
    expect(all<{ password_hash: string }>(db, 'SELECT password_hash FROM users').map((r) => r.password_hash)).toEqual(hashes);
  });

  it('다른 Database 로 가는 DMS 매핑은 논리 키 ref 로 담는다', async () => {
    const { db, a, c, upload, uid } = await setup();
    const migration = upload(a, c);
    const file = openExport(exportDatabases(db, [c.databaseId]).data);
    expect(refsOf(file)).toEqual([{
      kind: 'migration_pair',
      from: { dbUid: uid('A'), dbName: 'A', schemaName: 'legacy' },
      to: { dbUid: uid('C'), dbName: 'C', schemaName: 'newapp' },
      nextRevision: 2,
      revisions: [{
        revision: 1, filename: 'mapping.json', ruleCount: migration.ruleCount, note: null,
        uploadedBy: 'admin', uploadedAt: migration.uploadedAt, source: dmsFixture('mapping.json'),
      }],
    }]);
    expect(count(file, 'migration_mappings')).toBe(0);
    expect(count(file, 'migration_pairs')).toBe(0);
  });

  it('rename 매핑은 버전 쌍별 rename_set ref 로 담는다', async () => {
    const { db, a, put, uid } = await setup();
    const v2 = put('A', 'legacy', 'to-be.sql');
    replaceRenames(db, a.id, v2.id, [{ kind: 'table', from: 'tb_cust', to: 'customer' }, { kind: 'column', table: 'customer', from: 'cust_nm', to: 'name' }], 1);
    replaceRenames(db, v2.id, a.id, [], 1); // 빈 매핑으로 저장한 쌍
    const file = openExport(exportDatabases(db, [a.databaseId]).data);
    const key = (versionNo: number) => ({ dbUid: uid('A'), dbName: 'A', schemaName: 'legacy', versionNo });
    expect(refsOf(file)).toEqual([
      {
        kind: 'rename_set', base: key(1), target: key(2), mappings: [
          { kind: 'table', tableName: null, oldName: 'tb_cust', newName: 'customer', createdBy: 'admin' },
          { kind: 'column', tableName: 'customer', oldName: 'cust_nm', newName: 'name', createdBy: 'admin' },
        ],
      },
      { kind: 'rename_set', base: key(2), target: key(1), mappings: [] },
    ]);
    expect(count(file, 'rename_mappings')).toBe(0);
    expect(count(file, 'rename_mapping_sets')).toBe(0);
  });

  it('매핑 행만 있는 쌍과 pair·set 행만 있는 쌍을 모두 담는다 (다음 리비전은 pair 행 값, 없으면 max+1)', async () => {
    const { db, a, b, c, put, upload } = await setup();
    upload(a, c);
    deleteMigration(db, upload(a, c).id); // A→C: r1 만 남고 다음 번호는 3
    deleteMigration(db, upload(b, c).id); // B→C: 리비전 없이 pair 행만 남는다
    expect(collectMappingRefs(db, [c.databaseId])).toMatchObject([
      { kind: 'migration_pair', from: { dbName: 'A' }, nextRevision: 3, revisions: [{ revision: 1 }] },
      { kind: 'migration_pair', from: { dbName: 'B' }, nextRevision: 2, revisions: [] },
    ]);
    expect(collectMappingRefs(db, [b.databaseId])).toMatchObject([{ from: { dbName: 'B' }, to: { dbName: 'C' } }]);

    run(db, 'DELETE FROM migration_pairs');
    const v2 = put('A', 'legacy', 'to-be.sql');
    replaceRenames(db, a.id, v2.id, [{ kind: 'table', from: 'tb_cust', to: 'customer' }], 1);
    run(db, 'DELETE FROM rename_mapping_sets');
    expect(collectMappingRefs(db, [a.databaseId])).toMatchObject([
      { kind: 'rename_set', base: { versionNo: 1 }, target: { versionNo: 2 }, mappings: [{ oldName: 'tb_cust' }] },
      { kind: 'migration_pair', from: { dbName: 'A' }, nextRevision: 2, revisions: [{ revision: 1 }] },
    ]);
  });

  it('파일 이름', async () => {
    const { db, a, b } = await setup();
    const now = new Date(2026, 11, 8, 9, 30); // 서버 로컬 시각
    expect(exportDatabases(db, [a.databaseId], now).filename).toBe('A-20261208-0930.tdm');
    expect(exportDatabases(db, [a.databaseId, b.databaseId], now).filename).toBe('tdm-2db-20261208-0930.tdm');
  });

  it('없는 Database id 는 404', async () => {
    const { db, a } = await setup();
    expect(() => exportDatabases(db, [a.databaseId, 9999])).toThrow(expect.objectContaining({ status: 404 }));
    expect(() => exportDatabases(db, [])).toThrow(expect.objectContaining({ status: 400 }));
  });

  it('테이블 분류가 앱 DB 테이블 전체와 같다', () => {
    const app = openDb(':memory:');
    const tables = all<{ name: string }>(app, "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name").map((r) => r.name);
    expect(tables).toEqual([...COPIED_TABLES, ...REF_TABLES, ...EXCLUDED_TABLES].sort());
    app.close();
  });
});
