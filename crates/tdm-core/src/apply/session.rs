//! apply/session.ts: SET 문. FOREIGN_KEY_CHECKS·SQL_MODE 를 추적하고, time_zone 은 UTC 로 정했는지만 기억한다 (assert_utc_timestamp_default).
//! 세션 문자셋도 따라간다 (client_charset). 이후 테이블 정의 결과나 허용 여부를 바꾸는 세션 변수는 거부하고, 나머지는 값을 버린다.
//! 값을 쓰는 대상도 값을 모르는 변수에서 정하면 그 SET 에서 거부하지 않고 모르는 값으로 둔다 — 그 값에 기대는 뒤 문장만 거부한다 (unknown_session).
//! 서버 변수(SET GLOBAL·PERSIST·PERSIST_ONLY, @@global.x)는 이 스크립트의 세션을 바꾸지 않아 무시한다. 근거와 실측은 TS 주석에 있다
use serde_json::Value;

use crate::api::read_arg;
use crate::apply::client_charset::{
    NamesWrite, assign_charset, assignment_text, current_charset, is_charset_variable, names_write,
};
use crate::apply::def_parser::is_digits;
use crate::apply::lists::split_list;
use crate::apply::normalize_mysql::base_type;
use crate::apply::state::{SessionValue, State, capped_reason};
use crate::apply::stored_call::{forget_state_changed_by, stored_function_call};
use crate::apply::types::{DEFAULT_SQL_MODE, DefaultSpec, RE_EXPORT, fail};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::js::js_trim;
use crate::lexer::{Token, TokenType};

/// 값에 따라 이후 CREATE TABLE 의 결과나 허용 여부가 달라지는 세션 변수 (소문자)
const SCHEMA_VARIABLES: [&str; 10] = [
    "default_storage_engine",
    "storage_engine",
    "explicit_defaults_for_timestamp",
    "sql_require_primary_key",
    "sql_generate_invisible_primary_key",
    "restrict_fk_on_non_standard_key",
    "default_collation_for_utf8mb4",
    "character_set_database",
    "collation_database",
    "innodb_strict_mode",
];

/// 값을 쓰는 대상: 사용자 변수와 FOREIGN_KEY_CHECKS·SQL_MODE·time_zone·문자셋 변수. 그 밖의 세션 변수는 값을 버린다
fn uses_value(target: &str) -> bool {
    target.starts_with('@')
        || matches!(target, "foreign_key_checks" | "sql_mode" | "time_zone")
        || is_charset_variable(target)
}

/// MySQL 8.0/8.4 의 SQL_MODE 이름. SHOW CREATE·@@sql_mode 가 내는 순서대로 둔다 — resolve_sql_mode 가 이 순서로 줄 세운다
const SQL_MODES: [&str; 22] = [
    "REAL_AS_FLOAT",
    "PIPES_AS_CONCAT",
    "ANSI_QUOTES",
    "IGNORE_SPACE",
    "NOT_USED",
    "ONLY_FULL_GROUP_BY",
    "NO_UNSIGNED_SUBTRACTION",
    "NO_DIR_IN_CREATE",
    "ANSI",
    "NO_AUTO_VALUE_ON_ZERO",
    "NO_BACKSLASH_ESCAPES",
    "STRICT_TRANS_TABLES",
    "STRICT_ALL_TABLES",
    "NO_ZERO_IN_DATE",
    "NO_ZERO_DATE",
    "ALLOW_INVALID_DATES",
    "ERROR_FOR_DIVISION_BY_ZERO",
    "TRADITIONAL",
    "HIGH_NOT_PRECEDENCE",
    "NO_ENGINE_SUBSTITUTION",
    "PAD_CHAR_TO_FULL_LENGTH",
    "TIME_TRUNCATE_FRACTIONAL",
];
/// 다른 모드 여럿을 묶은 이름 (거부한다)
const COMBINATION_SQL_MODES: [&str; 2] = ["ANSI", "TRADITIONAL"];
/// 이후 테이블 정의를 다르게 읽게 하는 모드 (거부한다)
const DDL_SQL_MODES: [&str; 2] = ["REAL_AS_FLOAT", "ANSI_QUOTES"];

