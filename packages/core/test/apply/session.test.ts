import { describe, expect, it } from 'vitest';
import { ApplyFailure, applyScript, parseSqlDump, resolveSqlMode, type ApplyResult } from '../../src';
import { DEFAULT_SQL_MODE, RE_EXPORT, tdExport } from '../helpers';

// SET 문 하나하나의 처리(applySet)는 Rust 시험이 본다 (crates/tdm-core/src/apply/session/tests.rs). 여기서는 공개 함수로 본다
const empty = { name: 'shop', tables: [], views: [], routines: [] };

const messageOf = (fn: () => unknown): string => {
  try {
    fn();
  } catch (e) {
    return (e as Error).message;
  }
  throw new Error('예외가 나지 않았습니다');
};

// 처음 세션 SQL_MODE(ApplyOptions.sqlMode — 리뷰 5회차 M-1)와 서버의 기준 버전 루틴 SQL_MODE 짐작도 SET SQL_MODE = '…' 와 같은 검사·순서를 쓴다
describe('resolveSqlMode', () => {
  it('SET SQL_MODE 처럼 대문자·MySQL 순서로 맞추고 중복·빈 항목을 지운다', () => {
    expect(resolveSqlMode('no_zero_date,,strict_trans_tables,NO_ZERO_DATE')).toBe('STRICT_TRANS_TABLES,NO_ZERO_DATE');
    expect(resolveSqlMode('')).toBe('');
    expect(resolveSqlMode(DEFAULT_SQL_MODE)).toBe(DEFAULT_SQL_MODE);
  });

  it.each([['NO_SUCH_MODE'], ['ANSI'], ['TRADITIONAL'], ['REAL_AS_FLOAT'], ['ANSI_QUOTES']])('%s 는 SET SQL_MODE 와 같이 ApplyFailure 다', (mode) => {
    expect(() => resolveSqlMode(mode)).toThrow(ApplyFailure);
    const set = applyScript(empty, `SET SQL_MODE = '${mode}';`, { schemaName: 'shop' });
    expect(set).toMatchObject({ ok: false, error: { index: 1, reason: messageOf(() => resolveSqlMode(mode)) } });
  });
});

