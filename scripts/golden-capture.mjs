#!/usr/bin/env node
// 2단계(Node 서버 → Rust 서버) 골든 호환 자료를 만든다: node scripts/golden-capture.mjs [출력 폴더, 기본 testdata/golden]
// 먼저 npm install, npm run build:wasm 이 필요하다. Node 서버와 함께 Task 14 에서 지운다.
//   - Node 서버(apps/server)는 127.0.0.1 의 빈 포트, OS 임시 폴더의 DATA_DIR 로 띄우고 끝나면 끄고 지운다
//   - 첫 admin 은 HTTP 로 만들 수 없어 서버 함수(createAdmin)로 만들고, 그 밖은 공개 HTTP API 만 쓴다
//   - 실행마다 달라지는 값(시각·uid·세션 토큰·requestId 등)은 가려서 기록한다. 규칙은 testdata/golden/README.md
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createCipheriv, createHash, scryptSync } from 'node:crypto';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { register } from 'tsx/esm/api';

const ROOT = join(import.meta.dirname, '..');
const OUT = resolve(process.argv[2] ?? join(ROOT, 'testdata/golden'));
const SERVER_DIR = join(ROOT, 'apps/server');
const FIXTURES = 'packages/core/test/fixtures';

// 테스트 전용 계정·암호 (README 에 적는다. G8 로그인·G4 가져오기에 쓴다)
const ACCOUNTS = { admin: ['admin', 'golden-admin-1'], dba: ['dba', 'golden-dba-1'], viewer: ['viewer', 'golden-viewer-1'] };
const PASSPHRASE = 'Golden-Pass#2026';

register();
const { closeDb, openDb } = await import('../apps/server/src/db/connection.ts');
const { createAdmin } = await import('../apps/server/src/cli/create-admin.ts');
const { verifyPassword } = await import('../apps/server/src/auth/password.ts');
const { modelHash, sha256 } = await import('../apps/server/src/services/ingest.ts');
const { evidenceJson } = await import('../apps/server/src/repos/evidence.ts');
const { decryptBundleFile, PassphraseSchema } = await import('../apps/server/src/services/transfer/crypto.ts');
const { attachment } = await import('../apps/server/src/http.ts');
const { canonicalJson } = await import('@tdm/core');

const BOM = Buffer.from([0xef, 0xbb, 0xbf]);
const BOUNDARY = '----tdmgolden';
const MUTATING = new Set(['POST', 'PUT', 'PATCH', 'DELETE']);
// 응답 기록(G2·G3·G4)에 남기는 헤더. 보안 헤더 묶음은 G7 이 원래 순서 그대로 남긴다
const RELEVANT_HEADERS = ['content-type', 'content-disposition', 'connection', 'set-cookie', 'x-ratelimit-limit', 'x-ratelimit-remaining', 'x-ratelimit-reset', 'retry-after'];
const HOUR_MS = 60 * 60 * 1000;
const RATE_WINDOW_SECONDS = 60;
const SERVER_START_TIMEOUT_MS = 60_000;
const BUSY_PORT = 8000; // 다른 프로그램이 쓰는 포트 — 고르지 않는다
const WEB_MTIME = new Date('2026-01-01T00:00:00.000Z'); // ETag·Last-Modified 가 실행마다 같도록 정적 파일 mtime 을 고정한다

// 정찰 §1.1 의 라우트 32개: [번호, 메서드, 경로 패턴, 표시]
const ROUTES = [
  [1, 'POST', /^\/api\/auth\/login$/, '/api/auth/login'],
  [2, 'POST', /^\/api\/auth\/logout$/, '/api/auth/logout'],
  [3, 'GET', /^\/api\/auth\/me$/, '/api/auth/me'],
  [4, 'GET', /^\/api\/users\/?$/, '/api/users(/)'],
  [5, 'POST', /^\/api\/users\/?$/, '/api/users(/)'],
  [6, 'PATCH', /^\/api\/users\/[^/]+$/, '/api/users/:id'],
  [7, 'GET', /^\/api\/tree$/, '/api/tree'],
  [8, 'GET', /^\/api\/schemas\/[^/]+$/, '/api/schemas/:id'],
  [9, 'DELETE', /^\/api\/schemas\/[^/]+$/, '/api/schemas/:id'],
  [10, 'POST', /^\/api\/databases$/, '/api/databases'],
  [11, 'PATCH', /^\/api\/databases\/[^/]+$/, '/api/databases/:id'],
  [12, 'DELETE', /^\/api\/databases\/[^/]+$/, '/api/databases/:id'],
  [13, 'POST', /^\/api\/uploads\/?$/, '/api/uploads(/)'],
  [14, 'GET', /^\/api\/schemas\/[^/]+\/versions$/, '/api/schemas/:id/versions'],
  [15, 'GET', /^\/api\/versions\/[^/]+$/, '/api/versions/:id'],
  [16, 'GET', /^\/api\/versions\/[^/]+\/source$/, '/api/versions/:id/source'],
  [17, 'POST', /^\/api\/versions\/[^/]+\/alter$/, '/api/versions/:id/alter'],
  [18, 'GET', /^\/api\/versions\/[^/]+\/derivation$/, '/api/versions/:id/derivation'],
  [19, 'GET', /^\/api\/versions\/[^/]+\/alter-defaults$/, '/api/versions/:id/alter-defaults'],
  [20, 'DELETE', /^\/api\/versions\/[^/]+$/, '/api/versions/:id'],
  [21, 'GET', /^\/api\/diff\/?$/, '/api/diff(/)'],
  [22, 'PUT', /^\/api\/diff\/renames$/, '/api/diff/renames'],
  [23, 'GET', /^\/api\/objects\/[^/]+\/history$/, '/api/objects/:id/history'],
  [24, 'POST', /^\/api\/migrations$/, '/api/migrations'],
  [25, 'GET', /^\/api\/migrations$/, '/api/migrations'],
  [26, 'GET', /^\/api\/migrations\/[^/]+\/source$/, '/api/migrations/:id/source'],
  [27, 'DELETE', /^\/api\/migrations\/[^/]+$/, '/api/migrations/:id'],
  [28, 'GET', /^\/api\/migration-flow$/, '/api/migration-flow'],
  [29, 'POST', /^\/api\/databases\/export$/, '/api/databases/export'],
  [30, 'GET', /^\/api\/databases\/links$/, '/api/databases/links'],
  [31, 'POST', /^\/api\/databases\/import\/preview$/, '/api/databases/import/preview'],
  [32, 'POST', /^\/api\/databases\/import$/, '/api/databases/import'],
];

// ---------- 서버 ----------

const children = new Set();
let childTmp; // 서버의 os.tmpdir() (내보내기·가져오기 임시 폴더, tsx 캐시) — 실행 임시 폴더 안에 둔다
let webDist;

function freePort() {
  return new Promise((done, fail) => {
    const probe = net.createServer();
    probe.on('error', fail);
    probe.listen(0, '127.0.0.1', () => {
      const { port } = probe.address();
      probe.close(() => (port === BUSY_PORT ? freePort().then(done, fail) : done(port)));
    });
  });
}

async function startServer(dataDir, { secure = false } = {}) {
  const port = await freePort();
  // 사용자 환경변수(토큰 등)를 넘기지 않는다. COOKIE_SECURE 는 끌 때만 'false' 로 두고, 켤 때는 기본값(없음)이다
  const env = { PATH: process.env.PATH, TMPDIR: childTmp, HOST: '127.0.0.1', PORT: String(port), DATA_DIR: dataDir, WEB_DIST: webDist, ...(secure ? {} : { COOKIE_SECURE: 'false' }) };
  const child = spawn(process.execPath, ['--import', 'tsx', 'src/server.ts'], { cwd: SERVER_DIR, env, stdio: ['ignore', 'pipe', 'pipe'] });
  children.add(child);
  const exited = new Promise((done) => child.once('exit', (code) => { children.delete(child); done(code); }));
  let output = '';
  await new Promise((done, fail) => {
    const timer = setTimeout(() => fail(new Error(`서버가 ${SERVER_START_TIMEOUT_MS}ms 안에 뜨지 않았습니다\n${output}`)), SERVER_START_TIMEOUT_MS);
    const onData = (chunk) => {
      output += chunk;
      if (output.includes('"msg":"Server listening at')) {
        clearTimeout(timer);
        done();
      }
    };
    child.stdout.on('data', onData);
    child.stderr.on('data', (chunk) => { output += chunk; });
    exited.then((code) => { clearTimeout(timer); fail(new Error(`서버가 시작 중에 끝났습니다 (code ${code})\n${output}`)); });
  });
  child.stdout.resume();
  return { port, dataDir, child, exited, cookies: {} };
}

async function stopServer(srv) {
  srv.child.kill('SIGTERM');
  assert.equal(await srv.exited, 0, '서버가 정상 종료하지 않았습니다');
}

// 첫 admin: HTTP 로 만들 수 없으므로 create-admin CLI 와 같은 함수를 부른다 (openDb 가 마이그레이션까지 한다)
async function seedAdmin(dataDir) {
  const db = openDb(join(dataDir, 'tdm.db'));
  try {
    await createAdmin(db, ACCOUNTS.admin[0], ACCOUNTS.admin[1]);
  } finally {
    closeDb(db);
  }
}

// 실행 중인 서버의 DB 를 backup CLI(VACUUM INTO)로 뜬다
async function backup(dataDir, target) {
  rmSync(target, { force: true });
  const child = spawn(process.execPath, ['--import', 'tsx', 'src/cli/backup.ts', target], {
    cwd: SERVER_DIR, env: { PATH: process.env.PATH, TMPDIR: childTmp, DATA_DIR: dataDir }, stdio: ['ignore', 'pipe', 'pipe'],
  });
  let output = '';
  child.stdout.on('data', (c) => { output += c; });
  child.stderr.on('data', (c) => { output += c; });
  const code = await new Promise((done) => child.once('exit', done));
  assert.equal(code, 0, `backup 실패: ${output}`);
}

function makeWebDist(dir) {
  const files = {
    'index.html': '<!doctype html>\n<html lang="ko"><head><meta charset="utf-8"><title>tdm golden</title><link rel="stylesheet" href="/assets/app.css"><script type="module" src="/assets/app.js"></script></head><body><div id="app"></div></body></html>\n',
    'assets/app.js': "console.log('tdm golden');\n",
    'assets/app.css': 'body { margin: 0; }\n',
    'assets/icon.svg': '<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>\n',
    'assets/font.woff': Buffer.from('774f4646000100000000', 'hex'),
    'assets/font.woff2': Buffer.from('774f4632000100000000', 'hex'),
  };
  for (const [name, content] of Object.entries(files)) {
    const path = join(dir, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, content);
    utimesSync(path, WEB_MTIME, WEB_MTIME);
  }
}