/// 대입의 범위. Server: GLOBAL·PERSIST·PERSIST_ONLY — 서버 값을 바꾸고 이 스크립트의 세션 값은 그대로라 무시한다
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Session,
    Server,
}

/// 1단계에서 계산한 값. guessed: 짐작한 처음 세션 SQL_MODE 를 읽었는가 (그 값인 동안의 @@sql_mode 나 그 값을 담은 사용자 변수)
#[derive(Debug, Clone)]
struct Evaluated {
    value: SessionValue,
    guessed: bool,
}

/// 2단계에서 차례로 반영할 대입 하나 (TS `Write = () => void`)
enum Write<'a> {
    Names(NamesWrite),
    /// 서버 sql_mode 를 바꾼 사실 (sql_mode_default)
    ServerSqlMode,
    Assign {
        target: String,
        evaluated: Evaluated,
        /// 쓴 값의 첫 토큰
        written: Option<&'a Token>,
        /// 안내에 쓰는 이 대입 ('SET SQL_MODE=@OLD_SQL_MODE')
        assignment: String,
    },
}

impl Write<'_> {
    fn apply(self, st: &mut State) -> Result<(), CoreError> {
        match self {
            Write::Names(write) => write.apply(st),
            Write::ServerSqlMode => st.server_sql_mode_changed = true,
            Write::Assign {
                target,
                evaluated,
                written,
                assignment,
            } => assign_value(st, &target, evaluated, written, &assignment)?,
        }
        Ok(())
    }
}

/// MySQL 은 대입의 값을 모두 먼저 계산하고(이때 저장 함수가 돈다) 그 뒤에 차례로 대입한다 (set_var.cc sql_set_variables — 리뷰 11회차 Claude F2).
/// 1단계는 값을 차례로 계산하고, 2단계는 대입을 차례로 반영한다. 문장 안의 저장 함수 호출은 먼저 기억한다 (DEFAULT 가 읽는 전역 sql_mode)
pub fn apply_set(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    c.expect_word(&["SET"])?;
    if is_non_schema_set(c)? {
        return Ok(());
    }
    let items = split_list(c.toks.get(c.i..).unwrap_or_default(), "SET")?;
    let calls: Vec<Option<String>> = items
        .iter()
        .map(|toks| stored_function_call(st, toks, c.src))
        .collect();
    if let Some(call) = calls.iter().flatten().next() {
        st.stored_call = Some(call.clone());
    }
    let mut writes = Vec::new();
    let mut scope = Scope::Session;
    for (toks, call) in items.iter().zip(&calls) {
        let mut a = Cursor::new(toks, c.src);
        let (next, write) = evaluate(st, &mut a, scope, call.as_deref())?;
        scope = next;
        writes.extend(write);
    }
    writes.into_iter().try_for_each(|write| write.apply(st))
}

const SCOPE_WORDS: [&str; 5] = ["GLOBAL", "SESSION", "LOCAL", "PERSIST", "PERSIST_ONLY"];

/// 통째로 무시하는 SET: 트랜잭션 특성·활성 역할·계정의 기본 역할·스레드의 자원 그룹. 키워드 뒤에 아무것도 없으면 MySQL 처럼 1064 다. c 는 SET 바로 뒤다
fn is_non_schema_set(c: &Cursor) -> Result<bool, CoreError> {
    let scoped = SCOPE_WORDS.map(|w| [w, "TRANSACTION"]);
    let mut sets: Vec<&[&str]> = vec![&["TRANSACTION"]];
    sets.extend(scoped.iter().map(|w| w.as_slice()));
    sets.extend([
        ["ROLE"].as_slice(),
        ["DEFAULT", "ROLE"].as_slice(),
        ["RESOURCE", "GROUP"].as_slice(),
    ]);
    let Some(words) = sets.into_iter().find(|w| c.is_word(w)) else {
        return Ok(false);
    };
    if c.peek(words.len()).is_none() {
        return fail(format!(
            "SET {} 뒤에 정할 내용이 없습니다 (MySQL 1064)",
            words.join(" ")
        ));
    }
    Ok(true)
}

