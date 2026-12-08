import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { all, one, openDb, run, tx, type Db } from '../src/db/connection';
import { createDatabase } from '../src/repos/catalog';
import { loadDerivation } from '../src/repos/derivations';
import { objectHistory } from '../src/repos/objects';
import { createUser } from '../src/repos/users';
import { deleteVersion, getSource, listVersions, loadVersion } from '../src/repos/versions';
import { applyAlter } from '../src/services/alter';
import { ingest } from '../src/services/ingest';
import { openBundle } from '../src/services/transfer/bundle';
import { exportDatabases } from '../src/services/transfer/export';
import { checkDatabase, mergeDatabase } from '../src/services/transfer/merge';

// td-export 0.1.52 출력 (테이블 2·뷰 2·함수 tax·프로시저 mark_paid). 세율만 바꿔 버전마다 다른 원문을 만든다 — tax 만 바뀐다
const SHOP = readFileSync(fileURLToPath(new URL('../../../packages/core/test/fixtures/td-export-0152/shop.sql', import.meta.url)), 'utf8');
const shop = (rate: string, fn = 'tax') => SHOP.replace('RETURN a * 0.1;', `RETURN a * ${rate};`).replace('FUNCTION `tax`', `FUNCTION \`${fn}\``);

// 받은 파일(임시 파일)은 테스트가 끝나면 닫고 지운다
let cleanups: (() => void)[] = [];
afterEach(() => {
  cleanups.forEach((clean) => clean());
  cleanups = [];
});

// 원본(내보내는 쪽)의 Database app 과, 같은 uid 의 Database 행만 미리 만든 대상(Task 6 이 만드는 행).
// 대상에는 다른 Database 를 먼저 올려 두어 id 가 원본과 어긋나게 한다. 대상 계정: root(id 1, 가져온 사람)·admin(id 2)
function setup() {
  const src = openDb(':memory:');
  const tgt = openDb(':memory:');
  createUser(src, { username: 'admin', passwordHash: 'h', role: 'admin' });
  createUser(tgt, { username: 'root', passwordHash: 'h', role: 'admin' });
  createUser(tgt, { username: 'admin', passwordHash: 'h', role: 'admin' });
  ingest(tgt, { databaseName: 'other', schemaName: 'misc', filename: 'misc.sql', text: shop('0.9'), userId: 1 });
  const app = createDatabase(src, { name: 'app' });
  const uid = one<{ uid: string }>(src, 'SELECT uid FROM databases WHERE id = ?', app.id)!.uid;
  const ids = { bundleDbId: app.id, targetDbId: run(tgt, 'INSERT INTO databases (uid, name, created_at) VALUES (?, ?, ?)', uid, 'app', app.createdAt).lastInsertRowid };

  const put = (text: string, schemaName = 'shop', userId = 1) => ingest(src, { databaseName: 'app', schemaName, filename: `${schemaName}.sql`, text, userId });
  const exported = (): Db => {
    const dir = mkdtempSync(join(tmpdir(), 'tdm-merge-test-'));
    const path = join(dir, 'in.tdm');
    writeFileSync(path, exportDatabases(src, [app.id]).data);
    const bundle = openBundle(path);
    cleanups = [...cleanups, () => {
      bundle.db.close();
      rmSync(dir, { recursive: true, force: true });
    }];
    return bundle.db;
  };
  // 같은 이름 계정이 없으면 가져온 사람(root) — Task 6 의 userIdFor 를 흉내 낸다
  const byName = (username: string) => one<{ id: number }>(tgt, 'SELECT id FROM users WHERE username = ?', username)?.id ?? 1;
  const merge = (bundle: Db, userIdFor = byName) => tx(tgt, () => mergeDatabase(tgt, bundle, ids, userIdFor));
  const check = (bundle: Db) => checkDatabase(tgt, bundle, ids);
  return { src, tgt, put, exported, byName, merge, check };
}

const schemaIdOf = (db: Db, schemaName = 'shop') =>
  one<{ id: number }>(db, "SELECT s.id FROM schemas s JOIN databases d ON d.id = s.database_id WHERE d.name = 'app' AND s.name = ?", schemaName)!.id;
const versionIdOf = (db: Db, versionNo: number, schemaName = 'shop') =>
  one<{ id: number }>(db, 'SELECT id FROM schema_versions WHERE schema_id = ? AND version_no = ?', schemaIdOf(db, schemaName), versionNo)!.id;

