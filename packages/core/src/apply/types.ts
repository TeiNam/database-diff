// ALTER 스크립트 적용(apply)의 공개 타입과 상수 (구현은 Rust core: crates/tdm-core/src/apply/)
import type { RenameMapping } from '../diff';
import type { SchemaModel } from '../model';

// 스키마 기본 문자셋·콜레이션: 문자셋 없이 쓴 CREATE TABLE 과 문자열을 반환하는 함수에 MySQL 은 DB 기본값을 쓰는데,
// td-export 덤프에는 DB 기본값이 없어 사용자가 정한다
export interface ApplyDefaults {
  charset: string;
  collation: string;
}

export interface ApplyOptions {
  schemaName: string; // `cur`.`t` 처럼 한정한 이름과 USE 는 이 스키마일 때만 받는다
  defaults?: Partial<ApplyDefaults>; // 안 준 값(undefined 포함)은 MYSQL_DEFAULTS. 문자셋만 주면 그 기본 콜레이션, 콜레이션만 주면 그 문자셋 (resolveDefaults)
  // 스크립트가 SET SQL_MODE 를 하기 전의 세션 SQL_MODE — 스크립트를 실행한 서버의 sql_mode 다. SET SQL_MODE 없이 만든 루틴이 이 값을 기억한다.
  // SET SQL_MODE = '…' 의 값처럼 검사하고 MySQL 순서로 맞춘다 (resolveSqlMode). 안 주면 DEFAULT_SQL_MODE (리뷰 5회차 M-1)
  sqlMode?: string;
}

export interface ApplyError {
  index: number; // 1부터 (0: 특정 문장이 아님)
  line: number;
  statement: string; // 앞 500자
  reason: string;
}

export type ApplyResult =
  | { ok: true; model: SchemaModel; applied: number; renames: RenameMapping[]; defaults: ApplyDefaults } // defaults: MySQL 표기로 맞춘 스키마 기본값
  | { ok: false; error: ApplyError };

export const MYSQL_DEFAULTS: ApplyDefaults = { charset: 'utf8mb4', collation: 'utf8mb4_0900_ai_ci' };
