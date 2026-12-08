// printSqlDump 를 Rust 로 부른다. TS 구현(../apply/print-dump)은 그림자 모드 비교에 남는다
import { printSqlDump as tsPrintSqlDump } from '../apply/print-dump';
import { routed } from './shadow';

export const printSqlDump = routed('printSqlDump', tsPrintSqlDump);