// ---------- HTTP 와 기록 ----------

// 요청마다 연결을 새로 연다 (keep-alive 요청 헤더는 보내되 소켓은 다시 쓰지 않는다)
function send(port, method, path, headers, body) {
  return new Promise((done, fail) => {
    const agent = new http.Agent({ keepAlive: true });
    const all = body ? { ...headers, 'content-length': String(body.length) } : headers;
    const req = http.request({ host: '127.0.0.1', port, method, path, headers: all, agent }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('error', fail);
      res.on('end', () => {
        agent.destroy();
        done({ status: res.statusCode, headers: res.headers, rawHeaders: res.rawHeaders, body: Buffer.concat(chunks) });
      });
    });
    req.on('error', (e) => {
      agent.destroy();
      fail(e);
    });
    req.end(body);
  });
}

function partBytes(part) {
  const data = part.source ? readFileSync(join(ROOT, part.source))
    : part.golden ? readFileSync(join(OUT, part.golden))
      : part.hex !== undefined ? Buffer.from(part.hex, 'hex') : Buffer.from(part.text ?? '', 'utf8');
  return part.bom ? Buffer.concat([BOM, data]) : data;
}

// 파트: 필드는 {name, value}, 파일은 {name, filename, source(저장소 경로)|golden(골든 폴더 파일)|text|hex, bom?}
function multipartBody(parts) {
  const chunks = parts.flatMap((p) => (p.filename === undefined
    ? [Buffer.from(`--${BOUNDARY}\r\nContent-Disposition: form-data; name="${p.name}"\r\n\r\n${p.value}\r\n`)]
    : [Buffer.from(`--${BOUNDARY}\r\nContent-Disposition: form-data; name="${p.name}"; filename="${p.filename}"\r\nContent-Type: application/octet-stream\r\n\r\n`), partBytes(p), Buffer.from('\r\n')]));
  return Buffer.concat([...chunks, Buffer.from(`--${BOUNDARY}--\r\n`)]);
}

const isJson = (res) => (res.headers['content-type'] ?? '').startsWith('application/json');

// JSON 은 값으로, 다운로드 원문·텍스트는 문자열로, 그 밖의 바이너리는 크기만 남긴다
function decodeBody(res) {
  if (res.body.length === 0) return null;
  const type = res.headers['content-type'] ?? '';
  if (isJson(res) && !res.headers['content-disposition']) return JSON.parse(res.body.toString('utf8'));
  if (type.startsWith('text/') || type.includes('charset=') || type.startsWith('image/svg+xml')) return res.body.toString('utf8');
  return { bytes: res.body.length };
}

function routeOf(method, path) {
  let p = path.split('?')[0];
  try {
    p = decodeURIComponent(p); // Fastify 는 %XX 를 디코딩한 뒤 매칭한다
  } catch {
    // 잘못된 이스케이프는 원문으로 본다
  }
  const m = method === 'HEAD' ? 'GET' : method;
  return ROUTES.find(([, rm, re]) => rm === m && re.test(p))?.[0] ?? null;
}

// 기록기: 요청을 보내고 { label, route, request, status, headers|rawHeaders, body } 를 records 에 쌓는다.
// expect 와 상태가 다르면 멈춘다 (기록이 매번 같은 흐름을 탔는지 보장한다)
function client(srv, records, { raw = false } = {}) {
  const call = async (label, spec) => {
    const method = spec.method ?? 'GET';
    const headers = {};
    if (spec.as) headers.cookie = srv.cookies[spec.as];
    if (MUTATING.has(method) && spec.csrf !== false) headers['x-requested-with'] = 'tdm';
    let body;
    let recorded;
    if (spec.json !== undefined) {
      headers['content-type'] = 'application/json';
      body = Buffer.from(JSON.stringify(spec.json));
      recorded = spec.json;
    } else if (spec.multipart) {
      headers['content-type'] = `multipart/form-data; boundary=${BOUNDARY}`;
      body = multipartBody(spec.multipart);
      recorded = { multipart: spec.multipart };
    } else if (spec.body !== undefined) {
      body = Buffer.from(spec.body);
      recorded = spec.body;
    }
    Object.assign(headers, spec.headers);
    const res = await send(srv.port, method, spec.path, headers, body);
    const record = {
      label,
      route: routeOf(method, spec.path),
      request: { method, path: spec.path, ...(spec.as ? { as: spec.as } : {}), headers, ...(recorded === undefined ? {} : { body: recorded }) },
      status: res.status,
      ...(raw ? { rawHeaders: pairs(res.rawHeaders) } : { headers: pick(res.headers) }),
      body: decodeBody(res),
    };
    records.push(record);
    if (spec.expect !== undefined && res.status !== spec.expect) {
      throw new Error(`${label}: ${method} ${spec.path} → ${res.status} (기대 ${spec.expect}) ${res.body.toString('utf8').slice(0, 500)}`);
    }
    return { res, record, json: isJson(res) ? record.body : undefined };
  };
  call.srv = srv;
  return call;
}

const pairs = (raw) => Array.from({ length: raw.length / 2 }, (_, i) => [raw[i * 2], raw[i * 2 + 1]]);
const pick = (headers) => Object.fromEntries(RELEVANT_HEADERS.filter((h) => headers[h] !== undefined).map((h) => [h, headers[h]]));

async function login(call, role, label = `로그인 ${role}`) {
  const [username, password] = ACCOUNTS[role];
  const { res, record } = await call(label, { method: 'POST', path: '/api/auth/login', json: { username, password }, expect: 200 });
  call.srv.cookies[role] = res.headers['set-cookie'][0].split(';')[0];
  record.session = role; // 뒤 요청 중 request.as 가 이 역할인 것은 이 응답의 쿠키를 보낸다
}

// ---------- 가리기 ----------

let uidNames = new Map(); // G1 의 databases.uid → 이름. 가져오기 보고서와 choices 키에 나온다
const ISO = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z/g;
const HTTP_DATE = /^[A-Z][a-z]{2}, \d{2} [A-Z][a-z]{2} \d{4} \d{2}:\d{2}:\d{2} GMT$/;

function maskString(s) {
  let out = s;
  for (const [uid, name] of uidNames) out = out.replaceAll(uid, `<UID:${name}>`);
  out = out
    .replace(/tdm_session=[A-Za-z0-9_-]{43}(?![A-Za-z0-9_-])/g, 'tdm_session=<TOKEN>')
    .replace(ISO, '<ISO>')
    .replace(/-\d{8}-\d{4}\.tdm/g, '-<YYYYMMDD-HHmm>.tdm');
  return /^req-[0-9a-z]+$/.test(out) ? '<REQ_ID>' : out;
}

// 키의 첫 요청 기록. 그 응답의 x-ratelimit-reset 은 늘 창 길이(60)라 가리지 않는다 (Rust 의 창 시작을 확인한다)
const FIRST_OF_KEY = new WeakSet();

// 헤더 [이름, 값] 목록을 가린다. rate limit 은 고정 창이다: reset = ceil(창에 남은 ms / 1000) 이라 1..60 이고,
// 429 의 retry-after 는 같은 응답의 reset 이다 (상수 60 이 아니다). 값이 실행 속도에 따라 달라 확인한 뒤 가린다
function maskHeaders(pairs, isFirstOfKey = false) {
  const reset = pairs.find(([n]) => n.toLowerCase() === 'x-ratelimit-reset')?.[1];
  return pairs.map(([name, value]) => {
    const n = name.toLowerCase();
    if (n === 'date') {
      assert.match(value, HTTP_DATE);
      return [name, '<DATE>'];
    }
    if (n === 'x-ratelimit-reset' || n === 'retry-after') {
      assert.match(value, /^\d+$/);
      assert.ok(Number(value) >= 1 && Number(value) <= RATE_WINDOW_SECONDS, `${name}: ${value}`);
      if (n === 'retry-after') assert.equal(value, reset, 'retry-after 가 같은 응답의 x-ratelimit-reset 과 다릅니다');
      if (n === 'x-ratelimit-reset' && isFirstOfKey) {
        assert.equal(value, String(RATE_WINDOW_SECONDS), '키의 첫 요청인데 x-ratelimit-reset 이 창 길이가 아닙니다');
        return [name, value];
      }
      return [name, '<RESET>'];
    }
    return [name, Array.isArray(value) ? value.map(maskString) : maskString(value)];
  });
}

function mask(value, key) {
  if (typeof value === 'string') return maskString(value);
  if (Array.isArray(value)) return value.map((v) => mask(v));
  if (value && typeof value === 'object') {
    if (key === 'headers') return Object.fromEntries(maskHeaders(Object.entries(value)));
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [maskString(k), k === 'rawHeaders' ? maskHeaders(v, FIRST_OF_KEY.has(value)) : mask(v, k)]));
  }
  return value;
}

// 레코드 하나를 한 줄로 쓴다 (줄 단위로 비교·리뷰하기 쉽게). 객체면 키마다 레코드 배열이다
function writeRecords(file, value) {
  const lines = (list) => `[\n${list.map((r) => JSON.stringify(mask(r))).join(',\n')}\n]`;
  const text = Array.isArray(value) ? lines(value) : `{\n${Object.entries(value).map(([k, v]) => `${JSON.stringify(k)}: ${lines(v)}`).join(',\n')}\n}`;
  writeFileSync(join(OUT, file), `${text}\n`);
}

// ---------- 샘플 ----------

const SAMPLE_SQL = { source: `${FIXTURES}/td-export-0115/sample-app.sql` };
const SAMPLE_MD = { source: `${FIXTURES}/td-export-0115/sample-app.md` };
const SHOP = { source: `${FIXTURES}/td-export-0152/shop.sql` };
const AS_IS = { source: `${FIXTURES}/dms/as-is.sql` };
const TO_BE = { source: `${FIXTURES}/dms/to-be.sql` };
const MAPPING = readFileSync(join(ROOT, FIXTURES, 'dms/mapping.json'), 'utf8');
const CUSTOMER_DB = '고객/A:1 🚀'; // 한글·이모지·'/' 이름 (내보내기 파일 이름과 Content-Disposition 에도 쓰인다)

