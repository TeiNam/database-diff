// canonicalJson 을 Rust 로 부른다. TS 구현(../canonical)은 그림자 모드 비교와 core 안의 호출에 남는다
import { canonicalJson as tsCanonicalJson } from '../canonical';
import { routed } from './shadow';

export const canonicalJson = routed('canonicalJson', tsCanonicalJson);
