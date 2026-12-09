// 스키마 모델. 'unknown' 목록에 있는 속성은 출처(MD)에서 알 수 없으므로 diff에서 건너뛴다.
export type Fidelity = 'full' | 'partial';

export type ColumnField = 'charset' | 'collation' | 'default' | 'onUpdate' | 'generated' | 'invisible' | 'srid';

export type ColumnStorage = 'DISK' | 'MEMORY';
export type ColumnFormat = 'FIXED' | 'DYNAMIC' | 'DEFAULT';

export interface Column {
  name: string;
  type: string; // 정규화된 타입 원문: 'varchar(32)', 'int unsigned', "enum('a','b')"
  charset?: string; // DDL에 명시된 경우만
  collation?: string;
  generated?: { expr: string; stored: boolean }; // expr은 바깥 괄호 안쪽 원문
  nullable: boolean;
  srid?: number;
  storage?: ColumnStorage; // /*!50606 STORAGE DISK|MEMORY */ (NDB 용, InnoDB 는 보존만 한다)
  columnFormat?: ColumnFormat; // /*!50606 COLUMN_FORMAT FIXED|DYNAMIC|DEFAULT */
  invisible: boolean;
  default?: string; // SQL 원문: "NULL", "'0'", "CURRENT_TIMESTAMP", "(uuid())". undefined = DEFAULT 절 없음
  onUpdate?: string;
  autoIncrement: boolean;
  comment?: string; // 디코딩된 값
  unknown?: ColumnField[];
}

export type IndexKind = 'PRIMARY' | 'UNIQUE' | 'INDEX' | 'FULLTEXT' | 'SPATIAL';
export type IndexField = 'kind' | 'partDetails' | 'partOrder' | 'using' | 'parser' | 'comment' | 'invisible';

export interface IndexPart {
  column?: string;
  expr?: string; // 함수형 키 파트: ((expr))의 안쪽
  length?: number; // prefix 길이
  desc: boolean;
}

export interface Index {
  name: string; // PK는 'PRIMARY'
  kind: IndexKind;
  parts: IndexPart[];
  using?: string;
  keyBlockSize?: number; // KEY_BLOCK_SIZE=n (테이블 값과 다를 때만 SHOW CREATE 에 나온다)
  parser?: string;
  comment?: string;
  invisible: boolean;
  unknown?: IndexField[];
}

export interface ForeignKey {
  name: string;
  columns: string[];
  refSchema?: string;
  refTable: string;
  refColumns: string[];
  onDelete?: string; // undefined = 기본(RESTRICT/NO ACTION)
  onUpdate?: string;
}

export interface Check {
  name: string;
  expr: string; // CHECK (...)의 안쪽
  enforced: boolean;
}

export interface TableOption {
  key: string; // 'ENGINE', 'DEFAULT CHARSET', 'COLLATE', 'ROW_FORMAT', 'COMMENT' …
  value: string; // SQL 원문 ('InnoDB', "'주문'")
}

export interface PartitionDef {
  name: string;
  def: string; // 이름 뒤 원문: "VALUES LESS THAN (202511) COMMENT = '…' ENGINE = InnoDB"
}

export interface Partitioning {
  version: string; // /*!50100 의 숫자
  clause: string; // 'PARTITION BY …' 전체 원문 (출력용)
  method: string; // 'RANGE', 'RANGE COLUMNS', 'HASH', 'LINEAR KEY' … (대문자)
  expr: string; // 분할 표현식 (괄호 안쪽 원문)
  count?: number; // PARTITIONS n
  partitions: PartitionDef[];
}

export type TableField = 'checks' | 'partition';

export interface Table {
  kind: 'table';
  name: string;
  columns: Column[];
  indexes: Index[];
  foreignKeys: ForeignKey[];
  checks: Check[];
  options: TableOption[];
  partition?: Partitioning;
  fidelity: Fidelity;
  unknown?: TableField[];
  comparableOptions?: string[]; // partial 출처에서 비교 가능한 옵션 키. undefined = 전부 비교
  parseError?: string;
  rawDdl?: string; // 파싱 실패 또는 왕복 불일치 시 정규화된 원문
}

export interface View {
  kind: 'view';
  name: string;
  algorithm?: string;
  security?: string;
  checkOption?: string; // 'CASCADED' | 'LOCAL'
  columnList?: string; // VIEW `v` (…) 의 안쪽 원문
  body: string; // AS 뒤 SELECT 원문
  fidelity: Fidelity;
  parseError?: string;
  rawDdl?: string;
}

export type RoutineKind = 'function' | 'procedure';
export type RoutineDataAccess = 'CONTAINS SQL' | 'NO SQL' | 'READS SQL DATA' | 'MODIFIES SQL DATA';

// 루틴 특성. undefined 는 기본값(NOT DETERMINISTIC, CONTAINS SQL, SQL SECURITY DEFINER, LANGUAGE SQL, 주석 없음)
export interface RoutineCharacteristics {
  deterministic?: boolean;
  dataAccess?: RoutineDataAccess;
  security?: 'DEFINER' | 'INVOKER';
  comment?: string; // 디코딩된 값
  language?: 'SQL';
}

// 저장 함수·프로시저 (DEFINER는 비교 대상이 아니므로 버린다). 이름은 대소문자를 구분하지 않고 맞춘다
export interface Routine {
  kind: RoutineKind;
  name: string;
  params: string; // 괄호 안 원문 (앞뒤 공백 제거)
  returns?: string; // function 전용: RETURNS 뒤 타입 원문
  characteristics: RoutineCharacteristics;
  body: string; // 특성 뒤 본문 원문
  sqlMode?: string; // 루틴을 만들 때의 SQL_MODE (td-export 0.1.52+ 가 루틴마다 내보낸다)
  parseError?: string;
  rawDdl?: string; // 파싱 실패 또는 왕복 불일치 시 정규화된 원문
}

// 이름을 알아낼 수 없는 파싱 실패 문장(스키마 덤프가 아닌 내용 등)에 붙이는 객체 이름
export const UNIDENTIFIED_NAME = '(unknown)';

export interface SchemaModel {
  name: string;
  tables: Table[];
  views: View[];
  routines: Routine[];
  routinesUnknown?: boolean; // 출처(MD)에 루틴 정보가 없어 루틴을 알 수 없음
  // 원문이 완전한 td-export 스키마 출력이라는 증거 (completeness — 15회차). 없으면(직접 만든 모델·옛 JSON) unknown 으로 본다.
  // TARGET 의 증거가 complete 가 아니면 부재 기반 파괴 문장(객체·컬럼·파티션 삭제)을 수동 확인으로 돌린다
  evidence?: SchemaEvidence;
}

// complete: 양성 증거(td-export SQL 헤더·트레일러, MD 구조·모든 섹션·마지막 섹션 완결)가 있음. incomplete: 끊김·누락 등 음성 증거.
// unknown: 어느 쪽 증거도 없음 (td-export 0.1.15 SQL 등)
export type EvidenceLevel = 'complete' | 'incomplete' | 'unknown';

export interface SchemaEvidence {
  level: EvidenceLevel;
  reason?: string; // complete 가 아닌 이유
  objects: string[]; // 정의가 끊겼을 수 있는 객체 (이 객체의 문장은 모두 수동 확인)
}
