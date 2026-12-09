// PostgreSQL 파싱·출력·비교·DDL 생성을 Rust 로 부른다 (crates/tdm-core/src/pg/mod.rs)
import type { Statement } from '../ddl';
import type { RenameMapping } from '../diff';
import type { PgParsedDump, PgSchemaDiff, PgSchemaModel } from '../pg';
import { routed } from './runtime';

export const pgParseDump = routed<[text: string], PgParsedDump>('pgParseDump');
// object_key(`table:orders` 등) → 그 객체의 출력 글
export const pgPrintModel = routed<[model: PgSchemaModel], Record<string, string>>('pgPrintModel');
export const pgObjectKey = routed<[kind: string, name: string], string>('pgObjectKey');
export const pgDiffSchemas = routed<[base: PgSchemaModel, target: PgSchemaModel, renames?: RenameMapping[]], PgSchemaDiff>('pgDiffSchemas');
export const pgGenerateDdl = routed<[diff: PgSchemaDiff], Statement[]>('pgGenerateDdl');
