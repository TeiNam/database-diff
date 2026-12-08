import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { RenameMapping } from '@tdm/core';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { all, one, openDb, type Db } from '../src/db/connection';
import { getTree, updateDatabase } from '../src/repos/catalog';
import { JUDGE_REV } from '../src/repos/evidence';
import { deleteMigration, getMigrationSource, listMigrations } from '../src/repos/migrations';
import { listRenames, replaceRenames } from '../src/repos/renames';
import { createUser } from '../src/repos/users';
import { listVersions, loadVersion } from '../src/repos/versions';
import { ingest } from '../src/services/ingest';
import * as backfill from '../src/services/evidence-backfill';
import { uploadMigration } from '../src/services/migration-service';
import { exportDatabases } from '../src/services/transfer/export';
import { COPIED_TABLES } from '../src/services/transfer/format';
import { importBundle, ImportChoicesSchema, type ImportChoice } from '../src/services/transfer/import';
import { collectMappingRefs } from '../src/services/transfer/refs';
import { deriveVersion, dmsFixture } from './helpers';

const AS_IS = dmsFixture('as-is.sql');
const TO_BE = dmsFixture('to-be.sql');
const MAPPING = dmsFixture('mapping.json');
const OTHER_MAPPING = `${MAPPING}\n`; // 원문(sha256)만 다른 매핑
// 고객 테이블 주석만 바꾼 As-Is — 같은 Schema 에 서로 다른 버전을 만든다
const variant = (n: number) => AS_IS.replace("COMMENT='고객'", `COMMENT='고객 ${n}'`);
const BLOCKED = '가져오지 못했습니다 — 미리보기에서 사유를 확인하세요';

// Database 마다 Schema 가 하나다 (A: legacy, C: newapp). 이름으로 찾는다
const SCHEMA_OF: Record<string, string> = { A: 'legacy', C: 'newapp' };
const dbIdOf = (db: Db, dbName: string) => one<{ id: number }>(db, 'SELECT id FROM databases WHERE name = ?', dbName)!.id;
const uidOf = (db: Db, dbName: string) => one<{ uid: string }>(db, 'SELECT uid FROM databases WHERE name = ?', dbName)!.uid;
const schemaIdOf = (db: Db, dbName: string) => one<{ id: number }>(db, 'SELECT id FROM schemas WHERE database_id = ?', dbIdOf(db, dbName))!.id;
const versionIdOf = (db: Db, dbName: string, versionNo: number) =>
  one<{ id: number }>(db, 'SELECT id FROM schema_versions WHERE schema_id = ? AND version_no = ?', schemaIdOf(db, dbName), versionNo)!.id;
const put = (db: Db, dbName: string, text: string, userId = 1) =>
  ingest(db, { databaseName: dbName, schemaName: SCHEMA_OF[dbName], filename: `${SCHEMA_OF[dbName]}.sql`, text, userId });
const uploadDms = (db: Db, source = MAPPING) =>
  uploadMigration(db, { fromSchemaId: schemaIdOf(db, 'A'), toSchemaId: schemaIdOf(db, 'C'), filename: 'mapping.json', source, userId: 1 });
// A→C DMS 리비전 (번호, 원문)
const dmsOf = (db: Db) => listMigrations(db, schemaIdOf(db, 'A'), schemaIdOf(db, 'C')).map((m) => [m.revision, getMigrationSource(db, m.id).text]);
const created = (schemaName: string, addedVersions: number[]) => ({ schemaName, status: 'created', addedVersions });

