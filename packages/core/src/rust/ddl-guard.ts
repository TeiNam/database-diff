// holdAllStatements 를 Rust 로 부른다. TS 구현(../ddl-guard)은 그림자 모드 비교와 core 안의 호출에 남는다.
// 결과의 주석 문장은 입력 객체 그대로가 아니라 같은 값의 사본이다 (판정 1: 소비자는 동일성에 기대지 않는다, 조사 §2.4)
import { holdAllStatements as tsHoldAllStatements } from '../ddl-guard';
import { routed } from './shadow';

export const holdAllStatements = routed('holdAllStatements', tsHoldAllStatements);
