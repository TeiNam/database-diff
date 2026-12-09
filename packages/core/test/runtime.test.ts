import { describe, expect, it } from 'vitest';
import { ApplyFailure, canonicalJson, DigitLeadingNameError, DmsParseError, LexError, MAPPING_CONFLICT, MAX_DMS_RULES, MYSQL_DEFAULTS, objectStatements, ParseError, UNIDENTIFIED_NAME, UNVERIFIED_PREFIX, type Statement } from '../src';
import { UnsafeValueError } from '../src/errors';
import { callRust, wasmMemoryBytes } from '../src/rust/runtime';

// 던진 값을 돌려준다 (클래스까지 확인하려고)
function thrownBy(run: () => unknown): unknown {
  try {
    run();
  } catch (e) {
    return e;
  }
  throw new Error('던지지 않았습니다');
}

describe('Rust 호출 경계', () => {
  it('모르는 함수 이름은 Error 다', () => {
    const e = thrownBy(() => callRust('nope', []));
    expect((e as Error).constructor).toBe(Error);
    expect((e as Error).message).toBe('알 수 없는 core 함수: nope');
  });

  // __panic_for_test 는 인스턴스를 못 쓰게 표시하고 트랩을 낸다. 인스턴스를 새로 만들지 않으면 다음 호출도 실패한다
  it('panic 뒤에는 인스턴스를 새로 만들어 다음 호출이 동작한다', () => {
    const e = thrownBy(() => callRust('__panic_for_test', []));
    expect((e as Error).constructor).toBe(Error);
    expect((e as Error).message).toBe('core 내부 오류: __panic_for_test');
    expect(canonicalJson({ b: 1, a: 2 })).toBe('{"a":2,"b":1}');
    expect(() => callRust('__panic_for_test', [])).toThrow('core 내부 오류: __panic_for_test');
    expect(canonicalJson([1])).toBe('[1]');
  });

  it.each([
    ['Error', Error],
    ['ParseError', ParseError],
    ['DigitLeadingNameError', DigitLeadingNameError],
    ['LexError', LexError],
    ['UnsafeValueError', UnsafeValueError],
    ['DmsParseError', DmsParseError],
    ['ApplyFailure', ApplyFailure],
  ] as const)('Rust 의 %s 오류는 같은 TS 클래스로 다시 만들어진다', (kind, Class) => {
    const e = thrownBy(() => callRust('__error_for_test', [kind, `${kind} 문구`]));
    expect((e as Error).constructor).toBe(Class);
    expect((e as Error).message).toBe(`${kind} 문구`);
  });

  it('DigitLeadingNameError 는 ParseError 이기도 하고, DmsParseError 는 name 을 갖는다', () => {
    expect(thrownBy(() => callRust('__error_for_test', ['DigitLeadingNameError', 'm']))).toBeInstanceOf(ParseError);
    expect((thrownBy(() => callRust('__error_for_test', ['DmsParseError', 'm'])) as Error).name).toBe('DmsParseError');
  });

  // 자기 필드: DmsParseError 는 생성자가 name 을 붙이고, 그 밖에는 Rust 가 보낸 추가 필드만 있다
  it.each([
    ['ApplyFailure', ApplyFailure, {}],
    ['DmsParseError', DmsParseError, { name: 'DmsParseError' }],
  ] as const)('%s 의 추가 필드는 다시 만든 오류에 붙는다', (kind, Class, own) => {
    const extra = { line: 3, stmt: 'DROP TABLE t' };
    const e = thrownBy(() => callRust('__error_for_test', [kind, 'm', extra]));
    expect(e).toBeInstanceOf(Class);
    expect({ ...(e as object) }).toEqual({ ...own, ...extra });
  });

  // 서버의 MAPPING_CONFLICT 비교·ingest 의 UNIDENTIFIED_NAME 비교는 TS 상수와 Rust 가 낸 문구가 같아야 맞는다
  it('__constants_for_test 가 TS 공개 상수 5개와 같다', () => {
    expect(callRust('__constants_for_test', [])).toEqual({ MAPPING_CONFLICT, MAX_DMS_RULES, MYSQL_DEFAULTS, UNIDENTIFIED_NAME, UNVERIFIED_PREFIX });
  });

  // 래퍼의 revive 는 원래 인자를 받는다: objectStatements 는 Rust 가 고른 자리의 입력 문장 객체를 그대로 돌려준다 (웹 카드가 문장 동일성을 쓴다)
  it('objectStatements 는 입력 문장 객체 그대로 돌려준다', () => {
    const stmts: Statement[] = [
      { object: 't', kind: 'table', op: 'add', sql: 'CREATE TABLE `t` (`id` int)', comment: false },
      { object: 'u', kind: 'table', op: 'add', sql: 'CREATE TABLE `u` (`id` int)', comment: false },
    ];
    const { statements } = objectStatements(stmts, 'table', 'u');
    expect(statements).toHaveLength(1);
    expect(statements[0]).toBe(stmts[1]);
  });
});

