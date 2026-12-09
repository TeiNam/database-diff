// AWS DMS table-mapping 전환 매핑의 타입과 공개 상수 (구현은 Rust core: crates/tdm-core/src/dms_mapping.rs)

// AWS DMS table-mapping JSON → 전환 매핑. 모든 object-locator 는 As-Is 이름 기준이고, 이름 비교는 대소문자를 무시한다
export const MAX_DMS_RULES = 20_000;

// conflict: 서로 다른 원본이 같은 목적지로 가는 rename (17회차 2 — DMS 에서도 데이터가 한 대상에 합쳐진다)
export type DmsWarningCode = 'unsupported' | 'duplicate' | 'invalid' | 'conflict';

export interface DmsWarning {
  ruleId: string;
  code: DmsWarningCode;
  message: string;
}

export interface DmsTableRename {
  ruleId: string;
  from: string; // As-Is 테이블 (locator 원문)
  to: string; // To-Be 테이블
}

export interface DmsColumnRename {
  ruleId: string;
  table: string; // As-Is 테이블
  from: string; // As-Is 컬럼
  to: string; // To-Be 컬럼
}

export interface DmsRemovedColumn {
  ruleId: string;
  table: string; // As-Is 테이블
  column: string; // As-Is 컬럼
}

export interface DmsMapping {
  fromSchema: string;
  toSchema?: string;
  selection: { include: string[]; exclude: string[] }; // table-name 패턴 (% 와일드카드)
  tables: DmsTableRename[];
  columns: DmsColumnRename[];
  removedColumns: DmsRemovedColumn[];
  ruleCount: number;
}

export interface ParseDmsOptions {
  // As-Is 스키마 이름(BASE Schema). 지정하면 그 스키마(대소문자 무시)의 룰만 쓴다
  fromSchema?: string;
}
