// resolveSqlMode 를 Rust 로 부른다
import { routed } from './runtime';

export const resolveSqlMode = routed<[value: string], string>('resolveSqlMode');
