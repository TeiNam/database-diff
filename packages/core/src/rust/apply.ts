// applyScript·resolveDefaults 를 Rust 로 부른다. TS 구현(../apply)은 그림자 모드 비교와 계산량 테스트(apply-performance-*)에 남는다
import { applyScript as tsApplyScript, resolveDefaults as tsResolveDefaults } from '../apply';
import { routed } from './shadow';

export const applyScript = routed('applyScript', tsApplyScript);
export const resolveDefaults = routed('resolveDefaults', tsResolveDefaults);
