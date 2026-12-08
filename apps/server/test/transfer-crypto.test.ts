import { randomBytes } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { AppError } from '../src/errors';
import { afterEach, describe, expect, it } from 'vitest';
import { decryptBundleFile, encryptBundle, PassphraseSchema } from '../src/services/transfer/crypto';

const PASS = '운영서버-이관-2026';
const WRONG_PASS_MSG = '암호가 틀렸거나 파일이 손상되었습니다';
const NOT_TDM_MSG = '암호화된 내보내기 파일(.tdm)이 아닙니다';
const UNKNOWN_FORMAT_MSG = '이 앱이 모르는 파일 암호화 형식입니다';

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
    const plain = randomBytes(10 * 1024);
    const enc = await encryptBundle(plain, PASS);
    expect(enc.subarray(0, 4).toString('ascii')).toBe('TDME');
    expect(enc[4]).toBe(1);
    expect(enc.includes(Buffer.from('SQLite format 3'))).toBe(false);
    const { dest } = await decryptBuffer(enc, PASS);
    expect(readFileSync(dest).equals(plain)).toBe(true);
  });

  it('같은 입력도 매번 다른 암호문이 된다', async () => {
    const plain = Buffer.from('same');
    const [a, b] = [await encryptBundle(plain, PASS), await encryptBundle(plain, PASS)];
    expect(a.equals(b)).toBe(false);
  });

  it('틀린 암호는 400 이고 출력 파일이 남지 않는다', async () => {
    const enc = await encryptBundle(randomBytes(1000), PASS);
    const dir = tmp();
    await rejects(decryptBuffer(enc, '틀린암호입니다-123', dir), WRONG_PASS_MSG);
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

  it('NFC·NFD 로 입력한 같은 암호는 같은 키다', async () => {
    const plain = randomBytes(64);
    const enc = await encryptBundle(plain, '한글암호입니다'.normalize('NFD'));
    const { dest } = await decryptBuffer(enc, '한글암호입니다'.normalize('NFC'));
    expect(readFileSync(dest).equals(plain)).toBe(true);
  });

  it('PassphraseSchema 는 8자 미만·1024자 초과를 거부한다', () => {
    expect(PassphraseSchema.safeParse('a'.repeat(7)).success).toBe(false);
    expect(PassphraseSchema.safeParse('a'.repeat(1025)).success).toBe(false);
    expect(PassphraseSchema.safeParse('a'.repeat(8)).success).toBe(true);
    expect(PassphraseSchema.safeParse('a'.repeat(1024)).success).toBe(true);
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
