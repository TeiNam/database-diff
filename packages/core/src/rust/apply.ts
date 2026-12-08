// resolveDefaults 를 Rust 로 부른다. TS 구현(../apply)은 그림자 모드 비교와 core 안의 호출(applyScript)에 남는다
import { resolveDefaults as tsResolveDefaults } from '../apply';
import { routed } from './shadow';

export const resolveDefaults = routed('resolveDefaults', tsResolveDefaults);
