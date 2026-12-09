// holdAllStatements 를 Rust 로 부른다.
// 결과의 주석 문장은 입력 객체 그대로가 아니라 같은 값의 사본이다 (판정 1: 소비자는 동일성에 기대지 않는다, 조사 §2.4)
import type { Statement } from '../ddl';
import { routed } from './runtime';

export const holdAllStatements = routed<[stmts: Statement[], reason: string, note: string], Statement[]>('holdAllStatements');
