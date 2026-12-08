import { afterEach, describe, expect, it, vi } from 'vitest';
import { canonicalJson } from '../src';
import { callRust } from '../src/rust/runtime';
import { routed } from '../src/rust/shadow';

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
});
