// generateDdl·renderDdl·statementHeader·statementText·objectStatements 를 Rust 로 부른다. TS 구현(../ddl)은 그림자 모드 비교와 core 안의 호출에 남는다.
// objectStatements 는 Rust 가 고른 문장의 입력 자리(indices)를 받아 입력 객체 그대로 되돌린다 (Set<Statement> 동일성, 조사 §2.4)
import { generateDdl as tsGenerateDdl, objectStatements as tsObjectStatements, renderDdl as tsRenderDdl, statementHeader as tsStatementHeader, statementText as tsStatementText, type Statement } from '../ddl';
import { routed } from './shadow';

interface PickedStatements {
  indices: number[];
  dependencies: string[];
}

export const generateDdl = routed('generateDdl', tsGenerateDdl);
export const renderDdl = routed('renderDdl', tsRenderDdl);
export const statementHeader = routed('statementHeader', tsStatementHeader);
export const statementText = routed('statementText', tsStatementText);
export const objectStatements = routed('objectStatements', tsObjectStatements, {
  revive: (value, stmts: Statement[]) => {
    const { indices, dependencies } = value as PickedStatements;
    return { statements: indices.map((i) => stmts[i]), dependencies };
  },
});