// 세션 time_zone 과 TIMESTAMP 리터럴 기본값 (리뷰 3회차 M-1·4회차 M-1, 8.0.46·8.4.11 실측): MySQL 은 TIMESTAMP 리터럴 기본값을 쓰는 세션의 시간대에서 UTC 로 바꿔 저장하고,
// SHOW CREATE 는 읽는 세션의 시간대로 다시 바꿔 찍는다 ('+09:00' 세션의 DEFAULT '2020-01-01 09:00:00' 을 UTC 세션에서 읽으면 '2020-01-01 00:00:00'). td-export 는 UTC 세션
// (sqlx 기본값 time_zone='+00:00')에서 읽으므로 기준 버전의 값은 UTC 글자다. 스크립트가 앞에서 세션 time_zone 을 UTC 로 정한 뒤의 값은 쓴 그대로 받고, 그 밖(정하지 않아 서버
// 시간대인 세션, 다른 시간대, 변수로 되돌린 시간대)은 서버가 저장한 값을 알 수 없어 RE_EXPORT 로 거부한다
describe('세션 time_zone 과 TIMESTAMP 리터럴 기본값', () => {
  const base = parseSqlDump(tdExport('CREATE TABLE `ev` (\n  `id` int NOT NULL,\n  `ts` timestamp NULL DEFAULT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;')).model;
  const run = (script: string) => applyScript(base, script, { schemaName: 'shop' });
  const UTC_ZONES = [
    "/*!40103 SET TIME_ZONE='+00:00' */;", "SET time_zone = '+00:00';", "SET time_zone = '+0:00';", "SET time_zone = '-00:00';", 'SET time_zone = "+00:00";',
    "SET @@session.time_zone = 'UTC';", "SET LOCAL time_zone = 'gmt';", 'SET time_zone = UTC;', "SET NAMES utf8mb4, time_zone = '+00:00';", "SET time_zone = '+09:00'; SET time_zone = '+00:00';",
  ];
  const OTHER_ZONES = [
    "SET time_zone = '+09:00';", "SET @@session.time_zone = 'SYSTEM';", "SET LOCAL TIME_ZONE = 'Asia/Seoul';", "SET time_zone = '+00:30';",
    "SET GLOBAL time_zone = '+00:00';", "SET time_zone = '+00:00'; SET time_zone = DEFAULT;", "SET @tz = '+00:00'; SET time_zone = @tz;",
  ];
  // @@time_zone 으로 되돌린 시간대: 이 도구는 time_zone 의 값을 따라가지 않아 @@time_zone 은 모르는 값이고, 안내는 그 값으로 정한 SET 을 밝힌다 (리뷰 11회차 R11-3) — [시간대 문장, 정한 SET]
  const UNKNOWN_ZONES: [string, string][] = [
    ['SET @@time_zone = @@time_zone;', 'SET @@time_zone = @@time_zone'],
    ["/*!40103 SET @OLD_TIME_ZONE=@@TIME_ZONE */; /*!40103 SET TIME_ZONE='+00:00' */; /*!40103 SET TIME_ZONE=@OLD_TIME_ZONE */;", 'SET TIME_ZONE=@OLD_TIME_ZONE'],
  ];
  // [문장, 테이블, 컬럼, 모델에 남는 기본값]
  const LITERALS: [string, string, string, string][] = [
    ["CREATE TABLE ev2 (id INT PRIMARY KEY, starts_at TIMESTAMP NOT NULL DEFAULT '2020-01-01 09:00:00');", 'ev2', 'starts_at', "'2020-01-01 09:00:00'"],
    ["ALTER TABLE ev ADD starts_at TIMESTAMP NOT NULL DEFAULT '2020-01-01 09:00:00';", 'ev', 'starts_at', "'2020-01-01 09:00:00'"],
    ["ALTER TABLE ev MODIFY ts TIMESTAMP NULL DEFAULT '2020-01-01 09:00';", 'ev', 'ts', "'2020-01-01 09:00:00'"],
    ["ALTER TABLE ev CHANGE ts starts_at TIMESTAMP(3) NULL DEFAULT '2020-01-01 09:00:00';", 'ev', 'starts_at', "'2020-01-01 09:00:00.000'"],
    ["ALTER TABLE ev ALTER COLUMN ts SET DEFAULT '2020-01-01 09:00:00';", 'ev', 'ts', "'2020-01-01 09:00:00'"],
  ];
  const statementCount = (zone: string) => zone.split(';').length - 1; // 시간대 문장들 (값에 ';' 가 없다)
  const defaultOf = (r: ApplyResult, table: string, column: string) => (r.ok ? r.model.tables.find((t) => t.name === table)?.columns.find((c) => c.name === column)?.default : undefined);
  const expectUnknownZone = (r: ApplyResult, index: number) => {
    expect(r).toMatchObject({ ok: false, error: { index, reason: expect.stringContaining('서버의 시간대를 알 수 없어') } });
    if (!r.ok) expect(r.error.reason.endsWith(RE_EXPORT), r.error.reason).toBe(true);
  };

  it.each(UTC_ZONES.flatMap((zone) => LITERALS.map((l) => [zone, ...l])))('%s 뒤의 %s 는 쓴 값을 UTC 그대로 받는다', (zone, stmt, table, column, expected) => {
    const r = run(`${zone}\n${stmt}`);
    expect(r).toMatchObject({ ok: true, applied: 1 });
    expect(defaultOf(r, table, column)).toBe(expected);
  });

  it.each(LITERALS)('time_zone 을 정하지 않은 스크립트(서버 시간대 세션)의 %s 는 RE_EXPORT 로 거부한다', (stmt) => {
    expectUnknownZone(run(stmt), 1);
  });

  it.each(OTHER_ZONES.flatMap((zone) => LITERALS.map(([stmt]) => [zone, stmt])))('%s 뒤의 %s 는 RE_EXPORT 로 거부한다', (zone, stmt) => {
    expectUnknownZone(run(`${zone}\n${stmt}`), statementCount(zone) + 1);
  });

  it.each(UNKNOWN_ZONES.flatMap(([zone, set]) => LITERALS.map(([stmt]) => [zone, set, stmt])))('%s 뒤의 %s 문장이 정한 시간대에서 %s 는 RE_EXPORT 로 거부한다', (zone, set, stmt) => {
    const r = run(`${zone}\n${stmt}`);
    expect(r).toMatchObject({ ok: false, error: { index: statementCount(zone) + 1, reason: expect.stringContaining(`앞의 \`${set}\` 문장이 세션 시간대를 알 수 없는 값으로 정해`) } });
    if (!r.ok) expect(r.error.reason).toContain('시스템 변수 @@time_zone 의 값은 이 도구가 따라가지 않아 알 수 없습니다');
    if (!r.ok) expect(r.error.reason.endsWith(RE_EXPORT), r.error.reason).toBe(true);
  });

  it('거부 안내는 스크립트를 고치라고 하지 않는다 — 스크립트는 이미 서버 시간대로 실행됐다', () => {
    const r = run(LITERALS[1][0]);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.reason).not.toContain('time_zone');
  });

  it('CURRENT_TIMESTAMP·NULL 기본값과 DATETIME 리터럴은 시간대를 타지 않아 받는다', () => {
    const stmt = "ALTER TABLE ev ADD a TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, ADD b TIMESTAMP NULL DEFAULT NULL, ADD c DATETIME NOT NULL DEFAULT '2020-01-01 00:00:00', ALTER COLUMN ts SET DEFAULT NULL;";
    expect(run(stmt)).toMatchObject({ ok: true, applied: 1 });
    expect(run(`SET time_zone = '+09:00';\n${stmt}`)).toMatchObject({ ok: true, applied: 1 });
  });

  it('없는 날짜는 시간대와 상관없이 1067 이다', () => {
    expect(run("ALTER TABLE ev ALTER COLUMN ts SET DEFAULT '2020-02-30 00:00:00';")).toMatchObject({ ok: false, error: { index: 1, reason: expect.stringContaining('(MySQL 1067)') } });
  });
});

