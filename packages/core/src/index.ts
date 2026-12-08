export * from './lexer';
export * from './cursor';
export * from './model';
export * from './normalize';
export * from './parse-table';
export * from './parse-dump';
export * from './parse-view';
export * from './parse-routine';
export * from './print';
export * from './comment-text';
export * from './canonical';
export * from './diff';
export { holdsAbsenceDrops, targetEvidence, UNVERIFIED_PREFIX } from './completeness';
export * from './rename-check';
export * from './manual-review';
export * from './ddl';
export { holdAllStatements } from './ddl-guard';
export * from './partition-ddl';
export * from './parse-md';
export * from './suggest';
export * from './dms-mapping';
export * from './migration-flow';
export * from './apply';

// Rust(WASM)로 옮긴 공개 함수: 위 export * 보다 우선한다. 영역마다 한 줄
export { canonicalJson } from './rust/canonical';
export { parseDmsMapping } from './rust/dms-mapping';
export { buildMigrationFlow, flowRenameMappings } from './rust/migration-flow';
