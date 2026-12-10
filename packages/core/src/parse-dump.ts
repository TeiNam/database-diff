// td-export SQL 덤프 파싱 결과 타입 (구현은 Rust core: crates/tdm-core/src/parse_dump.rs)
import type { SchemaModel } from './model';

export interface ParseWarning {
  // parse-error: 파싱 실패(rawDdl만 보존), round-trip: 재출력이 원문과 다름, empty-schema: 객체가 0개인 빈 스키마 (업로드 시 서버가 붙인다)
  // non-schema: 스키마 정의가 아닌 문장·구조 (업로드 거부), incomplete: 끊긴 파일 등 불완전하다는 증거 (저장하되 경고),
  // unverified: 완전한 덤프라는 증거도 불완전하다는 증거도 없음 (td-export 0.1.15 SQL 등 — 업로드 시 서버가 붙인다. 삭제 문장은 수동 확인)
  code: 'parse-error' | 'round-trip' | 'empty-schema' | 'non-schema' | 'incomplete' | 'unverified';
  kind: 'table' | 'view' | 'routine' | 'schema' | 'sequence' | 'type' | 'extension'; // sequence·type·extension 은 PostgreSQL 덤프만
  object: string;
  line: number;
  message: string;
}

export interface ParsedDump {
  model: SchemaModel;
  warnings: ParseWarning[];
}

export interface DumpStatement {
  ddl: string;
  line: number;
  noBackslashEscapes: boolean; // 이 문장을 읽을 때의 세션 SQL_MODE 에 NO_BACKSLASH_ESCAPES 가 있었는지
  terminated: boolean; // 구분자로 끝났는지 (false: 파일 끝에서 끊긴 마지막 문장)
}

export interface DumpScan<S extends DumpStatement = DumpStatement> {
  statements: S[];
  // 파일이 문자열·주석 안에서 끝났다 (끊긴 파일). 그 앞까지의 문장만 statements 에 있고, 끊긴 문장은 terminated=false 로 남는다
  truncated: boolean;
}

// 실행 주석의 여는 표지 (ALTER 적용, 리뷰 11회차 R11-2): '/*!' 의 원문 자리와 뒤에 붙은 버전 숫자 ('' 은 번호 없는 '/*!')
export interface VersionMark {
  readonly at: number;
  readonly digits: string;
}

// 실행 주석 안에서 연 일반 블록 주석 (ALTER 적용, 리뷰 14회차 F1): at 은 그 '/*' 의 원문 자리, mark 는 렉서가 그때 열려 있다고 본 가장 안쪽 실행 주석의 표지
export interface NestedComment {
  readonly at: number;
  readonly mark: VersionMark;
}

// 렉서가 주석으로 건너뛴 힌트 (리뷰 15회차 F4): at 은 그 '/*+' 의 원문 자리, delimiter 는 그때의 구분자 — 힌트가 여러 줄이면 mysql 클라이언트는 둘째 줄부터 그 구분자에서 끊는다
export interface Hint {
  readonly at: number;
  readonly delimiter: string;
}

// 원문의 한 구간에서 렉서가 알린 것: marks 는 렉서가 연 실행 주석 표지, spaces 는 렉서가 공백으로 건너뛴 ASCII 밖 공백(NBSP 등)의 원문 자리 (리뷰 11회차 R11-2·Claude F5),
// closes 는 렉서가 실행 주석을 닫은 '*/' 의 원문 자리 (따옴표·주석 안의 것은 빠진다, 리뷰 13회차), nested 는 실행 주석 안에서 연 일반 주석 (리뷰 14회차 F1), hints 는 렉서가
// 주석으로 건너뛴 힌트 (리뷰 15회차 F4 — 여러 줄 힌트를 본다), comments 는 실행 주석 밖의 일반 블록 주석 '/*' 의 원문 자리 (리뷰 15회차 후속 — 안의 '/*' 를 본다)
export interface LexNotes {
  readonly marks: readonly VersionMark[];
  readonly spaces: readonly number[];
  readonly closes: readonly number[];
  readonly nested: readonly NestedComment[];
  readonly hints: readonly Hint[];
  readonly comments: readonly number[];
}

// DELIMITER 줄 (리뷰 15회차 F1·F2): at 은 DELIMITER 단어의 원문 자리, from 은 그 앞 덩어리가 시작한 자리 (앞 구분자·DELIMITER 줄 바로 뒤, 스크립트 처음) — mysql 클라이언트는
// 그 사이에서 버퍼에 남긴 것에 따라 그 줄을 명령으로 읽는다 (apply/delimiter-command.ts). 그 사이에는 토큰이 없다. end 는 그 줄의 끝(줄바꿈 자리), delimiter 는 문장 나누기가 읽은
// 구분자, previous 는 그 앞의 구분자 — 클라이언트가 인자를 다르게 읽는지 본다
export interface CommandLine {
  readonly from: number;
  readonly at: number;
  readonly end: number;
  readonly delimiter: string;
  readonly previous: string;
}

// 문장 앞(앞 문장 뒤부터)의 것: ends 는 그 안의 문장 없이 끝난 덩어리를 끝낸 구분자의 원문 자리 — 실행 주석이 덩어리 안에서 닫혔는지 본다 (리뷰 13회차). commands 는 그 안의
// DELIMITER 줄 (리뷰 15회차 F1)
export interface LeadingNotes extends LexNotes {
  readonly ends: readonly number[];
  readonly commands: readonly CommandLine[];
}

// ALTER 적용이 쓰는 문장 (splitForApply). offset: ddl 의 원문 자리. marks·spaces: 이 문장의 덩어리(앞 구분자·DELIMITER 줄 뒤부터 이 문장의 끝까지)에서 렉서가 알린 것 —
// 문장이 실행 주석 안에서 시작하면 여는 표지는 ddl 앞에 있다 ('/*!99999 ALTER … */;' 의 ddl 은 'ALTER … */'). leading: 그 앞(앞 문장 뒤부터)의 문장 없이 끝난 덩어리
// ('/*!99999 */;'·'<NBSP>;')와 DELIMITER 줄에서 알린 것 (apply/version-comment.ts·unicode-space.ts, 리뷰 12회차 Claude F5 — 11회차는 버렸다)
export interface ApplyStatement extends DumpStatement, LexNotes {
  readonly offset: number;
  readonly leading: LeadingNotes;
}

// splitForApply 의 결과. trailing: 마지막 문장 뒤(문장 없이 끝난 덩어리·DELIMITER 줄·파일 끝)에서 렉서가 알린 것 — 줄 주석이 뒤 DDL 을 삼킨 건너뛰는 실행 주석을 가린다
// (apply/version-comment.ts, 리뷰 12회차 R12-3)
export interface ApplySplit {
  readonly statements: ApplyStatement[];
  readonly trailing: LexNotes;
}