// 리뷰 9회차 (Claude 참고 2)·10회차 (참고 3·4): 트랜잭션 특성(SET [GLOBAL|SESSION|LOCAL|PERSIST|PERSIST_ONLY] TRANSACTION … — PERSIST 꼴도 MySQL 이 받는다, 8.0.46·8.4.11 실측)·
// 활성 역할(SET ROLE …)·계정의 기본 역할(SET DEFAULT ROLE … TO …)·스레드의 자원 그룹(SET RESOURCE GROUP rg [FOR id …])은 스키마와 이 도구가 따라가는 세션 값을 바꾸지 않아
// 무시한다. 키워드 뒤에 아무것도 없으면 MySQL 처럼 1064 다. 그 밖에 '변수 = 값' 꼴이 아닌 SET 은 ':' 필요 대신 알아보기 쉬운 안내로 거부한다
describe('스키마와 상관없는 SET', () => {
  it('스크립트 안에서도 적용한 문장 수에 세지 않고 넘어간다', () => {
    const r = applyScript(empty, "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED;\nSET ROLE ALL;\nSET DEFAULT ROLE ALL TO 'u'@'%';\nSET RESOURCE GROUP rg;\nCREATE TABLE t (id INT PRIMARY KEY);", { schemaName: 'shop' });
    expect(r).toMatchObject({ ok: true, applied: 1 });
  });
});

