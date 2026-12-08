import { createCipheriv, createDecipheriv, randomBytes, scrypt } from 'node:crypto';
import { createReadStream, createWriteStream } from 'node:fs';
import { open, rm } from 'node:fs/promises';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { promisify } from 'node:util';
import { z } from 'zod';
import { AppError } from '../../errors';

// 파일 배치: 머리(MAGIC + 형식 번호 + salt + IV) + AES-256-GCM 암호문 + 태그
const MAGIC = Buffer.from('TDME', 'ascii');
const FORMAT_VERSION = 1;
const SALT_LEN = 16;
const IV_LEN = 12;
const TAG_LEN = 16;
const FORMAT_OFFSET = MAGIC.length;
const SALT_OFFSET = FORMAT_OFFSET + 1;
const IV_OFFSET = SALT_OFFSET + SALT_LEN;
const HEADER_LEN = IV_OFFSET + IV_LEN; // 33
const KEY_LEN = 32;
// 암호화로 늘어나는 고정 바이트 수 (GCM 은 패딩이 없어 머리·태그뿐이다)
export const ENCRYPTION_OVERHEAD_BYTES = HEADER_LEN + TAG_LEN; // 49

// 비용 값은 코드에 고정한다(파일에서 읽지 않는다)
const SCRYPT_N = 2 ** 17;
const SCRYPT_R = 8;
const SCRYPT_P = 1;
const SCRYPT_MAXMEM = 256 * 1024 * 1024; // N=2^17 은 기본 32MiB 한도를 넘는다

// scrypt 한 번이 약 128MiB 이므로 프로세스 전체 동시 실행을 제한한다
const MAX_CONCURRENT_DERIVATIONS = 2;

const PASSPHRASE_MIN = 8;
const PASSPHRASE_MAX = 1024;

const MSG_NOT_TDM = '암호화된 내보내기 파일(.tdm)이 아닙니다';
const MSG_UNKNOWN_FORMAT = '이 앱이 모르는 파일 암호화 형식입니다 — 앱을 새 버전으로 올리세요';
const MSG_BUSY = '다른 내보내기·가져오기를 처리하는 중입니다 — 잠시 뒤 다시 시도하세요';
const MSG_WRONG = '암호가 틀렸거나 파일이 손상되었습니다';

export const PassphraseSchema = z
  .string()
  .min(PASSPHRASE_MIN, `암호는 ${PASSPHRASE_MIN}자 이상이어야 합니다`)
  .max(PASSPHRASE_MAX, `암호는 ${PASSPHRASE_MAX}자 이하여야 합니다`)
  // 공백을 뺀 출력 가능 ASCII 만 허용한다 — 정규화 없이 UTF-8 바이트가 곧 같은 키가 된다
  .regex(/^[\x21-\x7E]+$/, '암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다');

const scryptAsync = promisify(scrypt) as (
  password: Buffer,
  salt: Buffer,
  keylen: number,
  options: { N: number; r: number; p: number; maxmem: number },
) => Promise<Buffer>;

let activeDerivations = 0;

// 이벤트 루프를 막지 않도록 비동기. 자리는 호출 즉시 동기로 잡고 끝나면 푼다
async function deriveKey(passphrase: string, salt: Buffer): Promise<Buffer> {
  if (activeDerivations >= MAX_CONCURRENT_DERIVATIONS) throw new AppError(503, MSG_BUSY);
  activeDerivations += 1;
  try {
    return await scryptAsync(Buffer.from(passphrase, 'utf8'), salt, KEY_LEN, {
      N: SCRYPT_N,
      r: SCRYPT_R,
      p: SCRYPT_P,
      maxmem: SCRYPT_MAXMEM,
    });
  } finally {
    activeDerivations -= 1;
  }
}

export async function encryptBundle(plain: Buffer, passphrase: string): Promise<Buffer> {
  const salt = randomBytes(SALT_LEN);
  const iv = randomBytes(IV_LEN);
  const header = Buffer.concat([MAGIC, Buffer.from([FORMAT_VERSION]), salt, iv]);
  const cipher = createCipheriv('aes-256-gcm', await deriveKey(passphrase, salt), iv);
  cipher.setAAD(header);
  const body = Buffer.concat([cipher.update(plain), cipher.final()]);
  return Buffer.concat([header, body, cipher.getAuthTag()]);
}

// 머리·태그만 읽고 본문은 스트림으로 복호화한다. 실패하면 dest 를 남기지 않는다
export async function decryptBundleFile(src: string, dest: string, passphrase: string): Promise<void> {
  const header = Buffer.alloc(HEADER_LEN);
  const tag = Buffer.alloc(TAG_LEN);
  const fh = await open(src, 'r');
  let size: number;
  try {
    size = (await fh.stat()).size;
    if (size < HEADER_LEN + TAG_LEN) throw new AppError(400, MSG_NOT_TDM);
    await fh.read(header, 0, HEADER_LEN, 0);
    await fh.read(tag, 0, TAG_LEN, size - TAG_LEN);
  } finally {
    await fh.close();
  }
  if (!header.subarray(0, MAGIC.length).equals(MAGIC)) throw new AppError(400, MSG_NOT_TDM);
  if (header[FORMAT_OFFSET] !== FORMAT_VERSION) throw new AppError(400, MSG_UNKNOWN_FORMAT);

  const key = await deriveKey(passphrase, header.subarray(SALT_OFFSET, IV_OFFSET));
  const decipher = createDecipheriv('aes-256-gcm', key, header.subarray(IV_OFFSET, HEADER_LEN));
  decipher.setAAD(header);
  decipher.setAuthTag(tag);
  // createReadStream 의 end 는 포함 범위. 본문이 비면 빈 스트림으로 final() 만 검증한다
  const bodyEnd = size - TAG_LEN - 1;
  const input = bodyEnd >= HEADER_LEN ? createReadStream(src, { start: HEADER_LEN, end: bodyEnd }) : Readable.from([]);
  try {
    await pipeline(input, decipher, createWriteStream(dest));
  } catch (err) {
    await rm(dest, { force: true });
    // syscall 이 있으면 디스크·I/O 오류다 — 암호 오류로 감추지 않고 그대로 올린다
    if (err instanceof Error && 'syscall' in err) throw err;
    throw new AppError(400, MSG_WRONG);
  }
}
