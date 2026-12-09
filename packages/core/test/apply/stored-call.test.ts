import { describe, expect, it } from 'vitest';
import { applyScript } from '../../src';
import { RE_EXPORT } from '../helpers';

// 무시하는 문장 속 저장 함수 호출 찾기 (리뷰 7회차 R7-2·8회차 R8-1·R8-2·9회차 R9-1·R9-2·10회차 R10-1)는 Rust 시험이 본다 (crates/tdm-core/src/apply/stored_call.rs).
// 리뷰 11회차 Claude F9 (변이 M12 — isBuiltinCall 의 name.start !== open - 1): 숫자로 시작하는 저장 함수 `1now` 의 호출 1now() 는 이름이 단어 now 로 끝나도 내장 NOW 가 아니다.
// 렉서는 숫자 1 과 단어 now 로 나누므로 이름의 첫 토큰이 단어인지 보아야 한다 — 내장으로 보면 저장한 @m 을 잊지 않아 뒤 루틴이 틀린 SQL_MODE 를 기억한다
describe('무시한 문장의 저장 함수 호출 — 숫자로 시작하는 이름이 내장 함수 이름으로 끝날 때', () => {
  it('호출 뒤 저장한 @m 으로 정한 SQL_MODE 의 루틴은 RE_EXPORT 로 거부한다 (리뷰 입력)', () => {
    const r = applyScript({ name: 'shop', tables: [], views: [], routines: [] },
      "CREATE TABLE t (id INT PRIMARY KEY);\nCREATE FUNCTION `1now`() RETURNS INT DETERMINISTIC NO SQL RETURN 1;\nSET @m = 'STRICT_TRANS_TABLES';\nSELECT 1now();\nSET sql_mode = @m;\nCREATE PROCEDURE p() SELECT 1;", { schemaName: 'shop' });
    expect(r).toMatchObject({ ok: false, error: { index: 6, reason: expect.stringContaining('무시한 문장의 저장 함수 호출(`1now`)') } });
    expect(!r.ok && r.error.reason.endsWith(RE_EXPORT)).toBe(true);
  });
});
