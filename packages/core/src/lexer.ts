// SQL 토큰 타입 (렉서 구현은 Rust core: crates/tdm-core/src/lexer.rs)

export type TokenType = 'ident' | 'string' | 'number' | 'word' | 'op';

export interface Token {
  t: TokenType;
  v: string; // 디코딩된 값 (따옴표·이스케이프 제거)
  s: number; // 원문 시작 오프셋
  e: number; // 원문 끝 오프셋 (exclusive)
}

// 렉서가 토큰 없이 지나가는 것 가운데 ALTER 적용이 따로 보는 것 (리뷰 11회차 R11-2·Claude F5). 덤프 파서는 주지 않으므로 토큰은 그대로다
export interface LexWatch {
  // '/*!' 를 실행 주석으로 열었다: at 은 '/*!' 의 원문 자리, digits 는 뒤에 붙은 버전 숫자 ('' 이면 번호 없음)
  versioned(at: number, digits: string): void;
  // 열린 실행 주석을 닫는 '*/' 를 읽었다 (따옴표·주석 안의 것은 아니다): at 은 '*/' 의 원문 자리 (리뷰 13회차)
  closed(at: number): void;
  // 열린 실행 주석 안에서 일반 블록 주석('/* … */' — '/*!'·'/*+' 는 아니다)을 열었다: at 은 그 '/*' 의 원문 자리 (리뷰 14회차 F1)
  nested(at: number): void;
  // 힌트('/*+ … */')를 주석으로 건너뛰었다: at 은 '/*+' 의 원문 자리 (리뷰 14회차 — mysql 8.0 클라이언트는 힌트를 지우지 않고 버퍼에 남긴다)
  hinted(at: number): void;
  // 실행 주석 밖에서 일반 블록 주석('/* … */')을 건너뛰었다: at 은 그 '/*' 의 원문 자리 (리뷰 15회차 후속 — mysql 클라이언트가 안의 '/*' 를 달리 읽는 것을 본다)
  commented(at: number): void;
  // ASCII 가 아닌 공백(NBSP U+00A0·U+3000·U+FEFF … — JS 의 \s)을 토큰 사이 공백으로 건너뛰었다 (MySQL 은 이름의 글자로 읽는다). at 은 그 글자의 원문 자리
  space(at: number): void;
}

// 문자열 규칙. noBackslashEscapes: SQL_MODE 의 NO_BACKSLASH_ESCAPES (백슬래시를 이스케이프로 보지 않음)
// discardVersioned: 버전 번호가 붙은 버전 주석(/*!NNNNN …*/)을 그 버전보다 낮은 서버처럼 주석으로 건너뛴다 (첫 '*/' 까지 —
// 서버는 그 안의 따옴표를 보지 않는다). 번호 없는 '/*!' 는 어느 서버든 실행하므로 그대로 토큰으로 읽는다
// watch: 실행 주석의 여는 표지와 건너뛴 ASCII 밖 공백을 알린다 (LexWatch — 토큰은 바뀌지 않는다)
export interface LexMode {
  noBackslashEscapes?: boolean;
  discardVersioned?: boolean;
  watch?: LexWatch;
}

// 뷰 본문이 쓰는 객체 이름. relations: FROM/JOIN 뒤 테이블·뷰 (테이블·뷰 이름 공간), routines: `이름`( 형태의 함수 호출
// (`schema`.`fn`( 은 fn. 함수 이름 공간 — 같은 이름의 테이블과 무관하다). local 은 tableReferences 와 같다 (다른 스키마 함수도 뺀다)
export interface References {
  relations: string[];
  routines: string[];
}