// 대상의 모든 행 (아무것도 바뀌지 않았는지 확인)
const dump = (db: Db) => Object.fromEntries(all<{ name: string }>(db, "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
  .map(({ name }) => [name, all(db, `SELECT * FROM ${name} ORDER BY rowid`)]));

// 고른 Database 들의 인스턴스마다 다른 id 를 뺀 모습: 트리·uid, 버전 목록·객체·증거·파생, 매핑
function picture(db: Db, dbNames: string[]) {
  const tree = getTree(db).filter((d) => dbNames.includes(d.name));
  return {
    databases: tree.map(({ id: _id, schemas, ...d }) => ({
      ...d, uid: uidOf(db, d.name), schemas: schemas.map((s) => [s.name, s.latestVersion?.versionNo, s.latestVersion?.uploadedAt]),
    })),
    versions: tree.flatMap((d) => d.schemas).map((s) => listVersions(db, s.id).map(({ id, schemaId: _s, databaseId: _d, ...meta }) => ({
      meta,
      objects: loadVersion(db, id).objects.map(({ objectId: _o, ...o }) => o),
      evidence: one(db, 'SELECT level, evidence_json, judged_by, judge_rev, stale_reason FROM schema_version_evidence WHERE version_id = ?', id),
      derivation: one(db, `SELECT base_version_id IS NOT NULL AS linked, base_version_no, script, statement_count, default_charset, default_collation
                             FROM schema_version_derivations WHERE version_id = ?`, id),
    }))),
    refs: collectMappingRefs(db, tree.map((d) => d.id)),
  };
}

let cleanups: (() => void)[] = [];
afterEach(() => {
  cleanups.forEach((clean) => clean());
  cleanups = [];
  vi.restoreAllMocks();
});

// 원본(내보내는 쪽) A(As-Is legacy v1)·C(To-Be newapp v1), admin 이 올렸다. 대상 계정: root(id 1, 가져온 사람)·admin(id 2)
function setup() {
  const src = openDb(':memory:');
  const tgt = openDb(':memory:');
  createUser(src, { username: 'admin', passwordHash: 'h', role: 'admin' });
  createUser(tgt, { username: 'root', passwordHash: 'h', role: 'admin' });
  createUser(tgt, { username: 'admin', passwordHash: 'h', role: 'admin' });
  put(src, 'A', AS_IS);
  put(src, 'C', TO_BE);
  // 고른 Database 를 임시 .tdm 파일로 내보낸다 (접두어는 라우트의 'tdm-import-' 정리 검사와 겹치지 않게 한다)
  const exported = (...dbNames: string[]) => {
    const dir = mkdtempSync(join(tmpdir(), 'tdm-test-import-'));
    cleanups = [...cleanups, () => rmSync(dir, { recursive: true, force: true })];
    const path = join(dir, 'in.tdm');
    writeFileSync(path, exportDatabases(src, dbNames.map((name) => dbIdOf(src, name))).data);
    return path;
  };
  const importFile = (path: string, choices: Record<string, ImportChoice> = {}) => importBundle(tgt, path, { choices, importerId: 1, dryRun: false });
  const preview = (path: string, choices: Record<string, ImportChoice> = {}) => importBundle(tgt, path, { choices, importerId: 1, dryRun: true });
  return { src, tgt, exported, importFile, preview };
}

describe('Database 가져오기', () => {
  it('왕복: 빈 대상으로 가져오면 버전·객체·매핑·증거·파생·uid 가 같다', () => {
    const ctx = setup();
    updateDatabase(ctx.src, dbIdOf(ctx.src, 'A'), { description: '레거시' });
    put(ctx.src, 'A', TO_BE); // A v2
    deriveVersion(ctx.src, versionIdOf(ctx.src, 'C', 1), 'ALTER TABLE customer ADD COLUMN memo TEXT;'); // C v2 (파생)
    replaceRenames(ctx.src, versionIdOf(ctx.src, 'A', 1), versionIdOf(ctx.src, 'A', 2), [{ kind: 'table', from: 'tb_cust', to: 'customer' }], 1);
    uploadDms(ctx.src);
    expect(ctx.importFile(ctx.exported('A', 'C'))).toEqual({
      databases: [
        { uid: uidOf(ctx.src, 'A'), name: 'A', targetName: null, mode: 'create', status: 'ok', schemas: [created('legacy', [1, 2])] },
        { uid: uidOf(ctx.src, 'C'), name: 'C', targetName: null, mode: 'create', status: 'ok', schemas: [created('newapp', [1, 2])] },
      ],
      dropped: [], warnings: [], addedRefs: 3, applied: true, // rename A v1↔v2, ALTER 가 저장한 빈 rename C v1↔v2, DMS A→C
    });
    expect(picture(ctx.tgt, ['A', 'C'])).toEqual(picture(ctx.src, ['A', 'C']));
    // 표류 방지: 행을 그대로 옮기는 표마다 행 수가 같다. 원본이 모든 표에 행을 가져야 가져오기가 표 하나를 빠뜨렸을 때 실패한다
    const rowCounts = (db: Db) => COPIED_TABLES.map((table) => [table, one<{ n: number }>(db, `SELECT count(*) AS n FROM ${table}`)!.n]);
    expect(rowCounts(ctx.src).filter(([, n]) => n === 0)).toEqual([]);
    expect(rowCounts(ctx.tgt)).toEqual(rowCounts(ctx.src));
  });

  it('이름이 같고 uid 가 다르면 needs-name, 새 이름을 주면 만든다', () => {
    const ctx = setup();
    put(ctx.tgt, 'A', AS_IS); // 대상이 따로 만든 같은 이름의 Database (uid 가 다르다)
    const path = ctx.exported('A');
    const uid = uidOf(ctx.src, 'A');
    const fresh = { uid, name: 'A', targetName: null, mode: 'create', schemas: [created('legacy', [1])] };
    const needsName = { ...fresh, status: 'needs-name', reason: '같은 이름의 다른 Database `A` 가 있습니다 — 새 이름을 입력하세요' };
    const report = { databases: [needsName], dropped: [], warnings: [], addedRefs: 0, applied: false };
    expect(ctx.preview(path)).toEqual(report);
    const before = dump(ctx.tgt);
    expect(() => ctx.importFile(path)).toThrow(expect.objectContaining({ status: 409, message: BLOCKED, details: report }));
    expect(dump(ctx.tgt)).toEqual(before);

    expect(ctx.importFile(path, { [uid]: { mode: 'create', name: 'A-2' } }).databases).toEqual([{ ...fresh, status: 'ok' }]);
    expect(uidOf(ctx.tgt, 'A-2')).toBe(uid);
    expect(uidOf(ctx.tgt, 'A')).not.toBe(uid);
  });

  it('이름이 달라도 uid 가 같으면 이어 붙이고 경고한다', () => {
    const ctx = setup();
    ctx.importFile(ctx.exported('A'));
    updateDatabase(ctx.tgt, dbIdOf(ctx.tgt, 'A'), { name: 'A-ops' });
    put(ctx.src, 'A', TO_BE); // 원본 A v2
    const path = ctx.exported('A');
    const appended = { uid: uidOf(ctx.src, 'A'), name: 'A', targetName: 'A-ops', mode: 'append' };
    expect(ctx.importFile(path)).toEqual({
      databases: [{ ...appended, status: 'ok', schemas: [{ schemaName: 'legacy', status: 'appended', addedVersions: [2] }] }],
      dropped: [], warnings: ['파일의 `A` 를 이 서버의 `A-ops` 에 이어 붙였습니다'], addedRefs: 0, applied: true,
    });
    expect(listVersions(ctx.tgt, schemaIdOf(ctx.tgt, 'A-ops')).map((v) => v.versionNo)).toEqual([2, 1]);
    // 다시 가져오면 이미 최신이다
    expect(ctx.preview(path).databases).toEqual([{ ...appended, status: 'up-to-date', schemas: [{ schemaName: 'legacy', status: 'up-to-date', addedVersions: [] }] }]);
  });

  it('덮어쓰기: 확인 이름이 틀리면 거부, 맞으면 교체', () => {
    const ctx = setup();
    put(ctx.src, 'A', TO_BE); // 원본 A v2
    const path = ctx.exported('A');
    ctx.importFile(path);
    put(ctx.tgt, 'A', variant(3)); // 대상에만 있는 v3
    ingest(ctx.tgt, { databaseName: 'A', schemaName: 'extra', filename: 'extra.sql', text: AS_IS, userId: 1 }); // 대상에만 있는 Schema
    const uid = uidOf(ctx.src, 'A');
    const overwrite = { uid, name: 'A', targetName: 'A', mode: 'overwrite', schemas: [created('legacy', [1, 2])], removed: { schemas: 2, versions: 4 } };
    // 미리보기는 확인 이름 없이도 지워질 수를 보여 준다
    expect(ctx.preview(path, { [uid]: { mode: 'overwrite' } }).databases).toEqual([{ ...overwrite, status: 'ok' }]);
    const before = dump(ctx.tgt);
    expect(() => ctx.importFile(path, { [uid]: { mode: 'overwrite', confirmName: 'a' } })).toThrow(expect.objectContaining({
      status: 409, details: expect.objectContaining({ databases: [{ ...overwrite, status: 'rejected', reason: '확인용 이름이 일치하지 않습니다' }] }),
    }));
    expect(dump(ctx.tgt)).toEqual(before);

    expect(ctx.importFile(path, { [uid]: { mode: 'overwrite', confirmName: 'A' } }).databases).toEqual([{ ...overwrite, status: 'ok' }]);
    expect(all(ctx.tgt, 'SELECT name FROM schemas WHERE database_id = ?', dbIdOf(ctx.tgt, 'A'))).toEqual([{ name: 'legacy' }]);
    expect(picture(ctx.tgt, ['A'])).toEqual(picture(ctx.src, ['A']));
  });

  it('덮어쓰기는 대상 이름을 유지한다', () => {
    const ctx = setup();
    const path = ctx.exported('A');
    ctx.importFile(path);
    updateDatabase(ctx.tgt, dbIdOf(ctx.tgt, 'A'), { name: 'A-ops' });
    const uid = uidOf(ctx.src, 'A');
    expect(ctx.importFile(path, { [uid]: { mode: 'overwrite', confirmName: 'A-ops' } }).databases).toEqual([
      { uid, name: 'A', targetName: 'A-ops', mode: 'overwrite', status: 'ok', schemas: [created('legacy', [1])], removed: { schemas: 1, versions: 1 } },
    ]);
    expect(all(ctx.tgt, 'SELECT uid, name FROM databases')).toEqual([{ uid, name: 'A-ops' }]);
    // 이름을 고르면 그 이름으로 만든다
    ctx.importFile(path, { [uid]: { mode: 'overwrite', confirmName: 'A-ops', name: 'A-new' } });
    expect(all(ctx.tgt, 'SELECT uid, name FROM databases')).toEqual([{ uid, name: 'A-new' }]);
  });

  it('덮어쓰기에서 고른 이름이 겹치면 409 이고 아무것도 바뀌지 않는다', () => {
    const ctx = setup();
    const path = ctx.exported('A');
    ctx.importFile(path);
    put(ctx.tgt, 'C', TO_BE); // 대상의 다른 Database C
    const uid = uidOf(ctx.src, 'A');
    const before = dump(ctx.tgt);
    expect(() => ctx.importFile(path, { [uid]: { mode: 'overwrite', confirmName: 'A', name: 'C' } })).toThrow(expect.objectContaining({
      status: 409,
      message: BLOCKED,
      details: expect.objectContaining({
        databases: [{
          uid, name: 'A', targetName: 'A', mode: 'overwrite', status: 'needs-name', schemas: [created('legacy', [1])], removed: { schemas: 1, versions: 1 },
          reason: '같은 이름의 다른 Database `C` 가 있습니다 — 새 이름을 입력하세요',
        }],
      }),
    }));
    expect(dump(ctx.tgt)).toEqual(before);
  });

  it('덮어쓰기는 다른 Database 에 걸린 DMS 매핑을 보존한다', () => {
    const ctx = setup();
    ctx.importFile(ctx.exported('A', 'C'));
    put(ctx.tgt, 'C', variant(1)); // 대상에만 있는 C v2 — 덮어쓰면 사라진다
    uploadDms(ctx.tgt); // 대상에서만 올린 A→C r1
    const serverRenames: RenameMapping[] = [{ kind: 'table', from: 'tb_cust', to: 'customer' }];
    replaceRenames(ctx.tgt, versionIdOf(ctx.tgt, 'A', 1), versionIdOf(ctx.tgt, 'C', 1), serverRenames, 1);
    replaceRenames(ctx.tgt, versionIdOf(ctx.tgt, 'A', 1), versionIdOf(ctx.tgt, 'C', 2), serverRenames, 1);
    replaceRenames(ctx.src, versionIdOf(ctx.src, 'A', 1), versionIdOf(ctx.src, 'C', 1), [], 1); // 원본은 같은 쌍을 빈 목록으로 저장했다
    const uid = uidOf(ctx.src, 'C');
    expect(ctx.importFile(ctx.exported('C'), { [uid]: { mode: 'overwrite', confirmName: 'C' } })).toEqual({
      databases: [{ uid, name: 'C', targetName: 'C', mode: 'overwrite', status: 'ok', schemas: [created('newapp', [1])], removed: { schemas: 1, versions: 2 } }],
      dropped: ['`A › legacy v1` ↔ `C › newapp v2` rename 매핑'], // 새 내용에 C v2 가 없다
      // 보존한 이 서버의 매핑을 먼저 다시 붙이므로 파일 쪽과 다르면 이 서버의 것이 남는다
      warnings: ['`A › legacy v1` ↔ `C › newapp v1` 의 rename 매핑이 서로 달라 이 서버의 것을 유지했습니다'],
      addedRefs: 2,
      applied: true,
    });
    expect(dmsOf(ctx.tgt)).toEqual([[1, MAPPING]]);
    expect(listRenames(ctx.tgt, versionIdOf(ctx.tgt, 'A', 1), versionIdOf(ctx.tgt, 'C', 1))).toEqual(serverRenames);
  });

  // Ruling 21: rename 매핑처럼 이 서버의 것을 유지하고 경고한다. 갈라진 파일 리비전도, 이 서버가 지운 번호의 파일 리비전도 붙이지 않는다
  it.each([
    ['이 서버 r1·r2, 파일 r1·r2\' (갈라짐)', (ctx: ReturnType<typeof setup>) => { uploadDms(ctx.tgt); uploadDms(ctx.tgt); }, [[2, MAPPING], [1, MAPPING]]],
    ['이 서버가 리비전을 모두 지웠다 (쌍이 다음 번호를 기억한다)', (ctx: ReturnType<typeof setup>) => {
      for (const id of [uploadDms(ctx.tgt).migration.id, uploadDms(ctx.tgt).migration.id]) deleteMigration(ctx.tgt, id);
    }, []],
  ] as const)('덮어쓰기에서 보존한 DMS 매핑과 같은 쌍의 파일 매핑이 맞지 않으면 이 서버의 것을 유지한다: %s', (_label, serverDms, kept) => {
    const ctx = setup();
    ctx.importFile(ctx.exported('A', 'C'));
    serverDms(ctx);
    uploadDms(ctx.src); // 파일 r1
    uploadDms(ctx.src, OTHER_MAPPING); // 파일 r2' (다른 원문)
    const uid = uidOf(ctx.src, 'C');
    expect(ctx.importFile(ctx.exported('C'), { [uid]: { mode: 'overwrite', confirmName: 'C' } })).toEqual({
      databases: [{ uid, name: 'C', targetName: 'C', mode: 'overwrite', status: 'ok', schemas: [created('newapp', [1])], removed: { schemas: 1, versions: 1 } }],
      dropped: [],
      warnings: ['이 서버의 `A › legacy` → `C › newapp` DMS 매핑을 유지했습니다 (파일의 것과 갈라짐)'],
      addedRefs: 1, // 보존한 이 서버의 매핑을 다시 이은 것
      applied: true,
    });
    expect(dmsOf(ctx.tgt)).toEqual(kept);
  });

  it('ref 거부는 그 ref 의 첫 Database 에 붙고, 양쪽을 덮어쓰면 파일의 매핑을 받는다', () => {
    const ctx = setup();
    ctx.importFile(ctx.exported('A', 'C'));
    uploadDms(ctx.tgt); // 대상 r1
    uploadDms(ctx.src, OTHER_MAPPING); // 파일 r1 (다른 원문)
    const path = ctx.exported('A', 'C');
    const diverged = '`A › legacy` → `C › newapp` DMS 매핑 이력이 갈라졌습니다';
    expect(ctx.preview(path).databases.map((d) => [d.name, d.status, d.reason])).toEqual([['A', 'rejected', diverged], ['C', 'up-to-date', undefined]]);
    // 둘 다 덮어쓰면 둘 사이의 이 서버 매핑은 보존하지 않는다 — 보존하면 파일 쪽과 갈라져 덮어쓸 수 없다
    const choices: Record<string, ImportChoice> = {
      [uidOf(ctx.src, 'A')]: { mode: 'overwrite', confirmName: 'A' },
      [uidOf(ctx.src, 'C')]: { mode: 'overwrite', confirmName: 'C' },
    };
    expect(ctx.importFile(path, choices)).toMatchObject({ dropped: [], warnings: [], addedRefs: 1, applied: true });
    expect(dmsOf(ctx.tgt)).toEqual([[1, OTHER_MAPPING]]);
  });

  it('여러 Database 중 하나가 거부되면 아무것도 바뀌지 않는다', () => {
    const ctx = setup();
    ctx.importFile(ctx.exported('A'));
    put(ctx.tgt, 'A', variant(1)); // 대상 A v2
    put(ctx.src, 'A', variant(2)); // 원본 A v2 (다른 원문)
    const path = ctx.exported('A', 'C'); // C 는 새로 만들 수 있다
    const before = dump(ctx.tgt);
    const diverged = '`legacy` 의 v2 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요';
    expect(() => ctx.importFile(path)).toThrow(expect.objectContaining({
      status: 409,
      message: BLOCKED,
      details: {
        databases: [
          { uid: uidOf(ctx.src, 'A'), name: 'A', targetName: 'A', mode: 'append', status: 'rejected', reason: diverged,
            schemas: [{ schemaName: 'legacy', status: 'rejected', addedVersions: [], reason: diverged }] },
          { uid: uidOf(ctx.src, 'C'), name: 'C', targetName: null, mode: 'create', status: 'ok', schemas: [created('newapp', [1])] },
        ],
        dropped: [], warnings: [], addedRefs: 0, applied: false,
      },
    }));
    expect(dump(ctx.tgt)).toEqual(before);
  });

  it('막힌 Database 에 닿는 매핑은 미리보기에 버려질 매핑으로 나오지 않는다', () => {
    const ctx = setup();
    ctx.importFile(ctx.exported('A'));
    uploadDms(ctx.src); // A→C
    put(ctx.tgt, 'C', TO_BE); // 대상이 따로 만든 같은 이름의 C — 파일의 C 는 needs-name
    const needsName = ctx.preview(ctx.exported('C'));
    expect(needsName.databases.map((d) => d.status)).toEqual(['needs-name']);
    expect(needsName).toMatchObject({ dropped: [], warnings: [], addedRefs: 0 });
    // Schema 가 거부된 Database 도 같다: 판정했다면 rename 은 대상의 다른 v2 에 붙고(added) A→C 는 빠졌을 것이다(dropped)
    put(ctx.tgt, 'A', variant(1)); // 대상 A v2
    put(ctx.src, 'A', variant(2)); // 원본 A v2 (갈라짐)
    replaceRenames(ctx.src, versionIdOf(ctx.src, 'A', 1), versionIdOf(ctx.src, 'A', 2), [{ kind: 'table', from: 'tb_cust', to: 'customer' }], 1);
    const rejected = ctx.preview(ctx.exported('A'));
    expect(rejected.databases.map((d) => d.status)).toEqual(['rejected']);
    expect(rejected).toMatchObject({ dropped: [], warnings: [], addedRefs: 0 });
  });

  it('dryRun 은 아무것도 남기지 않는다', () => {
    const ctx = setup();
    ctx.importFile(ctx.exported('A'));
    put(ctx.src, 'A', TO_BE); // 원본 A v2 — 이어 붙일 것
    uploadDms(ctx.src); // C 를 만든 뒤에야 이을 수 있는 매핑
    const path = ctx.exported('A', 'C');
    const before = dump(ctx.tgt);
    const report = ctx.preview(path);
    expect(report).toEqual({
      databases: [
        { uid: uidOf(ctx.src, 'A'), name: 'A', targetName: 'A', mode: 'append', status: 'ok', schemas: [{ schemaName: 'legacy', status: 'appended', addedVersions: [2] }] },
        { uid: uidOf(ctx.src, 'C'), name: 'C', targetName: null, mode: 'create', status: 'ok', schemas: [created('newapp', [1])] },
      ],
      dropped: [], warnings: [], addedRefs: 1, applied: false,
    });
    expect(ctx.preview(path)).toEqual(report);
    // 덮어쓰기 미리보기도 지운 Database 를 되돌린다
    expect(ctx.preview(path, { [uidOf(ctx.src, 'A')]: { mode: 'overwrite' } }).databases[0]).toMatchObject({ status: 'ok', removed: { schemas: 1, versions: 1 } });
    expect(dump(ctx.tgt)).toEqual(before);
  });

  it('append 를 골랐는데 대상에 uid 가 없으면 400', () => {
    const ctx = setup();
    const path = ctx.exported('A');
    const uid = uidOf(ctx.src, 'A');
    const before = dump(ctx.tgt);
    const missing = expect.objectContaining({ status: 400, message: '파일의 `A` 가 이 서버에 없어 이어 붙이거나 덮어쓸 수 없습니다' });
    expect(() => ctx.importFile(path, { [uid]: { mode: 'append' } })).toThrow(missing);
    expect(() => ctx.preview(path, { [uid]: { mode: 'overwrite' } })).toThrow(missing);
    expect(() => ctx.preview(path, { ['0'.repeat(32)]: { mode: 'create' } })).toThrow(expect.objectContaining({ status: 400, message: '파일에 없는 Database 를 골랐습니다' }));
    expect(dump(ctx.tgt)).toEqual(before);
    ctx.importFile(path);
    expect(() => ctx.preview(path, { [uid]: { mode: 'create' } }))
      .toThrow(expect.objectContaining({ status: 400, message: '파일의 `A` 는 이 서버의 `A` 와 같은 Database 라 새로 만들 수 없습니다' }));
  });

  it('업로더는 같은 이름 계정(대소문자 무시), 없으면 가져온 사람', () => {
    const ctx = setup();
    const bob = createUser(ctx.src, { username: 'BOB', passwordHash: 'h', role: 'dba' });
    const carol = createUser(ctx.src, { username: 'carol', passwordHash: 'h', role: 'dba' });
    createUser(ctx.tgt, { username: 'bob', passwordHash: 'h', role: 'viewer' });
    put(ctx.src, 'A', TO_BE, bob.id);
    put(ctx.src, 'A', variant(1), carol.id);
    ctx.importFile(ctx.exported('A'));
    expect(listVersions(ctx.tgt, schemaIdOf(ctx.tgt, 'A')).map((v) => [v.versionNo, v.uploadedBy])).toEqual([[3, 'root'], [2, 'bob'], [1, 'admin']]);
  });

  it('적용한 뒤 옛 규칙으로 판정한 완전성 증거를 다시 판정한다', () => {
    const ctx = setup();
    const path = ctx.exported('A');
    const file = new DatabaseSync(path);
    file.exec('UPDATE schema_version_evidence SET judge_rev = 0'); // 옛 판정 규칙으로 판정한 파일
    file.close();
    const judged = () => all(ctx.tgt, 'SELECT judged_by, judge_rev FROM schema_version_evidence WHERE version_id = ?', versionIdOf(ctx.tgt, 'A', 1));
    ctx.importFile(path);
    expect(judged()).toEqual([{ judged_by: 'backfill', judge_rev: JUDGE_REV }]);
  });

  it('커밋 뒤 완전성 재판정이 실패해도 가져온 것으로 보고하고 경고한다', () => {
    const ctx = setup();
    const path = ctx.exported('A');
    const failing = vi.spyOn(backfill, 'backfillEvidence').mockImplementation(() => {
      throw new Error('disk I/O error');
    });
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    expect(ctx.importFile(path)).toMatchObject({ applied: true, warnings: ['완전성 증거 재판정은 다음 기동 때 다시 합니다'] });
    expect(failing).toHaveBeenCalledTimes(1);
    expect(warn).toHaveBeenCalledTimes(1);
    expect(uidOf(ctx.tgt, 'A')).toBe(uidOf(ctx.src, 'A')); // 가져온 것은 커밋됐다
  });

  it('선택은 uid 키·모드·이름을 검사한다', () => {
    const uid = 'a'.repeat(32);
    expect(ImportChoicesSchema.parse({ [uid]: { mode: 'create', name: ' A-2 ' } })).toEqual({ [uid]: { mode: 'create', name: 'A-2' } });
    expect(ImportChoicesSchema.parse({ [uid]: { mode: 'overwrite', confirmName: 'A' } })).toEqual({ [uid]: { mode: 'overwrite', confirmName: 'A' } });
    for (const bad of [{ ['A'.repeat(32)]: { mode: 'create' } }, { [uid]: { mode: 'replace' } }, { [uid]: { mode: 'create', name: '  ' } }, { [uid]: { mode: 'create', name: 'x'.repeat(129) } }]) {
      expect(ImportChoicesSchema.safeParse(bad).success).toBe(false);
    }
  });
});
