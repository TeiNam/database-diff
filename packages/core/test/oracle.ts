// 시험의 판정 도구: Rust core 의 테스트 전용 경계 함수(crates/tdm-core/src/api.rs test_hooks)를 부른다. @tdm/core 에서 내보내지 않는다.
// TS 구현을 지운 뒤(Task 14) 생성 DDL 을 문장으로 나눠 실 MySQL 에 보내고, 주석 부분에 토큰이 없는지·실행 문장이 한 문장인지 본다
import type { Token } from '../src';
import type { StatementBody } from '../src/ddl-alter';
import { callRust } from '../src/rust/runtime';

// 텍스트를 문장으로 나눈다 (끝의 ';'·앞쪽 주석은 빼고, DELIMITER 를 따른다)
export const splitStatements = (text: string): { ddl: string; line: number }[] => callRust('__split_statements_for_test', [text]) as { ddl: string; line: number }[];

// 토큰의 종류와 값 (주석은 토큰이 아니다)
export const tokenize = (text: string): Pick<Token, 't' | 'v'>[] => callRust('__tokenize_for_test', [text]) as Pick<Token, 't' | 'v'>[];

// 문장 본문이 모든 읽기 모드(NO_BACKSLASH_ESCAPES 유무·버전 주석 실행 여부)에서 한 문장인지 (주석 문장은 늘 참)
export const isSingleStatement = (body: StatementBody): boolean => callRust('__is_single_statement_for_test', [body]) as boolean;
