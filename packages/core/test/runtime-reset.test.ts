import { expect, it, vi } from 'vitest';
import { ParseError } from '../src';
import { callRust } from '../src/rust/runtime';

// 인스턴스 다시 만들기가 실패하는 경우: 이 파일에서만 __wbg_reset_state 를 실패하게 바꾼다
vi.mock('../wasm/tdm_core_wasm.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../wasm/tdm_core_wasm.js')>()),
  __wbg_reset_state: () => {
    throw new Error('다시 만들기 실패');
  },
}));

// 아래 트랩 시험은 인스턴스를 고치지 못한 채 남기므로 이 시험이 먼저 돈다 (최종 리뷰 I-2)
it('큰 호출 뒤 메모리를 돌려주려 다시 만들기가 실패해도 그 호출의 결과를 돌려주고, 옛 인스턴스로 계속 동작한다', () => {
  // 문턱 0: 호출마다 다시 만들기를 해 본다 (이 파일에서는 늘 실패한다)
  expect(callRust('canonicalJson', [{ b: 1, a: 2 }], 0)).toBe('{"a":2,"b":1}');
  expect(callRust('canonicalJson', [[1]], 0)).toBe('[1]');
  expect(() => callRust('__error_for_test', ['ParseError', 'm'], 0)).toThrow(ParseError);
});

it('인스턴스를 다시 만들지 못해도 core 내부 오류를 던지고, 트랩과 다시 만들기 오류를 함께 남긴다', () => {
  let thrown: unknown;
  try {
    callRust('__panic_for_test', []);
  } catch (e) {
    thrown = e;
  }
  const e = thrown as Error & { resetError?: unknown };
  expect(e.constructor).toBe(Error);
  expect(e.message).toBe('core 내부 오류: __panic_for_test');
  expect((e.cause as Error).name).toBe('RuntimeError'); // WebAssembly 트랩 (테스트 타입 설정에는 WebAssembly 전역 선언이 없다)
  expect((e.resetError as Error).message).toBe('다시 만들기 실패');
});