const ROUTINE_SQL_MODE = "SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = 'ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION';";
const routine = (create) => [ROUTINE_SQL_MODE, 'DELIMITER ;;', create, 'DELIMITER ;', 'SET SQL_MODE = @OLD_ROUTINE_SQL_MODE;'];
// 루틴이 있는 td-export 0.1.52 형식 덤프. 함수 이름의 대소문자만 바꾼 판은 같은 객체의 새 리비전이 된다
const routineDump = (functionName, tables) => [
  '/* Database : rt */', 'SET NAMES utf8mb4;', 'SET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;', "SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';", '',
  '/* Routines */',
  ...routine(`CREATE DEFINER=\`root\`@\`localhost\` FUNCTION \`${functionName}\`(a decimal(10,2)) RETURNS decimal(10,2)\n    DETERMINISTIC\nBEGIN RETURN a * 0.1; END;;`),
  ...routine('CREATE DEFINER=`root`@`localhost` PROCEDURE `refresh_stats`()\n    MODIFIES SQL DATA\nBEGIN UPDATE stats SET n = n + 1; END;;'),
  '',
  ...tables.flatMap((t) => [`/* Table : ${t} */`, `CREATE TABLE \`${t}\` (\n  \`id\` int NOT NULL AUTO_INCREMENT,\n  \`n\` int NOT NULL DEFAULT '0',\n  PRIMARY KEY (\`id\`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;`, '']),
  'SET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;', 'SET SQL_MODE = @OLD_SQL_MODE;', '',
].join('\n');

const ALTER_SAVE = 'ALTER TABLE orders ADD COLUMN paid_at datetime DEFAULT NULL;\nALTER TABLE order_audit RENAME COLUMN at TO logged_at;';
const ALTER_OTHER = 'ALTER TABLE orders ADD COLUMN memo varchar(100) DEFAULT NULL;';
const MANUAL_RENAME = { kind: 'column', table: 'promotion', from: 'reg_dt', to: 'registered_at' };

const meta = (filename, databaseName, schemaName, note) => ({ filename, databaseName, schemaName, ...(note === undefined ? {} : { note }) });
const upload = (call, label, metas, files, { as = 'dba', expect = 200, metaRaw } = {}) => call(label, {
  method: 'POST', path: '/api/uploads', as, expect,
  multipart: [{ name: 'meta', value: metaRaw ?? JSON.stringify(metas) }, ...files.map((f) => ({ name: 'files', ...f }))],
});
const versionOf = (r, i = 0) => {
  assert.equal(r.json.results[i].status, 'ok', JSON.stringify(r.json.results[i]));
  return r.json.results[i].versionId;
};

// ---------- G3: 빈 DB 에서 G1 을 만드는 변경 요청 ----------

