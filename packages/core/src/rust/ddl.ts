// generateDdl·renderDdl·statementHeader·statementText·objectStatements·objectStatementsMany 를 Rust 로 부른다.
// objectStatements 는 Rust 가 고른 문장의 입력 자리(indices)를 받아 입력 객체 그대로 되돌린다 (Set<Statement> 동일성, 조사 §2.4).
// objectStatementsMany 는 카드 여러 개의 objectStatements 를 한 번에 낸다: 문장 배열이 경계를 한 번만 넘는다 (카드마다 부르면 카드 × 문장, 최종 리뷰 I-1)
import type { Statement } from '../ddl';
import type { StatementBody } from '../ddl-alter';
import type { SchemaDiff } from '../diff';
import { routed } from './runtime';

interface PickedStatements {
  indices: number[];
  dependencies: string[];
}

type ObjectStatements = { statements: Statement[]; dependencies: string[] };

const revivePicked = (stmts: Statement[], { indices, dependencies }: PickedStatements): ObjectStatements => ({
  statements: indices.map((i) => stmts[i]),
  dependencies,
});

export const generateDdl = routed<[diff: SchemaDiff], Statement[]>('generateDdl');
export const renderDdl = routed<[stmts: Statement[], partial?: boolean], string>('renderDdl');
export const statementHeader = routed<[s: Pick<Statement, 'op' | 'kind' | 'object'>], string>('statementHeader');
export const statementText = routed<[s: StatementBody], string>('statementText');
export const objectStatements = routed<[stmts: Statement[], kind: Statement['kind'], name: string], ObjectStatements>(
  'objectStatements',
  (value, stmts) => revivePicked(stmts, value as PickedStatements),
);
// 결과는 targets 차례다. 대상의 다른 키는 읽지 않지만 JSON 으로 넘기므로 { kind, name } 만 넘긴다
export const objectStatementsMany = routed<[stmts: Statement[], targets: { kind: Statement['kind']; name: string }[]], ObjectStatements[]>(
  'objectStatementsMany',
  (value, stmts) => (value as PickedStatements[]).map((picked) => revivePicked(stmts, picked)),
);
