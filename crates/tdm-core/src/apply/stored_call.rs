//! apply/stored-call.ts: 무시하는 문장 속 저장 함수 호출 (리뷰 7회차 R7-2·8회차·9회차·10회차). 이 도구는 문장을 실행하지 않으므로
//! 저장 함수가 바꿨을 수 있는 세션 상태를 모르는 값으로 둔다. 문장은 받는다 — 거부는 뒤에서 그 값에 기대는 문장이 한다 (unknown_session·session).
//! 이름이 같은 저장 함수가 있어도 MySQL 이 내장 함수를 부르는 꼴은 native_functions 가 가른다
use crate::apply::def_parser::is_digits;
use crate::apply::native_functions::calls_native_function;
use crate::apply::state::{State, routine_key};
use crate::lexer::{Token, TokenType};
use crate::model::RoutineKind;

/// TS 의 음수 자리(`toks[-1]`)는 undefined 다
fn tok(toks: &[Token], k: isize) -> Option<&Token> {
    usize::try_from(k).ok().and_then(|k| toks.get(k))
}

fn is_op(t: Option<&Token>, v: &str) -> bool {
    t.is_some_and(|t| t.t == TokenType::Op && t.v == v)
}

fn is_model_function(st: &State, name: &str) -> bool {
    st.routine_keys
        .contains(&routine_key(RoutineKind::Function, name))
}

struct Name {
    text: String,
    /// 이름의 첫 토큰 자리
    start: isize,
}

/// toks[end] 에서 끝나는 이름: 백틱 식별자, 단어, 숫자로 시작하는 단어. 렉서는 1fn 을 숫자 1 과 단어 fn 으로 나누므로,
/// 단어 바로 앞에 붙은 숫자 토큰을 이름에 넣는다 (리뷰 8회차 R8-2)
fn name_ending_at(toks: &[Token], end: isize) -> Option<Name> {
    let t = tok(toks, end)?;
    if t.t == TokenType::Ident {
        return Some(Name {
            text: t.v.clone(),
            start: end,
        });
    }
    if t.t != TokenType::Word {
        return None;
    }
    match tok(toks, end - 1) {
        Some(d) if d.t == TokenType::Number && is_digits(&d.v) && d.e == t.s => Some(Name {
            text: format!("{}{}", d.v, t.v),
            start: end - 1,
        }),
        _ => Some(Name {
            text: t.v.clone(),
            start: end,
        }),
    }
}

struct Callee {
    name: Name,
    /// '스키마.이름(' 의 스키마
    schema: Option<Name>,
}

/// toks[open] 의 '(' 앞의 [스키마.]이름. 스키마로 한정한 자리('.' 바로 뒤)는 숫자처럼 보이는 토큰(0xface·0b101·123)도 이름이다
/// (리뷰 9회차 R9-2). 한정하지 않은 숫자는 MySQL 도 리터럴로 읽는다
fn callee_before(toks: &[Token], open: isize) -> Option<Callee> {
    if let Some(last) = tok(toks, open - 1).filter(|t| t.t == TokenType::Number) {
        let schema = if is_op(tok(toks, open - 2), ".") {
            name_ending_at(toks, open - 3)
        } else {
            None
        };
        return schema.map(|schema| Callee {
            name: Name {
                text: last.v.clone(),
                start: open - 1,
            },
            schema: Some(schema),
        });
    }
    let name = name_ending_at(toks, open - 1)?;
    let schema = if is_op(tok(toks, name.start - 1), ".") {
        name_ending_at(toks, name.start - 2)
    } else {
        None
    };
    Some(Callee { name, schema })
}

fn has_mode(sql_mode: &str, mode: &str) -> bool {
    sql_mode.split(',').any(|m| m == mode)
}

/// 호출을 읽는 세션 SQL_MODE 의 IGNORE_SPACE (리뷰 10회차 R10-1). 모르면 None: 세션 SQL_MODE 를 모르거나,
/// 지금 값이 짐작한 처음 세션 SQL_MODE 에서 왔다 (보수적, st.sql_mode_guessed)
fn ignore_space(st: &State) -> Option<bool> {
    if st.sql_mode_unknown.is_some() {
        return None;
    }
    if !has_mode(&st.sql_mode, "IGNORE_SPACE") {
        return Some(false);
    }
    if st.sql_mode_guessed && st.sql_mode == st.initial_sql_mode {
        None
    } else {
        Some(true)
    }
}