// 리뷰 11회차 Claude F2 (MySQL set_var.cc sql_set_variables — 값 검사·계산(check)을 모두 마친 뒤 대입(update)한다, 8.0.46·8.4.11 실측): 한 SET 문의 대입은 값을 모두 먼저
// 계산한 뒤 차례로 대입한다. 뒤 대입이 앞 대입이 바꾼 변수를 읽어도 문장 전의 값이다. 값 계산 중에 부른 저장 함수는 그 뒤에 계산하는 값만 바꿀 수 있고, 대입은 그 뒤에 한다
describe('한 SET 문은 값을 모두 계산한 뒤 차례로 대입한다', () => {
  const T = 'CREATE TABLE t (id INT PRIMARY KEY);';
  const modesOf = (r: ApplyResult) => (r.ok ? r.model.routines.filter((x) => x.kind === 'procedure').map((x) => `${x.name}:${x.sqlMode}`) : r.error.reason);

  it("설정을 앞에 쓴 'SET SQL_MODE = …, @OLD_SQL_MODE = @@SQL_MODE' 의 @OLD_SQL_MODE 는 문장 전의 SQL_MODE 다 (리뷰 재현)", () => {
    const r = applyScript(empty, `${T}\nSET SQL_MODE='NO_AUTO_VALUE_ON_ZERO', @OLD_SQL_MODE=@@SQL_MODE;\nALTER TABLE t ADD c INT;\nSET SQL_MODE=@OLD_SQL_MODE;\nCREATE PROCEDURE p() SELECT 1;`, { schemaName: 'shop' });
    expect(modesOf(r)).toEqual([`p:${DEFAULT_SQL_MODE}`]);
  });

  it('앞 대입이 바꾼 사용자 변수를 뒤 대입이 읽어도 문장 전의 값이다 (리뷰 재현)', () => {
    const r = applyScript(empty, `${T}\nSET @m = 'STRICT_TRANS_TABLES';\nSET @m = 'NO_ENGINE_SUBSTITUTION', sql_mode = @m;\nCREATE PROCEDURE p() SELECT 1;`, { schemaName: 'shop' });
    expect(modesOf(r)).toEqual(['p:STRICT_TRANS_TABLES']);
  });

  it('값 계산 중 저장 함수 호출: 앞에서 계산한 대입은 호출 뒤에 반영하고, 뒤에서 읽는 사용자 변수는 모른다 (8.0.46·8.4.11 실측)', () => {
    const FN = 'CREATE FUNCTION fn_one() RETURNS INT DETERMINISTIC NO SQL RETURN 1;';
    const after = applyScript(empty, `${T}\n${FN}\nSET @a = 'NO_ENGINE_SUBSTITUTION', time_zone = '+00:00', GLOBAL max_connections = fn_one();\nSET sql_mode = @a;\nCREATE PROCEDURE p() SELECT 1;\nALTER TABLE t ADD ts TIMESTAMP NULL DEFAULT '2020-01-01 00:00:00';`, { schemaName: 'shop' });
    expect(after).toMatchObject({ ok: true, applied: 4 });
    expect(modesOf(after)).toEqual(['p:NO_ENGINE_SUBSTITUTION']);
    const before = applyScript(empty, `${T}\n${FN}\nSET @a = 'NO_ENGINE_SUBSTITUTION';\nSET GLOBAL max_connections = fn_one(), @c = @a;\nSET sql_mode = @c;\nCREATE PROCEDURE p() SELECT 1;`, { schemaName: 'shop' });
    expect(before).toMatchObject({ ok: false, error: { index: 6, reason: expect.stringContaining('사용자 변수 @a 의 값을 알 수 없습니다') } });
  });
});


// 리뷰 11회차 Claude F8 (8.0.46·8.4.11 실측): MySQL 은 정수로 쓴 sql_mode 를 모드 비트로 읽는다 — 0 은 빈 모드, 문자열 '0' 은 1231.
// 값 하나하나의 판정은 Rust 시험이 본다 (crates/tdm-core/src/apply/session/tests.rs). 여기는 스크립트로 본 끝 결과다
describe('숫자로 쓴 SQL_MODE', () => {
  it("따옴표 친 '0' 은 MySQL 처럼 1231 이고, 0 으로 정한 뒤 만든 루틴은 빈 SQL_MODE 를 기억한다", () => {
    expect(applyScript(empty, "SET sql_mode = '0';", { schemaName: 'shop' })).toMatchObject({ ok: false, error: { index: 1, reason: expect.stringContaining('(MySQL 1231)') } });
    const r = applyScript(empty, 'CREATE TABLE t (id INT PRIMARY KEY);\nSET sql_mode = 0;\nCREATE PROCEDURE p() SELECT 1;', { schemaName: 'shop' });
    expect(r.ok && r.model.routines.map((x) => x.sqlMode)).toEqual(['']);
  });
});
