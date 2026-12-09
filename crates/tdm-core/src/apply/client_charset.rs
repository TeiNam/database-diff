//! apply/client-charset.ts: 세션 문자셋 (리뷰 11회차 Claude F4·12회차 R12-2). MySQL 은 문장의 바이트를 character_set_client 로 읽고
//! 문자열 리터럴은 character_set_connection 으로 바꿔 저장한다. 두 문자셋이 UTF-8 계열이나 binary 가 아니면, 또는 모르면, ASCII 밖 글자가 든
//! DDL·루틴 문장을 거부한다 — 깨진 글자를 재현하지 않는다. 처음 세션은 utf8mb4 와 utf8mb4_0900_ai_ci 다 (CLIENT_DEFAULTS)
use crate::apply::normalize_mysql::known_primary_collation;
use crate::apply::state::{SessionValue, State, capped_reason};
use crate::apply::types::{RE_EXPORT, fail};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::lexer::{Token, TokenType};

/// 값을 따라가는 세션 문자셋 변수 (소문자). character_set_connection 과 collation_connection 은 서로를 정한다
pub const CHARSET_VARIABLES: [&str; 4] = [
    "character_set_client",
    "character_set_connection",
    "character_set_results",
    "collation_connection",
];
/// 스크립트(UTF-8)의 바이트를 같은 글자로 읽는 문자셋 (utf8 은 utf8mb3 로 읽는다)
const SAFE_CHARSETS: [&str; 3] = ["utf8mb4", "utf8mb3", "binary"];
const GLOBAL_DEFAULT: &str = "DEFAULT 는 서버의 전역 값을 읽는데 그 값을 알 수 없습니다";

pub fn is_charset_variable(name: &str) -> bool {
    CHARSET_VARIABLES.contains(&name)
}

/// 세션의 연결 문자셋과 콜레이션 (character_set_connection·collation_connection)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub charset: SessionValue,
    pub collation: SessionValue,
}

/// 문자셋 이름 (소문자, utf8 은 MySQL 8.0 처럼 utf8mb3)
fn charset_name(name: &str) -> String {
    let lower = name.to_lowercase();
    if lower == "utf8" {
        "utf8mb3".to_owned()
    } else {
        lower
    }
}

/// 콜레이션 이름 (소문자, utf8_ 로 시작하면 MySQL 8.0 처럼 utf8mb3_)
fn collation_name(name: &str) -> String {
    let lower = name.to_lowercase();
    match lower.strip_prefix("utf8_") {
        Some(rest) => format!("utf8mb3_{rest}"),
        None => lower,
    }
}

/// 문자셋을 정한 연결: 콜레이션은 그 문자셋의 기본 콜레이션이다. 이 도구가 기본 콜레이션을 모르는 문자셋이면 콜레이션만 모른다
fn connection_of(charset: SessionValue) -> Connection {
    let collation = match &charset {
        SessionValue::Unknown(_) => charset.clone(),
        SessionValue::Known(cs) => match known_primary_collation(cs) {
            Some(collation) => SessionValue::Known(collation.to_owned()),
            None => {
                SessionValue::Unknown(format!("문자셋 {cs} 의 기본 콜레이션은 이 도구가 모릅니다"))
            }
        },
    };
    Connection { charset, collation }
}

/// 콜레이션을 정한 연결: 문자셋은 binary 면 binary, 그 밖에는 첫 '_' 앞이다
fn connection_with(collation: SessionValue) -> Connection {
    let charset = match &collation {
        SessionValue::Unknown(_) => collation.clone(),
        SessionValue::Known(c) if c == "binary" => SessionValue::Known("binary".to_owned()),
        SessionValue::Known(c) => {
            SessionValue::Known(charset_name(c.split('_').next().unwrap_or_default()))
        }
    };
    Connection { charset, collation }
}

fn set_connection(st: &mut State, c: Connection) {
    st.connection_charset = c.charset;
    st.connection_collation = c.collation;
}

/// @@character_set_client·@@character_set_connection·@@character_set_results·@@collation_connection 은 따라간 값을 읽는다. 아니면 None
pub fn current_charset(st: &State, name: &str) -> Option<SessionValue> {
    let value = match name {
        "character_set_client" => &st.client_charset,
        "character_set_connection" => &st.connection_charset,
        "character_set_results" => &st.results_charset,
        "collation_connection" => &st.connection_collation,
        _ => return None,
    };
    Some(value.clone())
}