/// 대입 하나의 값을 계산한다 (1단계). call: 이 대입의 값이 부르는 저장 함수. 돌려주는 범위는 다음 대입이 물려받는다 (가장 최근 수식어).
/// '@@global.x' 처럼 이름에 붙인 범위는 그 대입에만 쓴다
fn evaluate<'a>(
    st: &mut State,
    a: &mut Cursor<'a>,
    inherited: Scope,
    call: Option<&str>,
) -> Result<(Scope, Option<Write<'a>>), CoreError> {
    if a.is_word(&["NAMES"]) || a.is_word(&["CHARACTER"]) || a.is_word(&["CHARSET"]) {
        return Ok((inherited, Some(Write::Names(names_write(st, a)?))));
    }
    let scope = scope_word(a).unwrap_or(inherited);
    let variable = target(a)?;
    if !variable.name.starts_with('@') && variable.scope.unwrap_or(scope) == Scope::Server {
        // 서버 변수: 이 세션과 상관없다. 값 안의 저장 함수 호출은 값을 계산할 때 실행되므로 다른 무시하는 문장과 같이 다룬다 (리뷰 8회차)
        forget_state_changed_by(st, call);
        let write = (variable.name == "sql_mode").then_some(Write::ServerSqlMode);
        return Ok((scope, write));
    }
    Ok((scope, session_write(st, a, variable.name)?))
}

fn scope_word(a: &mut Cursor) -> Option<Scope> {
    if a.accept_word(&["GLOBAL"]) || a.accept_word(&["PERSIST"]) || a.accept_word(&["PERSIST_ONLY"])
    {
        return Some(Scope::Server);
    }
    (a.accept_word(&["SESSION"]) || a.accept_word(&["LOCAL"])).then_some(Scope::Session)
}

/// 세션 변수·사용자 변수 대입의 값을 계산하고(1단계) 반영할 대입을 돌려준다. 값을 버리는 변수면 None — 모르는 값이어도 받는다
fn session_write<'a>(
    st: &State,
    a: &mut Cursor<'a>,
    target: String,
) -> Result<Option<Write<'a>>, CoreError> {
    if SCHEMA_VARIABLES.contains(&target.as_str()) {
        return fail(format!(
            "이후 테이블 정의 결과를 바꾸는 세션 변수는 받을 수 없습니다: {target} — {RE_EXPORT}"
        ));
    }
    if !a.accept_op("=") && !(a.accept_op(":") && a.accept_op("=")) {
        return fail(not_assignment(a));
    }
    let written = a.peek(0);
    let evaluated = value_of(st, a)?;
    if let Some(rest) = a.peek(0) {
        // TS 는 그 토큰부터 원문 끝까지 자른다
        let tail = js_trim(a.src.get(rest.bs..).unwrap_or_default());
        return fail(format!("SET 값은 리터럴·@변수·@@변수만 받습니다: {tail}"));
    }
    if !uses_value(&target) {
        return Ok(None);
    }
    let assignment = assignment_text(a, None);
    Ok(Some(Write::Assign {
        target,
        evaluated,
        written,
        assignment,
    }))
}

/// 계산해 둔 값을 대입한다 (2단계). 세션 sql_mode 의 DEFAULT 는 이때 전역 값, 곧 짐작한 처음 세션 SQL_MODE 를 읽는다 (sql_mode_default)
fn assign_value(
    st: &mut State,
    target: &str,
    evaluated: Evaluated,
    written: Option<&Token>,
    assignment: &str,
) -> Result<(), CoreError> {
    let Evaluated { value, guessed } = evaluated;
    if target.starts_with('@') {
        save_variable(st, target, value, guessed, assignment);
        return Ok(());
    }
    if is_charset_variable(target) {
        assign_charset(st, target, value, written, assignment);
        return Ok(());
    }
    let is_default =
        target == "sql_mode" && matches!(&value, SessionValue::Known(v) if v == "DEFAULT");
    let tracked = if is_default {
        sql_mode_default(st)
    } else {
        value
    };
    match tracked {
        SessionValue::Unknown(why) => {
            set_unknown(st, target, assignment, &why);
            Ok(())
        }
        SessionValue::Known(v) => set_known(st, target, &v, written, is_default || guessed),
    }
}

