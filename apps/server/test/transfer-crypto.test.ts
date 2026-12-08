import { randomBytes } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { AppError } from '../src/errors';
import { afterEach, describe, expect, it } from 'vitest';
import { decryptBundleFile, encryptBundle, ENCRYPTION_OVERHEAD_BYTES, PassphraseSchema } from '../src/services/transfer/crypto';

const PASS = 'Ops-Migrate#2026';
const WRONG_PASS_MSG = '암호가 틀렸거나 파일이 손상되었습니다';
const NOT_TDM_MSG = '암호화된 내보내기 파일(.tdm)이 아닙니다';
const UNKNOWN_FORMAT_MSG = '이 앱이 모르는 파일 암호화 형식입니다';

// v1 KAT: 지금 구현으로 한 번 만든 파일이다 (암호 KAT_PASS, 평문 KAT_PLAIN).
// 형식을 바꾸면 FORMAT_VERSION 을 올리고 v1 복호화는 남긴다
const KAT_PASS = 'Kat-Vector#2026';
const KAT_PLAIN = 'TDM KAT v1\n';
const KAT_V1_HEX = '54444d4501a317e12038ec948781b5e8d087df11ed0bfecccb4e3d3a1b2f777372012234d61c87fc7b895fba1c8050b3397b8a982348c96a899e4167';

let dirs: string[] = [];
afterEach(() => {
  dirs.forEach((d) => rmSync(d, { recursive: true, force: true }));
  dirs = [];
});

function tmp(): string {
  const d = mkdtempSync(join(tmpdir(), 'tdm-crypto-'));
  dirs.push(d);
  return d;
}

// 파일로 쓰고 복호화를 시도한다
async function decryptBuffer(data: Buffer, pass: string, dir = tmp()): Promise<{ dest: string }> {
  const src = join(dir, 'in.tdme');
  const dest = join(dir, 'out.tdm');
  writeFileSync(src, data);
  await decryptBundleFile(src, dest, pass);
  return { dest };
}

const rejects = (p: Promise<unknown>, msg: string) =>
  expect(p).rejects.toMatchObject({ status: 400, message: expect.stringContaining(msg) });

