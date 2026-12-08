import { afterEach, describe, expect, it, vi } from 'vitest';
import { canonicalJson } from '../src';
import { ApplyFailure } from '../src/apply/types';
import { DigitLeadingNameError, ParseError } from '../src/cursor';
import { DmsParseError } from '../src/dms-mapping';
import { LexError } from '../src/lexer';
import { callRust } from '../src/rust/runtime';
import { routed, sameShadowValue } from '../src/rust/shadow';
import { UnsafeValueError } from '../src/sql-safety';

// 던진 값을 돌려준다 (클래스까지 확인하려고)
function thrownBy(run: () => unknown): unknown {
  try {
    run();
  } catch (e) {
    return e;
  }
  throw new Error('던지지 않았습니다');
}

afterEach(() => {
  vi.unstubAllEnvs();
});

describe('그림자 모드 (vitest 설정의 TDM_CORE_SHADOW=1)', () => {
  it('TS 와 Rust 결과가 다르면 불일치로 실패한다', () => {
    const wrong = routed('canonicalJson', (_value: unknown) => 'x');
    expect(() => wrong({ a: 1 })).toThrow('core 그림자 불일치: canonicalJson $.value: ts="x" rust="{\\"a\\":1}"');
  });

  it('TS 만 던지면 불일치로 실패한다', () => {
    const tsThrows = routed('canonicalJson', (_value: unknown): string => {
      throw new Error('TS 만 던짐');
    });
    expect(() => tsThrows({})).toThrow('core 그림자 불일치: canonicalJson $.throws: ts={"class":"Error","message":"TS 만 던짐"} rust=undefined');
  });

  it('두 쪽 오류 문구가 다르면 불일치로 실패한다', () => {
    const other = routed('__no_such_fn', (): never => {
      throw new Error('다른 문구');
    });
    expect(() => other()).toThrow('core 그림자 불일치: __no_such_fn $.throws.message: ts="다른 문구" rust="알 수 없는 core 함수: __no_such_fn"');
  });

  it('두 쪽 오류 클래스가 다르면 불일치로 실패한다', () => {
    const other = routed('__no_such_fn', (): never => {
      throw new TypeError('알 수 없는 core 함수: __no_such_fn');
    });
    expect(() => other()).toThrow('core 그림자 불일치: __no_such_fn $.throws.class: ts="TypeError" rust="Error"');
  });

  it('두 쪽이 같은 오류를 던지면 Rust 쪽 오류를 그대로 던진다', () => {
    const tsError = new Error('알 수 없는 core 함수: __no_such_fn');
    const same = routed('__no_such_fn', (): never => {
      throw tsError;
    });
    const e = thrownBy(() => same());
    expect(e).not.toBe(tsError);
    expect((e as Error).constructor).toBe(Error);
    expect((e as Error).message).toBe('알 수 없는 core 함수: __no_such_fn');
  });

  it('TS 에는 인자 사본을, Rust 쪽(revive)에는 원래 인자를 준다', () => {
    const input = { a: 1 };
    const seen: unknown[] = [];
    const spy = routed(
      'canonicalJson',
      (value: unknown) => {
        seen.push(value);
        return 'same';
      },
      {
        revive: (_json, value) => {
          seen.push(value);
          return 'same';
        },
      },
    );
    expect(spy(input)).toBe('same');
    expect(seen[0]).not.toBe(input);
    expect(seen[0]).toEqual(input);
    expect(seen[1]).toBe(input);
  });

  it('비교는 객체 키 순서·undefined 속성을 무시하고, Map·Set 은 항목 배열로, 배열은 순서대로 본다', () => {
    const pair = (ts: unknown, rust: unknown) => routed('canonicalJson', () => ts, { revive: () => rust })();
    expect(pair({ a: 1, gone: undefined, b: [new Map([['k', 1]])] }, { b: [new Map([['k', 1]])], a: 1 })).toEqual({ b: [new Map([['k', 1]])], a: 1 });
    expect(() => pair([1, 2], [2, 1])).toThrow('core 그림자 불일치: canonicalJson $.value[0]: ts=1 rust=2');
    expect(() => pair(new Set([1, 2]), new Set([2, 1]))).toThrow('core 그림자 불일치: canonicalJson $.value[0]: ts=1 rust=2');
    expect(() => pair(new Map([['k', 1]]), new Map([['k', 2]]))).toThrow('core 그림자 불일치: canonicalJson $.value[0][1]: ts=1 rust=2');
    expect(() => pair({ a: 1 }, { a: 1, b: null })).toThrow('core 그림자 불일치: canonicalJson $.value.b: ts=undefined rust=null');
  });

  it('Date 는 시각으로, RegExp 는 원문으로 비교한다', () => {
    const pair = (ts: unknown, rust: unknown) => routed('canonicalJson', () => ts, { revive: () => rust })();
    expect(pair(new Date(0), new Date(0))).toEqual(new Date(0));
    expect(() => pair(new Date(0), new Date(1))).toThrow('core 그림자 불일치: canonicalJson $.value.$date: ts="1970-01-01T00:00:00.000Z" rust="1970-01-01T00:00:00.001Z"');
    expect(() => pair(new Date(Number.NaN), new Date(0))).toThrow('core 그림자 불일치: canonicalJson $.value.$date: ts="Invalid Date" rust="1970-01-01T00:00:00.000Z"');
    expect(() => pair(/a/g, /a/i)).toThrow('core 그림자 불일치: canonicalJson $.value.$regexp: ts="/a/g" rust="/a/i"');
    expect(() => pair(new Date(0), {})).toThrow('core 그림자 불일치: canonicalJson $.value.$date: ts="1970-01-01T00:00:00.000Z" rust=undefined');
  });

  it('BigInt·순환 값이 있어도 불일치 문구를 만든다', () => {
    const pair = (ts: unknown, rust: unknown) => routed('canonicalJson', () => ts, { revive: () => rust })();
    expect(() => pair(10n, 10)).toThrow('core 그림자 불일치: canonicalJson $.value: ts="10n" rust=10');
    expect(() => pair({ big: [1n] }, {})).toThrow('core 그림자 불일치: canonicalJson $.value.big: ts=["1n"] rust=undefined');
    const loop: Record<string, unknown> = { x: 1 };
    loop.self = loop;
    expect(pair(loop, loop)).toBe(loop);
    expect(() => pair(loop, { x: 1 })).toThrow('core 그림자 불일치: canonicalJson $.value.self: ts={"$circular":true} rust=undefined');
  });

  // 판정 5: Rust 문자열은 외짝 서로게이트를 담지 못해 U+FFFD 로 낸다. 비교는 양쪽 문자열의 외짝을 U+FFFD 로 바꿔서 본다
  it('외짝 서로게이트가 든 TS 문자열과 U+FFFD 를 담은 Rust 문자열을 같다고 본다', () => {
    const pair = (ts: unknown, rust: unknown) => routed('canonicalJson', () => ts, { revive: () => rust })();
    const rust = { statement: 'a\ufffd', parts: ['\ufffdb', '😀'] };
    expect(pair({ statement: 'a\ud83d', parts: ['\ude00b', '😀'] }, rust)).toBe(rust);
    expect(() => pair('a\ud83d', 'a')).toThrow('core 그림자 불일치: canonicalJson $.value: ts="a\ufffd" rust="a"');
    expect(sameShadowValue('😀\ud800x', '😀\ufffdx')).toBeUndefined();
    expect(sameShadowValue({ a: [1, 'x\udc00'], gone: undefined }, { a: [1, 'xy'] })).toBe('$.a[1]');
  });

  // 판정 5 는 던진 오류의 문구에도 닿는다 (DMS clip 64 가 대리 쌍을 가른 문구)
  it('던진 오류 문구의 외짝 서로게이트도 U+FFFD 와 같다고 본다', () => {
    const tsThrows = routed('__error_for_test', (_kind: string, _message: string): never => {
      throw new DmsParseError('a\ud83d…');
    });
    const e = thrownBy(() => tsThrows('DmsParseError', 'a\ufffd…'));
    expect(e).toBeInstanceOf(DmsParseError);
    expect((e as Error).message).toBe('a\ufffd…');
  });

  // JSON 경계에서 유한하지 않은 수(NaN·±Infinity)는 null 이 된다. 비교도 양쪽의 유한하지 않은 수를 null 로 본다
  it('NaN·±Infinity 는 null 과 같다고 본다', () => {
    const pair = (ts: unknown, rust: unknown) => routed('canonicalJson', () => ts, { revive: () => rust })();
    const rust = { srid: null, sizes: [null, null, 1] };
    expect(pair({ srid: Number.NaN, sizes: [Infinity, -Infinity, 1] }, rust)).toBe(rust);
    expect(() => pair({ a: Number.NaN }, { a: 0 })).toThrow('core 그림자 불일치: canonicalJson $.value.a: ts=null rust=0');
    // null 과 키 없음은 여전히 다르다 (JSON 에서도 {"a":null} 과 {} 는 다르다)
    expect(sameShadowValue({ a: Number.NaN }, {})).toBe('$.a');
  });

  it('그림자 모드를 끄면 TS 구현은 부르지 않고 Rust 결과만 돌려준다', () => {
    vi.stubEnv('TDM_CORE_SHADOW', '');
    const tsImpl = vi.fn((_value: unknown) => 'x');
    expect(routed('canonicalJson', tsImpl)({ b: 1, a: 2 })).toBe('{"a":2,"b":1}');
    expect(tsImpl).not.toHaveBeenCalled();
  });
});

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
});

