// parseMdDump 을 Rust 로 부른다
import type { ParsedDump } from '../parse-dump';
import { routed } from './runtime';

export const parseMdDump = routed<[text: string], ParsedDump>('parseMdDump');