/// 대입 하나의 원문 (`SET ` + 첫 토큰부터 끝 토큰까지). session 의 안내도 쓴다
pub(crate) fn assignment_text(a: &Cursor, end: Option<&Token>) -> String {
    let text = match (a.toks.first(), end.or(a.toks.last())) {
        (Some(first), Some(last)) => a.src.get(first.bs..last.be).unwrap_or_default(),
        _ => "",
    };
    format!("SET {text}")
}

/// SET NAMES·CHARACTER SET 이 2단계에서 반영할 대입 (applySet)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamesWrite {
    charset: SessionValue,
    connection: Connection,
}

impl NamesWrite {
    pub fn apply(self, st: &mut State) {
        st.client_charset = self.charset.clone();
        st.results_charset = self.charset;
        set_connection(st, self.connection);
    }
}

/// SET NAMES x [COLLATE y] · NAMES DEFAULT 는 client·results·connection 을 함께 x 로, collation_connection 을 y 나 x 의 기본 콜레이션으로 정한다.
/// SET CHARACTER SET x · CHARSET x 는 client·results 를 x 로, connection 을 스키마 기본 문자셋·콜레이션으로 정한다. DEFAULT 는 모르는 값이다.
/// a 는 NAMES·CHARACTER·CHARSET 자리이고, 돌려주는 대입은 apply_set 이 2단계에서 반영한다
pub fn names_write(st: &State, a: &mut Cursor) -> Result<NamesWrite, CoreError> {
    let statement = assignment_text(a, None);
    let names = a.accept_word(&["NAMES"]);
    if !names && !a.accept_word(&["CHARSET"]) {
        a.expect_word(&["CHARACTER", "SET"])?;
    }
    let t = a.next()?;
    if !matches!(t.t, TokenType::Word | TokenType::Ident | TokenType::String) {
        return fail(format!("문자셋 이름이 필요합니다: {} (MySQL 1064)", t.v));
    }
    let charset = if t.t == TokenType::Word && t.v.to_uppercase() == "DEFAULT" {
        SessionValue::Unknown(format!("앞의 `{statement}` 문장의 {GLOBAL_DEFAULT}"))
    } else {
        SessionValue::Known(charset_name(&t.v))
    };
    // COLLATE 는 NAMES x 뒤에만 쓴다 (NAMES DEFAULT COLLATE y 는 1064)
    let collate = if names && !charset.is_unknown() && a.accept_word(&["COLLATE"]) {
        Some(collation_name(&a.next()?.v))
    } else {
        None
    };
    if let Some(rest) = a.peek(0) {
        return fail(format!("알 수 없는 내용입니다: {} (MySQL 1064)", rest.v));
    }
    let connection = match (names, collate) {
        (false, _) => Connection {
            charset: SessionValue::Known(charset_name(&st.defaults.charset)),
            collation: SessionValue::Known(st.defaults.collation.clone()),
        },
        (true, None) => connection_of(charset.clone()),
        (true, Some(collate)) => Connection {
            charset: charset.clone(),
            collation: SessionValue::Known(collate),
        },
    };
    Ok(NamesWrite {
        charset,
        connection,
    })
}

/// 문자셋 변수 대입 (apply_set 2단계). written: 쓴 값의 첫 토큰 (단어 DEFAULT 는 서버의 전역 값을 읽는다). 모르는 값이면 이 대입(assignment)과 까닭을 남긴다
pub fn assign_charset(
    st: &mut State,
    target: &str,
    value: SessionValue,
    written: Option<&Token>,
    assignment: &str,
) {
    let is_default_word = written.is_some_and(|t| t.t == TokenType::Word)
        && matches!(&value, SessionValue::Known(v) if v == "DEFAULT");
    let resolved = if is_default_word {
        SessionValue::Unknown(GLOBAL_DEFAULT.to_owned())
    } else {
        value
    };
    let known = match resolved {
        SessionValue::Unknown(why) => SessionValue::Unknown(capped_reason(&format!(
            "앞의 `{assignment}` 문장이 세션 {target} 를 알 수 없는 값으로 정했습니다 — {why}"
        ))),
        known => known,
    };
    if target == "collation_connection" {
        let collation = match known {
            SessionValue::Known(c) => SessionValue::Known(collation_name(&c)),
            unknown => unknown,
        };
        return set_connection(st, connection_with(collation));
    }
    let charset = match known {
        SessionValue::Known(c) => SessionValue::Known(charset_name(&c)),
        unknown => unknown,
    };
    match target {
        "character_set_connection" => set_connection(st, connection_of(charset)),
        "character_set_client" => st.client_charset = charset,
        _ => st.results_charset = charset,
    }
}