async function buildG1(srv) {
  const g3 = [];
  const call = client(srv, g3);
  const ids = { db: {}, schema: {}, version: {}, user: {} };

  // 계정
  await call('로그인 실패 — 비밀번호 틀림', { method: 'POST', path: '/api/auth/login', json: { username: 'admin', password: 'wrong-password' }, expect: 401 });
  await login(call, 'admin');
  for (const role of ['dba', 'viewer']) {
    const r = await call(`사용자 만들기 ${role}`, { method: 'POST', path: '/api/users', as: 'admin', json: { username: ACCOUNTS[role][0], password: ACCOUNTS[role][1], role }, expect: 201 });
    ids.user[role] = r.json.id;
  }
  ids.user.admin = 1;
  await call('사용자 만들기 — 대소문자만 다른 이름 409', { method: 'POST', path: '/api/users/', as: 'admin', json: { username: 'DBA', password: 'another-pass-1', role: 'dba' }, expect: 409 });
  await call('사용자 만들기 — zod 이슈 셋', { method: 'POST', path: '/api/users', as: 'admin', json: { username: 'a!', password: 'short', role: 'root' }, expect: 400 });
  await login(call, 'dba');
  await login(call, 'viewer');
  await call('사용자 만들기 — dba 는 403', { method: 'POST', path: '/api/users', as: 'dba', json: { username: 'x-user', password: 'another-pass-1', role: 'viewer' }, expect: 403 });
  await call('로그인 — 대문자 사용자명(NOCASE)', { method: 'POST', path: '/api/auth/login', json: { username: 'ADMIN', password: ACCOUNTS.admin[1] }, expect: 200 });

  // CSRF
  await call('CSRF 헤더 없음 403', { method: 'POST', path: '/api/databases', as: 'dba', csrf: false, json: { name: 'x' }, expect: 403 });
  await call('CSRF 헤더 값 TDM 403', { method: 'POST', path: '/api/databases', as: 'dba', csrf: false, headers: { 'x-requested-with': 'TDM' }, json: { name: 'x' }, expect: 403 });

  // Database (한글·이모지 이름은 직접 만든다)
  const created = await call('Database 만들기 — 앞뒤 공백은 trim', { method: 'POST', path: '/api/databases', as: 'dba', json: { name: `  ${CUSTOMER_DB}  `, description: '  DMS As-Is 원본  ' }, expect: 201 });
  ids.db.customer = created.json.id;
  await call('Database 만들기 — 이름 중복 409', { method: 'POST', path: '/api/databases', as: 'dba', json: { name: CUSTOMER_DB }, expect: 409 });
  await call('Database 만들기 — viewer 403', { method: 'POST', path: '/api/databases', as: 'viewer', json: { name: 'v' }, expect: 403 });
  await call('Database 만들기 — 공백 이름 400', { method: 'POST', path: '/api/databases', as: 'dba', json: { name: '   ' }, expect: 400 });
  await call('Database 고치기 — 설명', { method: 'PATCH', path: `/api/databases/${ids.db.customer}`, as: 'dba', json: { description: 'DMS As-Is' }, expect: 200 });
  await call('Database 고치기 — 빈 본문 refine 400', { method: 'PATCH', path: `/api/databases/${ids.db.customer}`, as: 'dba', json: {}, expect: 400 });

  // 업로드
  const sample = await upload(call, '업로드 — td-export 0.1.15 SQL·MD 두 파일', [
    meta('sample-app(10.0.0.15).sql', 'sample-app', 'sample-app', ' 0.1.15 SQL '),
    meta('sample-app(10.0.0.15).md', 'sample-app', 'sample-app', ''),
  ], [{ filename: 'sample-app(10.0.0.15).sql', ...SAMPLE_SQL }, { filename: 'sample-app(10.0.0.15).md', ...SAMPLE_MD }]);
  [ids.version.sampleSql, ids.version.sampleMd] = [versionOf(sample, 0), versionOf(sample, 1)];
  ids.version.shop1 = versionOf(await upload(call, '업로드 — td-export 0.1.52 shop(루틴·뷰)', [meta('shop.sql', 'shop', 'shop')], [{ filename: 'shop.sql', ...SHOP }]));
  const dup = await upload(call, '업로드 — BOM 붙은 같은 원문은 duplicate', [meta('shop-bom.sql', 'shop', 'shop')], [{ filename: 'shop-bom.sql', ...SHOP, bom: true }]);
  assert.equal(dup.json.results[0].status, 'duplicate');
  ids.version.legacy = versionOf(await upload(call, '업로드 — DMS As-Is(한글·이모지 Database)', [meta('as-is.sql', CUSTOMER_DB, 'legacy')], [{ filename: 'as-is.sql', ...AS_IS }]));
  ids.version.newapp = versionOf(await upload(call, '업로드 — DMS To-Be, 앞에 BOM', [meta('to-be.sql', 'newapp', 'newapp')], [{ filename: 'to-be.sql', ...TO_BE, bom: true }]));
  const rt = await upload(call, '업로드 — 루틴 덤프 세 판(함수 이름 대소문자만 바꾼 판 포함)', [meta('rt-v1.sql', 'rt', 'rt'), meta('rt-v2.sql', 'rt', 'rt'), meta('rt-v3.sql', 'rt', 'rt')], [
    { filename: 'rt-v1.sql', text: routineDump('Calc_Tax', ['stats']) },
    { filename: 'rt-v2.sql', text: routineDump('CALC_TAX', ['stats']) },
    { filename: 'rt-v3.sql', text: routineDump('CALC_TAX', ['stats', 'stats_daily']) },
  ]);
  [ids.version.rt1, ids.version.rt2, ids.version.rt3] = [0, 1, 2].map((i) => versionOf(rt, i));
  await upload(call, '업로드 — 파일별 오류(파일 없음·UTF-8 아님·형식·스키마 아님·메타 없음)', [
    meta('missing.sql', 'err', 'err'), meta('latin1.sql', 'err', 'err'), meta('notes.txt', 'err', 'err'), meta('junk.sql', 'err', 'err'),
  ], [
    { filename: 'latin1.sql', hex: Buffer.from('/* Database : err */\n-- caf\xe9\n', 'latin1').toString('hex') },
    { filename: 'notes.txt', text: 'not a dump\n' },
    { filename: 'junk.sql', text: 'INSERT INTO t VALUES (1);\n' },
    { filename: 'extra.sql', text: routineDump('f', ['t']) },
  ]);
  await upload(call, '업로드 — viewer 403', [meta('shop.sql', 'shop', 'shop')], [{ filename: 'shop.sql', ...SHOP }], { as: 'viewer', expect: 403 });
  await call('업로드 — multipart 아님 400', { method: 'POST', path: '/api/uploads', as: 'dba', json: {}, expect: 400 });
  await upload(call, '업로드 — meta 가 JSON 아님 400', [], [{ filename: 'shop.sql', ...SHOP }], { metaRaw: 'not json', expect: 400 });
  await upload(call, '업로드 — 같은 파일명 파트 둘 400', [meta('shop.sql', 'shop', 'shop')], [{ filename: 'shop.sql', ...SHOP }, { filename: 'shop.sql', ...SHOP }], { expect: 400 });
  await upload(call, '업로드 — meta 에 같은 파일명 둘 400', [meta('shop.sql', 'shop', 'shop'), meta('shop.sql', 'shop', 'shop')], [{ filename: 'shop.sql', ...SHOP }], { expect: 400 });
  await upload(call, '업로드 — meta 빈 배열 zod 400', [], [{ filename: 'shop.sql', ...SHOP }], { expect: 400 });

  // 버전 번호 공백: rt v2 를 지운다
  await call('버전 지우기 — rt v2', { method: 'DELETE', path: `/api/versions/${ids.version.rt2}`, as: 'dba', expect: 200 });
  await call('버전 지우기 — 다시 지우면 404', { method: 'DELETE', path: `/api/versions/${ids.version.rt2}`, as: 'dba', expect: 404 });
  await call('버전 지우기 — viewer 403', { method: 'DELETE', path: `/api/versions/${ids.version.rt1}`, as: 'viewer', expect: 403 });

  // Schema id (트리에서)
  const tree = (await call('트리 (Schema id 확인)', { path: '/api/tree', as: 'viewer', expect: 200 })).json;
  for (const d of tree) {
    ids.db[d.name === CUSTOMER_DB ? 'customer' : d.name] = d.id;
    for (const s of d.schemas) ids.schema[s.name] = s.id;
  }

  // DMS 매핑
  const dms = (extra) => ({ fromSchemaId: ids.schema.legacy, toSchemaId: ids.schema.newapp, filename: 'mapping.json', source: MAPPING, ...extra });
  await call('DMS 매핑 올리기 — 리비전 1', { method: 'POST', path: '/api/migrations', as: 'dba', json: dms({ note: '1차' }), expect: 201 });
  const second = await call('DMS 매핑 올리기 — 리비전 2(note 빈 문자열은 NULL)', { method: 'POST', path: '/api/migrations', as: 'dba', json: dms({ note: '' }), expect: 201 });
  await call('DMS 매핑 지우기 — 리비전 2', { method: 'DELETE', path: `/api/migrations/${second.json.migration.id}`, as: 'dba', expect: 200 });
  await call('DMS 매핑 지우기 — 없는 id 404', { method: 'DELETE', path: '/api/migrations/9999', as: 'dba', expect: 404 });
  await call('DMS 매핑 — JSON 아님 400', { method: 'POST', path: '/api/migrations', as: 'dba', json: dms({ source: '{ not json' }), expect: 400 });
  await call('DMS 매핑 — 같은 Schema 400', { method: 'POST', path: '/api/migrations', as: 'dba', json: dms({ toSchemaId: ids.schema.legacy }), expect: 400 });
  await call('DMS 매핑 — 없는 Schema 404', { method: 'POST', path: '/api/migrations', as: 'dba', json: dms({ toSchemaId: 9999 }), expect: 404 });
  await call('DMS 매핑 — viewer 403', { method: 'POST', path: '/api/migrations', as: 'viewer', json: dms(), expect: 403 });

  // 수동 rename
  const renames = (renamesList, extra) => ({ base: ids.version.legacy, target: ids.version.newapp, renames: renamesList, ...extra });
  await call('rename 저장 — DMS 위에 수동 매핑 하나', { method: 'PUT', path: '/api/diff/renames', as: 'dba', json: renames([MANUAL_RENAME]), expect: 200 });
  await call('rename 저장 — viewer 403', { method: 'PUT', path: '/api/diff/renames', as: 'viewer', json: renames([MANUAL_RENAME]), expect: 403 });
  await call('rename 저장 — 같은 버전 400', { method: 'PUT', path: '/api/diff/renames', as: 'dba', json: renames([MANUAL_RENAME], { target: ids.version.legacy }), expect: 400 });
  await call('rename 저장 — 같은 대상 중복 400', { method: 'PUT', path: '/api/diff/renames', as: 'dba', json: renames([MANUAL_RENAME, MANUAL_RENAME]), expect: 400 });
  await call('rename 저장 — column 매핑에 table 없음(refine) 400', { method: 'PUT', path: '/api/diff/renames', as: 'dba', json: renames([{ kind: 'column', from: 'a', to: 'b' }]), expect: 400 });
  await call('rename 저장 — DMS 와 같은 목적지 400', { method: 'PUT', path: '/api/diff/renames', as: 'dba', json: renames([{ kind: 'table', from: 'tb_tmp_bak', to: 'customer' }]), expect: 400 });
  await call('rename 저장 — 없는 버전 404', { method: 'PUT', path: '/api/diff/renames', as: 'dba', json: renames([MANUAL_RENAME], { base: 9999 }), expect: 404 });

  // ALTER (shop v1)
  const alter = (label, id, body, expect, as = 'dba') => call(label, { method: 'POST', path: `/api/versions/${id}/alter`, as, json: body, expect });
  const preview = await alter('ALTER 미리보기', ids.version.shop1, { script: ALTER_SAVE, dryRun: true }, 200);
  const { base } = preview.json;
  await alter('ALTER 저장 — expectedBase 없음 400', ids.version.shop1, { script: ALTER_SAVE }, 400);
  await alter('ALTER 저장 — 지문 다름 409', ids.version.shop1, { script: ALTER_SAVE, expectedBase: { ...base, modelHash: '0'.repeat(64) } }, 409);
  const saved = await alter('ALTER 저장', ids.version.shop1, { script: ALTER_SAVE, expectedBase: base, note: 'ALTER 저장', filename: 'alter-1.sql' }, 200);
  ids.version.shop2 = saved.json.versionId;
  await alter('ALTER 저장 — 같은 저장을 다시 보내면 duplicate', ids.version.shop1, { script: ALTER_SAVE, expectedBase: base, note: 'ALTER 저장', filename: 'alter-1.sql' }, 200);
  const other = await alter('ALTER 미리보기 — 옛 기준 버전(latestVersionNo 2)', ids.version.shop1, { script: ALTER_OTHER, dryRun: true }, 200);
  await alter('ALTER 저장 — 더 새 버전 있음 409', ids.version.shop1, { script: ALTER_OTHER, expectedBase: other.json.base }, 409);
  await alter('ALTER 미리보기 — 적용 실패 400(details)', ids.version.shop1, { script: 'ALTER TABLE orders ADD COLUMN amount int;', dryRun: true }, 400);
  await alter('ALTER 미리보기 — 변경 없음 400', ids.version.shop1, { script: 'ALTER TABLE orders ENGINE=InnoDB;', dryRun: true }, 400);
  await alter('ALTER 미리보기 — 빈 스크립트 zod 400', ids.version.shop1, { script: '', dryRun: true }, 400);
  await alter('ALTER 미리보기 — 문자셋 이름 zod 400', ids.version.shop1, { script: ALTER_OTHER, dryRun: true, defaults: { charset: 'utf8 mb4' } }, 400);
  await alter('ALTER 미리보기 — 파일 이름 .sql 아님 400', ids.version.shop1, { script: ALTER_OTHER, dryRun: true, filename: 'a.txt' }, 400);
  await alter('ALTER 미리보기 — MD 버전 400', ids.version.sampleMd, { script: ALTER_OTHER, dryRun: true }, 400);
  await alter('ALTER 미리보기 — viewer 403', ids.version.shop1, { script: ALTER_OTHER, dryRun: true }, 403, 'viewer');
  await alter('ALTER 미리보기 — 없는 버전 404', 9999, { script: ALTER_OTHER, dryRun: true }, 404);

  // 사용자 PATCH (그 사용자의 세션을 모두 지운다)
  const patch = (label, id, body, expect, as = 'admin') => call(label, { method: 'PATCH', path: `/api/users/${id}`, as, json: body, expect });
  await patch('사용자 고치기 — viewer 역할 그대로(세션 삭제)', ids.user.viewer, { role: 'viewer' }, 200);
  await call('고친 뒤 viewer 의 옛 세션 401', { path: '/api/auth/me', as: 'viewer', expect: 401 });
  await login(call, 'viewer', '로그인 viewer — 다시');
  await patch('사용자 고치기 — 마지막 admin 강등 409', ids.user.admin, { role: 'dba' }, 409);
  await patch('사용자 고치기 — 마지막 admin 비활성 409', ids.user.admin, { disabled: true }, 409);
  await patch('사용자 고치기 — 없는 사용자 404', 9999, { disabled: true }, 404);
  await patch('사용자 고치기 — 빈 본문 refine 400', ids.user.dba, {}, 400);
  await patch('사용자 고치기 — zod 이슈 셋', ids.user.dba, { role: 'root', disabled: 'yes', password: 'short' }, 400);
  await patch('사용자 고치기 — dba 403', ids.user.dba, { disabled: true }, 403, 'dba');
  await patch('사용자 고치기 — dba 비활성', ids.user.dba, { disabled: true }, 200);
  await call('비활성 사용자 로그인 401', { method: 'POST', path: '/api/auth/login', json: { username: ACCOUNTS.dba[0], password: ACCOUNTS.dba[1] }, expect: 401 });
  await patch('사용자 고치기 — dba 다시 활성', ids.user.dba, { disabled: false }, 200);
  await login(call, 'dba', '로그인 dba — 다시');

  // 로그아웃
  await call('로그아웃 viewer', { method: 'POST', path: '/api/auth/logout', as: 'viewer', expect: 200 });
  await call('로그아웃 뒤 viewer 의 옛 세션 401', { path: '/api/auth/me', as: 'viewer', expect: 401 });
  await call('로그아웃 — 세션 없음', { method: 'POST', path: '/api/auth/logout', expect: 200 });
  await call('로그아웃 — JSON 타입 + 빈 본문 400', { method: 'POST', path: '/api/auth/logout', headers: { 'content-type': 'application/json' }, body: '', expect: 400 });
  await login(call, 'viewer', '로그인 viewer — 로그아웃 뒤');

  // 만들고 지우는 Database·Schema (G1 에 남지 않는다)
  const temp = await call('Database 만들기 — 지울 것', { method: 'POST', path: '/api/databases', as: 'dba', json: { name: '임시 DB' }, expect: 201 });
  await call('Database 지우기 — 확인 이름 틀림 400', { method: 'DELETE', path: `/api/databases/${temp.json.id}`, as: 'dba', json: { confirmName: '임시' }, expect: 400 });
  await call('Database 지우기', { method: 'DELETE', path: `/api/databases/${temp.json.id}`, as: 'dba', json: { confirmName: '임시 DB' }, expect: 200 });
  await call('Database 고치기 — 지운 Database 404', { method: 'PATCH', path: `/api/databases/${temp.json.id}`, as: 'dba', json: { name: 'x' }, expect: 404 });
  const tmpVersion = versionOf(await upload(call, '업로드 — 지울 Schema', [meta('shop.sql', 'shop', 'shop_tmp')], [{ filename: 'shop.sql', ...SHOP }]));
  const tmpSchema = (await call('버전 (지울 Schema id 확인)', { path: `/api/versions/${tmpVersion}`, as: 'viewer', expect: 200 })).json.version.schemaId;
  await call('Schema 지우기 — 확인 이름 틀림 400', { method: 'DELETE', path: `/api/schemas/${tmpSchema}`, as: 'dba', json: { confirmName: 'shop' }, expect: 400 });
  await call('Schema 지우기 — 본문 없음 zod 400', { method: 'DELETE', path: `/api/schemas/${tmpSchema}`, as: 'dba', expect: 400 });
  await call('Schema 지우기', { method: 'DELETE', path: `/api/schemas/${tmpSchema}`, as: 'dba', json: { confirmName: 'shop_tmp' }, expect: 200 });
  await call('Schema 지우기 — 다시 지우면 404', { method: 'DELETE', path: `/api/schemas/${tmpSchema}`, as: 'dba', json: { confirmName: 'shop_tmp' }, expect: 404 });
  return { g3, ids };
}

