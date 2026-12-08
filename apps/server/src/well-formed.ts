// 신뢰 경계 검사: 짝이 맞지 않는 UTF-16 서로게이트가 든 문자열은 받지 않는다.
// Rust core 는 JSON 으로 나타낼 수 있는 값만 받으므로 (packages/core/src/rust/runtime.ts) 이런 값이 저장되면 뒤의 core 호출이 실패한다
import { AppError } from './errors';

export const LONE_SURROGATE_MESSAGE = '입력값에 짝이 맞지 않는 유니코드 문자가 있습니다';

// u 플래그에서 \p{Surrogate} 는 짝을 이룬 서로게이트(이모지 등)에는 맞지 않고 짝 없는 것에만 맞는다
const LONE_SURROGATE = /\p{Surrogate}/u;

// JSON 값(문자열·배열·객체 키와 값)을 사본 없이 훑는다. 깊게 중첩돼도 스택이 넘치지 않게 재귀 대신 반복으로 돈다
export function hasLoneSurrogate(root: unknown): boolean {
  const pending: unknown[] = [root];
  while (pending.length > 0) {
    const v = pending.pop();
    if (typeof v === 'string') {
      if (LONE_SURROGATE.test(v)) return true;
    } else if (Array.isArray(v)) {
      for (const x of v) pending.push(x);
    } else if (v !== null && typeof v === 'object') {
      for (const [k, x] of Object.entries(v)) {
        if (LONE_SURROGATE.test(k)) return true;
        pending.push(x);
      }
    }
  }
  return false;
}

export function assertWellFormed<T>(value: T): T {
  if (hasLoneSurrogate(value)) throw new AppError(400, LONE_SURROGATE_MESSAGE);
  return value;
}
