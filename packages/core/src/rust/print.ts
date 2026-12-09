// printTable·printView·printRoutine 을 Rust 로 부른다
import type { Routine, Table, View } from '../model';
import { routed } from './runtime';

export const printTable = routed<[t: Table, opts?: { foreignKeys?: boolean }], string>('printTable');
export const printView = routed<[v: View, opts?: { orReplace?: boolean }], string>('printView');
export const printRoutine = routed<[r: Routine, opts?: { executable?: boolean }], string>('printRoutine');