/// 사용자 변수에 저장한다. guessed: 짐작한 세션 SQL_MODE 를 담는다 (guessed_sql_modes — 다시 저장하면 그 값을 따른다)
fn save_variable(st: &mut State, name: &str, value: SessionValue, guessed: bool, assignment: &str) {
    let stored = match value {
        SessionValue::Unknown(why) => SessionValue::Unknown(capped_reason(&format!(
            "사용자 변수 {name} 에 앞의 `{assignment}` 문장이 알 수 없는 값을 넣었습니다 — {why}"
        ))),
        known => known,
    };
    st.saved.insert(name.to_owned(), stored);
    if guessed {
        st.guessed_sql_modes.insert(name.to_owned());
    } else {
        st.guessed_sql_modes.remove(name);
    }
}

/// 아는 값으로 정한 세션 값 (모르던 값이면 다시 안다). guessed: SQL_MODE 가 짐작한 처음 값에서 왔다
fn set_known(
    st: &mut State,
    target: &str,
    value: &str,
    written: Option<&Token>,
    guessed: bool,
) -> Result<(), CoreError> {
    match target {
        "foreign_key_checks" => {
            st.fk_checks = foreign_key_checks_of(value)?;
            st.fk_checks_unknown = None;
        }
        "sql_mode" => {
            st.sql_mode = sql_mode_of(value, written)?;
            st.sql_mode_unknown = None;
            st.sql_mode_guessed = guessed;
        }
        _ => {
            st.time_zone_utc = is_utc_zone(written);
            st.time_zone_unknown = None;
        }
    }
    Ok(())
}

/// 값을 모르는 변수에서 정한 세션 값 (리뷰 10회차): 거부하지 않고 모르는 값으로 둔다 — 이 대입(assignment)과 까닭(why)을 밝힌다
fn set_unknown(st: &mut State, target: &str, assignment: &str, why: &str) {
    if target == "time_zone" {
        st.time_zone_utc = false;
        st.time_zone_unknown = Some(format!(
            "앞의 `{assignment}` 문장이 세션 시간대를 알 수 없는 값으로 정해({})",
            capped_reason(why)
        ));
        return;
    }
    let reason = capped_reason(&format!(
        "앞의 `{assignment}` 문장이 세션 {} 를 알 수 없는 값으로 정했습니다 — {why}",
        target.to_uppercase()
    ));
    if target == "sql_mode" {
        st.sql_mode_unknown = Some(reason);
        st.sql_mode_guessed = false;
    } else {
        st.fk_checks_unknown = Some(reason);
    }
}

/// 대입한 SQL_MODE 값 (written: 쓴 값의 첫 토큰). 따옴표 없는 FALSE·TRUE 는 정수 0·1 이다. 정수 0 은 빈 모드로 받고 그 밖의 숫자는 거부한다.
/// 변수의 숫자·TRUE·FALSE 는 정수인지 문자열인지 따라가지 않아 함께 거부한다 (리뷰 11회차 Claude F8·12회차 Claude F4)
fn sql_mode_of(value: &str, written: Option<&Token>) -> Result<String, CoreError> {
    let boolean = match value {
        "FALSE" => Some("0"),
        "TRUE" => Some("1"),
        _ => None,
    };
    let shown = match boolean {
        None => value.to_owned(),
        Some(b) => format!("{value}(정수 {b})"),
    };
    let integer = match written.map(|t| t.t) {
        Some(TokenType::Number) => Some(value),
        Some(TokenType::Word) => boolean,
        _ => None,
    };
    if let Some(integer) = integer {
        if !integer.is_empty() && integer.bytes().all(|b| b == b'0') {
            return Ok(String::new());
        }
        let literal = match boolean {
            None => format!("숫자 {value}"),
            Some(_) => shown,
        };
        return fail(format!(
            "SQL_MODE 를 {literal} 로 쓰면 MySQL 이 모드 비트로 읽습니다 — 0(빈 모드) 밖의 숫자는 받지 않습니다 — {RE_EXPORT}"
        ));
    }
    if written.map(|t| t.t) != Some(TokenType::String) && (is_digits(value) || boolean.is_some()) {
        return fail(format!(
            "SQL_MODE 에 넣은 변수 값 {shown} 가 숫자입니다 — MySQL 은 정수면 모드 비트로 읽고 문자열이면 1231 로 거부하는데, 이 도구는 변수 값이 정수인지 따라가지 않습니다 — {RE_EXPORT}"
        ));
    }
    resolve_sql_mode(value)
}

