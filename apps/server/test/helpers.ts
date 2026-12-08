import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import type { FastifyInstance } from 'fastify';
import { buildApp } from '../src/app';
import { hashPassword } from '../src/auth/password';
import type { Config } from '../src/config';
import { all, openDb, type Db } from '../src/db/connection';
import { createUser, type Role } from '../src/repos/users';
import { applyAlter } from '../src/services/alter';
import { ingest } from '../src/services/ingest';

export const PASSWORD = 'password-1234';
export const CSRF = { 'x-requested-with': 'tdm' };
export const TEST_CONFIG: Config = {
  host: '127.0.0.1', port: 0, dataDir: ':memory:', cookieSecure: false, sessionTtlMs: 12 * 60 * 60 * 1000,
};

export async function testApp(overrides: Partial<Config> = {}): Promise<{ app: FastifyInstance; db: Db }> {
  const db = openDb(':memory:');
  const app = await buildApp({ db, config: { ...TEST_CONFIG, ...overrides } }, { logger: false });
  return { app, db };
}

export async function seedUser(db: Db, username: string, role: Role) {
  return createUser(db, { username, passwordHash: await hashPassword(PASSWORD), role });
}

export async function login(app: FastifyInstance, username: string, password = PASSWORD): Promise<string> {
  const res = await app.inject({ method: 'POST', url: '/api/auth/login', headers: CSRF, payload: { username, password } });
  if (res.statusCode !== 200) throw new Error(`로그인 실패: ${res.statusCode} ${res.body}`);
  const cookie = res.cookies.find((c) => c.name === 'tdm_session');
  return `tdm_session=${cookie!.value}`;
}

export const as = (cookie: string) => ({ cookie, ...CSRF });

// admin·dba·viewer 계정을 만들고 각각 로그인한 앱 (admin 의 id 는 1)
export async function loggedInApp() {
  const { app, db } = await testApp();
  await seedUser(db, 'admin', 'admin');
  await seedUser(db, 'viewer', 'viewer');
  await seedUser(db, 'dba', 'dba');
  return { app, db, admin: as(await login(app, 'admin')), viewer: as(await login(app, 'viewer')), dba: as(await login(app, 'dba')) };
}

export const SAMPLE_SQL = 'sample-app(10.0.0.15).sql';
export const SAMPLE_MD = 'sample-app(10.0.0.15).md';

// 업로드 파일명은 td-export 0.1.15 형식을 유지하고, 내용은 core 테스트 픽스처를 공유한다
export function sampleText(name: string): string {
  const kind = name.endsWith('.md') ? 'md' : 'sql';
  return readFileSync(fileURLToPath(new URL(`../../../packages/core/test/fixtures/td-export-0115/sample-app.${kind}`, import.meta.url)), 'utf8');
}

// app.inject 용 multipart/form-data 본문
export function multipart(fields: Record<string, string>, files: { filename: string; content: string | Buffer }[]) {
  const boundary = `----tdm${Math.random().toString(16).slice(2)}`;
  const chunks: Buffer[] = [];
  for (const [name, value] of Object.entries(fields)) {
    chunks.push(Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`));
  }
  for (const f of files) {
    chunks.push(Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="files"; filename="${f.filename}"\r\nContent-Type: application/octet-stream\r\n\r\n`));
    chunks.push(Buffer.isBuffer(f.content) ? f.content : Buffer.from(f.content));
    chunks.push(Buffer.from('\r\n'));
  }
  chunks.push(Buffer.from(`--${boundary}--\r\n`));
  return { payload: Buffer.concat(chunks), headers: { 'content-type': `multipart/form-data; boundary=${boundary}` } };
}

// DMS 전환 매핑 픽스처 (core 테스트와 공유): mapping.json, as-is.sql, to-be.sql
export function dmsFixture(name: 'mapping.json' | 'as-is.sql' | 'to-be.sql'): string {
  return readFileSync(fileURLToPath(new URL(`../../../packages/core/test/fixtures/dms/${name}`, import.meta.url)), 'utf8');
}

// 옛 스키마(user_version < 7)에서 업로드한 것처럼 저장한다: 지금의 ingest 는 완전성 증거(007·008)를 함께 쓰므로, 그 표를 잠시 만들었다가
// 지워 옛 앱이 남긴 상태(증거 행 없음)로 되돌린다
export function ingestLegacy(db: Db, input: Parameters<typeof ingest>[1]): ReturnType<typeof ingest> {
  db.exec(`CREATE TABLE schema_version_evidence (version_id INTEGER PRIMARY KEY, level TEXT NOT NULL, evidence_json TEXT NOT NULL, judged_by TEXT NOT NULL, judge_rev INTEGER NOT NULL DEFAULT 0, stale_reason TEXT) STRICT`);
  // 010 이전 스키마에는 databases.uid 도 없다 — ensureDatabase 가 uid 를 쓰므로 그 열도 잠시 만든다
  const needsUid = !all<{ name: string }>(db, 'PRAGMA table_info(databases)').some((c) => c.name === 'uid');
  if (needsUid) db.exec("ALTER TABLE databases ADD COLUMN uid TEXT NOT NULL DEFAULT ''");
  try {
    return ingest(db, input);
  } finally {
    db.exec('DROP TABLE schema_version_evidence');
    if (needsUid) db.exec('ALTER TABLE databases DROP COLUMN uid');
  }
}

// ALTER 적용으로 파생 버전을 만든다 (미리보기가 돌려준 기준 지문으로 저장)
export function deriveVersion(db: Db, baseId: number, script: string) {
  const preview = applyAlter(db, { baseId, script, dryRun: true, userId: 1 });
  if (preview.status !== 'preview') throw new Error('미리보기가 아닙니다');
  const saved = applyAlter(db, { baseId, script, expectedBase: preview.base, userId: 1 });
  if (saved.status !== 'ok') throw new Error('새 버전을 만들지 않았습니다');
  return saved;
}