// 인스턴스마다 다른 id 를 뺀 Schema 이력: 목록 메타·원문·해시·모델·객체 리비전 번호·증거 행
function history(db: Db, schemaName = 'shop') {
  return listVersions(db, schemaIdOf(db, schemaName)).map(({ id, schemaId: _s, databaseId: _d, ...meta }) => {
    const detail = loadVersion(db, id);
    return {
      meta,
      hashes: one(db, 'SELECT source_sha256, model_hash FROM schema_versions WHERE id = ?', id),
      source: getSource(db, id).text,
      model: detail.model,
      objects: detail.objects.map(({ objectId: _o, ...o }) => o),
      evidence: one(db, 'SELECT level, evidence_json, judged_by, judge_rev, stale_reason FROM schema_version_evidence WHERE version_id = ?', id),
    };
  });
}

// 다음 번호 카운터 (Schema 의 버전 번호, 객체의 리비전 번호)
const counters = (db: Db, schemaName = 'shop') => ({
  versions: one(db, 'SELECT next_version_no FROM schemas WHERE id = ?', schemaIdOf(db, schemaName)),
  objects: all(db, 'SELECT kind, name, next_revision_no FROM objects WHERE schema_id = ? ORDER BY kind, name', schemaIdOf(db, schemaName)),
});

// 대상의 모든 이력 행 (아무것도 쓰지 않았는지 확인)
const TABLES = ['schemas', 'schema_versions', 'schema_version_sources', 'schema_version_evidence', 'schema_version_derivations', 'objects', 'object_revisions', 'version_objects'];
const snapshot = (db: Db) => Object.fromEntries(TABLES.map((t) => [t, all(db, `SELECT * FROM ${t} ORDER BY rowid`)]));

// 버전의 객체 이름 → 대상 리비전 id
const revisionIdsOf = (db: Db, versionNo: number) => Object.fromEntries(all<{ name: string; revision_id: number }>(db,
  'SELECT o.name, vo.revision_id FROM version_objects vo JOIN objects o ON o.id = vo.object_id WHERE vo.version_id = ?', versionIdOf(db, versionNo))
  .map((r) => [r.name, r.revision_id]));

