// routineNameKey·diffSchemas 를 Rust 로 부른다. TS 구현(../diff)은 그림자 모드 비교와 core 안의 호출에 남는다.
// diffSchemas 결과의 from·to·mapping 은 입력 객체 그대로가 아니라 같은 값의 사본이다 (판정 1·6, 조사 §1.3·§1.4: 소비자는 동일성에 기대지 않는다)
import { diffSchemas as tsDiffSchemas, routineNameKey as tsRoutineNameKey } from '../diff';
import { routed } from './shadow';

export const routineNameKey = routed('routineNameKey', tsRoutineNameKey);
export const diffSchemas = routed('diffSchemas', tsDiffSchemas);
