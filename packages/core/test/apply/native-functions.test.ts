import { describe, expect, it } from 'vitest';
import { applyScript, parseSqlDump, type ApplyResult } from '../../src';
import { tdExport } from '../helpers';

// R10-1 재현 (Codex): 이름이 같은 저장 함수가 있어도 내장 함수를 부르는 꼴은 사용자 변수를 잊게 하지 않는다 — 뒤 루틴이 되돌린 SQL_MODE 를 그대로 쓴다
describe('R10-1 — IGNORE_SPACE 세션과 9회차 목록에 없던 내장 함수', () => {
  const base = parseSqlDump(tdExport('CREATE TABLE `t` (\n  `id` int NOT NULL,\n  `v` longtext,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;\n')).model;
  const run = (script: string, sqlMode?: string): ApplyResult => applyScript(base, script, { schemaName: 'shop', ...(sqlMode === undefined ? {} : { sqlMode }) });
  const modeOfP = (r: ApplyResult) => (r.ok ? r.model.routines.find((x) => x.name === 'p')?.sqlMode : r.error.reason);
  const fn = (name: string) => `CREATE FUNCTION \`${name}\`() RETURNS INT DETERMINISTIC NO SQL RETURN 1;`;
  const PROC = 'CREATE PROCEDURE p() SELECT 1;';

  it("IGNORE_SPACE 를 리터럴로 정한 세션의 NOW () 는 내장 함수다 (Codex 재현 + 뒤 루틴)", () => {
    const script = [fn('now'), "SET sql_mode='IGNORE_SPACE';", 'SET @old_sql_mode=@@sql_mode;', 'INSERT INTO t VALUES (1, NOW ());', 'ALTER TABLE t ADD COLUMN y INT;', 'SET sql_mode=@old_sql_mode;'];
    expect(run(script.join('\n'))).toMatchObject({ ok: true, applied: 2 });
    expect(modeOfP(run([...script, PROC].join('\n')))).toBe('IGNORE_SPACE');
    expect(modeOfP(run([...script.slice(0, 3), 'INSERT INTO t VALUES (1, NOW\n());', 'SET sql_mode=@old_sql_mode;', PROC].join('\n')))).toBe('IGNORE_SPACE');
  });

  it('IGNORE_SPACE 세션이어도 주석을 끼운 꼴, 기본 SQL_MODE 의 공백 낀 꼴은 저장 함수 호출이다', () => {
    for (const [mode, call] of [["SET sql_mode='IGNORE_SPACE';", 'NOW/**/()'], ["SET sql_mode='IGNORE_SPACE';", 'NOW -- x\n()'], ["SET sql_mode='STRICT_TRANS_TABLES';", 'NOW ()']]) {
      const r = run([fn('now'), mode, 'SET @old=@@sql_mode;', `INSERT INTO t VALUES (1, ${call});`, 'SET sql_mode=@old;', PROC].join('\n'));
      expect(r, call).toMatchObject({ ok: false, error: { index: 6, reason: expect.stringContaining('저장 함수 호출(`NOW`)') } });
    }
  });

  it('한 SET 문 안에서는 문장을 읽을 때의 SQL_MODE 로 가른다 — 앞 대입이 켠 IGNORE_SPACE 는 뒤 대입의 NOW () 에 쓰지 않는다', () => {
    const head = [fn('now'), "SET @m = 'NO_ENGINE_SUBSTITUTION';"];
    const same = run([...head, "SET sql_mode = 'IGNORE_SPACE', GLOBAL max_connections = NOW ();", 'SET sql_mode = @m;', PROC].join('\n'));
    expect(same).toMatchObject({ ok: false, error: { index: 5, reason: expect.stringContaining('저장 함수 호출(`NOW`)') } });
    expect(modeOfP(run([...head, "SET sql_mode = 'IGNORE_SPACE';", 'SET GLOBAL max_connections = NOW ();', 'SET sql_mode = @m;', PROC].join('\n')))).toBe('NO_ENGINE_SUBSTITUTION');
  });

  it('세션 SQL_MODE 를 모르거나 처음 세션 SQL_MODE(서버가 짐작한 값)에 IGNORE_SPACE 가 있으면 공백 낀 꼴을 저장 함수 호출로 본다 (보수적)', () => {
    const unknown = run([fn('now'), 'SET sql_mode = @never_saved;', "SET @m = 'NO_ENGINE_SUBSTITUTION';", 'SELECT NOW ();', "SET sql_mode = 'IGNORE_SPACE';", 'SET sql_mode = @m;', PROC].join('\n'));
    expect(unknown).toMatchObject({ ok: false, error: { index: 7, reason: expect.stringContaining('저장 함수 호출(`NOW`)') } });
    const guessed = run([fn('now'), "SET @m = 'NO_ENGINE_SUBSTITUTION';", 'SELECT NOW ();', 'SET sql_mode = @m;', PROC].join('\n'), 'IGNORE_SPACE');
    expect(guessed).toMatchObject({ ok: false, error: { index: 5, reason: expect.stringContaining('저장 함수 호출(`NOW`)') } });
  });

  it.each(['JSON_LENGTH', 'POW', 'DAYOFMONTH', 'Json_Length /* x */', 'REGEXP_LIKE\n', 'CHAR '])("9회차 목록에 없던 내장 함수 %s('…') 는 이름이 같은 저장 함수가 있어도 사용자 변수를 잊게 하지 않는다", (call) => {
    const name = call.trim().split(/[\s/]/)[0].toLowerCase();
    const script = [fn(name), 'SET @old_sql_mode=@@sql_mode;', `INSERT INTO t VALUES (1, ${call}('{}'));`, 'ALTER TABLE t ADD COLUMN y INT;', 'SET sql_mode=@old_sql_mode;', PROC];
    expect(modeOfP(run(script.join('\n')))).toBe('ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION');
  });
});
