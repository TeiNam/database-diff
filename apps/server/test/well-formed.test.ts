import { describe, expect, it } from 'vitest';
import { parseOrReject } from '../src/services/migration-service';
import { hasLoneSurrogate, LONE_SURROGATE_MESSAGE } from '../src/well-formed';
import { CSRF, dmsFixture, loggedInApp, multipart, PASSWORD } from './helpers';

// 짝 없는 서로게이트: 높은 것만, 낮은 것만, 순서가 뒤바뀐 쌍
const LONE = ['\ud800', 'a\udc00b', '\ude00\ud83d'];
const REJECTED = { status: 400, body: { error: LONE_SURROGATE_MESSAGE } };

describe('hasLoneSurrogate', () => {
  it('문자열·배열·객체의 키와 값에서 찾는다', () => {
    for (const s of LONE) {
      expect(hasLoneSurrogate(s)).toBe(true);
      expect(hasLoneSurrogate([1, { a: [null, s] }])).toBe(true);
      expect(hasLoneSurrogate({ ok: 1, [s]: 'v' })).toBe(true);
    }
  });

  it('짝을 이룬 서로게이트(이모지)와 다른 값은 통과한다', () => {
    expect(hasLoneSurrogate({ '😀': ['😀 한글', 1, true, null, undefined], n: { m: [] } })).toBe(false);
    expect(hasLoneSurrogate(undefined)).toBe(false);
  });

  it('깊게 중첩돼도 스택이 넘치지 않는다', () => {
    let deep: unknown = '\ud800';
    for (let i = 0; i < 100_000; i++) deep = [{ x: deep }];
    expect(hasLoneSurrogate(deep)).toBe(true);
  });
});

describe('신뢰 경계에서 짝 없는 서로게이트를 거른다', () => {
  it('JSON 본문: 400 으로 거부하고, 정상 요청은 그대로 처리한다', async () => {
    const { app } = await loggedInApp();
    const login = async (username: string) => {
      const res = await app.inject({ method: 'POST', url: '/api/auth/login', headers: CSRF, payload: { username, password: PASSWORD } });
      return { status: res.statusCode, body: res.json() as unknown };
    };
    for (const s of LONE) expect(await login(`admin${s}`)).toEqual(REJECTED);
    expect((await login('admin')).status).toBe(200);
    // 짝을 이룬 서로게이트는 통과해 로그인 검사(없는 계정)까지 간다
    expect((await login('admin😀')).status).toBe(401);
  });

  it('multipart 의 JSON 필드: 가져오기 choices 와 업로드 meta', async () => {
    const { app, admin } = await loggedInApp();
    const send = async (url: string, fields: Record<string, string>) => {
      const mp = multipart(fields, [{ filename: 'a.sql', content: 'x' }]);
      const res = await app.inject({ method: 'POST', url, headers: { ...admin, ...mp.headers }, payload: mp.payload });
      return { status: res.statusCode, body: res.json() as unknown };
    };
    // JSON.stringify 는 짝 없는 서로게이트를 \ud800 이스케이프로 적는다 (본문 바이트는 올바른 UTF-8)
    const choices = JSON.stringify({ x: '\ud800' });
    expect(choices).toContain('\\ud800');
    expect(await send('/api/databases/import/preview', { passphrase: 'Passw0rd!x', choices })).toEqual(REJECTED);
    const meta = JSON.stringify([{ filename: 'a.sql', databaseName: 'd\ud800', schemaName: 's' }]);
    expect(await send('/api/uploads', { meta })).toEqual(REJECTED);
  });

  it('전환 매핑: 원문 JSON 의 이스케이프로 생기는 것도 업로드에서 거부한다', () => {
    const source = dmsFixture('mapping.json');
    const lone = source.replace('"value": "promotion"', '"value": "promotion\\ud800"');
    expect(lone).not.toBe(source);
    // core 의 JSON 파서가 짝 없는 서로게이트 이스케이프를 받지 않는다 (DmsParseError → 400)
    expect(() => parseOrReject(lone, 'legacy')).toThrow(expect.objectContaining({ status: 400, message: 'JSON 형식이 아닙니다' }));
    expect(parseOrReject(source, 'legacy').mapping.tables.length).toBeGreaterThan(0);
  });
});