// core 입력 범위는 JSON 으로 나타낼 수 있는 값이다 (src/rust/runtime.ts). 범위 밖 입력은 경계 오류로 끝난다.
// routed 를 거치면 그림자 모드가 불일치로 바꾸므로 callRust 를 바로 부른다
describe('core 입력 범위 (JSON 경계)', () => {
  const nested = (depth: number): unknown => {
    let value: unknown = 0;
    for (let i = 0; i < depth; i++) value = [value];
    return value;
  };

  it('짝이 맞지 않는 서로게이트가 든 문자열은 경계 오류다', () => {
    for (const text of ['a\ud800', '\udc00', '\ude00\ud83d']) {
      const e = thrownBy(() => callRust('canonicalJson', [{ name: text }]));
      expect((e as Error).constructor).toBe(Error);
      expect((e as Error).message).toMatch(/^core 인자 JSON 을 읽을 수 없습니다: canonicalJson: /);
    }
    expect(callRust('canonicalJson', [{ name: '😀' }])).toBe('{"name":"😀"}');
  });

  it('중첩은 126 단까지 받고, 그보다 깊으면 경계 오류다', () => {
    expect(callRust('canonicalJson', [nested(126)])).toBe(`${'['.repeat(126)}0${']'.repeat(126)}`);
    const e = thrownBy(() => callRust('canonicalJson', [nested(127)]));
    expect((e as Error).constructor).toBe(Error);
    expect((e as Error).message).toMatch(/^core 인자 JSON 을 읽을 수 없습니다: canonicalJson: recursion limit exceeded/);
  });
});