/// TS `/^[+-]0?0:00$/`
fn is_utc_offset(v: &str) -> bool {
    let rest = v.strip_prefix('+').or_else(|| v.strip_prefix('-'));
    matches!(rest, Some("0:00" | "00:00"))
}

/// UTC 를 쓴 리터럴인가. 변수에서 되돌리는 대입·@@time_zone·DEFAULT 는 서버 시간대일 수 있어 UTC 로 보지 않는다
fn is_utc_zone(t: Option<&Token>) -> bool {
    t.is_some_and(|t| {
        matches!(t.t, TokenType::String | TokenType::Word)
            && (is_utc_offset(&t.v) || matches!(t.v.to_uppercase().as_str(), "UTC" | "GMT"))
    })
}

/// TIMESTAMP 컬럼의 리터럴 기본값 (리뷰 3회차 M-1·4회차 M-1): MySQL 은 그 값을 쓰는 세션의 시간대에서 UTC 로 바꿔 저장한다.
/// 스크립트가 앞에서 세션 time_zone 을 UTC 로 정했으면 그대로 받고, 그 밖에는 저장된 값을 알 수 없어 받지 않는다. CURRENT_TIMESTAMP·NULL 과 DATETIME 은 시간대를 타지 않는다
pub fn assert_utc_timestamp_default(
    st: &State,
    column: &str,
    column_type: &str,
    value: Option<&DefaultSpec>,
) -> Result<(), CoreError> {
    if st.time_zone_utc
        || matches!(
            value,
            None | Some(DefaultSpec::Null) | Some(DefaultSpec::Now(_))
        )
        || base_type(column_type) != "timestamp"
    {
        return Ok(());
    }
    let unknown = st
        .time_zone_unknown
        .as_deref()
        .unwrap_or("스크립트를 실행한 서버의 시간대를 알 수 없어");
    fail(format!(
        "TIMESTAMP 컬럼 `{column}` 의 리터럴 기본값은 MySQL 이 세션 시간대에서 UTC 로 바꿔 저장하는데, {unknown} 저장된 값을 정할 수 없습니다 — {RE_EXPORT}"
    ))
}

struct Variable {
    /// '@v' (사용자 변수) 또는 시스템 변수 이름 (소문자)
    name: String,
    /// '@@global.x'·'@@session.x' 처럼 이름에 붙인 범위
    scope: Option<Scope>,
}

/// '@v', '@@[global.|session.]x', 'x'
fn target(a: &mut Cursor) -> Result<Variable, CoreError> {
    if !a.accept_op("@") {
        return Ok(Variable {
            name: a.ident()?.to_lowercase(),
            scope: None,
        });
    }
    if a.accept_op("@") {
        return system_name(a);
    }
    Ok(Variable {
        name: format!("@{}", a.ident()?.to_lowercase()),
        scope: None,
    })
}

fn name_scope(name: &str) -> Option<Scope> {
    match name {
        "global" | "persist" | "persist_only" => Some(Scope::Server),
        "session" | "local" => Some(Scope::Session),
        _ => None,
    }
}

fn system_name(a: &mut Cursor) -> Result<Variable, CoreError> {
    let first = a.ident()?.to_lowercase();
    if !a.accept_op(".") {
        return Ok(Variable {
            name: first,
            scope: None,
        });
    }
    Ok(Variable {
        name: a.ident()?.to_lowercase(),
        scope: name_scope(&first),
    })
}

