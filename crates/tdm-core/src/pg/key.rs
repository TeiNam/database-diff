//! PG 객체 식별 키. MySQL 과 달리 이름을 소문자로 바꾸지 않는다 — PG 의 인용 이름은 대소문자를 구분한다

/// `{kind}:{name}` — kind 는 객체 자신의 kind 글자 (`table`, `materialized_view`, `function`, …)
pub fn object_key(kind: &str, name: &str) -> String {
    format!("{kind}:{name}")
}

/// 함수·프로시저 객체 이름 `fname(identity 인자 타입, …)` — 이름이 같은 오버로드를 가른다
pub fn routine_name(fname: &str, identity_args: &[String]) -> String {
    format!("{fname}({})", identity_args.join(", "))
}
