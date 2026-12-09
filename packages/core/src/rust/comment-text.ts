// commentLine 을 Rust 로 부른다
import { routed } from './runtime';

export const commentLine = routed<[text: string], string>('commentLine');
