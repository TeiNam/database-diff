// suggestTarget 을 Rust 로 부른다. TS 구현(../suggest)은 그림자 모드 비교와 core 안의 호출에 남는다
import { suggestTarget as tsSuggestTarget } from '../suggest';
import { routed } from './shadow';

export const suggestTarget = routed('suggestTarget', tsSuggestTarget);
