// parseSqlDump 을 Rust 로 부른다. TS 구현(../parse-dump)은 그림자 모드 비교와 core 안의 호출에 남는다
import { parseSqlDump as tsParseSqlDump } from '../parse-dump';
import { routed } from './shadow';

export const parseSqlDump = routed('parseSqlDump', tsParseSqlDump);
