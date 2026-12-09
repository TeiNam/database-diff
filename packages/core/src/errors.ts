// core 오류 클래스. Rust core(WASM)가 결과 봉투의 err.kind 로 이 이름을 보내면 rust/runtime.ts 가 같은 클래스로 다시 만들어 던진다
// (클래스마다 추가 필드는 없다. LongComment 는 Rust 안에서 ApplyFailure 사유 문구로 바뀌어 경계를 넘지 않는다)

// SQL 텍스트를 토큰으로 나누지 못했다 (닫히지 않은 따옴표·주석 등)
export class LexError extends Error {}

// 토큰을 정의로 읽지 못했다
export class ParseError extends Error {}
// 따옴표 없는 숫자 시작 이름(2024_sales)을 읽지 못했다 — MySQL 은 받는 이름이라 MySQL 오류 번호를 붙이지 않는다
export class DigitLeadingNameError extends ParseError {}

// 실행 문장에 그대로 넣을 수 없는 값 (식별자형 값·식·데이터 타입)
export class UnsafeValueError extends Error {}

// 업로드 자체를 거부해야 하는 DMS 매핑 오류 (JSON 아님, rules 없음, 룰 수 초과)
export class DmsParseError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'DmsParseError';
  }
}

// 문장을 적용할 수 없을 때 (MySQL 이 거부하거나 1차 지원 범위 밖). 메시지는 화면에 그대로 보인다
export class ApplyFailure extends Error {}
