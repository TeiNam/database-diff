// buildMigrationFlow·flowRenameMappings 를 Rust 로 부른다
import type { RenameMapping } from '../diff';
import type { DmsMapping } from '../dms-mapping';
import type { MigrationFlow, RenameDirection } from '../migration-flow';
import type { SchemaModel } from '../model';
import { routed } from './runtime';

export const buildMigrationFlow = routed<[base: SchemaModel, target: SchemaModel, mapping: DmsMapping], MigrationFlow>('buildMigrationFlow');
export const flowRenameMappings = routed<[flow: MigrationFlow, direction?: RenameDirection], RenameMapping[]>('flowRenameMappings');
