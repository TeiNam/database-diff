// suggestTarget 을 Rust 로 부른다
import type { TargetSuggestion } from '../suggest';
import { routed } from './runtime';

export const suggestTarget = routed<[filename: string, text: string], TargetSuggestion>('suggestTarget');
