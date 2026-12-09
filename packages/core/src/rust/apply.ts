// applyScript·resolveDefaults 를 Rust 로 부른다
import type { ApplyDefaults, ApplyOptions, ApplyResult } from '../apply/types';
import type { SchemaModel } from '../model';
import { routed } from './runtime';

export const applyScript = routed<[base: SchemaModel, script: string, opts: ApplyOptions], ApplyResult>('applyScript');
export const resolveDefaults = routed<[given?: Partial<ApplyDefaults>], ApplyDefaults>('resolveDefaults');
