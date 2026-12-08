import { existsSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { one } from '../src/db/connection';
import { AppCache } from '../src/services/cache';
import { ingest } from '../src/services/ingest';
import { uploadMigration } from '../src/services/migration-service';
import { exportDatabases } from '../src/services/transfer/export';
import { CSRF, dmsFixture, loggedInApp, multipart } from './helpers';

// 파일 한도 검사 테스트가 한도를 낮출 수 있게 한다 (다른 테스트에는 원래 값)
vi.mock('../src/limits', async (orig) => {
  const actual = await orig<typeof import('../src/limits')>();
  return { ...actual, get MAX_TRANSFER_BYTES() { return (globalThis as { __tdmMaxTransfer?: number }).__tdmMaxTransfer ?? actual.MAX_TRANSFER_BYTES; } };
});

// 업로드가 쓴 파일 경로를 기록한다 (busboy 가 파일명의 경로 부분을 이미 걷어내므로, 파일명을 쓰는 회귀는 경로로 잡는다)
const written: string[] = [];
vi.mock('node:fs', async (orig) => {
  const actual = await orig<typeof import('node:fs')>();
  return { ...actual, createWriteStream: ((path: string, ...rest: never[]) => { written.push(String(path)); return actual.createWriteStream(path, ...rest); }) as typeof actual.createWriteStream };
});

const AS_IS = dmsFixture('as-is.sql');
const TO_BE = dmsFixture('to-be.sql');
const PASS = 'Passw0rd!x';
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
  const res = await ctx.app.inject({ method: 'POST', url: '/api/databases/export', headers: { ...ctx.admin, ...CSRF }, payload: { ids: ids.split(',').map(Number), passphrase: PASS } });
  return { res, body: res.rawPayload };
};
const upload = (ctx: Ctx, url: string, headers: Record<string, string>, content: Buffer, fields: Record<string, string> = { passphrase: PASS }) => {
  const mp = multipart(fields, [{ filename: '../evil.tdm', content }]);
  return ctx.app.inject({ method: 'POST', url, headers: { ...headers, ...mp.headers }, payload: mp.payload });
};