/// 스키마 없이 쓴 이름이 MySQL 이 내장 함수로 읽는 꼴인가 (이름과 '(' 사이의 원문으로 공백·주석을 가른다). 이름 토큰이 단어여야 한다
fn is_builtin_call(st: &State, toks: &[Token], src: &str, open: usize, name: &Name) -> bool {
    let (Some(word), Some(paren)) = (
        open.checked_sub(1).and_then(|k| toks.get(k)),
        toks.get(open),
    ) else {
        return false;
    };
    if word.t != TokenType::Word || name.start != open as isize - 1 {
        return false;
    }
    let gap = src.get(word.be..paren.bs).unwrap_or_default();
    calls_native_function(&word.v, gap, ignore_space(st))
}

/// toks[open] 의 '(' 가 저장 함수 호출을 여는가 — 안내에 쓰는 이름. 스키마를 붙인 호출은 늘 저장 함수다: 현재 스키마면 모델의 함수만 보고,
/// 다른 스키마의 함수는 함께 센다. 'INTO t (' 는 INSERT·REPLACE 의 테이블과 컬럼 목록이다. 스키마 없는 이름은 모델의 함수만 보되 내장 함수가 이기는 꼴은 뺀다
fn stored_call_at(st: &State, toks: &[Token], src: &str, open: usize) -> Option<String> {
    let Callee { name, schema } = callee_before(toks, open as isize)?;
    let before = tok(toks, schema.as_ref().unwrap_or(&name).start - 1);
    if before.is_some_and(|t| t.t == TokenType::Word && t.v.to_uppercase() == "INTO") {
        return None;
    }
    if let Some(schema) = schema {
        if schema.text == st.schema_name && !is_model_function(st, &name.text) {
            return None;
        }
        return Some(format!("{}.{}", schema.text, name.text));
    }
    if !is_model_function(st, &name.text) || is_builtin_call(st, toks, src, open, &name) {
        return None;
    }
    Some(name.text)
}

/// 문장이 부르는 첫 저장 함수 (없으면 None). src: 토큰의 원문. 내장 함수 판정은 지금 세션 SQL_MODE 로 한다 —
/// SET 문은 대입하기 전에 문장 전체를 읽으므로 session 이 대입보다 먼저 부른다
pub fn stored_function_call(st: &State, toks: &[Token], src: &str) -> Option<String> {
    (1..toks.len())
        .filter(|&k| is_op(toks.get(k), "("))
        .find_map(|k| stored_call_at(st, toks, src, k))
}

