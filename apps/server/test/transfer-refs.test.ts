import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { RenameMapping } from '@tdm/core';
import { describe, expect, it } from 'vitest';
import { all, one, openDb, run, tx, type Db } from '../src/db/connection';
import { deleteMigration, getMigrationSource, listMigrations } from '../src/repos/migrations';
import { listRenames, replaceRenames } from '../src/repos/renames';
import { createUser } from '../src/repos/users';
import { ingest } from '../src/services/ingest';
import { uploadMigration } from '../src/services/migration-service';
import { openBundle } from '../src/services/transfer/bundle';
import { exportDatabases } from '../src/services/transfer/export';
import { REF_TABLES, type MappingRef } from '../src/services/transfer/format';
import { mergeDatabase } from '../src/services/transfer/merge';
import { applyMappingRefs, collectMappingRefs } from '../src/services/transfer/refs';
import { dmsFixture } from './helpers';

const MAPPING = dmsFixture('mapping.json');
const OTHER_MAPPING = `${MAPPING}\n`; // 원문(sha256)만 다른 매핑
const NOTHING = { added: 0, dropped: [], warnings: [], rejections: [] };

// Database 마다 Schema 가 하나다 (A: legacy, B·C: newapp). 이름으로 찾는다
const dbIdOf = (db: Db, dbName: string) => one<{ id: number }>(db, 'SELECT id FROM databases WHERE name = ?', dbName)!.id;
const schemaIdOf = (db: Db, dbName: string) => one<{ id: number }>(db, 'SELECT id FROM schemas WHERE database_id = ?', dbIdOf(db, dbName))!.id;
const versionIdOf = (db: Db, dbName: string, versionNo: number) =>
  one<{ id: number }>(db, 'SELECT id FROM schema_versions WHERE schema_id = ? AND version_no = ?', schemaIdOf(db, dbName), versionNo)!.id;
const upload = (db: Db, from: string, to: string, source = MAPPING) =>
  uploadMigration(db, { fromSchemaId: schemaIdOf(db, from), toSchemaId: schemaIdOf(db, to), filename: 'mapping.json', source, userId: 1 }).migration;
// 고른 Database 에 걸린 매핑을 논리 키로 본다 — 인스턴스마다 다른 id 없이 원본과 대상을 비교한다
const refsOf = (db: Db, ...dbNames: string[]) => collectMappingRefs(db, dbNames.map((name) => dbIdOf(db, name)));
// 대상의 매핑 표 전체 (아무것도 쓰지 않았는지 확인)
const snapshot = (db: Db) => Object.fromEntries(REF_TABLES.map((t) => [t, all(db, `SELECT * FROM ${t} ORDER BY rowid`)]));