// 파일 part 를 먼저, 필드를 나중에 쓰는 multipart 본문 (헬퍼는 필드를 먼저 쓴다)
function fileFirst(fields: Record<string, string>, content: Buffer, filenames = ['a.tdm']) {
  const boundary = `----tdm${Math.random().toString(16).slice(2)}`;
  const chunks = filenames.flatMap((filename) => [Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="files"; filename="${filename}"\r\nContent-Type: application/octet-stream\r\n\r\n`), content, Buffer.from('\r\n')]);
  for (const [name, value] of Object.entries(fields)) chunks.push(Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`));
  chunks.push(Buffer.from(`--${boundary}--\r\n`));
  return { payload: Buffer.concat(chunks), headers: { 'content-type': `multipart/form-data; boundary=${boundary}` } };
}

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
    const tooMany = Array.from({ length: 101 }, (_, i) => i + 1);
    const post = (payload: unknown) => ctx.app.inject({ method: 'POST', url: '/api/databases/export', headers: { ...ctx.admin, ...CSRF }, payload: payload as object });
    for (const ids of [[], ['a'], [0], [-1], [1.5], tooMany, '1,2', undefined]) {
      expect((await post({ ids, passphrase: PASS })).statusCode, `ids=${JSON.stringify(ids)}`).toBe(400);
    }
    expect((await post({ passphrase: PASS })).statusCode).toBe(400);
    expect((await post({ ids: [999], passphrase: PASS })).statusCode).toBe(404);
  });

  it('익명은 401, viewer 는 403 (네 경로 모두), CSRF 헤더가 없으면 403, dba·admin 은 성공', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const ctx = await loggedInApp();
    const routes = [
      ['POST', '/api/databases/export'], ['GET', '/api/databases/links'],
      ['POST', '/api/databases/import/preview'], ['POST', '/api/databases/import'],
    ] as const;
    for (const [method, url] of routes) {
      const mp = multipart({ passphrase: PASS }, [{ filename: 'a.tdm', content: body }]);
      const isExport = url.endsWith('/export');
      const send = (headers: Record<string, string>) => isExport
        ? ctx.app.inject({ method, url, headers, payload: { ids: [1], passphrase: PASS } })
        : ctx.app.inject({ method, url, headers: { ...headers, ...(method === 'POST' ? mp.headers : {}) }, payload: method === 'POST' ? mp.payload : undefined });
      expect((await send(CSRF)).statusCode, `anon ${url}`).toBe(401);
      expect((await send(ctx.viewer)).statusCode, `viewer ${url}`).toBe(403);
      if (method === 'POST') expect((await send({ cookie: ctx.admin.cookie })).statusCode, `no csrf ${url}`).toBe(403);
    }
    expect((await ctx.app.inject({ method: 'GET', url: '/api/databases/links', headers: ctx.dba })).statusCode).toBe(200);
    expect((await upload(ctx, '/api/databases/import/preview', ctx.dba, body)).statusCode).toBe(200);
    expect((await upload(ctx, '/api/databases/import', ctx.admin, body)).statusCode).toBe(200);
  });

  it('choices 가 파일 앞·뒤 어느 쪽에 와도 동작하고, 파일이 없거나 choices 가 깨지면 400', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    const uid = one<{ uid: string }>(src.db, "SELECT uid FROM databases WHERE name = 'C'")!.uid;
    put(tgt.db, 'C', 'other', AS_IS); // 이름이 겹쳐 새 이름이 필요하다
    const choices = JSON.stringify({ [uid]: { mode: 'create', name: '새이름' } });
    expect((await upload(tgt, '/api/databases/import/preview', tgt.admin, body)).json().databases[0].status).toBe('needs-name');
    const res = await upload(tgt, '/api/databases/import/preview', tgt.admin, body, { choices, passphrase: PASS });
    expect(res.json().databases[0]).toMatchObject({ status: 'ok' });

    // 파일 뒤에 온 choices 도 반영된다
    const after = fileFirst({ choices, passphrase: PASS }, body);
    const afterRes = await tgt.app.inject({ method: 'POST', url: '/api/databases/import/preview', headers: { ...tgt.admin, ...after.headers }, payload: after.payload });
    expect(afterRes.json().databases[0].status).toBe('ok');

    const none = multipart({ choices: '{}', passphrase: PASS }, []);
    const noFile = await tgt.app.inject({ method: 'POST', url: '/api/databases/import', headers: { ...tgt.admin, ...none.headers }, payload: none.payload });
    expect(noFile.statusCode).toBe(400);
    expect(noFile.json().error).toBe('가져올 파일(.tdm)을 올리세요');

    const bad = await upload(tgt, '/api/databases/import', tgt.admin, body, { choices: '{not json', passphrase: PASS });
    expect(bad.statusCode).toBe(400);
    expect(bad.json().error).toBe('선택 정보가 올바른 JSON 이 아닙니다');
  });

  it('파일 part 가 둘이면 400', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    const two = fileFirst({ passphrase: PASS }, body, ['a.tdm', 'b.tdm']);
    const res = await tgt.app.inject({ method: 'POST', url: '/api/databases/import', headers: { ...tgt.admin, ...two.headers }, payload: two.payload });
    expect(res.statusCode).toBe(400);
    expect(res.json().error).toBe('가져올 파일은 하나만 올릴 수 있습니다');
  });

  it('클라이언트 파일명(../evil.tdm)은 경로에 쓰이지 않는다', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    // upload() 는 파일명을 '../evil.tdm' 으로 보낸다 — 임시 디렉터리 밖에 아무것도 만들지 않는다
    const evil = join(tmpdir(), 'evil.tdm');
    written.length = 0;
    expect((await upload(tgt, '/api/databases/import/preview', tgt.admin, body)).statusCode).toBe(200);
    expect(existsSync(evil)).toBe(false);
    expect(written.map((p) => basename(p)).sort()).toEqual(['upload.enc', 'upload.tdm']);
    // 받은 파일과 풀린 파일이 모두 같은 요청 디렉터리에 있어야 finally 가 평문까지 지운다
    expect(new Set(written.map((p) => dirname(p))).size).toBe(1);
    expect(dirname(written[0]).startsWith(join(tmpdir(), 'tdm-import-'))).toBe(true);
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
    expect((await upload(tgt, '/api/databases/import', tgt.admin, Buffer.from('not a sqlite file'))).statusCode).toBe(400);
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

  it('GET 내보내기는 없다', async () => {
    const ctx = await source(); // 실제 id 로 불러도 경로 자체가 없어야 한다 (200 이면 암호 없는 내보내기가 남은 것)
    expect((await ctx.app.inject({ method: 'GET', url: `/api/databases/export?ids=${idOf(ctx.db, 'C')}`, headers: ctx.admin })).statusCode).toBe(404);
  });

  it('내보내기는 암호가 없거나 8자 미만이면 400 이고, 결과는 TDME 로 시작한다', async () => {
    const src = await source();
    const id = idOf(src.db, 'C');
    const post = (passphrase?: string) => src.app.inject({ method: 'POST', url: '/api/databases/export', headers: { ...src.admin, ...CSRF }, payload: { ids: [id], ...(passphrase === undefined ? {} : { passphrase }) } });
    for (const p of [undefined, '', 'short7!', 'has space1']) expect((await post(p)).statusCode, `pass=${p}`).toBe(400);
    const ok = await post(PASS);
    expect(ok.statusCode).toBe(200);
    expect(ok.rawPayload.subarray(0, 4).toString('ascii')).toBe('TDME');
  });

  it('내보낸 파일이 가져오기 한도보다 크면 413', async () => {
    const src = await source();
    (globalThis as { __tdmMaxTransfer?: number }).__tdmMaxTransfer = 1024;
    try {
      const { res } = await exportBytes(src, String(idOf(src.db, 'C')));
      expect(res.statusCode).toBe(413);
      expect(res.json().error).toBe('내보낼 파일이 가져오기 한도보다 큽니다 — Database 를 나눠서 내보내세요');
    } finally {
      delete (globalThis as { __tdmMaxTransfer?: number }).__tdmMaxTransfer;
    }
  });

  it("미리보기에 틀린 암호를 주면 400 '암호가 틀렸거나 파일이 손상되었습니다' 이고 임시 디렉터리를 지운다", async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    const before = importTmp();
    const res = await upload(tgt, '/api/databases/import/preview', tgt.admin, body, { passphrase: 'Wrong-pass1' });
    expect(res.statusCode).toBe(400);
    expect(res.json().error).toBe('암호가 틀렸거나 파일이 손상되었습니다');
    expect(res.body).not.toContain('Wrong-pass1');
    expect(importTmp()).toBe(before);
  });

  it("암호 필드가 없으면 400 '파일 암호를 입력하세요'", async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    for (const fields of [{}, { passphrase: '' }] as Record<string, string>[]) {
      const res = await upload(tgt, '/api/databases/import/preview', tgt.admin, body, fields);
      expect(res.statusCode).toBe(400);
      expect(res.json().error).toBe('파일 암호를 입력하세요');
    }
  });

  it('미리보기도 암호 규칙을 복호화 전에 검사해 규칙 문구로 400 을 낸다', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    for (const [passphrase, error] of [
      ['with space1', '암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다'],
      ['short1!', '암호는 8자 이상이어야 합니다'],
    ] as const) {
      const res = await upload(tgt, '/api/databases/import/preview', tgt.admin, body, { passphrase });
      expect(res.statusCode, passphrase).toBe(400);
      expect(res.json().error, passphrase).toBe(error);
      expect(res.body).not.toContain(passphrase);
    }
  });

  it("평문 SQLite 파일을 올리면 400 '암호화된 내보내기 파일(.tdm)이 아닙니다'", async () => {
    const src = await source();
    const plain = exportDatabases(src.db, [idOf(src.db, 'C')]).data;
    const tgt = await loggedInApp();
    const res = await upload(tgt, '/api/databases/import/preview', tgt.admin, plain);
    expect(res.statusCode).toBe(400);
    expect(res.json().error).toBe('암호화된 내보내기 파일(.tdm)이 아닙니다');
  });

  it('암호 필드가 파일 뒤에 와도 동작한다', async () => {
    const src = await source();
    const { body } = await exportBytes(src, String(idOf(src.db, 'C')));
    const tgt = await loggedInApp();
    const after = fileFirst({ passphrase: PASS }, body);
    const res = await tgt.app.inject({ method: 'POST', url: '/api/databases/import/preview', headers: { ...tgt.admin, ...after.headers }, payload: after.payload });
    expect(res.statusCode).toBe(200);
  });

  it('links 는 Database 를 넘는 매핑 쌍을 a < b 로 돌려준다', async () => {
    const ctx = await source();
    const res = await ctx.app.inject({ method: 'GET', url: '/api/databases/links', headers: ctx.admin });
    const [a, b] = [idOf(ctx.db, '고객/A:1'), idOf(ctx.db, 'C')].sort((x, y) => x - y);
    expect(res.json()).toEqual([[a, b]]);
  });
});
