import { expect, it, vi } from 'vitest';
import { callRust } from '../src/rust/runtime';

// 인스턴스 다시 만들기가 실패하는 경우: 이 파일에서만 __wbg_reset_state 를 실패하게 바꾼다
vi.mock('../wasm/tdm_core_wasm.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../wasm/tdm_core_wasm.js')>()),
  __wbg_reset_state: () => {
    throw new Error('다시 만들기 실패');
  },
}));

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