/// 쓴 값: 리터럴·@변수·@@변수. 값을 알 수 없는 읽기는 왜 모르는지 밝힌 Unknown 이다 — 거부는 그 값에 기대는 뒤 문장이 한다
fn value_of(st: &State, a: &mut Cursor) -> Result<Evaluated, CoreError> {
    if a.accept_op("@") {
        return if a.accept_op("@") {
            system_value(st, a)
        } else {
            user_value(st, a)
        };
    }
    let t = a.next()?;
    let value = match t.t {
        TokenType::String | TokenType::Number => t.v.clone(),
        TokenType::Word => t.v.to_uppercase(),
        _ => return fail(format!("SET 값을 읽을 수 없습니다: {}", t.v)),
    };
    Ok(Evaluated {
        value: SessionValue::Known(value),
        guessed: false,
    })
}

fn system_value(st: &State, a: &mut Cursor) -> Result<Evaluated, CoreError> {
    let source = system_name(a)?;
    if source.scope == Some(Scope::Server) {
        return Ok(Evaluated {
            value: SessionValue::Unknown(format!(
                "서버 변수 값(@@global·@@persist 의 {})은 알 수 없습니다",
                source.name
            )),
            guessed: false,
        });
    }
    Ok(Evaluated {
        value: current(st, &source.name),
        guessed: source.name == "sql_mode" && st.sql_mode_guessed,
    })
}

fn user_value(st: &State, a: &mut Cursor) -> Result<Evaluated, CoreError> {
    let name = format!("@{}", a.ident()?.to_lowercase());
    let value = st
        .saved
        .get(&name)
        .cloned()
        .unwrap_or_else(|| SessionValue::Unknown(unknown_variable(st, &name)));
    Ok(Evaluated {
        value,
        guessed: st.guessed_sql_modes.contains(&name),
    })
}

/// 값을 모르는 사용자 변수. 무시한 문장이 저장 함수를 부른 뒤로 다시 정하지 않은 변수는 그 함수가 바꿨을 수 있다 (리뷰 7회차 R7-2·8회차·9회차)
fn unknown_variable(st: &State, name: &str) -> String {
    let Some(stored_call) = &st.stored_call else {
        return format!("값을 저장하지 않은 변수입니다: {name}");
    };
    let call = format!("무시한 문장의 저장 함수 호출(`{stored_call}`)");
    let reason = if st.forgotten.contains(name) {
        format!(
            "{call}이 이 변수를 바꿨을 수 있습니다. 호출 전에 저장한 값이지만 저장 함수는 어느 사용자 변수든 바꿀 수 있어 그 값을 그대로 쓰지 않는데"
        )
    } else {
        format!("{call}이 이 변수를 바꿨을 수 있는데")
    };
    format!(
        "사용자 변수 {name} 의 값을 알 수 없습니다 — {reason}, 이 도구는 문장을 실행하지 않아 바뀐 값을 모릅니다"
    )
}

/// '변수 = 값' 꼴이 아닌 대입 (SET autocommit 1): 무엇을 바꾸는지 가르지 않고 받지 않는다 (리뷰 9회차 Claude 참고 2)
fn not_assignment(a: &Cursor) -> String {
    format!(
        "'변수 = 값' 꼴이 아닌 SET 은 받지 않습니다: {} … — {RE_EXPORT}",
        assignment_text(a, a.peek(0))
    )
}

/// @@x 로 읽은 세션 값 (모르는 세션 값이면 그 까닭을 그대로 넘긴다). 값을 따라가지 않는 변수(time_zone·unique_checks …)는 모르는 값이다 (리뷰 11회차 R11-3·Claude F6)
fn current(st: &State, name: &str) -> SessionValue {
    match name {
        "foreign_key_checks" => match &st.fk_checks_unknown {
            Some(why) => SessionValue::Unknown(why.clone()),
            None => SessionValue::Known(if st.fk_checks { "1" } else { "0" }.to_owned()),
        },
        "sql_mode" => match &st.sql_mode_unknown {
            Some(why) => SessionValue::Unknown(why.clone()),
            None => SessionValue::Known(st.sql_mode.clone()),
        },
        _ => current_charset(st, name).unwrap_or_else(|| {
            SessionValue::Unknown(format!(
                "시스템 변수 @@{name} 의 값은 이 도구가 따라가지 않아 알 수 없습니다"
            ))
        }),
    }
}

