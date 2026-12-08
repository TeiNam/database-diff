// printTable·printView·printRoutine 을 Rust 로 부른다. TS 구현(../print)은 그림자 모드 비교와 core 안의 호출에 남는다
import { printRoutine as tsPrintRoutine, printTable as tsPrintTable, printView as tsPrintView } from '../print';
import { routed } from './shadow';

export const printTable = routed('printTable', tsPrintTable);
export const printView = routed('printView', tsPrintView);
export const printRoutine = routed('printRoutine', tsPrintRoutine);