// ---------- G4: 내보내기와 가져오기 ----------

const PREVIEW = '/api/databases/import/preview';
const IMPORT = '/api/databases/import';

// passphrase·file 을 null 로 주면 그 파트를 빼고 보낸다
function importer(call) {
  return (label, { path = PREVIEW, file = 'g4-multi.tdm', passphrase = PASSPHRASE, choices, extraParts = [], expect = 200, as = 'dba' } = {}) => {
    const parts = [
      ...(passphrase === null ? [] : [{ name: 'passphrase', value: passphrase }]),
      ...(choices === undefined ? [] : [{ name: 'choices', value: typeof choices === 'string' ? choices : JSON.stringify(choices) }]),
      ...extraParts,
      ...(file === null ? [] : [{ name: 'file', filename: file, golden: file }]),
    ];
    return call(label, { method: 'POST', path, as, multipart: parts, expect });
  };
}

async function exportG4(srv, ids) {
  const records = [];
  const call = client(srv, records);
  const exp = async (label, file, dbIds) => {
    const r = await call(label, { method: 'POST', path: '/api/databases/export', as: 'dba', json: { ids: dbIds, passphrase: PASSPHRASE }, expect: 200 });
    writeFileSync(join(OUT, file), r.res.body);
    r.record.body = { golden: file, bytes: r.res.body.length };
  };
  await exp('내보내기 — Database 하나(한글·이모지·/ 이름)', 'g4-single.tdm', [ids.db.customer]);
  await exp('내보내기 — Database 둘(DMS 쌍과 수동 rename 이 둘을 잇는다)', 'g4-multi.tdm', [ids.db.customer, ids.db.newapp]);
  await call('내보내기 — viewer 403', { method: 'POST', path: '/api/databases/export', as: 'viewer', json: { ids: [ids.db.customer], passphrase: PASSPHRASE }, expect: 403 });
  await call('내보내기 — zod 이슈(빈 ids, 암호 규칙 둘)', { method: 'POST', path: '/api/databases/export', as: 'dba', json: { ids: [], passphrase: 'a b' }, expect: 400 });
  await call('내보내기 — 없는 Database 404', { method: 'POST', path: '/api/databases/export', as: 'dba', json: { ids: [9999], passphrase: PASSPHRASE }, expect: 404 });
  return records;
}

// G1 상태의 서버에 같은 파일을 다시 넣는다 (이어 붙이기·덮어쓰기 판정과 오류 문구). 적용되는 요청은 보내지 않는다
async function importOnG1(srv) {
  const records = [];
  const imp = importer(client(srv, records));
  const customer = [...uidNames].find(([, name]) => name === CUSTOMER_DB)[0];
  await imp('미리보기 — 둘 다 이미 있음(append, up-to-date)');
  await imp('미리보기 — Database 하나 파일', { file: 'g4-single.tdm' });
  await imp('미리보기 — 덮어쓰기 선택(removed)', { choices: { [customer]: { mode: 'overwrite' } } });
  await imp('가져오기 — 덮어쓰기인데 확인 이름 없음 409(details=보고서)', { path: IMPORT, choices: { [customer]: { mode: 'overwrite' } }, expect: 409 });
  await imp('가져오기 — 이미 있는 Database 를 새로 만들기 400', { path: IMPORT, choices: { [customer]: { mode: 'create' } }, expect: 400 });
  await imp('미리보기 — 파일에 없는 uid 400', { choices: { ['0'.repeat(32)]: { mode: 'create' } }, expect: 400 });
  await imp('미리보기 — choices 키가 uid 형식 아님 zod 400', { choices: { x: { mode: 'create' } }, expect: 400 });
  await imp('미리보기 — choices 가 JSON 아님 400', { choices: 'not json', expect: 400 });
  await imp('미리보기 — 암호 틀림 400', { passphrase: 'Wrong-Pass#2026', expect: 400 });
  await imp('미리보기 — 암호 규칙(8자 미만) 400', { passphrase: 'short', expect: 400 });
  await imp('미리보기 — 암호 없음 400', { passphrase: null, expect: 400 });
  await imp('미리보기 — 파일 없음 400', { file: null, expect: 400 });
  await imp('미리보기 — .tdm 아님 400', { file: null, extraParts: [{ name: 'file', filename: 'x.tdm', text: 'not encrypted\n'.repeat(8) }], expect: 400 });
  await imp('미리보기 — 파일 둘 400', { extraParts: [{ name: 'file2', filename: 'b.tdm', golden: 'g4-single.tdm' }], expect: 400 });
  await imp('미리보기 — 필드 셋 413', { choices: '{}', extraParts: [{ name: 'extra', value: 'x' }], expect: 413 });
  await imp('미리보기 — viewer 403', { as: 'viewer', expect: 403 });
  return records;
}

// 빈 서버(admin 만)에 가져온다: 새로 만들기 → 적용 → 다시 적용(up-to-date) → 가져온 내용 읽기
async function importOnEmpty(srv) {
  const records = [];
  const call = client(srv, records);
  const importAs = importer(call);
  const imp = (label, opts = {}) => importAs(label, { as: 'admin', ...opts }); // 빈 서버에는 admin 만 있다
  await login(call, 'admin');
  await imp('빈 서버 미리보기 — Database 하나(짝 Database 가 없어 매핑이 빠진다)', { file: 'g4-single.tdm' });
  await imp('빈 서버 미리보기 — Database 둘');
  await imp('빈 서버 가져오기 — Database 둘', { path: IMPORT });
  await imp('다시 가져오기 — 모두 최신(up-to-date)', { path: IMPORT });
  await imp('다시 미리보기 — Database 하나 파일', { file: 'g4-single.tdm' });
  const tree = (await call('가져온 뒤 트리', { path: '/api/tree', as: 'admin', expect: 200 })).json;
  const versionIds = {};
  for (const d of tree) {
    for (const s of d.schemas) {
      const list = (await call(`가져온 뒤 버전 목록 ${d.name} › ${s.name}`, { path: `/api/schemas/${s.id}/versions`, as: 'admin', expect: 200 })).json;
      versionIds[s.name] = list[0].id;
      await call(`가져온 뒤 버전 ${d.name} › ${s.name}`, { path: `/api/versions/${list[0].id}`, as: 'admin', expect: 200 });
    }
  }
  const schemaIds = Object.fromEntries(tree.flatMap((d) => d.schemas.map((s) => [s.name, s.id])));
  await call('가져온 뒤 DMS 매핑 목록', { path: `/api/migrations?from=${schemaIds.legacy}&to=${schemaIds.newapp}`, as: 'admin', expect: 200 });
  await call('가져온 뒤 diff — DMS + 수동 rename', { path: `/api/diff?base=${versionIds.legacy}&target=${versionIds.newapp}`, as: 'admin', expect: 200 });
  await call('가져온 뒤 migration-flow', { path: `/api/migration-flow?base=${versionIds.legacy}&target=${versionIds.newapp}`, as: 'admin', expect: 200 });
  await call('가져온 뒤 links', { path: '/api/databases/links', as: 'admin', expect: 200 });
  await call('가져온 뒤 사용자 목록(업로더 계정은 만들지 않는다)', { path: '/api/users', as: 'admin', expect: 200 });
  return records;
}

// ---------- G2: G1 사본으로 띄운 서버의 읽기 응답 ----------

