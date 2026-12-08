// resolveSqlMode 를 Rust 로 부른다. TS 구현(../apply/session)은 그림자 모드 비교와 core 안의 호출(applyScript·SET SQL_MODE)에 남는다
import { resolveSqlMode as tsResolveSqlMode } from '../apply/session';
import { routed } from './shadow';

export const resolveSqlMode = routed('resolveSqlMode', tsResolveSqlMode);
