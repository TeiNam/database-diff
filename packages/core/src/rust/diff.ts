// routineNameKey·diffSchemas 를 Rust 로 부른다.
// diffSchemas 결과의 from·to·mapping 은 입력 객체 그대로가 아니라 같은 값의 사본이다 (판정 1·6, 조사 §1.3·§1.4: 소비자는 동일성에 기대지 않는다)
import type { RenameMapping, SchemaDiff } from '../diff';
import type { SchemaModel } from '../model';
import { routed } from './runtime';

export const routineNameKey = routed<[name: string], string>('routineNameKey');
export const diffSchemas = routed<[base: SchemaModel, target: SchemaModel, renames?: RenameMapping[]], SchemaDiff>('diffSchemas');
