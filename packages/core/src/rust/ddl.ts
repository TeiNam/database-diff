// generateDdl·renderDdl·statementHeader·statementText·objectStatements 를 Rust 로 부른다.
// objectStatements 는 Rust 가 고른 문장의 입력 자리(indices)를 받아 입력 객체 그대로 되돌린다 (Set<Statement> 동일성, 조사 §2.4)
import type { Statement } from '../ddl';
import type { StatementBody } from '../ddl-alter';
import type { SchemaDiff } from '../diff';
import { routed } from './runtime';

interface PickedStatements {
  indices: number[];
  dependencies: string[];
}

export const generateDdl = routed<[diff: SchemaDiff], Statement[]>('generateDdl');
export const renderDdl = routed<[stmts: Statement[], partial?: boolean], string>('renderDdl');
export const statementHeader = routed<[s: Pick<Statement, 'op' | 'kind' | 'object'>], string>('statementHeader');
export const statementText = routed<[s: StatementBody], string>('statementText');
export const objectStatements = routed<[stmts: Statement[], kind: Statement['kind'], name: string], { statements: Statement[]; dependencies: string[] }>(
  'objectStatements',
  (value, stmts) => {
    const { indices, dependencies } = value as PickedStatements;
    return { statements: indices.map((i) => stmts[i]), dependencies };
  },
);
