// canonicalJson 을 Rust 로 부른다. TS 구현(../canonical)은 그림자 모드 비교와 core 안의 호출에 남는다
// 입력 범위는 JSON 으로 나타낼 수 있는 값이다 (runtime.ts): 짝 없는 서로게이트·126 단을 넘는 중첩은 경계 오류, 함수·Date·구멍·클래스 인스턴스는 TS 와 결과가 다를 수 있다
import { canonicalJson as tsCanonicalJson } from '../canonical';
import { routed } from './shadow';

export const canonicalJson = routed('canonicalJson', tsCanonicalJson);