// 원본 Database A(As-Is legacy)·B·C(To-Be newapp), 모두 admin 이 올렸다. 대상 계정: root(id 1, 가져온 사람)·admin(id 2).
// 대상에는 같은 Schema 이름을 가진 다른 Database 를 먼저 올려 id 가 원본과 어긋나고, uid 를 보지 않으면 엉뚱한 Schema 에 붙게 한다
function setup() {
  const src = openDb(':memory:');
  const tgt = openDb(':memory:');
  createUser(src, { username: 'admin', passwordHash: 'h', role: 'admin' });
  createUser(tgt, { username: 'root', passwordHash: 'h', role: 'admin' });
  createUser(tgt, { username: 'admin', passwordHash: 'h', role: 'admin' });
  ingest(tgt, { databaseName: 'other', schemaName: 'newapp', filename: 'to-be.sql', text: dmsFixture('to-be.sql'), userId: 1 });
  const put = (databaseName: string, schemaName: string, file: 'as-is.sql' | 'to-be.sql') =>
    ingest(src, { databaseName, schemaName, filename: file, text: dmsFixture(file), userId: 1 });
  put('A', 'legacy', 'as-is.sql');
  put('B', 'newapp', 'to-be.sql');
  put('C', 'newapp', 'to-be.sql');
  // 같은 이름 계정이 없으면 가져온 사람(root) — Task 6 의 userIdFor 를 흉내 낸다
  const byName = (username: string) => one<{ id: number }>(tgt, 'SELECT id FROM users WHERE username = ?', username)?.id ?? 1;

  // Task 6 을 흉내 낸다: 고른 Database 를 내보내 대상의 같은 uid Database 에 이어 붙이고(없으면 만든다) 파일의 ref 를 돌려준다
  const transfer = (...dbNames: string[]): MappingRef[] => {
    const dir = mkdtempSync(join(tmpdir(), 'tdm-refs-test-'));
    try {
      const path = join(dir, 'in.tdm');
      writeFileSync(path, exportDatabases(src, dbNames.map((name) => dbIdOf(src, name))).data);
      const bundle = openBundle(path);
      try {
        for (const d of all<{ id: number; uid: string; name: string; created_at: string }>(bundle.db, 'SELECT id, uid, name, created_at FROM databases ORDER BY id')) {
          const targetDbId = one<{ id: number }>(tgt, 'SELECT id FROM databases WHERE uid = ?', d.uid)?.id
            ?? run(tgt, 'INSERT INTO databases (uid, name, created_at) VALUES (?, ?, ?)', d.uid, d.name, d.created_at).lastInsertRowid;
          const reports = tx(tgt, () => mergeDatabase(tgt, bundle.db, { bundleDbId: d.id, targetDbId }, byName));
          if (reports.some((r) => r.status === 'rejected')) throw new Error(`병합 거부: ${JSON.stringify(reports)}`);
        }
        return bundle.refs;
      } finally {
        bundle.db.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };
  // 호출자(Task 6)처럼 트랜잭션 안에서 적용한다 — applyMappingRefs 가 트랜잭션을 열면 중첩 BEGIN 으로 실패한다
  const apply = (refs: readonly MappingRef[]) => tx(tgt, () => applyMappingRefs(tgt, refs, byName));
  return { src, tgt, transfer, apply };
}

describe('매핑 ref 적용', () => {
  it('같은 파일 안 Database 끼리의 DMS 매핑이 이어진다', () => {
    const ctx = setup();
    upload(ctx.src, 'A', 'B');
    expect(ctx.apply(ctx.transfer('A', 'B'))).toEqual({ ...NOTHING, added: 1 });
    const revisions = listMigrations(ctx.tgt, schemaIdOf(ctx.tgt, 'A'), schemaIdOf(ctx.tgt, 'B'));
    expect(revisions).toHaveLength(1);
    expect(getMigrationSource(ctx.tgt, revisions[0].id).text).toBe(MAPPING);
    // 리비전 번호·올린 사람·시각·다음 번호까지 원본과 같다
    expect(refsOf(ctx.tgt, 'A', 'B')).toEqual(refsOf(ctx.src, 'A', 'B'));
  });

  it('대상 리비전 뒤의 새 리비전만 붙인다', () => {
    const ctx = setup();
    upload(ctx.src, 'A', 'B');
    ctx.apply(ctx.transfer('A', 'B'));
    upload(ctx.src, 'A', 'B', OTHER_MAPPING);
    expect(ctx.apply(ctx.transfer('A', 'B'))).toEqual({ ...NOTHING, added: 1 });
    expect(refsOf(ctx.tgt, 'A', 'B')).toEqual(refsOf(ctx.src, 'A', 'B'));
  });

  it('하나만 가져와도 대상에 상대가 있으면 다시 잇는다', () => {
    const ctx = setup();
    ctx.apply(ctx.transfer('A'));
    upload(ctx.src, 'A', 'C');
    expect(ctx.apply(ctx.transfer('C'))).toEqual({ ...NOTHING, added: 1 });
    expect(refsOf(ctx.tgt, 'A', 'C')).toEqual(refsOf(ctx.src, 'A', 'C'));
  });

  it('상대가 없으면 매핑만 빠진다', () => {
    const ctx = setup();
    upload(ctx.src, 'A', 'C');
    replaceRenames(ctx.src, versionIdOf(ctx.src, 'A', 1), versionIdOf(ctx.src, 'C', 1), [{ kind: 'table', from: 'tb_cust', to: 'customer' }], 1);
    expect(ctx.apply(ctx.transfer('C'))).toEqual({
      ...NOTHING,
      dropped: ['`A › legacy v1` ↔ `C › newapp v1` rename 매핑', '`A › legacy` → `C › newapp` DMS 매핑'],
    });
    expect(versionIdOf(ctx.tgt, 'C', 1)).toBeTypeOf('number'); // Database 는 가져왔다
    expect(Object.values(snapshot(ctx.tgt)).flat()).toEqual([]);
  });

  it('rename 매핑: 대상에 set 이 없을 때만 받는다', () => {
    const ctx = setup();
    ingest(ctx.src, { databaseName: 'A', schemaName: 'legacy', filename: 'to-be.sql', text: dmsFixture('to-be.sql'), userId: 1 }); // A v2
    ctx.apply(ctx.transfer('A')); // 대상에 v1·v2 가 생겼고 그 쌍의 set 은 없다
    const renames: RenameMapping[] = [{ kind: 'table', from: 'tb_cust', to: 'customer' }, { kind: 'column', table: 'customer', from: 'cust_nm', to: 'name' }];
    replaceRenames(ctx.src, versionIdOf(ctx.src, 'A', 1), versionIdOf(ctx.src, 'A', 2), renames, 1);
    const refs = ctx.transfer('A');
    expect(ctx.apply(refs)).toEqual({ ...NOTHING, added: 1 });
    expect(refsOf(ctx.tgt, 'A')).toEqual(refsOf(ctx.src, 'A'));

    const [v1, v2] = [versionIdOf(ctx.tgt, 'A', 1), versionIdOf(ctx.tgt, 'A', 2)];
    replaceRenames(ctx.tgt, v1, v2, renames.toReversed(), 1); // 순서·만든 사람(root)만 다르면 같은 매핑이다
    expect(ctx.apply(refs)).toEqual(NOTHING);
    replaceRenames(ctx.tgt, v1, v2, [], 1); // 대상은 빈 목록으로 저장했다
    expect(ctx.apply(refs)).toEqual({ ...NOTHING, warnings: ['`A › legacy v1` ↔ `A › legacy v2` 의 rename 매핑이 서로 달라 이 서버의 것을 유지했습니다'] });
    expect(listRenames(ctx.tgt, v1, v2)).toEqual([]);
  });

  it('DMS 이력이 갈라지면 거부한다', () => {
    const ctx = setup();
    ctx.apply(ctx.transfer('A', 'C'));
    upload(ctx.tgt, 'A', 'C', MAPPING); // 대상 r1 (원문 X)
    upload(ctx.src, 'A', 'C', OTHER_MAPPING); // 파일 r1 (원문 Y)
    const before = snapshot(ctx.tgt);
    expect(ctx.apply(ctx.transfer('A', 'C'))).toEqual({ ...NOTHING, rejections: ['`A › legacy` → `C › newapp` DMS 매핑 이력이 갈라졌습니다'] });
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  it('DMS 리비전도 지운 번호를 되살리지 않는다', () => {
    const ctx = setup();
    upload(ctx.src, 'A', 'C');
    upload(ctx.src, 'A', 'C', OTHER_MAPPING);
    const refs = ctx.transfer('A', 'C');
    ctx.apply(refs);
    const [r2] = listMigrations(ctx.tgt, schemaIdOf(ctx.tgt, 'A'), schemaIdOf(ctx.tgt, 'C')); // 최신이 먼저 온다
    deleteMigration(ctx.tgt, r2.id);
    const before = snapshot(ctx.tgt);
    const rejected = { ...NOTHING, rejections: ['`A › legacy` → `C › newapp` DMS 매핑에서 지운 리비전 r2 을 되살리지 않습니다'] };
    expect(ctx.apply(refs)).toEqual(rejected);
    // 파일의 리비전 배열 순서가 바뀌어도 같은 판정이다
    expect(ctx.apply(refs.map((r) => (r.kind === 'migration_pair' ? { ...r, revisions: r.revisions.toReversed() } : r)))).toEqual(rejected);
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  it('DMS 파일이 뒤처졌으면 아무것도 붙이지 않고 거부하지 않는다', () => {
    const ctx = setup();
    upload(ctx.src, 'A', 'C');
    const old = ctx.transfer('A', 'C');
    expect(ctx.apply(old)).toEqual({ ...NOTHING, added: 1 });
    expect(ctx.apply(old)).toEqual(NOTHING); // 같은 파일
    upload(ctx.tgt, 'A', 'C', OTHER_MAPPING); // 대상에만 올린 r2
    const before = snapshot(ctx.tgt);
    expect(ctx.apply(old)).toEqual(NOTHING);
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  it('리비전을 모두 지운 쌍도 다음 번호를 옮긴다', () => {
    const ctx = setup();
    deleteMigration(ctx.src, upload(ctx.src, 'A', 'C').id); // 원본에는 pair 행(다음 번호 2)만 남는다
    expect(ctx.apply(ctx.transfer('A', 'C'))).toEqual({ ...NOTHING, added: 1 });
    expect(refsOf(ctx.tgt, 'A', 'C')).toEqual(refsOf(ctx.src, 'A', 'C'));
    expect(upload(ctx.tgt, 'A', 'C').revision).toBe(2);
  });
});
