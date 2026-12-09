// canonicalJson 을 Rust 로 부른다.
// 입력 범위는 JSON 으로 나타낼 수 있는 값이다 (runtime.ts): 짝 없는 서로게이트·126 단을 넘는 중첩은 경계 오류, 함수·Date·구멍·클래스 인스턴스는 JSON.stringify 가 바꾼 값으로 계산된다
import { routed } from './runtime';

export const canonicalJson = routed<[value: unknown], string>('canonicalJson');
