import { readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { describe, expect, it, vi } from 'vitest';
import { one } from '../src/db/connection';
import { AppCache } from '../src/services/cache';
import { ingest } from '../src/services/ingest';
import { uploadMigration } from '../src/services/migration-service';
import { CSRF, dmsFixture, loggedInApp, multipart } from './helpers';

// 파일 한도 검사 테스트가 한도를 낮출 수 있게 한다 (다른 테스트에는 원래 값)
vi.mock('../src/limits', async (orig) => {
  const actual = await orig<typeof import('../src/limits')>();
  return { ...actual, get MAX_TRANSFER_BYTES() { return (globalThis as { __tdmMaxTransfer?: number }).__tdmMaxTransfer ?? actual.MAX_TRANSFER_BYTES; } };
});

const AS_IS = dmsFixture('as-is.sql');
const TO_BE = dmsFixture('to-be.sql');
const BLOCKED = '가져오지 못했습니다 — 미리보기에서 사유를 확인하세요';
const importTmp = () => readdirSync(tmpdir()).filter((n) => n.startsWith('tdm-import-')).length;

type Ctx = Awaited<ReturnType<typeof loggedInApp>>;
const put = (db: Ctx['db'], dbName: string, schema: string, text: string) =>
  ingest(db, { databaseName: dbName, schemaName: schema, filename: `${schema}.sql`, text, userId: 1 });
const idOf = (db: Ctx['db'], name: string) => one<{ id: number }>(db, 'SELECT id FROM databases WHERE name = ?', name)!.id;

// 원본 앱: '고객/A:1' 과 C 를 올리고 DMS 매핑으로 잇는다
async function source() {
  const ctx = await loggedInApp();
  put(ctx.db, '고객/A:1', 'legacy', AS_IS);
  put(ctx.db, 'C', 'newapp', TO_BE);
  const sid = (n: string) => one<{ id: number }>(ctx.db, 'SELECT id FROM schemas WHERE database_id = ?', idOf(ctx.db, n))!.id;
  uploadMigration(ctx.db, { fromSchemaId: sid('고객/A:1'), toSchemaId: sid('C'), filename: 'mapping.json', source: dmsFixture('mapping.json'), userId: 1 });
  return ctx;
}
const exportBytes = async (ctx: Ctx, ids: string) => {
  const res = await ctx.app.inject({ method: 'GET', url: `/api/databases/export?ids=${ids}`, headers: ctx.admin });
  return { res, body: res.rawPayload };
};
const upload = (ctx: Ctx, url: string, headers: Record<string, string>, content: Buffer, fields: Record<string, string> = {}) => {
  const mp = multipart(fields, [{ filename: '../evil.tdm', content }]);
  return ctx.app.inject({ method: 'POST', url, headers: { ...headers, ...mp.headers }, payload: mp.payload });
};

describe('Database 내보내기·가져오기 API', () => {
  it('export → import 왕복 (HTTP), 한글·특수문자 이름은 RFC 5987 로 내려간다', async () => {
    const src = await source();
    const { res, body } = await exportBytes(src, `${idOf(src.db, '고객/A:1')},${idOf(src.db, 'C')}`);
    expect(res.statusCode).toBe(200);
    expect(res.headers['content-type']).toBe('application/octet-stream');
    expect(res.headers['content-disposition']).toMatch(/^attachment; filename="[^"]*"; filename\*=UTF-8''/);

    const tgt = await loggedInApp();
    const preview = await upload(tgt, '/api/databases/import/preview', tgt.dba, body);
    expect(preview.statusCode).toBe(200);
    expect(preview.json().databases[0].mode).toBe('create');
    expect(preview.json().applied).toBe(false);
    expect((await tgt.app.inject({ method: 'GET', url: '/api/tree', headers: tgt.viewer })).json()).toEqual([]);

    const done = await upload(tgt, '/api/databases/import', tgt.admin, body);
    expect(done.statusCode).toBe(200);
    expect(done.json().applied).toBe(true);
    const tree = (await tgt.app.inject({ method: 'GET', url: '/api/tree', headers: tgt.viewer })).json();
    expect(tree.map((d: { name: string }) => d.name).sort()).toEqual(['C', '고객/A:1']);
  });

  it('ids 가 비었거나 숫자가 아니거나 100개를 넘으면 400', async () => {
    const ctx = await loggedInApp();
    const tooMany = Array.from({ length: 101 }, (_, i) => i + 1).join(',');
    for (const ids of ['', 'a', '1,,2', '0', '-1', '1.5', tooMany]) {
      const res = await ctx.app.inject({ method: 'GET', url: `/api/databases/export?ids=${ids}`, headers: ctx.admin });
      expect(res.statusCode, `ids=${ids}`).toBe(400);
    }
    expect((await ctx.app.inject({ method: 'GET', url: '/api/databases/export', headers: ctx.admin })).statusCode).toBe(400);
    expect((await ctx.app.inject({ method: 'GET', url: '/api/databases/export?ids=999', headers: ctx.admin })).statusCode).toBe(404);
  });

  it('익명은 401, viewer 는 403 (네 경로 모두), CSRF 헤더가 없으면 403, dba·admin 은 성공', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const ctx = await loggedInApp();
    const routes = [
      ['GET', '/api/databases/export?ids=1'], ['GET', '/api/databases/links'],
      ['POST', '/api/databases/import/preview'], ['POST', '/api/databases/import'],
    ] as const;
    for (const [method, url] of routes) {
      const mp = multipart({}, [{ filename: 'a.tdm', content: body }]);
      const send = (headers: Record<string, string>) => ctx.app.inject({ method, url, headers: { ...headers, ...(method === 'POST' ? mp.headers : {}) }, payload: method === 'POST' ? mp.payload : undefined });
      expect((await send(CSRF)).statusCode, `anon ${url}`).toBe(401);
      expect((await send(ctx.viewer)).statusCode, `viewer ${url}`).toBe(403);
      if (method === 'POST') expect((await send({ cookie: ctx.admin.cookie })).statusCode, `no csrf ${url}`).toBe(403);
    }
    expect((await ctx.app.inject({ method: 'GET', url: '/api/databases/links', headers: ctx.dba })).statusCode).toBe(200);
    expect((await upload(ctx, '/api/databases/import/preview', ctx.dba, body)).statusCode).toBe(200);
    expect((await upload(ctx, '/api/databases/import', ctx.admin, body)).statusCode).toBe(200);
  });

  it('choices 가 파일 뒤에 와도 동작하고, 파일이 없거나 choices 가 깨지면 400', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    const uid = one<{ uid: string }>(src.db, "SELECT uid FROM databases WHERE name = 'C'")!.uid;
    put(tgt.db, 'C', 'other', AS_IS); // 이름이 겹쳐 새 이름이 필요하다
    const choices = JSON.stringify({ [uid]: { mode: 'create', name: '새이름' } });
    expect((await upload(tgt, '/api/databases/import/preview', tgt.admin, body)).json().databases[0].status).toBe('needs-name');
    const res = await upload(tgt, '/api/databases/import/preview', tgt.admin, body, { choices });
    expect(res.json().databases[0]).toMatchObject({ status: 'ok' });

    const none = multipart({ choices: '{}' }, []);
    const noFile = await tgt.app.inject({ method: 'POST', url: '/api/databases/import', headers: { ...tgt.admin, ...none.headers }, payload: none.payload });
    expect(noFile.statusCode).toBe(400);
    expect(noFile.json().error).toBe('가져올 파일(.tdm)을 올리세요');

    const bad = await upload(tgt, '/api/databases/import', tgt.admin, body, { choices: '{not json' });
    expect(bad.statusCode).toBe(400);
    expect(bad.json().error).toBe('선택 정보가 올바른 JSON 이 아닙니다');
  });

  it('한도를 넘은 파일은 413 이고 아무것도 가져오지 않는다', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    (globalThis as { __tdmMaxTransfer?: number }).__tdmMaxTransfer = 1024;
    try {
      const res = await upload(tgt, '/api/databases/import', tgt.admin, body);
      expect(res.statusCode).toBe(413);
      expect(res.json().error).toBe('파일이 너무 큽니다');
    } finally {
      delete (globalThis as { __tdmMaxTransfer?: number }).__tdmMaxTransfer;
    }
    expect((await tgt.app.inject({ method: 'GET', url: '/api/tree', headers: tgt.viewer })).json()).toEqual([]);
  });

  it('거부(409)는 report 를 details 로 돌려주고, 실패해도 임시 디렉터리를 지운다', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    // 가져올 Database 의 이름이 이미 다른 uid 로 있으면 create 가 거부된다
    put(tgt.db, 'C', 'other', AS_IS);
    const before = importTmp();
    const res = await upload(tgt, '/api/databases/import', tgt.admin, body);
    expect(res.statusCode).toBe(409);
    expect(res.json().error).toBe(BLOCKED);
    expect(res.json().details).toMatchObject({ applied: false, databases: [{ status: 'needs-name' }] });
    expect((await upload(tgt, '/api/databases/import', tgt.admin, Buffer.from('not a sqlite file'))).statusCode).toBeGreaterThanOrEqual(400);
    expect(importTmp()).toBe(before);
  });

  it('가져오면 diff 캐시를 비우고, 미리보기는 비우지 않는다', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    const clear = vi.spyOn(AppCache.prototype, 'clear');
    await upload(tgt, '/api/databases/import/preview', tgt.admin, body);
    expect(clear).not.toHaveBeenCalled();
    await upload(tgt, '/api/databases/import', tgt.admin, body);
    expect(clear).toHaveBeenCalledTimes(1);
    clear.mockRestore();
  });

  it('links 는 Database 를 넘는 매핑 쌍을 a < b 로 돌려준다', async () => {
    const ctx = await source();
    const res = await ctx.app.inject({ method: 'GET', url: '/api/databases/links', headers: ctx.admin });
    const [a, b] = [idOf(ctx.db, '고객/A:1'), idOf(ctx.db, 'C')].sort((x, y) => x - y);
    expect(res.json()).toEqual([[a, b]]);
  });
});
