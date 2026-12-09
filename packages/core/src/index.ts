// @tdm/core 공개 면: 타입·공개 상수·오류 클래스는 TS 에 있고, 함수는 모두 Rust core(WASM)를 부르는 래퍼다 (rust/)
export * from './lexer';
export * from './model';
export * from './parse-dump';
export * from './parse-view';
export * from './diff';
export { UNVERIFIED_PREFIX } from './completeness';
export * from './rename-check';
export * from './manual-review';
export * from './ddl';
export * from './pg';
export * from './partition-ddl';
export * from './suggest';
export * from './dms-mapping';
export * from './migration-flow';
export * from './apply/types';
export { ApplyFailure, DigitLeadingNameError, DmsParseError, LexError, ParseError } from './errors';

// Rust(WASM)를 부르는 공개 함수: 영역마다 한 줄
export { applyScript, resolveDefaults } from './rust/apply';
export { canonicalJson } from './rust/canonical';
export { commentLine } from './rust/comment-text';
export { generateDdl, objectStatements, objectStatementsMany, renderDdl, statementHeader, statementText } from './rust/ddl';
export { holdAllStatements } from './rust/ddl-guard';
export { diffSchemas, routineNameKey } from './rust/diff';
export { parseDmsMapping } from './rust/dms-mapping';
export { buildMigrationFlow, flowRenameMappings } from './rust/migration-flow';
export { parseSqlDump } from './rust/parse-dump';
export { parseMdDump } from './rust/parse-md';
export { pgDiffSchemas, pgGenerateDdl, pgObjectKey, pgParseDump, pgPrintModel } from './rust/pg';
export { printRoutine, printTable, printView } from './rust/print';
export { printSqlDump } from './rust/print-dump';
export { resolveSqlMode } from './rust/session';
export { suggestTarget } from './rust/suggest';
