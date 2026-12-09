// parseSqlDump 을 Rust 로 부른다
import type { ParsedDump } from '../parse-dump';
import { routed } from './runtime';

export const parseSqlDump = routed<[text: string], ParsedDump>('parseSqlDump');