describe('Database 병합', () => {
  it('빈 대상에 Schema 를 통째로 만든다', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.put(shop('0.2'));
    expect(ctx.merge(ctx.exported())).toEqual([{ schemaName: 'shop', status: 'created', addedVersions: [1, 2] }]);
    expect(history(ctx.tgt)).toEqual(history(ctx.src));
    expect(counters(ctx.tgt)).toEqual(counters(ctx.src));
  });

  it('앞부분이 같으면 새 버전만 붙인다', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.put(shop('0.2'));
    ctx.merge(ctx.exported());
    const v2 = revisionIdsOf(ctx.tgt, 2);
    ctx.put(shop('0.3'));
    ctx.put(shop('0.4'));
    const bundle = ctx.exported();
    const appended = [{ schemaName: 'shop', status: 'appended', addedVersions: [3, 4] }];
    expect(ctx.check(bundle)).toEqual(appended);
    expect(ctx.merge(bundle)).toEqual(appended);
    expect(history(ctx.tgt)).toEqual(history(ctx.src));
    expect(counters(ctx.tgt)).toEqual(counters(ctx.src));
    // 바뀌지 않은 객체(tax 밖)는 대상 v2 의 리비전 id 를 그대로 쓴다
    const { tax: tax2, ...unchanged } = v2;
    const { tax: tax4, ...kept } = revisionIdsOf(ctx.tgt, 4);
    expect(kept).toEqual(unchanged);
    expect(tax4).not.toBe(tax2);
  });

  it('같으면 up-to-date', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.put(shop('0.2'));
    const bundle = ctx.exported();
    ctx.merge(bundle);
    const before = snapshot(ctx.tgt);
    expect(ctx.merge(bundle)).toEqual([{ schemaName: 'shop', status: 'up-to-date', addedVersions: [] }]);
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  it('파일이 대상보다 뒤처졌으면 up-to-date 이고 아무것도 쓰지 않는다', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.put(shop('0.2'));
    const old = ctx.exported();
    ctx.merge(old);
    ingest(ctx.tgt, { databaseName: 'app', schemaName: 'shop', filename: 'shop.sql', text: shop('0.3'), userId: 1 }); // 대상에만 올린 v3
    const before = snapshot(ctx.tgt);
    expect(ctx.merge(old)).toEqual([{ schemaName: 'shop', status: 'up-to-date', addedVersions: [] }]);
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  it('파일 Schema 에 버전이 없으면 대상이 있어도 up-to-date', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.merge(ctx.exported());
    deleteVersion(ctx.src, versionIdOf(ctx.src, 1)); // 원본은 하나뿐인 버전을 지워 빈 Schema 가 됐다
    const before = snapshot(ctx.tgt);
    expect(ctx.merge(ctx.exported())).toEqual([{ schemaName: 'shop', status: 'up-to-date', addedVersions: [] }]);
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  it('같은 번호에 다른 해시면 갈라짐으로 거부한다', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.merge(ctx.exported());
    ingest(ctx.tgt, { databaseName: 'app', schemaName: 'shop', filename: 'shop.sql', text: shop('0.2'), userId: 1 }); // 대상 v2
    ctx.put(shop('0.3')); // 원본 v2 (다른 원문)
    const before = snapshot(ctx.tgt);
    expect(ctx.merge(ctx.exported())).toEqual([
      { schemaName: 'shop', status: 'rejected', addedVersions: [], reason: '`shop` 의 v2 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요' },
    ]);
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  it('대상에만 있는 버전이 있으면 거부하고 아무것도 쓰지 않는다', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.put(shop('0.2'));
    ctx.merge(ctx.exported());
    ingest(ctx.tgt, { databaseName: 'app', schemaName: 'shop', filename: 'shop.sql', text: shop('0.5'), userId: 1 }); // 대상 v3
    deleteVersion(ctx.src, ctx.put(shop('0.3')).versionId); // 원본은 v3 을 지우고 v4 를 올렸다
    ctx.put(shop('0.4'));
    ctx.put(shop('0.1'), 'extra'); // 같은 파일의 다른 Schema 도 쓰지 않는다
    const before = snapshot(ctx.tgt);
    expect(ctx.merge(ctx.exported())).toEqual([
      { schemaName: 'extra', status: 'created', addedVersions: [1] },
      { schemaName: 'shop', status: 'rejected', addedVersions: [], reason: '`shop` 의 v3 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요' },
    ]);
    expect(snapshot(ctx.tgt)).toEqual(before);
  });

  describe('대상에서 버전을 지웠으면 거부한다', () => {
    // 원본 v1~v3 을 대상에 만든 뒤 대상에서 versionNo 를 지우고 같은 파일을 다시 붙인다
    function mergeAfterTargetDeletes(versionNo: number) {
      const ctx = setup();
      ['0.1', '0.2', '0.3'].forEach((rate) => ctx.put(shop(rate)));
      const bundle = ctx.exported();
      ctx.merge(bundle);
      deleteVersion(ctx.tgt, versionIdOf(ctx.tgt, versionNo));
      const before = snapshot(ctx.tgt);
      const report = ctx.merge(bundle);
      expect(snapshot(ctx.tgt)).toEqual(before);
      return report;
    }

    it('맨 뒤 버전: 지운 번호를 되살리지 않는다', () => {
      expect(mergeAfterTargetDeletes(3)).toEqual([
        { schemaName: 'shop', status: 'rejected', addedVersions: [], reason: '`shop` 에서 지운 버전 v3 을 되살리지 않습니다 — 덮어쓰기로 가져오세요' },
      ]);
    });

    it('중간 버전: 처음 어긋난 번호부터 갈라졌다', () => {
      expect(mergeAfterTargetDeletes(2)).toEqual([
        { schemaName: 'shop', status: 'rejected', addedVersions: [], reason: '`shop` 의 v2 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요' },
      ]);
    });
  });

  it('루틴은 대소문자만 다른 이름을 같은 객체로 붙인다', () => {
    const ctx = setup();
    // 두 인스턴스가 같은 v2 원문을 따로 올렸다. 대상은 지운 v1 에서 GetUser 로 처음 적어 객체 이름이 GetUser, 원본은 v2 에서 처음 생겨 getuser 다
    const t1 = ingest(ctx.tgt, { databaseName: 'app', schemaName: 'shop', filename: 'shop.sql', text: shop('0.1', 'GetUser'), userId: 1 });
    ingest(ctx.tgt, { databaseName: 'app', schemaName: 'shop', filename: 'shop.sql', text: shop('0.2', 'getuser'), userId: 2 });
    deleteVersion(ctx.tgt, t1.versionId);
    deleteVersion(ctx.src, ctx.put(shop('0.1')).versionId);
    ctx.put(shop('0.2', 'getuser'));
    ctx.put(shop('0.3', 'getuser'));
    expect(ctx.merge(ctx.exported())).toEqual([{ schemaName: 'shop', status: 'appended', addedVersions: [3] }]);
    const functions = all<{ id: number; name: string }>(ctx.tgt, "SELECT id, name FROM objects WHERE schema_id = ? AND kind = 'function'", schemaIdOf(ctx.tgt));
    expect(functions.map((f) => f.name)).toEqual(['GetUser']);
    expect(objectHistory(ctx.tgt, functions[0].id).revisions.map((r) => [r.revisionNo, r.firstVersion.versionNo])).toEqual([[2, 2], [3, 3]]);
    expect(loadVersion(ctx.tgt, versionIdOf(ctx.tgt, 3)).model.routines.find((r) => r.kind === 'function')?.name).toBe('getuser');
  });

  it('A→B→A 이력의 리비전을 원본처럼 보존한다', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.merge(ctx.exported());
    ctx.put(shop('0.2'));
    ctx.put(shop('0.1'));
    expect(ctx.merge(ctx.exported())).toEqual([{ schemaName: 'shop', status: 'appended', addedVersions: [2, 3] }]);
    const taxRevisions = (db: Db) => {
      const tax = one<{ id: number }>(db, "SELECT id FROM objects WHERE schema_id = ? AND name = 'tax'", schemaIdOf(db))!;
      return objectHistory(db, tax.id).revisions.map((r) => [r.revisionNo, r.firstVersion.versionNo]);
    };
    expect(taxRevisions(ctx.tgt)).toEqual([[1, 1], [2, 2], [3, 3]]);
    expect(taxRevisions(ctx.tgt)).toEqual(taxRevisions(ctx.src));
    expect(history(ctx.tgt)).toEqual(history(ctx.src));
  });

  it('파일의 다음 번호가 들어 있는 번호보다 작아도 대상 번호가 겹치지 않는다', () => {
    const ctx = setup();
    ctx.put(shop('0.1'));
    ctx.put(shop('0.2'));
    const bundle = ctx.exported();
    run(bundle, 'UPDATE schemas SET next_version_no = 1');
    run(bundle, 'UPDATE objects SET next_revision_no = 1');
    ctx.merge(bundle);
    expect(counters(ctx.tgt)).toEqual(counters(ctx.src));
    const next = ingest(ctx.tgt, { databaseName: 'app', schemaName: 'shop', filename: 'shop.sql', text: shop('0.3'), userId: 1 });
    expect(next).toMatchObject({ status: 'ok', versionNo: 3 });
  });

  it('업로더는 같은 이름 계정, 없으면 가져온 사람', () => {
    const ctx = setup();
    const bob = createUser(ctx.src, { username: 'bob', passwordHash: 'h', role: 'dba' });
    ctx.put(shop('0.1'));
    ctx.put(shop('0.2'), 'shop', bob.id);
    const userIdFor = vi.fn(ctx.byName);
    ctx.merge(ctx.exported(), userIdFor);
    expect(userIdFor.mock.calls).toEqual([['admin'], ['bob']]);
    expect(listVersions(ctx.tgt, schemaIdOf(ctx.tgt)).map((v) => [v.versionNo, v.uploadedBy])).toEqual([[2, 'root'], [1, 'admin']]);
  });

  describe('파생 버전', () => {
    // ALTER 적용으로 원본에 파생 버전을 만든다 (미리보기가 돌려준 기준 지문으로 저장)
    const alter = (db: Db, baseId: number, script: string) => {
      const preview = applyAlter(db, { baseId, script, dryRun: true, userId: 1 });
      if (preview.status !== 'preview') throw new Error('미리보기가 아닙니다');
      const saved = applyAlter(db, { baseId, script, expectedBase: preview.base, userId: 1 });
      if (saved.status !== 'ok') throw new Error('새 버전을 만들지 않았습니다');
      return saved;
    };

    it('파생 버전의 기준 버전을 다시 잇는다', () => {
      const ctx = setup();
      const v1 = ctx.put(shop('0.1'));
      const v2 = alter(ctx.src, v1.versionId, 'ALTER TABLE orders ADD COLUMN memo TEXT;');
      ctx.merge(ctx.exported());
      const target = versionIdOf(ctx.tgt, 1);
      expect(target).not.toBe(v1.versionId); // 대상 id 가 원본과 다를 때만 재매핑을 확인할 수 있다
      expect(loadDerivation(ctx.tgt, versionIdOf(ctx.tgt, 2))).toEqual({ ...loadDerivation(ctx.src, v2.versionId), baseVersionId: target });
      expect(history(ctx.tgt)).toEqual(history(ctx.src));
    });

    it('기준 버전이 파일에 없으면 NULL 로 둔다', () => {
      const ctx = setup();
      const v1 = ctx.put(shop('0.1'));
      const v2 = alter(ctx.src, v1.versionId, 'ALTER TABLE orders ADD COLUMN memo TEXT;');
      deleteVersion(ctx.src, v1.versionId);
      ctx.merge(ctx.exported());
      expect(loadDerivation(ctx.tgt, versionIdOf(ctx.tgt, 2))).toEqual({ ...loadDerivation(ctx.src, v2.versionId), baseVersionId: null });
    });
  });
});
