// PostgreSQL 실증 테스트 공용: 대상 서버(13·17·18), 컨테이너 안 psql 로 SQL 실행, td-export 로 다시 내보내 읽기
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { pgParseDump, type PgParsedDump } from '../src';

// 포트는 PG13_PORT·PG17_PORT·PG18_PORT 로 바꿀 수 있다 (기본 55613·55617·55618 — docker-compose.test.yml)
function portOf(env: string | undefined, fallback: number): number {
  if (env === undefined || env === '') return fallback;
  const port = Number(env);
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error(`잘못된 PostgreSQL 포트: ${env}`);
  return port;
}

// 컨테이너는 PG13_CONTAINER 등으로 바꿀 수 있다 (CI 는 service 컨테이너 id). '-' 로 시작하면 docker 가 옵션으로 읽으므로 이름·id 꼴만 받는다
function containerOf(env: string | undefined, fallback: string): string {
  if (env === undefined || env === '') return fallback;
  if (!/^[A-Za-z0-9][A-Za-z0-9_.-]*$/.test(env)) throw new Error(`잘못된 PostgreSQL 컨테이너: ${env}`);
  return env;
}

export const PG_TARGETS = [13, 17, 18].map((major) => ({
  name: `PostgreSQL ${major}`,
  major,
  port: portOf(process.env[`PG${major}_PORT`], 55600 + major),
  container: containerOf(process.env[`PG${major}_CONTAINER`], `tdm-pg-it-${major}`),
}));

const repoFile = (rel: string) => readFileSync(fileURLToPath(new URL(`../../../${rel}`, import.meta.url)), 'utf8');

// testdata/pg 의 v1·v2 스크립트
export const script = (name: string): string => repoFile(`testdata/pg/scripts/${name}`);

// testdata/pg 의 td-export 0.1.59 샘플 (서버 버전마다 포트 554NN 의 shop DB 에서 내보낸 스키마 파일)
export const sample = (major: number, version: 'v1' | 'v2', schema: string): string =>
  repoFile(`testdata/pg/td-export-0.1.59/pg${major}/${version}/${schema}(127.0.0.1_554${major}@shop).sql`);

// 서버와 같은 판의 psql 로 컨테이너 안에서 실행한다. 오류 문장에서 멈추고(ON_ERROR_STOP) psql 의 오류 글과 함께 던진다
export function psql(container: string, db: string, sql: string): void {
  execFileSync('docker', ['exec', '-i', container, 'psql', '-X', '-q', '-v', 'ON_ERROR_STOP=1', '-U', 'postgres', '-d', db, '-f', '-'], { input: sql, stdio: 'pipe' });
}

// 실행 파일이 없으면 맨 ENOENT 대신 TD_EXPORT 설정 방법을 알려 준다
function runTdExport(args: string[], env: NodeJS.ProcessEnv): void {
  const bin = process.env.TD_EXPORT || 'td-export';
  try {
    execFileSync(bin, args, { input: '\n\n', stdio: 'pipe', env });
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code !== 'ENOENT') throw e;
    throw new Error(`td-export 를 찾을 수 없습니다 (${bin}). 0.1.59 바이너리를 PATH 에 두거나 TD_EXPORT=/경로/td-export 로 지정하세요`);
  }
}

// td-export 로 db 의 모든 스키마를 SQL 로 내보내 읽는다 (testdata/pg/scripts/export.sh 와 같은 인자). 키는 정의서 머리의 스키마 이름
export function exportSchemas(port: number, db: string): Map<string, PgParsedDump> {
  const dir = mkdtempSync(join(tmpdir(), 'tdm-pg-it-'));
  try {
    // --target-db·--except-tables 를 주지 않으면 stdin 으로 묻는다: 빈 줄 두 개 = 전체 스키마, 제외 없음. 비밀번호는 환경변수로만 넘긴다
    runTdExport(['--db-type', 'postgresql', '--endpoint', '127.0.0.1', '--port', String(port), '--user', 'postgres',
      '--database', db, '--ssl-mode', 'disable', '--output', 'sql', '--output-dir', dir], { ...process.env, TD_EXPORT_PASSWORD: 'test' });
    // 스키마 파일만 읽는다 (.cross-schema-fk.sql 은 비교하지 않는다 — 설계 §4.3)
    const files = readdirSync(dir).filter((f) => f.endsWith(').sql'));
    return new Map(files.map((f) => {
      const parsed = pgParseDump(readFileSync(join(dir, f), 'utf8'));
      return [parsed.model.name, parsed];
    }));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
