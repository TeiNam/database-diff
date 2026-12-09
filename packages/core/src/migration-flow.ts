// DMS 전환 표 타입 (구현은 Rust core: crates/tdm-core/src/migration_flow.rs)

// conflict: 서로 다른 As-Is 원본(룰 없이 같은 이름으로 이어지는 것 포함)이 같은 To-Be 목적지로 간다 (17회차 2). 검증 완료가 아니다
export type TableFlowStatus = 'ok' | 'conflict' | 'missing-target' | 'missing-source' | 'excluded' | 'unmapped-target';

export type ColumnFlowStatus = 'renamed' | 'same' | 'conflict' | 'removed' | 'added' | 'dropped' | 'missing';

export interface ColumnFlow {
  asIs?: string;
  toBe?: string;
  asIsType?: string;
  toBeType?: string;
  status: ColumnFlowStatus;
}

export interface TableFlow {
  asIs?: string;
  toBe?: string;
  status: TableFlowStatus;
  renamed: boolean; // 테이블 rename 룰이 적용됨
  columns: ColumnFlow[];
}

export interface MigrationFlowTotals {
  tables: Record<TableFlowStatus, number>;
  columns: Record<ColumnFlowStatus, number>;
  inScope: number; // 전환 대상 테이블 (ok + conflict + missing-target + missing-source)
  verified: number; // ok 이면서 컬럼 missing·conflict 가 없는 테이블
}

export interface MigrationFlow {
  fromSchema: string;
  toSchema?: string;
  tables: TableFlow[];
  totals: MigrationFlowTotals;
}

export type RenameDirection = 'forward' | 'reverse';
