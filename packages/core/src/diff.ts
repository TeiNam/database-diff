// 두 스키마 모델의 차이 타입 (구현은 Rust core: crates/tdm-core/src/diff.rs)
import type { Check, Column, ForeignKey, Index, Partitioning, Routine, RoutineKind, SchemaEvidence, Table, View } from './model';
import type { ManualTable } from './manual-review';
import type { IgnoredRename } from './rename-check';

export type Op = 'add' | 'drop' | 'modify' | 'rename';

export interface Change<T> {
  op: Op;
  name: string;
  oldName?: string;
  from?: T;
  to?: T;
  fields: string[];
}

export interface OptionChange {
  key: string;
  from?: string;
  to?: string;
}

export interface TableDiff {
  op: Op;
  name: string;
  oldName?: string;
  from?: Table;
  to?: Table;
  columns: Change<Column>[];
  moved: string[]; // 위치가 바뀐 컬럼 (TARGET 이름)
  indexes: Change<Index>[];
  foreignKeys: Change<ForeignKey>[];
  checks: Change<Check>[];
  options: OptionChange[];
  partition?: { from?: Partitioning; to?: Partitioning };
  skipped: string[]; // partial 출처라 비교하지 못한 속성 ('column.charset' 등)
  unparsed: boolean; // 파싱 실패 객체의 원문이 달라졌음
}

export interface ViewDiff {
  op: 'add' | 'drop' | 'modify';
  name: string;
  from?: View;
  to?: View;
  fields: string[];
}

export interface RoutineDiff {
  op: 'add' | 'drop' | 'modify';
  kind: RoutineKind;
  name: string; // TARGET 표기 (drop 은 BASE 표기)
  from?: Routine;
  to?: Routine;
  fields: string[]; // 'params', 'returns', 'characteristics.deterministic' …, 'body', 'sqlMode'
}

export interface RenameMapping {
  kind: 'table' | 'column' | 'index';
  table?: string; // column/index: TARGET 테이블명
  from: string;
  to: string;
  // column 전용: 겹치는 같은 이름 컬럼이 따로 삭제·추가됨이 확인된 rename (전환 매핑의 remove-column·To-Be 신규 컬럼).
  // 이름이 겹쳐도 먼저 짝지어, 겹친 컬럼은 DROP·ADD 로 처리한다
  allowOverlap?: boolean;
}

export interface SchemaDiff {
  tables: TableDiff[];
  views: ViewDiff[];
  renameCandidates: RenameMapping[];
  ignoredRenames: IgnoredRename[]; // 적용하지 못한 rename 매핑과 이유
  partial: boolean;
  routines: RoutineDiff[];
  routinesUnknown: boolean; // 한쪽이라도 MD 출처라 루틴을 비교하지 않음 (routines 는 빈 배열)
  objectNames: string[]; // BASE·TARGET 의 모든 테이블·뷰 이름 (맞바꾸기 임시 이름이 겹치지 않게 예약)
  manualTables: ManualTable[]; // 생성 DDL 을 그대로 실행할 수 없어 문장을 수동 확인으로 돌릴 테이블과 이유
  // BASE·TARGET 스키마 이름 (빈 이름 제외). 뷰 본문의 `스키마`.`객체` 참조가 이 목록 밖이면 다른 스키마 객체라 로컬 의존이 아니다.
  // 비었거나 없으면(옛 JSON) 한정자로 판정하지 않는다 (같은 이름이면 로컬로 보는 안전 쪽)
  schemaNames?: string[];
  // TARGET 완전성 증거 (completeness.targetEvidence — 원문 판정, 식별 불가 파싱 실패 문장, 객체 0개). complete 가 아니면 부재 기반
  // 파괴 문장(객체·컬럼·파티션 삭제)을 수동 확인으로 돌리고, objects(정의가 끊겼을 수 있는 객체)의 문장은 모두 수동 확인이다.
  // 없으면(옛 JSON) unknown 으로 본다 (15회차)
  targetEvidence?: SchemaEvidence;
}

// 적용된 rename (BASE 이름 → TARGET 이름). InnoDB 는 RENAME TABLE·RENAME/CHANGE COLUMN 때 다른 테이블 FK 의
// 참조 테이블·참조 컬럼도 따라 옮기므로, FK 는 BASE 참조에 이 rename 을 적용한 값으로 TARGET 과 비교한다
export interface AppliedRenames {
  tables: ReadonlyMap<string, string>;
  columns: ReadonlyMap<string, ReadonlyMap<string, string>>; // BASE 테이블명 → (BASE 컬럼명 → TARGET 컬럼명)
}