async function readG2(srv, ids) {
  const g2 = [];
  const call = client(srv, g2);
  for (const role of ['admin', 'dba', 'viewer']) await login(call, role, `G8 — G1 계정 ${role} 로그인`);
  for (const role of ['admin', 'dba', 'viewer']) await call(`내 정보 ${role}`, { path: '/api/auth/me', as: role, expect: 200 });
  await call('사용자 목록', { path: '/api/users', as: 'admin', expect: 200 });
  await call('사용자 목록 — 끝 슬래시', { path: '/api/users/', as: 'admin', expect: 200 });
  const tree = (await call('트리', { path: '/api/tree', as: 'viewer', expect: 200 })).json;
  const versions = [];
  for (const d of tree) {
    for (const s of d.schemas) {
      await call(`Schema ${d.name} › ${s.name}`, { path: `/api/schemas/${s.id}`, as: 'viewer', expect: 200 });
      const list = (await call(`버전 목록 ${d.name} › ${s.name}`, { path: `/api/schemas/${s.id}/versions`, as: 'viewer', expect: 200 })).json;
      versions.push(...list.map((v) => ({ id: v.id, derived: v.derivedFrom !== undefined, name: `${d.name} › ${s.name} v${v.versionNo}` })));
    }
  }
  const objectIds = new Set();
  for (const v of versions) {
    const detail = (await call(`버전 ${v.name}`, { path: `/api/versions/${v.id}`, as: 'viewer', expect: 200 })).json;
    for (const o of detail.objects) objectIds.add(o.objectId);
    await call(`원문 ${v.name}`, { path: `/api/versions/${v.id}/source`, as: 'viewer', expect: 200 });
    await call(`파생 정보 ${v.name}`, { path: `/api/versions/${v.id}/derivation`, as: 'viewer', expect: v.derived ? 200 : 404 });
    await call(`ALTER 기본값 ${v.name}`, { path: `/api/versions/${v.id}/alter-defaults`, as: 'viewer', expect: 200 });
  }
  for (const id of [...objectIds].sort((a, b) => a - b)) await call(`객체 이력 ${id}`, { path: `/api/objects/${id}/history`, as: 'viewer', expect: 200 });

  const v = ids.version;
  const diffs = [
    ['sample-app SQL → MD', v.sampleSql, v.sampleMd], ['shop v1 → v2(ALTER)', v.shop1, v.shop2], ['shop v2 → v1(역방향)', v.shop2, v.shop1],
    ['legacy → newapp(DMS + 수동 rename)', v.legacy, v.newapp], ['newapp → legacy(역방향)', v.newapp, v.legacy], ['rt v1 → v3(루틴)', v.rt1, v.rt3],
    ['같은 버전', v.shop1, v.shop1],
  ];
  for (const [name, base, target] of diffs) await call(`diff ${name}`, { path: `/api/diff?base=${base}&target=${target}`, as: 'viewer', expect: 200 });
  await call('diff — 끝 슬래시', { path: `/api/diff/?base=${v.rt1}&target=${v.rt3}`, as: 'viewer', expect: 200 });
  const migrations = (await call('DMS 매핑 목록 legacy → newapp', { path: `/api/migrations?from=${ids.schema.legacy}&to=${ids.schema.newapp}`, as: 'viewer', expect: 200 })).json;
  await call('DMS 매핑 목록 — 매핑 없는 쌍', { path: `/api/migrations?from=${ids.schema.shop}&to=${ids.schema.rt}`, as: 'viewer', expect: 200 });
  for (const m of migrations) await call(`DMS 매핑 원문 리비전 ${m.revision}`, { path: `/api/migrations/${m.id}/source`, as: 'viewer', expect: 200 });
  await call('migration-flow — 매핑 있음', { path: `/api/migration-flow?base=${v.legacy}&target=${v.newapp}`, as: 'viewer', expect: 200 });
  await call('migration-flow — 매핑 없음', { path: `/api/migration-flow?base=${v.shop1}&target=${v.shop2}`, as: 'viewer', expect: 200 });
  await call('links', { path: '/api/databases/links', as: 'dba', expect: 200 });

  // 대표 오류
  await call('401 익명 트리', { path: '/api/tree', expect: 401 });
  await call('401 익명 사용자 목록(scope 훅)', { path: '/api/users', expect: 401 });
  await call('401 익명 diff(scope 훅)', { path: `/api/diff?base=${v.shop1}&target=${v.shop2}`, expect: 401 });
  await call('403 dba 의 사용자 목록', { path: '/api/users', as: 'dba', expect: 403 });
  await call('403 viewer 의 links', { path: '/api/databases/links', as: 'viewer', expect: 403 });
  for (const path of ['/api/nope', '/api/schemas/9999', '/api/schemas/9999/versions', '/api/versions/9999', '/api/versions/9999/source', '/api/versions/9999/derivation',
    '/api/versions/9999/alter-defaults', '/api/objects/9999/history', '/api/migrations/9999/source', `/api/migrations?from=9999&to=${ids.schema.newapp}`,
    `/api/diff?base=9999&target=${v.shop1}`, `/api/migration-flow?base=9999&target=${v.shop1}`]) {
    await call(`404 ${path}`, { path, as: 'viewer', expect: 404 });
  }
  await call('404 scope 안의 없는 경로는 scope 훅 없이 404(익명)', { path: '/api/users/abc/def', expect: 404 });
  for (const [path, expect] of [['/api/schemas/abc', 400], ['/api/schemas/0', 400], ['/api/schemas/1.5', 400], ['/api/schemas/9007199254740993', 400],
    [`/api/schemas/%20${ids.schema.shop}`, 200], [`/api/schemas/0x${ids.schema.shop.toString(16)}`, 200], ['/api/diff', 400],
    [`/api/diff?base=${v.shop1}&base=${v.shop2}&target=${v.shop1}`, 400], [`/api/diff?base[]=${v.shop1}&target=${v.shop1}`, 400],
    [`/api/diff?base=+${v.shop1}&target=%20${v.shop2}`, 200], [`/api/migrations?from=${ids.schema.legacy}`, 400], ['/api/migration-flow?base=abc&target=1', 400]]) {
    await call(`zod·coerce ${path}`, { path, as: 'viewer', expect });
  }
  await call('414 경로 파라미터 101자', { path: `/api/schemas/${'1'.repeat(101)}`, as: 'viewer', expect: 414 });
  await call('415 application/xml', { method: 'POST', path: '/api/databases', as: 'dba', headers: { 'content-type': 'application/xml' }, body: '<x/>', expect: 415 });
  await call('400 text/plain 은 문자열로 받아 zod', { method: 'POST', path: '/api/databases', as: 'dba', headers: { 'content-type': 'text/plain' }, body: 'x', expect: 400 });
  await call('400 깨진 JSON', { method: 'POST', path: '/api/databases', as: 'dba', headers: { 'content-type': 'application/json' }, body: '{', expect: 400 });
  await call('400 __proto__ 키', { method: 'POST', path: '/api/databases', as: 'dba', headers: { 'content-type': 'application/json' }, body: '{"__proto__":{"x":1},"name":"p"}', expect: 400 });
  await call('400 짝 없는 서로게이트', { method: 'POST', path: '/api/databases', as: 'dba', headers: { 'content-type': 'application/json' }, body: '{"name":"\\ud800"}', expect: 400 });

  // 라우팅 경계 (웹 dist 가 있는 서버)
  await call('HEAD 익명 /api/auth/me', { method: 'HEAD', path: '/api/auth/me', expect: 401 });
  await call('HEAD 트리', { method: 'HEAD', path: '/api/tree', as: 'viewer', expect: 200 });
  for (const path of ['/api', '/api/', '/api?x=1', '/api/tree/']) await call(`404 ${path}`, { path, as: 'viewer', expect: 404 });
  await call('메서드 불일치 DELETE /api/tree 404', { method: 'DELETE', path: '/api/tree', as: 'dba', expect: 404 });
  await call('OPTIONS /api/tree 404', { method: 'OPTIONS', path: '/api/tree', expect: 404 });
  await call('PATCH /api/databases/links 는 :id 라우트 400', { method: 'PATCH', path: '/api/databases/links', as: 'dba', json: { name: 'x' }, expect: 400 });
  await call('/%61pi/tree 는 디코딩 뒤 매칭(익명 401)', { path: '/%61pi/tree', expect: 401 });
  for (const path of ['/API/tree', '//api/tree', '/%61pi/nope']) await call(`SPA 폴백 ${path}`, { path, expect: 200 });
  return g2;
}

// ---------- G7: 헤더 묶음·쿠키 문자열·rate limit ----------

function sessionDb(srv, fn) {
  const db = new DatabaseSync(join(srv.dataDir, 'tdm.db'));
  try {
    db.exec('PRAGMA busy_timeout = 5000');
    return fn(db);
  } finally {
    db.close();
  }
}
const setExpiry = (srv, iso) => sessionDb(srv, (db) => db.prepare('UPDATE sessions SET expires_at = ?').run(iso));
const sessionRows = (srv) => sessionDb(srv, (db) => db.prepare('SELECT expires_at FROM sessions').all());

async function headersG7(srv) {
  const records = [];
  const call = client(srv, records, { raw: true });
  await call('401 익명 API', { path: '/api/auth/me', expect: 401 });
  await login(call, 'admin', '쿠키 발급 — 로그인 200');
  await call('200 API JSON', { path: '/api/auth/me', as: 'admin', expect: 200 });
  // 연장: 남은 시간이 6시간 미만이면 DB 만 12시간으로 늘리고 쿠키는 다시 보내지 않는다
  setExpiry(srv, new Date(Date.now() + HOUR_MS).toISOString());
  const extended = await call('연장 응답 — 남은 시간 1시간(Set-Cookie 없음)', { path: '/api/auth/me', as: 'admin', expect: 200 });
  assert.equal(extended.res.headers['set-cookie'], undefined);
  const [row] = sessionRows(srv);
  assert.ok(Date.parse(row.expires_at) > Date.now() + 11 * HOUR_MS, `연장되지 않았습니다: ${row.expires_at}`);
  await call('403 CSRF 헤더 없음', { method: 'POST', path: '/api/databases', as: 'admin', csrf: false, json: { name: 'x' }, expect: 403 });
  await call('404 없는 API 경로', { path: '/api/nope', expect: 404 });
  await call('400 깨진 JSON(connection: close)', { method: 'POST', path: '/api/databases', as: 'admin', headers: { 'content-type': 'application/json' }, body: '{', expect: 400 });
  await call('415 application/xml', { method: 'POST', path: '/api/databases', as: 'admin', headers: { 'content-type': 'application/xml' }, body: '<x/>', expect: 415 });
  await call('414 경로 파라미터 101자(보안 헤더 없음)', { path: `/api/schemas/${'1'.repeat(101)}`, expect: 414 });
  await call('500 boundary 없는 multipart', { method: 'POST', path: '/api/uploads', as: 'admin', headers: { 'content-type': 'multipart/form-data' }, body: 'x', expect: 500 });
  const index = await call('정적 index.html', { path: '/', expect: 200 });
  for (const file of ['assets/app.js', 'assets/app.css', 'assets/icon.svg', 'assets/font.woff', 'assets/font.woff2']) await call(`정적 ${file}`, { path: `/${file}`, expect: 200 });
  const etag = index.res.headers.etag;
  await call('정적 304 If-None-Match', { path: '/', headers: { 'if-none-match': etag }, expect: 304 });
  await call('정적 206 Range', { path: '/assets/app.js', headers: { range: 'bytes=0-3' }, expect: 206 });
  await call('SPA 폴백', { path: '/db/1/schema/2?x=1', expect: 200 });
  await call('SPA 폴백 304', { path: '/db/1/schema/2?x=1', headers: { 'if-none-match': etag }, expect: 304 });
  await call('HEAD 정적', { method: 'HEAD', path: '/', expect: 200 });
  await call('HEAD 는 SPA 폴백 없음 404', { method: 'HEAD', path: '/db/1', expect: 404 });
  await call('쿠키 삭제 — 로그아웃', { method: 'POST', path: '/api/auth/logout', as: 'admin', expect: 200 });
  await call('쿠키 삭제 — 세션 없이 로그아웃', { method: 'POST', path: '/api/auth/logout', expect: 200 });
  await login(call, 'admin', '쿠키 발급 — 다시 로그인(만료 시험용)');
  setExpiry(srv, new Date(Date.now() - 1000).toISOString());
  await call('만료 세션 401(행 삭제, Set-Cookie 없음)', { path: '/api/auth/me', as: 'admin', expect: 401 });
  assert.equal(sessionRows(srv).length, 0);
  return records;
}