/// 세션 문자셋이 스크립트의 UTF-8 바이트를 같은 글자로 읽지 않으면 ASCII 밖 글자가 든 DDL·루틴 문장을 거부한다.
/// ddl: 문장 원문, toks: 그 토큰 (주석 속 글자는 토큰이 아니다)
pub fn assert_utf8_session(st: &State, ddl: &str, toks: &[Token]) -> Result<(), CoreError> {
    let Some(refusal) = unsafe_charset(st) else {
        return Ok(());
    };
    if toks
        .iter()
        .any(|t| !ddl.get(t.bs..t.be).unwrap_or_default().is_ascii())
    {
        return fail(refusal);
    }
    Ok(())
}

/// 받을 수 없는 세션 문자셋의 안내 (둘 다 UTF-8 계열·binary 면 None)
fn unsafe_charset(st: &State) -> Option<String> {
    for (name, value) in [
        ("character_set_client", &st.client_charset),
        ("character_set_connection", &st.connection_charset),
    ] {
        match value {
            SessionValue::Unknown(why) => {
                return Some(format!(
                    "세션 {name} 를 알 수 없어 MySQL 이 이 문장의 ASCII 밖 글자(한글 등)를 어떤 글자로 저장했는지 정할 수 없습니다 — {why} — {RE_EXPORT}"
                ));
            }
            SessionValue::Known(cs) if !SAFE_CHARSETS.contains(&cs.as_str()) => {
                return Some(format!(
                    "세션 {name}={cs} 가 UTF-8 이 아니어서 MySQL 이 이 문장의 ASCII 밖 글자(한글 등)를 {cs} 바이트로 읽어 다른 글자로 저장합니다 — {RE_EXPORT}"
                ));
            }
            SessionValue::Known(_) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::state::test_support::empty_state;
    use crate::lexer::tokenize;

    fn known(v: &str) -> SessionValue {
        SessionValue::Known(v.to_owned())
    }

    /// SET 뒤의 대입 하나를 names_write 로 읽어 반영한다
    fn names(st: &mut State, item: &str) -> Result<(), CoreError> {
        let toks = tokenize(item)?;
        let mut a = Cursor::new(&toks, item);
        names_write(st, &mut a)?.apply(st);
        Ok(())
    }

    fn session(st: &State) -> [&SessionValue; 4] {
        [
            &st.client_charset,
            &st.results_charset,
            &st.connection_charset,
            &st.connection_collation,
        ]
    }

    #[test]
    fn names_write_sets_client_results_and_connection() {
        let mut st = empty_state();
        names(&mut st, "NAMES latin1").unwrap();
        assert_eq!(
            session(&st),
            [
                &known("latin1"),
                &known("latin1"),
                &known("latin1"),
                &known("latin1_swedish_ci")
            ]
        );
        names(&mut st, "names UTF8 collate UTF8_BIN").unwrap();
        assert_eq!(
            session(&st),
            [
                &known("utf8mb3"),
                &known("utf8mb3"),
                &known("utf8mb3"),
                &known("utf8mb3_bin")
            ]
        );
        // 기본 콜레이션을 모르는 문자셋은 콜레이션만 모른다
        names(&mut st, "NAMES 'nope'").unwrap();
        assert_eq!(
            st.connection_collation,
            SessionValue::Unknown("문자셋 nope 의 기본 콜레이션은 이 도구가 모릅니다".into())
        );
    }

    #[test]
    fn character_set_uses_schema_defaults_for_connection() {
        let mut st = empty_state();
        st.defaults.charset = "UTF8".into();
        st.defaults.collation = "utf8mb3_general_ci".into();
        names(&mut st, "CHARACTER SET latin1").unwrap();
        assert_eq!(
            session(&st),
            [
                &known("latin1"),
                &known("latin1"),
                &known("utf8mb3"),
                &known("utf8mb3_general_ci")
            ]
        );
        names(&mut st, "CHARSET `binary`").unwrap();
        assert_eq!(st.client_charset, known("binary"));
    }

    #[test]
    fn names_default_is_unknown_with_statement() {
        let mut st = empty_state();
        names(&mut st, "NAMES DEFAULT").unwrap();
        let why = "앞의 `SET NAMES DEFAULT` 문장의 DEFAULT 는 서버의 전역 값을 읽는데 그 값을 알 수 없습니다";
        assert_eq!(st.client_charset, SessionValue::Unknown(why.into()));
        assert_eq!(st.connection_collation, SessionValue::Unknown(why.into()));
        // NAMES DEFAULT 뒤의 COLLATE 는 읽지 않아 남은 내용이다
        let e = names(&mut empty_state(), "NAMES DEFAULT COLLATE utf8mb4_bin").unwrap_err();
        assert_eq!(e.message, "알 수 없는 내용입니다: COLLATE (MySQL 1064)");
    }

    #[test]
    fn names_write_refuses_bad_names() {
        let message = |item: &str| names(&mut empty_state(), item).unwrap_err().message;
        assert_eq!(
            message("NAMES 1"),
            "문자셋 이름이 필요합니다: 1 (MySQL 1064)"
        );
        assert_eq!(
            message("NAMES utf8mb4 x"),
            "알 수 없는 내용입니다: x (MySQL 1064)"
        );
        assert_eq!(message("CHARACTER latin1"), "CHARACTER SET 필요 (줄 1)");
        assert_eq!(message("NAMES"), "예상치 못한 끝 (줄 끝)");
    }

    #[test]
    fn assign_charset_tracks_each_variable() {
        let mut st = empty_state();
        let word = tokenize("DEFAULT").unwrap();
        assign_charset(
            &mut st,
            "collation_connection",
            known("UTF8_unicode_ci"),
            None,
            "SET collation_connection = 'UTF8_unicode_ci'",
        );
        assert_eq!(st.connection_charset, known("utf8mb3"));
        assert_eq!(st.connection_collation, known("utf8mb3_unicode_ci"));
        assign_charset(&mut st, "collation_connection", known("binary"), None, "x");
        assert_eq!(st.connection_charset, known("binary"));
        assign_charset(
            &mut st,
            "character_set_connection",
            known("UTF8"),
            None,
            "x",
        );
        assert_eq!(st.connection_collation, known("utf8mb3_general_ci"));
        assign_charset(
            &mut st,
            "character_set_client",
            known("DEFAULT"),
            word.first(),
            "SET character_set_client = DEFAULT",
        );
        assert_eq!(
            st.client_charset,
            SessionValue::Unknown("앞의 `SET character_set_client = DEFAULT` 문장이 세션 character_set_client 를 알 수 없는 값으로 정했습니다 — DEFAULT 는 서버의 전역 값을 읽는데 그 값을 알 수 없습니다".into())
        );
        // 따옴표 친 'DEFAULT' 는 문자셋 이름이다
        assign_charset(
            &mut st,
            "character_set_results",
            known("DEFAULT"),
            None,
            "x",
        );
        assert_eq!(st.results_charset, known("default"));
    }

    /// §5.2: ASCII 밖 글자는 토큰 원문만 본다 (UTF-16 위치 대신 바이트로 잘라도 같은 글자) — 주석 속 한글은 걸리지 않는다
    #[test]
    fn assert_utf8_session_checks_token_text_only() {
        let mut st = empty_state();
        let check = |st: &State, sql: &str| {
            let toks = tokenize(sql).unwrap();
            assert_utf8_session(st, sql, &toks).map_err(|e| e.message)
        };
        assert_eq!(check(&st, "CREATE TABLE `가` (id INT)"), Ok(()));
        names(&mut st, "NAMES latin1").unwrap();
        assert_eq!(check(&st, "CREATE TABLE t (id INT) /* 한글 */"), Ok(()));
        let latin1 = format!(
            "세션 character_set_client=latin1 가 UTF-8 이 아니어서 MySQL 이 이 문장의 ASCII 밖 글자(한글 등)를 latin1 바이트로 읽어 다른 글자로 저장합니다 — {RE_EXPORT}"
        );
        assert_eq!(
            check(&st, "CREATE TABLE `😀` (id INT)"),
            Err(latin1.clone())
        );
        assert_eq!(
            check(&st, "/* 앞 */ CREATE TABLE t (c INT COMMENT 'é')"),
            Err(latin1)
        );
        let mut unknown = empty_state();
        unknown.connection_charset = SessionValue::Unknown("까닭".into());
        assert_eq!(
            check(&unknown, "CREATE TABLE `가` (id INT)"),
            Err(format!(
                "세션 character_set_connection 를 알 수 없어 MySQL 이 이 문장의 ASCII 밖 글자(한글 등)를 어떤 글자로 저장했는지 정할 수 없습니다 — 까닭 — {RE_EXPORT}"
            ))
        );
    }

    #[test]
    fn current_charset_reads_tracked_values_only() {
        let st = empty_state();
        assert_eq!(
            current_charset(&st, "collation_connection"),
            Some(known("utf8mb4_0900_ai_ci"))
        );
        assert_eq!(current_charset(&st, "character_set_database"), None);
    }
}
