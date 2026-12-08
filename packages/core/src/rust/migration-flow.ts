// buildMigrationFlow·flowRenameMappings 를 Rust 로 부른다. TS 구현(../migration-flow)은 그림자 모드 비교와 core 안의 호출(toRenameMappings 등)에 남는다
import { buildMigrationFlow as tsBuildMigrationFlow, flowRenameMappings as tsFlowRenameMappings } from '../migration-flow';
import { routed } from './shadow';

export const buildMigrationFlow = routed('buildMigrationFlow', tsBuildMigrationFlow);
export const flowRenameMappings = routed('flowRenameMappings', tsFlowRenameMappings);