/// 단어 ON·OFF·TRUE·FALSE(대소문자 무관)와 숫자 0·1 을 받는다. DEFAULT 는 버전마다 달라질 수 있어 받지 않는다
fn foreign_key_checks_of(value: &str) -> Result<bool, CoreError> {
    match value.to_uppercase().as_str() {
        "0" | "OFF" | "FALSE" => Ok(false),
        "1" | "ON" | "TRUE" => Ok(true),
        "DEFAULT" => {
            fail("FOREIGN_KEY_CHECKS = DEFAULT 는 받을 수 없습니다 — 0 이나 1 로 써 주세요")
        }
        _ => fail(format!(
            "FOREIGN_KEY_CHECKS 에 쓸 수 없는 값입니다: {value} (MySQL 1231)"
        )),
    }
}

/// SET sql_mode = DEFAULT: 세션 값을 전역 값, 곧 처음 세션 SQL_MODE 로 되돌린다. 앞에서 서버 sql_mode 를 바꿨거나 무시한 문장이 저장 함수를 불렀으면
/// 그 전역 값은 알 수 없어 모르는 값이다 (리뷰 7회차 R7-1·8회차·10회차)
fn sql_mode_default(st: &State) -> SessionValue {
    let changed = if st.server_sql_mode_changed {
        Some("이 스크립트가 그 앞에서 전역(GLOBAL·PERSIST) sql_mode 를 바꿔".to_owned())
    } else {
        st.stored_call.as_ref().map(|call| {
            format!("무시한 문장의 저장 함수 호출(`{call}`)이 전역 sql_mode 를 바꿨을 수 있어")
        })
    };
    match changed {
        None => SessionValue::Known(st.initial_sql_mode.clone()),
        Some(changed) => SessionValue::Unknown(format!(
            "DEFAULT 는 세션 값을 전역 sql_mode 로 되돌리는데, {changed} 그 값을 알 수 없습니다"
        )),
    }
}

/// 쓴 모드를 MySQL 순서로 줄 세워 대문자로 돌려준다. 같은 이름은 한 번만 쓰고 빈 항목은 건너뛴다. 묶음 이름과 REAL_AS_FLOAT·ANSI_QUOTES 는 받지 않는다.
/// 여기서 DEFAULT 는 MySQL 기본 모드다. 문구의 이름은 쓴 차례(TS Set 의 넣은 차례)에서 처음 걸린 것이다 — 겹친 이름은 차례를 바꾸지 않아 목록을 그대로 훑는다
pub fn resolve_sql_mode(value: &str) -> Result<String, CoreError> {
    if value == "DEFAULT" {
        return Ok(DEFAULT_SQL_MODE.to_owned());
    }
    let upper = value.to_uppercase();
    let written: Vec<&str> = upper.split(',').filter(|mode| !mode.is_empty()).collect();
    if let Some(unknown) = written.iter().find(|mode| !SQL_MODES.contains(mode)) {
        return fail(format!(
            "SQL_MODE 에 쓸 수 없는 값입니다: {unknown} (MySQL 1231)"
        ));
    }
    if let Some(combination) = written
        .iter()
        .find(|mode| COMBINATION_SQL_MODES.contains(mode))
    {
        return fail(format!(
            "SQL_MODE {combination} 는 다른 모드 여럿을 묶은 이름이라 받을 수 없습니다 — {RE_EXPORT}"
        ));
    }
    if let Some(ddl) = written.iter().find(|mode| DDL_SQL_MODES.contains(mode)) {
        return fail(format!(
            "SQL_MODE {ddl} 는 이후 테이블 정의를 다르게 읽게 해 받을 수 없습니다 — {RE_EXPORT}"
        ));
    }
    let ordered: Vec<&str> = SQL_MODES
        .into_iter()
        .filter(|mode| written.contains(mode))
        .collect();
    Ok(ordered.join(","))
}

/// 경계 분기: resolveSqlMode(value)
pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "resolveSqlMode" => Some(
            read_arg::<String>(name, args.first().unwrap_or(&Value::Null))
                .and_then(|value| resolve_sql_mode(&value))
                .map(Value::String),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