/// 무시하는 문장이 저장 함수를 부르면, 함수가 바꿨을 수 있는 세션 상태를 모르는 값으로 둔다 (리뷰 8회차): 사용자 변수는 모두 잊고
/// (호출 전에 저장한 이름은 안내에 쓰려고 st.forgotten 에 남긴다), UTC 로 정한 세션 time_zone 도 UTC 로 보지 않으며, 전역 sql_mode 도
/// 바뀌었을 수 있다고 기억한다 (st.stored_call). call: 그 문장이 부르는 저장 함수 (None 이면 아무것도 바꾸지 않는다)
pub fn forget_state_changed_by(st: &mut State, call: Option<&str>) {
    let Some(call) = call else {
        return;
    };
    st.forgotten.extend(st.saved.drain().map(|(name, _)| name));
    st.guessed_sql_modes.clear();
    if st.time_zone_utc {
        st.time_zone_unknown = Some(format!(
            "무시한 문장의 저장 함수 호출(`{call}`)이 세션 시간대를 바꿨을 수 있어"
        ));
    }
    st.time_zone_utc = false;
    st.stored_call = Some(call.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::state::initial_state;
    use crate::apply::types::{DEFAULT_SQL_MODE, MYSQL_DEFAULTS};
    use crate::lexer::tokenize;
    use crate::model::SchemaModel;

    const FUNCTIONS: [&str; 12] = [
        "fn_one",
        "1set_m",
        "0xface",
        "0b101",
        "123",
        "concat",
        "now",
        "ifnull",
        "count",
        "json_length",
        "pow",
        "char",
    ];

    /// 현재 스키마 shop 의 함수(FUNCTIONS + extra)와 프로시저 proc_one
    fn model(extra: &[&str]) -> SchemaModel {
        let routine = |kind: &str, name: &str| serde_json::json!({ "kind": kind, "name": name, "params": "", "characteristics": {}, "body": "RETURN 1" });
        let mut routines: Vec<_> = FUNCTIONS
            .iter()
            .chain(extra)
            .map(|n| routine("function", n))
            .collect();
        routines.push(routine("procedure", "proc_one"));
        serde_json::from_value(
            serde_json::json!({ "name": "shop", "tables": [], "views": [], "routines": routines }),
        )
        .unwrap()
    }

    fn state_with(mode: &str, initial: &str) -> State {
        let mut st = initial_state(&model(&[]), "shop", MYSQL_DEFAULTS.clone(), initial);
        st.sql_mode = mode.to_owned();
        st
    }

    fn st() -> State {
        initial_state(
            &model(&[]),
            "shop",
            MYSQL_DEFAULTS.clone(),
            DEFAULT_SQL_MODE,
        )
    }

    fn call_in(sql: &str, st: &State) -> Option<String> {
        stored_function_call(st, &tokenize(sql).unwrap(), sql)
    }

    #[test]
    fn stored_function_call_finds_called_stored_functions() {
        let st = st();
        for (sql, name) in [
            ("SELECT fn_one()", "fn_one"),
            ("select FN_ONE ()", "FN_ONE"),
            ("SELECT `fn_one`()", "fn_one"),
            ("SELECT /* 주석 */ fn_one /* 주석 */ (1)", "fn_one"),
            ("SELECT shop.fn_one()", "shop.fn_one"),
            ("SELECT `shop`.`fn_one`(1)", "shop.fn_one"),
            ("SELECT shop . fn_one()", "shop.fn_one"),
            ("SELECT 1set_m()", "1set_m"),
            ("DO shop.1set_m()", "shop.1set_m"),
            ("SELECT `1set_m`()", "1set_m"),
            ("SELECT 1 + 1set_m(2)", "1set_m"),
            ("SELECT shop.0xface()", "shop.0xface"),
            ("DO shop.0b101()", "shop.0b101"),
            ("SELECT 1 + shop.123(2)", "shop.123"),
            ("SELECT shop.`0xface`()", "shop.0xface"),
            ("SELECT other.0xface()", "other.0xface"),
            ("SELECT NOW ()", "NOW"),
            ("SELECT NOW/**/()", "NOW"),
            ("SELECT count\n(1)", "count"),
            ("SELECT `now`()", "now"),
            ("SELECT `count`(1)", "count"),
            ("SELECT `concat`(1)", "concat"),
            ("SELECT shop.concat(1)", "shop.concat"),
            ("SELECT other.anything(1)", "other.anything"),
            ("SELECT SHOP.fn_one()", "SHOP.fn_one"),
            ("INSERT other.t (id) VALUES (1)", "other.t"),
        ] {
            assert_eq!(call_in(sql, &st).as_deref(), Some(name), "{sql}");
        }
    }

    #[test]
    fn stored_function_call_skips_builtins_literals_and_tables() {
        let st = st();
        for sql in [
            "SELECT NOW(), CONCAT('a', 'b'), IFNULL(NULL, 1), COUNT(*)",
            "SELECT now(), Concat(1)",
            "SELECT CONCAT ('a', 'b')",
            "SELECT CONCAT/**/('a', 'b')",
            "SELECT Ifnull\n(NULL, 1)",
            "SELECT concat /* 주석 */ ('a')",
            "SELECT 0xface()",
            "SELECT 0b101(), 123()",
            "SELECT JSON_LENGTH('{}'), POW(2, 3), CHAR (65)",
            "SELECT json_length /* x */ ('[]')",
            "SELECT fn_one FROM t",
            "SELECT unknown_fn(1)",
            "SELECT proc_one()",
            "SELECT set_m()",
            "SELECT 'fn_one(1)'",
            "SELECT 1 /* fn_one() */",
            "SELECT 1set_m FROM t",
            "SELECT 1e5, 0x1F, 12 FROM t",
            "SELECT shop.unknown_fn(1)",
            "SELECT 1 set_m()",
            "INSERT INTO fn_one (id) VALUES (1)",
            "INSERT INTO other.t (id) VALUES (1)",
            "REPLACE INTO shop.fn_one (id) VALUES (1)",
            "INSERT IGNORE INTO `fn_one`(id) VALUES (1)",
        ] {
            assert_eq!(call_in(sql, &st), None, "{sql}");
        }
    }

    #[test]
    fn ignore_space_session_reads_spaced_names_as_builtins() {
        let st = state_with("IGNORE_SPACE,STRICT_TRANS_TABLES", DEFAULT_SQL_MODE);
        for sql in [
            "SELECT NOW ()",
            "SELECT now\n()",
            "SELECT COUNT\t(1)",
            "SELECT NOW \r\n ()",
        ] {
            assert_eq!(call_in(sql, &st), None, "{sql:?}");
        }
    }

    #[test]
    fn ignore_space_session_still_counts_commented_and_quoted_calls() {
        let st = state_with("IGNORE_SPACE", DEFAULT_SQL_MODE);
        for (sql, name) in [
            ("SELECT NOW/**/()", "NOW"),
            ("SELECT NOW -- x\n()", "NOW"),
            ("SELECT count # x\n(1)", "count"),
            ("SELECT `now`()", "now"),
            ("SELECT shop.now()", "shop.now"),
        ] {
            assert_eq!(call_in(sql, &st).as_deref(), Some(name), "{sql:?}");
        }
    }

    #[test]
    fn unknown_or_guessed_ignore_space_counts_spaced_calls() {
        let mut unknown = state_with("IGNORE_SPACE", DEFAULT_SQL_MODE);
        unknown.sql_mode_unknown = Some("앞의 SET …".into());
        assert_eq!(call_in("SELECT NOW ()", &unknown).as_deref(), Some("NOW"));
        let guessed = state_with("IGNORE_SPACE", "IGNORE_SPACE");
        assert_eq!(call_in("SELECT NOW ()", &guessed).as_deref(), Some("NOW"));
        assert_eq!(call_in("SELECT NOW()", &unknown), None);
    }

    #[test]
    fn literal_sql_mode_equal_to_initial_is_trusted() {
        let mut st = state_with("IGNORE_SPACE", "IGNORE_SPACE");
        st.sql_mode_guessed = false;
        assert_eq!(call_in("SELECT NOW ()", &st), None);
    }

    #[test]
    fn digit_leading_name_ending_in_builtin_is_stored_call() {
        let st = initial_state(
            &model(&["1now"]),
            "shop",
            MYSQL_DEFAULTS.clone(),
            DEFAULT_SQL_MODE,
        );
        assert_eq!(call_in("SELECT 1now()", &st).as_deref(), Some("1now"));
    }

    /// §5.2: 숫자 이음은 ASCII 숫자만 본다 — 전각·아랍 숫자는 렉서가 숫자로 읽지 않고, 비 ASCII 앞 글자가 있어도 자리(UTF-16·바이트)가 맞다
    #[test]
    fn digit_join_is_ascii_only_and_offsets_survive_non_ascii() {
        let st = initial_state(
            &model(&["１set_m", "٣set_m"]),
            "shop",
            MYSQL_DEFAULTS.clone(),
            DEFAULT_SQL_MODE,
        );
        assert_eq!(
            call_in("SELECT '한글😀', 1set_m()", &st).as_deref(),
            Some("1set_m")
        );
        assert_eq!(call_in("SELECT ١set_m()", &st), None);
        assert_eq!(
            call_in("SELECT `한글`.fn_one()", &st).as_deref(),
            Some("한글.fn_one")
        );
        // 내장 판정의 틈도 바이트로 자른다: 비 ASCII 주석을 끼우면 저장 함수다
        assert_eq!(
            call_in("SELECT '😀' + NOW/*한*/()", &st).as_deref(),
            Some("NOW")
        );
        assert_eq!(call_in("SELECT '😀' + NOW()", &st), None);
    }

    #[test]
    fn forget_state_changed_by_moves_saved_names_and_clears_session_guesses() {
        use crate::apply::state::SessionValue;
        let mut st = st();
        forget_state_changed_by(&mut st, None);
        assert_eq!(st.stored_call, None);
        st.saved
            .insert("@a".into(), SessionValue::Known("1".into()));
        st.guessed_sql_modes.insert("@a".into());
        st.time_zone_utc = true;
        forget_state_changed_by(&mut st, Some("fn_one"));
        assert!(st.saved.is_empty() && st.guessed_sql_modes.is_empty());
        assert!(st.forgotten.contains("@a"));
        assert!(!st.time_zone_utc);
        assert_eq!(
            st.time_zone_unknown.as_deref(),
            Some("무시한 문장의 저장 함수 호출(`fn_one`)이 세션 시간대를 바꿨을 수 있어")
        );
        assert_eq!(st.stored_call.as_deref(), Some("fn_one"));
        // UTC 가 아니면 시간대 까닭은 그대로다
        forget_state_changed_by(&mut st, Some("other.f"));
        assert_eq!(
            st.time_zone_unknown.as_deref(),
            Some("무시한 문장의 저장 함수 호출(`fn_one`)이 세션 시간대를 바꿨을 수 있어")
        );
        assert_eq!(st.stored_call.as_deref(), Some("other.f"));
    }
}
