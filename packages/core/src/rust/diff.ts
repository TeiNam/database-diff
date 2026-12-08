// routineNameKey 를 Rust 로 부른다. TS 구현(../diff)은 그림자 모드 비교와 core 안의 호출에 남는다
import { routineNameKey as tsRoutineNameKey } from '../diff';
import { routed } from './shadow';

export const routineNameKey = routed('routineNameKey', tsRoutineNameKey);