// 키(ip:소문자 사용자명)마다 1분 5회 고정 창. CSRF 403 은 세지 않고, zod 400·401 은 센다
async function rateLimitG7(srv) {
  const records = [];
  const call = client(srv, records, { raw: true });
  const attempt = (label, json, expect, extra = {}) => call(label, { method: 'POST', path: '/api/auth/login', json, expect, ...extra });
  for (let i = 1; i <= 5; i++) {
    const { record } = await attempt(`ghost 로그인 실패 ${i}회`, { username: 'ghost', password: 'wrong-password' }, 401);
    if (i === 1) FIRST_OF_KEY.add(record);
  }
  await attempt('ghost 로그인 6회 → 429', { username: 'ghost', password: 'wrong-password' }, 429);
  await attempt('GHOST(같은 키) → 429', { username: 'GHOST', password: 'wrong-password' }, 429);
  await attempt('ghost2(다른 키) 1회', { username: 'ghost2', password: 'wrong-password' }, 401);
  await attempt('CSRF 403 은 세지 않는다(헤더 없음)', { username: 'ghost3', password: 'wrong-password' }, 403, { csrf: false });
  await attempt('빈 사용자명 zod 400 은 ip 키로 센다', { username: '', password: 'x' }, 400);
  return records;
}

// ---------- G6: KAT ----------

const RECON = {
  password: 'scrypt$32768$8$1$AAECAwQFBgcICQoLDA0ODw==$swa2ZlujVvFGLHfxmzDxfKHUBqc+Y3WO9RxTnamEK9ZvjfxlSkC33ZPG4XWkzD+1hs8gzXFPpeu0vWVwhQ8vmg==',
  token: 'AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8',
  tokenHash: 'ea866a757e4c38babfa8127cbe9a409d3e1f93a00ff1488ff735fcf917afffd0',
  m1: ['{"tables":[{"columns":[{"name":"id","nullable":false,"type":"int"}],"fidelity":"full","kind":"table","name":"a"},{"columns":[{"name":"id","nullable":false,"type":"int"}],"fidelity":"full","kind":"table","name":"b"}],"views":[]}', '7dbef7e3543ea702570ae79e72b5e49069429c965ec730336fb725a90cad1a90'],
  m2: ['{"routines":[{"body":"BEGIN END","kind":"function","name":"a"},{"body":"BEGIN END","kind":"function","name":"B"},{"body":"BEGIN END","kind":"procedure","name":"p"}],"tables":[],"views":[]}', '59b7426efc1eed03fc7eadb8c196cfafdfd35690f5ce76918659e9d4473fab4d'],
  canonical: '{"10":1,"9":2,"a":[null,1.5,0,1e+21],"b":1,"é":"x"}',
  evidence: ['{"level":"incomplete","reason":"r","objects":["t"]}', '{"level":"complete","objects":[]}'],
  tdmV1: '54444d4501a317e12038ec948781b5e8d087df11ed0bfecccb4e3d3a1b2f777372012234d61c87fc7b895fba1c8050b3397b8a982348c96a899e4167',
  tdmNewKey: '8dba17d9d2e4b33eea8e7ce1d38b47748b689dd19d035c5a5037826c8530d387',
  tdmNew: '54444d4501000102030405060708090a0b0c0d0e0fa0a1a2a3a4a5a6a7a8a9aaab0efbe6ee5bfa7980454e165dbfaea32709e4c81f4fd9dafdf3fdea',
  disposition: [
    ['sample-app(10.0.0.15).sql', "attachment; filename=\"sample-app(10.0.0.15).sql\"; filename*=UTF-8''sample-app%2810.0.0.15%29.sql"],
    ['고객/A:1-20261208-2318.tdm', "attachment; filename=\"__/A:1-20261208-2318.tdm\"; filename*=UTF-8''%EA%B3%A0%EA%B0%9D%2FA%3A1-20261208-2318.tdm"],
    ['a"b\\c%d.sql', "attachment; filename=\"a_b_c_d.sql\"; filename*=UTF-8''a%22b%5Cc%25d.sql"],
    ['😀.sql', "attachment; filename=\"__.sql\"; filename*=UTF-8''%F0%9F%98%80.sql"],
    ["it's*~!.sql", "attachment; filename=\"it's*~!.sql\"; filename*=UTF-8''it%27s%2A~!.sql"],
    ['tab\tname.sql', "attachment; filename=\"tab_name.sql\"; filename*=UTF-8''tab%09name.sql"],
  ],
};

const hex = (b) => Buffer.from(b).toString('hex');
const seq = (n, start = 0) => Buffer.from(Array.from({ length: n }, (_, i) => start + i));
const sha256Hex = (data) => createHash('sha256').update(data).digest('hex');

async function passwordKat() {
  const params = { N: 2 ** 15, r: 8, p: 1, keyLen: 64, saltLen: 16, maxmem: 64 * 1024 * 1024 };
  const salt = seq(16);
  const hash = scryptSync('password-1234', salt, params.keyLen, { N: params.N, r: params.r, p: params.p, maxmem: params.maxmem });
  const stored = ['scrypt', params.N, params.r, params.p, salt.toString('base64'), hash.toString('base64')].join('$');
  assert.equal(stored, RECON.password);
  const parts = stored.split('$');
  const swap = (i, value) => parts.map((p, j) => (j === i ? value : p)).join('$');
  const cases = [
    ['그대로', stored, 'password-1234'], ['비밀번호 다름', stored, 'password-1235'],
    ['N 을 0x8000 으로(Number())', swap(1, '0x8000'), 'password-1234'], ['hash 패딩 없음', swap(5, parts[5].replace(/=+$/, '')), 'password-1234'],
    ['hash 를 base64url 로', swap(5, parts[5].replaceAll('+', '-').replaceAll('/', '_')), 'password-1234'], ['salt 패딩 없음', swap(4, parts[4].replace(/=+$/, '')), 'password-1234'],
    ['N=16384', swap(1, '16384'), 'password-1234'], ['조각 7개', `${stored}$x`, 'password-1234'], ['bcrypt 접두', swap(0, 'bcrypt'), 'password-1234'],
    ['salt 15바이트', swap(4, seq(15).toString('base64')), 'password-1234'], ['빈 문자열', '', 'password-1234'],
  ];
  const verify = [];
  for (const [note, value, password] of cases) verify.push({ note, stored: value, password, node: await verifyPassword(password, value) });
  assert.deepEqual(verify.map((c) => c.node), [true, false, true, true, true, true, false, false, false, false, false]);
  return { params, vectors: [{ password: 'password-1234', saltHex: hex(salt), stored }], verify };
}

function hashKat() {
  const T = (name) => ({ kind: 'table', name, fidelity: 'full', columns: [{ name: 'id', type: 'int', nullable: false }] });
  const R = (kind, name) => ({ kind, name, body: 'BEGIN END' });
  // m3: UTF-16 코드 유닛 순('😀' D83D < 'ｚ' FF5A)과 코드 포인트 순(ｚ < 😀)이 갈리는 이름
  const utf16Sorted = canonicalJson({ tables: [T('😀'), T('ｚ')], views: [] });
  const models = [
    { name: 'm1', model: { name: 's', tables: [T('b'), T('a')], views: [], routines: [] }, canonical: RECON.m1[0], expected: RECON.m1[1] },
    { name: 'm2', model: { name: 's', tables: [], views: [], routines: [R('procedure', 'p'), R('function', 'B'), R('function', 'a')] }, canonical: RECON.m2[0], expected: RECON.m2[1] },
    { name: 'm3', model: { name: 's', tables: [T('ｚ'), T('😀')], views: [], routines: [] }, canonical: utf16Sorted },
  ].map(({ name, model, canonical, expected }) => {
    const hash = modelHash(model);
    assert.equal(sha256Hex(canonical), hash, `${name} 해시 입력이 다릅니다`);
    if (expected) assert.equal(hash, expected);
    return { name, model, canonical, modelHash: hash };
  });
  const canonicalInput = '{"b":1,"a":[null,1.5,-0,1e21],"é":"x","10":1,"9":2}';
  const canonical = canonicalJson(JSON.parse(canonicalInput));
  assert.equal(canonical, RECON.canonical);
  const decode = (bytes) => new TextDecoder('utf-8', { fatal: true }).decode(bytes); // uploads.ts 와 같다: 앞 BOM 하나를 뗀다
  const text = Buffer.from('/* Database : x */\n');
  const sources = [text, Buffer.concat([BOM, text]), Buffer.concat([BOM, BOM, Buffer.from('x')])].map((b) => ({ bytesHex: hex(b), text: decode(b), sha256: sha256(decode(b)) }));
  assert.equal(sources[0].sha256, sources[1].sha256);
  const object = T('a');
  // 세션 토큰: randomBytes(32) 의 base64url(43자) 문자열 자체를 sha256 한다
  const token = seq(32).toString('base64url');
  assert.equal(token, RECON.token);
  assert.equal(sha256Hex(token), RECON.tokenHash);
  return {
    modelHash: models,
    canonicalJson: [{ inputJson: canonicalInput, output: canonical, note: 'inputJson 은 JSON 원문이다(-0 을 살리려고). JS undefined 는 JSON 으로 적을 수 없어 뺐다(배열 안 undefined → null, 객체 값 undefined → 키 없음)' }],
    sourceSha256: sources,
    contentHash: [{ object, canonical: canonicalJson(object), sha256: sha256(canonicalJson(object)) }],
    sessionToken: [{ bytesHex: hex(seq(32)), token, tokenHash: sha256Hex(token) }],
  };
}

function evidenceKat() {
  const cases = [
    { level: 'incomplete', reason: 'r', objects: ['t'] },
    { level: 'complete', objects: [] },
    { level: 'unknown', reason: 'q" b\\ c\u0001\b\f\n\r\t \u2028 \u007f 한글 😀', objects: ['é', '😀'] },
  ].map((input) => ({ input, json: evidenceJson(input) }));
  assert.deepEqual(cases.slice(0, 2).map((c) => c.json), RECON.evidence);
  return cases;
}

// .tdm: MAGIC 'TDME' + 형식 1 + salt 16 + IV 12 + AES-256-GCM 암호문 + 태그 16, AAD 는 앞 33바이트, 키는 scrypt N=2^17
function tdmVector(passphrase, plain, salt, iv) {
  const key = scryptSync(Buffer.from(passphrase, 'utf8'), salt, 32, { N: 2 ** 17, r: 8, p: 1, maxmem: 256 * 1024 * 1024 });
  const header = Buffer.concat([Buffer.from('TDME', 'ascii'), Buffer.from([1]), salt, iv]);
  const cipher = createCipheriv('aes-256-gcm', key, iv);
  cipher.setAAD(header);
  const ciphertext = Buffer.concat([cipher.update(plain), cipher.final()]);
  const tag = cipher.getAuthTag();
  return { passphrase, plaintextHex: hex(plain), saltHex: hex(salt), ivHex: hex(iv), keyHex: hex(key), ciphertextHex: hex(ciphertext), tagHex: hex(tag), fileHex: hex(Buffer.concat([header, ciphertext, tag])) };
}

