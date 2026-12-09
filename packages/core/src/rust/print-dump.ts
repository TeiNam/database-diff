// printSqlDump 를 Rust 로 부른다
import type { SchemaModel } from '../model';
import { routed } from './runtime';

export const printSqlDump = routed<[model: SchemaModel], string>('printSqlDump');