describe('transfer crypto', () => {
  it('암호화한 파일은 같은 암호로 원래 바이트가 된다', async () => {
    const plain = Buffer.concat([Buffer.from('SQLite format 3\0'), randomBytes(10 * 1024)]);
    const enc = await encryptBundle(plain, PASS);
    expect(enc.subarray(0, 4).toString('ascii')).toBe('TDME');
    expect(enc[4]).toBe(1);
    expect(enc.includes(Buffer.from('SQLite format 3'))).toBe(false);
    const { dest } = await decryptBuffer(enc, PASS);
    expect(readFileSync(dest).equals(plain)).toBe(true);
  });

  it('v1 KAT: 고정된 파일을 정해진 암호로 풀면 정해진 평문이 된다', async () => {
    const { dest } = await decryptBuffer(Buffer.from(KAT_V1_HEX, 'hex'), KAT_PASS);
    expect(readFileSync(dest, 'utf8')).toBe(KAT_PLAIN);
  });

  it('암호문은 평문보다 ENCRYPTION_OVERHEAD_BYTES(머리·태그)만큼 길다', async () => {
    const plain = randomBytes(1001);
    const enc = await encryptBundle(plain, PASS);
    expect(enc.length - plain.length).toBe(ENCRYPTION_OVERHEAD_BYTES);
  });

  it('빈 평문도 왕복한다', async () => {
    const enc = await encryptBundle(Buffer.alloc(0), PASS);
    expect(enc.length).toBe(49);
    const { dest } = await decryptBuffer(enc, PASS);
    expect(readFileSync(dest).length).toBe(0);
  });

  it("TDME+1 로 시작하는 조작된 49바이트 파일은 400 '암호가 틀렸거나 파일이 손상되었습니다' 이고 출력 파일이 남지 않는다", async () => {
    const forged = Buffer.concat([Buffer.from('TDME'), Buffer.from([1]), randomBytes(44)]);
    expect(forged.length).toBe(49);
    const dir = tmp();
    await rejects(decryptBuffer(forged, PASS, dir), WRONG_PASS_MSG);
    expect(existsSync(join(dir, 'out.tdm'))).toBe(false);
  });

  it('같은 입력도 매번 다른 암호문이 된다', async () => {
    const plain = Buffer.from('same');
    const [a, b] = [await encryptBundle(plain, PASS), await encryptBundle(plain, PASS)];
    expect(a.equals(b)).toBe(false);
  });

  it('틀린 암호는 400 이고 출력 파일이 남지 않는다', async () => {
    const enc = await encryptBundle(randomBytes(1000), PASS);
    const dir = tmp();
    await rejects(decryptBuffer(enc, 'Wrong-Pass#2026', dir), WRONG_PASS_MSG);
    expect(existsSync(join(dir, 'out.tdm'))).toBe(false);
  });

  it('머리·본문·태그의 바이트 하나만 바뀌어도 거부한다', { timeout: 30_000 }, async () => {
    const enc = await encryptBundle(randomBytes(1000), PASS);
    for (const idx of [5, 33, enc.length - 1]) {
      const bad = Buffer.from(enc);
      bad[idx] ^= 0xff;
      const dir = tmp();
      await rejects(decryptBuffer(bad, PASS, dir), WRONG_PASS_MSG);
      expect(existsSync(join(dir, 'out.tdm'))).toBe(false);
    }
    const v2 = Buffer.from(enc);
    v2[4] = 2;
    await rejects(decryptBuffer(v2, PASS), UNKNOWN_FORMAT_MSG);
  });

  it('TDME 로 시작하지 않거나 너무 짧은 파일은 거부한다', async () => {
    await rejects(decryptBuffer(Buffer.concat([Buffer.from('SQLite format 3\0'), randomBytes(100)]), PASS), NOT_TDM_MSG);
    const short = Buffer.concat([Buffer.from('TDME'), Buffer.from([1]), randomBytes(43)]);
    expect(short.length).toBe(48);
    await rejects(decryptBuffer(short, PASS), NOT_TDM_MSG);
  });

  it('PassphraseSchema 는 8자 미만·1024자 초과·한글·공백을 거부한다', () => {
    const ok = (v: string) => PassphraseSchema.safeParse(v).success;
    expect(ok('a'.repeat(7))).toBe(false);
    expect(ok('a'.repeat(1025))).toBe(false);
    expect(ok('a'.repeat(8))).toBe(true);
    expect(ok('a'.repeat(1024))).toBe(true);
    expect(ok('한글암호12345678')).toBe(false);
    expect(ok('with space1')).toBe(false);
    expect(ok('Aa1!@#$%^&*()-_=+[]{};:\'",.<>/?\|`~')).toBe(true);
  });

  it('키 생성은 동시에 2개까지이고 넘치면 503 으로 거절한다', async () => {
    const plain = Buffer.from('x');
    const results = await Promise.allSettled([1, 2, 3].map(() => encryptBundle(plain, PASS)));
    const rejected = results.filter((r): r is PromiseRejectedResult => r.status === 'rejected');
    expect(rejected).toHaveLength(1);
    expect(rejected[0].reason).toMatchObject({
      status: 503,
      message: '다른 내보내기·가져오기를 처리하는 중입니다 — 잠시 뒤 다시 시도하세요',
    });
    await expect(encryptBundle(plain, PASS)).resolves.toBeInstanceOf(Buffer);
  });

  it('디스크 오류는 암호 오류로 바꾸지 않고 그대로 올리며 출력 파일을 남기지 않는다', async () => {
    const dir = tmp();
    const src = join(dir, 'in.tdme');
    const dest = join(dir, 'no-such-dir', 'out.tdm');
    writeFileSync(src, await encryptBundle(randomBytes(100), PASS));
    const err = await decryptBundleFile(src, dest, PASS).catch((e: unknown) => e);
    expect(err).not.toBeInstanceOf(AppError);
    expect((err as NodeJS.ErrnoException).code).toBe('ENOENT');
    expect(existsSync(dest)).toBe(false);
  });
});
