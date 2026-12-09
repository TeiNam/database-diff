// SHOW CREATE VIEW 읽기 옵션 타입 (구현은 Rust core: crates/tdm-core/src/parse_view.rs)

// strict: 출처가 SHOW CREATE 가 아닌 텍스트(MD 의 View Create SQL 블록)라 본문의 주석도 거부한다.
// 출처와 무관하게 본문·컬럼 목록에 문장 끝(;)·괄호 불균형·클라이언트 명령이 있으면 거부한다 (주입 방지, sql-safety)
export interface ViewParseOptions {
  strict?: boolean;
}