async function decryptOutcome(dir, fileHex, passphrase) {
  const src = join(dir, 'in.tdm');
  const dest = join(dir, 'out.tdm');
  writeFileSync(src, Buffer.from(fileHex, 'hex'));
  try {
    await decryptBundleFile(src, dest, passphrase);
    return { plaintextHex: hex(readFileSync(dest)) };
  } catch (e) {
    return { status: e.status, error: e.message };
  } finally {
    rmSync(dest, { force: true });
  }
}

async function tdmKat(dir) {
  const plain = Buffer.from('TDM KAT v1\n');
  const pass = 'Kat-Vector#2026';
  const vectors = [
    { name: '기존 KAT(transfer-crypto.test.ts)', ...tdmVector(pass, plain, Buffer.from('a317e12038ec948781b5e8d087df11ed', 'hex'), Buffer.from('0bfecccb4e3d3a1b2f777372', 'hex')) },
    { name: '고정 salt·IV', ...tdmVector(pass, plain, seq(16), seq(12, 0xa0)) },
    { name: '빈 평문(49바이트 파일)', ...tdmVector(pass, Buffer.alloc(0), seq(16), seq(12, 0xa0)) },
  ];
  assert.equal(vectors[0].fileHex, RECON.tdmV1);
  assert.equal(vectors[1].keyHex, RECON.tdmNewKey);
  assert.equal(vectors[1].fileHex, RECON.tdmNew);
  for (const v of vectors) assert.deepEqual(await decryptOutcome(dir, v.fileHex, pass), { plaintextHex: v.plaintextHex });
  const file = Buffer.from(vectors[1].fileHex, 'hex');
  const withByte = (offset, value) => {
    const copy = Buffer.from(file);
    copy[offset] = value;
    return hex(copy);
  };
  const rejects = [
    ['48바이트(머리+태그보다 짧음)', hex(file.subarray(0, 48)), pass],
    ['MAGIC 다름', withByte(3, 'X'.charCodeAt(0)), pass],
    ['형식 번호 2', withByte(4, 2), pass],
    ['암호문 1비트 변조', withByte(33, file[33] ^ 0x01), pass],
    ['태그 1비트 변조', withByte(file.length - 1, file[file.length - 1] ^ 0x01), pass],
    ['암호 틀림', vectors[1].fileHex, 'Wrong-Vector#2026'],
  ];
  const decryptErrors = [];
  for (const [note, fileHex, passphrase] of rejects) decryptErrors.push({ note, fileHex, passphrase, ...(await decryptOutcome(dir, fileHex, passphrase)) });
  assert.ok(decryptErrors.every((e) => e.status === 400), JSON.stringify(decryptErrors));
  const passphraseRules = ['short', 'a b', 'x'.repeat(1025), '한글한글한글한글', '😀😀😀😀', 'ok-pass!', PASSPHRASE].map((input) => {
    const result = PassphraseSchema.safeParse(input);
    return { input, ok: result.success, messages: result.success ? [] : result.error.issues.map((i) => i.message) };
  });
  return { scrypt: { N: 2 ** 17, r: 8, p: 1, keyLen: 32, maxmem: 256 * 1024 * 1024 }, aadBytes: 33, overheadBytes: 49, vectors, decryptErrors, passphraseRules };
}

async function katG6(dir) {
  const contentDisposition = RECON.disposition.map(([filename, expected]) => {
    assert.equal(attachment(filename), expected);
    return { filename, header: expected };
  });
  contentDisposition.push({ filename: `${CUSTOMER_DB}-20261209-0930.tdm`, header: attachment(`${CUSTOMER_DB}-20261209-0930.tdm`) });
  return { password: await passwordKat(), ...hashKat(), evidenceJson: evidenceKat(), tdm: await tdmKat(dir), contentDisposition };
}

// ---------- 확인 ----------

// 기동이 G1 을 바꾸지 않는지(backfill no-op) 보려고 표 내용을 문자열로 뜬다 (sessions 는 로그인 때문에 뺀다)
function dumpTables(file) {
  const db = new DatabaseSync(file, { readOnly: true });
  try {
    const names = db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'sessions' ORDER BY name").all().map((r) => r.name);
    return JSON.stringify(names.map((n) => [n, db.prepare(`SELECT * FROM "${n}" ORDER BY rowid`).all()]));
  } finally {
    db.close();
  }
}

function inspectG1(file) {
  const db = new DatabaseSync(file, { readOnly: true });
  try {
    const value = (sql) => Object.values(db.prepare(sql).get())[0];
    uidNames = new Map(db.prepare('SELECT uid, name FROM databases ORDER BY id').all().map((r) => [r.uid, r.name]));
    return {
      userVersion: value('PRAGMA user_version'), journalMode: value('PRAGMA journal_mode'), applicationId: value('PRAGMA application_id'),
      tables: value("SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"),
      databases: value('SELECT count(*) FROM databases'), versions: value('SELECT count(*) FROM schema_versions'), users: value('SELECT count(*) FROM users'),
    };
  } finally {
    db.close();
  }
}

// 정찰 §1.1 의 모든 GET 이 G2 에 성공 기록을 갖고, 변경 라우트는 G2·G3·G4 어딘가에 성공 기록을 갖는다. G2 에 대표 오류가 있다
function checkCoverage(sets) {
  const count = (records, no) => records.filter((r) => r.route === no).length;
  const succeeded = (records, no) => records.some((r) => r.route === no && r.status < 300);
  const writes = [...sets.g2, ...sets.g3, ...sets.g4];
  const missing = ROUTES.filter(([no, method]) => !succeeded(method === 'GET' ? sets.g2 : writes, no)).map(([no]) => no);
  assert.deepEqual(missing, [], `성공 기록이 없는 라우트: ${missing}`);
  const statuses = new Set(sets.g2.map((r) => r.status));
  for (const status of [400, 401, 403, 404, 414, 415]) assert.ok(statuses.has(status), `G2 에 ${status} 가 없습니다`);
  assert.ok(sets.g2.some((r) => r.status === 400 && r.body?.details), 'G2 에 zod 400 이 없습니다');
  return ROUTES.map(([no, method, , path]) => `| ${no} | ${method} ${path} | ${count(sets.g2, no)} | ${count(sets.g3, no)} | ${count(sets.g4, no)} |`);
}

function versionsInfo() {
  const pkg = (name) => JSON.parse(readFileSync(join(ROOT, 'node_modules', name, 'package.json'), 'utf8')).version;
  return {
    node: process.versions.node, sqlite: process.versions.sqlite,
    ...Object.fromEntries(['fastify', 'zod', '@fastify/cookie', '@fastify/helmet', '@fastify/multipart', '@fastify/rate-limit', '@fastify/static', 'tsx'].map((n) => [n, pkg(n)])),
  };
}

// ---------- 실행 ----------

async function main() {
  mkdirSync(OUT, { recursive: true });
  const tmpRoot = mkdtempSync(join(tmpdir(), 'tdm-golden-'));
  childTmp = join(tmpRoot, 'tmp');
  webDist = join(tmpRoot, 'web');
  mkdirSync(childTmp);
  makeWebDist(webDist);
  const started = Date.now();
  try {
    // G3 → G1
    const dirA = join(tmpRoot, 'a');
    await seedAdmin(dirA);
    const a = await startServer(dirA);
    const { g3, ids } = await buildG1(a);
    console.log(`G3 ${g3.length}건 (${Date.now() - started}ms)`);
    const g1File = join(OUT, 'g1-tdm.sqlite');
    await backup(dirA, g1File);
    const g1 = inspectG1(g1File);
    // G4 내보내기와 G1 상태 서버에 다시 넣기
    const exports = await exportG4(a, ids);
    const onG1 = await importOnG1(a);
    await stopServer(a);

    // G2: G1 사본으로 띄운 서버
    const dirB = join(tmpRoot, 'b');
    mkdirSync(dirB);
    copyFileSync(g1File, join(dirB, 'tdm.db'));
    const before = dumpTables(join(dirB, 'tdm.db'));
    const b = await startServer(dirB);
    const g2 = await readG2(b, ids);
    await stopServer(b);
    assert.equal(dumpTables(join(dirB, 'tdm.db')), before, 'G1 으로 기동하고 읽은 뒤 표 내용이 바뀌었습니다(sessions 제외)');

    // G4: 빈 서버에 가져오기
    const dirC = join(tmpRoot, 'c');
    await seedAdmin(dirC);
    const c = await startServer(dirC);
    const onEmpty = await importOnEmpty(c);
    await stopServer(c);

    // G7: 두 모드
    const g7 = {};
    for (const [mode, secure] of [['secure', true], ['insecure', false]]) {
      const dir = join(tmpRoot, mode);
      await seedAdmin(dir);
      const srv = await startServer(dir, { secure });
      g7[mode] = await headersG7(srv);
      if (!secure) g7.rateLimit = await rateLimitG7(srv);
      await stopServer(srv);
    }

    const kat = await katG6(tmpRoot);
    const g4 = { exports, importOnG1: onG1, importOnEmpty: onEmpty };
    const coverage = checkCoverage({ g2, g3, g4: [...exports, ...onG1, ...onEmpty] });

    writeRecords('g2-read.json', g2);
    writeRecords('g3-write.json', g3);
    writeRecords('g4-transfer.json', g4);
    writeRecords('g7-headers.json', g7);
    writeFileSync(join(OUT, 'g6-kat.json'), `${JSON.stringify(kat, null, 2)}\n`);

    console.log(JSON.stringify({ versions: versionsInfo(), g1, counts: { g2: g2.length, g3: g3.length, g4: exports.length + onG1.length + onEmpty.length, g7: Object.values(g7).flat().length } }, null, 2));
    console.log(['| # | 라우트 | G2 | G3 | G4 |', '|---|---|---|---|---|', ...coverage].join('\n'));
    for (const f of ['g1-tdm.sqlite', 'g2-read.json', 'g3-write.json', 'g4-single.tdm', 'g4-multi.tdm', 'g4-transfer.json', 'g6-kat.json', 'g7-headers.json']) {
      console.log(`${f}\t${statSync(join(OUT, f)).size}`);
    }
    console.log(`완료 (${Date.now() - started}ms)`);
  } finally {
    for (const child of children) child.kill('SIGKILL');
    rmSync(tmpRoot, { recursive: true, force: true });
  }
}

await main();