// 최종 리뷰 I-2: WASM 메모리는 늘기만 한다. 호출이 끝난 뒤 메모리가 문턱(운영 256 MiB, 여기서는 시험용으로 낮춘다)을 넘으면 인스턴스를 새로 만든다
describe('큰 호출 뒤 WASM 메모리', () => {
  const MIB = 1024 * 1024;
  const LIMIT = 32 * MIB;
  const text = 'x'.repeat(16 * MIB);
  const expected = `{"text":"${text}"}`;

  it('문턱을 넘긴 호출 뒤에는 새 인스턴스로 바꿔 메모리가 줄고, 결과·다음 호출·오류 복원은 그대로다', () => {
    // 기본 문턱이면 커진 메모리가 그대로 남는다 — 이 호출은 시험 문턱을 넘는다
    expect(callRust('canonicalJson', [{ text }]) === expected).toBe(true);
    const grown = wasmMemoryBytes();
    expect(grown).toBeGreaterThan(LIMIT);
    // 같은 호출을 시험 문턱으로: 결과는 같고, 호출 뒤 새 인스턴스라 메모리가 처음 크기로 돌아간다
    expect(callRust('canonicalJson', [{ text }], LIMIT) === expected).toBe(true);
    const fresh = wasmMemoryBytes();
    expect(fresh).toBeLessThan(LIMIT);
    expect(fresh).toBeLessThan(grown);
    // 새 인스턴스에서 다음 호출과 오류 복원(종류·트랩)이 그대로 동작한다
    expect(canonicalJson({ b: 1, a: 2 })).toBe('{"a":2,"b":1}');
    expect(thrownBy(() => callRust('__error_for_test', ['ParseError', 'm']))).toBeInstanceOf(ParseError);
    expect(() => callRust('__panic_for_test', [])).toThrow('core 내부 오류: __panic_for_test');
    expect(canonicalJson([1])).toBe('[1]');
  });
});

// core 입력 범위는 JSON 으로 나타낼 수 있는 값이다 (src/rust/runtime.ts). 범위 밖 입력은 경계 오류로 끝난다
describe('core 입력 범위 (JSON 경계)', () => {
  const nested = (depth: number): unknown => {
    let value: unknown = 0;
    for (let i = 0; i < depth; i++) value = [value];
    return value;
  };

  it('짝이 맞지 않는 서로게이트가 든 문자열은 경계 오류다', () => {
    for (const text of ['a\ud800', '\udc00', '\ude00\ud83d']) {
      const e = thrownBy(() => canonicalJson({ name: text }));
      expect((e as Error).constructor).toBe(Error);
      expect((e as Error).message).toMatch(/^core 인자 JSON 을 읽을 수 없습니다: canonicalJson: /);
    }
    expect(canonicalJson({ name: '😀' })).toBe('{"name":"😀"}');
  });

  it('중첩은 126 단까지 받고, 그보다 깊으면 경계 오류다', () => {
    expect(canonicalJson(nested(126))).toBe(`${'['.repeat(126)}0${']'.repeat(126)}`);
    const e = thrownBy(() => canonicalJson(nested(127)));
    expect((e as Error).constructor).toBe(Error);
    expect((e as Error).message).toMatch(/^core 인자 JSON 을 읽을 수 없습니다: canonicalJson: recursion limit exceeded/);
  });
});
