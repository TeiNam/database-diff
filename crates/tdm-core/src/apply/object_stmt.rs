//! apply/object-stmt.ts: CREATE·DROP FUNCTION·PROCEDURE, DROP VIEW. 루틴 본문은 쓴 그대로 저장한다 (MySQL SHOW CREATE 도 그렇다).
//! 정규식의 JS `\s`·`\S` 는 SPACE_CLASS·NOT_SPACE_CLASS 로 쓰고, `(?i)`·`\b`·`\w` 는 TS(u 플래그 없음)처럼 ASCII 만 본다 (판정 11)
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex_lite::Regex;
use serde_json::Value;

use crate::apply::normalize_mysql::{assert_bmp_text, routine_returns};
use crate::apply::state::{State, object_name, object_name_list, routine_key};
use crate::apply::types::{RE_EXPORT, fail};
use crate::apply::unknown_session::routine_sql_mode;
use crate::apply::version_comment::{is_joined_close, is_op};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::js::{NOT_SPACE_CLASS, SPACE_CLASS, is_js_space, js_trim_end, regex};
use crate::lexer::{Token, tokenize_with};
use crate::model::{Routine, RoutineCharacteristics, RoutineKind, literal};
use crate::parse_dump::string_rules;
use crate::parse_routine::parse_routine;
use crate::routine_body::is_single_routine_body;
use crate::routine_defaults::is_default_characteristic;

/// TS 정규식들의 머리: 'CREATE\s+(?:DEFINER\s*=\s*\S+\s+)?(?:FUNCTION|PROCEDURE)'
fn create_head() -> String {
    let s = SPACE_CLASS;
    format!("CREATE{s}+(?:DEFINER{s}*={s}*{NOT_SPACE_CLASS}+{s}+)?(?:FUNCTION|PROCEDURE)")
}

/// TS CREATE_ROUTINE_RE
static CREATE_ROUTINE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i)^{}\b", create_head())));
/// TS IF_NOT_EXISTS_RE
static IF_NOT_EXISTS: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(
        "(?i)^({}{s}+)IF{s}+NOT{s}+EXISTS{s}+",
        create_head()
    ))
});
/// TS QUALIFIED_NAME_RE: 이름 앞에 스키마를 붙인 꼴 (`db`.name). parse_routine 은 식별자 하나만 이름으로 읽으므로 현재 스키마면 떼고 읽는다
/// (IF NOT EXISTS 는 이미 뗀 문장을 본다)
static QUALIFIED_NAME: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(
        r"(?i)^({}{s}+)(`(?:[^`]|``)*`|\w+){s}*\.{s}*",
        create_head()
    ))
});

fn label(kind: RoutineKind) -> &'static str {
    match kind {
        RoutineKind::Function => "FUNCTION",
        RoutineKind::Procedure => "PROCEDURE",
    }
}

pub fn is_create_routine(ddl: &str) -> bool {
    CREATE_ROUTINE.is_match(ddl)
}

/// 루틴은 만들 때의 세션 SQL_MODE 를 기억한다 (모르면 거부한다 — routine_sql_mode). 이름은 대소문자를 구분하지 않는다
pub fn create_routine(
    st: &mut State,
    ddl: &str,
    no_backslash_escapes: bool,
) -> Result<(), CoreError> {
    let nbe = no_backslash_escapes;
    assert_no_executable_comment(ddl, &tokenize_with(ddl, string_rules(nbe))?)?;
    let if_not_exists = IF_NOT_EXISTS.is_match(ddl);
    let written = if if_not_exists {
        IF_NOT_EXISTS.replace(ddl, "${1}")
    } else {
        Cow::Borrowed(ddl)
    };
    let r = read_routine(
        &without_schema(st, without_terminator(&written, nbe)?)?,
        nbe,
    )?;
    let key = routine_key(r.kind, &r.name);
    let named = format!("{} `{}`", label(r.kind), r.name);
    if st.routine_keys.contains(&key) {
        if if_not_exists {
            return Ok(());
        }
        return fail(format!("{named} 이 이미 있습니다 (MySQL 1304)"));
    }
    let returns = r
        .returns
        .as_deref()
        .map(|raw| routine_returns(raw, &st.defaults.charset, Some(&st.defaults.collation)))
        .transpose()?;
    let sql_mode = routine_sql_mode(st, &named)?;
    st.model.routines.push(Routine {
        returns,
        sql_mode: Some(sql_mode),
        ..r
    });
    st.routine_keys.insert(key);
    Ok(())
}

/// 루틴 정의 안의 실행 주석(/*!NNNNN … */, 번호 없는 /*!): MySQL 은 본문을 표지를 지운 글로 저장한다 (8.0.46·8.4.11 실측: 'BEGIN /*!80000 SELECT 1; */ END' →
/// 'BEGIN  SELECT 1;  END', 버전이 서버보다 높으면 안의 글까지 지운다). 본문은 쓴 그대로 저장하므로 받지 않는다. 루틴을 통째로 감싼 꼴은 applyStatement 가 이미
/// 풀었고, 그 닫는 '*/' 가 문장 가운데 남았으면 (감싼 주석 뒤에 글이 더 있다) 붙은 '*' '/' 토큰으로 보인다. 일반 주석 속 '/*!' 글자도 함께 거부한다 (보수적)
fn assert_no_executable_comment(ddl: &str, toks: &[Token]) -> Result<(), CoreError> {
    let mut pos = 0;
    // 토큰 사이(와 마지막 토큰 뒤)의 글 — 렉서가 건너뛴 공백과 주석
    let mut gaps = toks
        .iter()
        .map(|t| (t.bs, t.be))
        .chain([(ddl.len(), ddl.len())]);
    let marked = toks
        .windows(2)
        .any(|w| matches!(w, [star, slash] if is_joined_close(star, slash)))
        || gaps.any(|(start, end)| {
            let gap = ddl.get(pos..start).unwrap_or_default();
            pos = end;
            gap.contains("/*!")
        });
    if marked {
        return fail(format!(
            "루틴 정의 안의 실행 주석(/*!…*/)은 MySQL 이 표지를 지운 본문으로 저장해 1차 지원 범위가 아닙니다 (루틴을 통째로 감싼 꼴만 받습니다) — {RE_EXPORT}"
        ));
    }
    Ok(())
}

/// 문장 끝의 ';' 는 본문이 아니다: DELIMITER 를 바꾼 스크립트의 'RETURN x + 1; //' 에서 MySQL 은 본문을 'RETURN x + 1' 로 저장한다 (8.0.46·8.4.11 실측; 공백이
/// 끼어도, ';' 가 여럿이어도 같다). 본문 안의 ';' 는 마지막 토큰이 아니고, 뒤에 주석이 따르는 ';' 는 MySQL 도 본문에 남긴다. 둘 다 건드리지 않는다
fn without_terminator(ddl: &str, no_backslash_escapes: bool) -> Result<&str, CoreError> {
    let toks = tokenize_with(ddl, string_rules(no_backslash_escapes))?;
    let mut cut = ddl.len();
    for t in toks.iter().rev() {
        // TS /^\s*$/: 그 ';' 뒤가 JS 공백뿐이다
        let spaces_after = ddl
            .get(t.be..cut)
            .is_some_and(|gap| gap.chars().all(is_js_space));
        if !(is_op(t, ";") && spaces_after) {
            break;
        }
        cut = t.bs;
    }
    Ok(if cut == ddl.len() {
        ddl
    } else {
        js_trim_end(ddl.get(..cut).unwrap_or_default())
    })
}

/// 현재 스키마로 한정한 이름(`shop`.f)은 테이블처럼 받고 스키마를 뗀다 — MySQL 의 SHOW CREATE 도 스키마를 찍지 않는다. 다른 스키마는 거부한다 (object_name 과 같다)
fn without_schema<'d>(st: &State, ddl: &'d str) -> Result<Cow<'d, str>, CoreError> {
    let Some(m) = QUALIFIED_NAME.captures(ddl) else {
        return Ok(Cow::Borrowed(ddl));
    };
    let (Some(all), Some(head), Some(name)) = (m.get(0), m.get(1), m.get(2)) else {
        return Ok(Cow::Borrowed(ddl));
    };
    let schema = match name.as_str().strip_prefix('`') {
        Some(quoted) => quoted
            .strip_suffix('`')
            .unwrap_or(quoted)
            .replace("``", "`"),
        None => name.as_str().to_owned(),
    };
    if schema != st.schema_name {
        return fail(format!(
            "다른 스키마 `{schema}` 의 객체는 바꿀 수 없습니다 — 이 버전은 스키마 `{}` 하나를 나타냅니다",
            st.schema_name
        ));
    }
    Ok(Cow::Owned(format!(
        "{}{}",
        head.as_str(),
        ddl.get(all.end()..).unwrap_or_default()
    )))
}

fn read_routine(ddl: &str, no_backslash_escapes: bool) -> Result<Routine, CoreError> {
    let parsed = parse_or_fail(ddl, no_backslash_escapes)?;
    assert_one_routine(&tokenize_with(
        &parsed.body,
        string_rules(no_backslash_escapes),
    )?)?;
    let characteristics = without_default_characteristics(&parsed.characteristics);
    if let Some(comment) = &characteristics.comment {
        assert_bmp_text(comment, "루틴 COMMENT")?;
        // parse_routine 은 SHOW CREATE 출력을 읽도록 만들어져 COMMENT 를 SQL_MODE 와 상관없이 일반 이스케이프 규칙으로 다시 읽는다.
        // NO_BACKSLASH_ESCAPES 세션에서 직접 쓴 COMMENT 의 백슬래시는 값이 달라지므로 받지 않는다
        if no_backslash_escapes && ddl.contains('\\') {
            return fail(format!(
                "NO_BACKSLASH_ESCAPES 세션에서 백슬래시가 든 루틴 COMMENT 는 받을 수 없습니다 — {RE_EXPORT}"
            ));
        }
    }
    Ok(Routine {
        characteristics,
        ..parsed
    })
}

/// 구분자 덩어리 하나에는 루틴 하나만 받는다 (리뷰 1회차 I-1): mysql 클라이언트는 덩어리를 다중 문장으로 보내고 서버는 루틴이 끝난 뒤의 문장을 따로 실행하는데,
/// 덩어리 전체를 본문으로 읽으면 뒤 DDL 이 본문에 들어가 조용히 사라진다. 본문 판정은 DDL 생성 쪽 최종 검사와 같은 is_single_routine_body 다. 끝의 ';' 는 본문이
/// 아니다 (without_terminator 가 못 뗀, 뒤에 주석이 따르는 ';'). 문장을 끊는 mysql 클라이언트 명령('\g'·'\G')도 받지 않는다 — 문자열 밖 백슬래시는 SQL 이 아니다
fn assert_one_routine(body: &[Token]) -> Result<(), CoreError> {
    let end = body
        .iter()
        .rposition(|t| !is_op(t, ";"))
        .map_or(0, |k| k + 1);
    let toks = body.get(..end).unwrap_or_default();
    if is_single_routine_body(toks) && !toks.iter().any(|t| is_op(t, "\\")) {
        return Ok(());
    }
    fail(format!(
        "구분자 덩어리 하나에는 루틴 하나만 받습니다 — 루틴 뒤에 다른 문장이 이어져 있거나(DELIMITER 를 되돌리지 않았거나 '\\g' 를 썼습니다) 본문이 BEGIN … END 하나나 ';' 없는 문장 하나가 아니어서 MySQL 과 같게 루틴의 끝을 가를 수 없습니다 — {RE_EXPORT}"
    ))
}

/// 덤프에서 읽은 모델과 같은 모양으로 맞춘다: 직접 쓴 기본값 특성(LANGUAGE SQL·NOT DETERMINISTIC·CONTAINS SQL·SQL SECURITY DEFINER·빈 COMMENT)은 저장하지
/// 않는다. 남기면 diff 에 변경이 잘못 잡히고 print·parse 왕복이 달라진다. 기본값이 아닌 특성은 그대로 두고, 새 값을 돌려준다
/// (TS Object.fromEntries(filter) — 키 차례는 구조체 차례다, 판정 1)
fn without_default_characteristics(ch: &RoutineCharacteristics) -> RoutineCharacteristics {
    let kept = |name: &str, value: Value| !is_default_characteristic(name, &value);
    RoutineCharacteristics {
        deterministic: ch
            .deterministic
            .filter(|&v| kept("deterministic", v.into())),
        data_access: ch
            .data_access
            .filter(|v| kept("dataAccess", literal(v).into())),
        security: ch.security.filter(|v| kept("security", literal(v).into())),
        comment: ch
            .comment
            .clone()
            .filter(|v| kept("comment", v.as_str().into())),
        language: ch.language.filter(|v| kept("language", literal(v).into())),
    }
}

/// parse_routine 의 ParseError 는 안내로 바꾼다. 따옴표 없는 숫자 시작 이름(1fn)은 MySQL 이 받으므로 MySQL 오류 번호를 붙이지 않는다 (리뷰 9회차 Claude 참고 3).
/// 그 밖의 오류(LexError)는 그대로 낸다 (TS e instanceof ParseError)
fn parse_or_fail(ddl: &str, no_backslash_escapes: bool) -> Result<Routine, CoreError> {
    parse_routine(ddl, &string_rules(no_backslash_escapes)).or_else(|e| match e.kind {
        "ParseError" => fail(format!(
            "루틴 정의를 읽을 수 없습니다: {} (MySQL 1064)",
            e.message
        )),
        "DigitLeadingNameError" => fail(format!("루틴 정의를 읽을 수 없습니다: {}", e.message)),
        _ => Err(e),
    })
}

/// DROP {FUNCTION|PROCEDURE} [IF EXISTS] name (c 는 DROP 뒤)
pub fn drop_routine(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let kind = if c.accept_word(&["FUNCTION"]) {
        RoutineKind::Function
    } else {
        c.expect_word(&["PROCEDURE"])?;
        RoutineKind::Procedure
    };
    let if_exists = c.accept_word(&["IF", "EXISTS"]);
    let name = object_name(c, st)?;
    if let Some(t) = c.peek(0) {
        return fail(format!("알 수 없는 내용입니다: {} (MySQL 1064)", t.v));
    }
    let key = routine_key(kind, name);
    if !st.routine_keys.contains(&key) {
        if !if_exists {
            return fail(format!("{} `{name}` 이 없습니다 (MySQL 1305)", label(kind)));
        }
        return Ok(());
    }
    st.model
        .routines
        .retain(|r| routine_key(r.kind, &r.name) != key);
    st.routine_keys.remove(&key);
    Ok(())
}

/// DROP VIEW [IF EXISTS] v [, w …] [RESTRICT|CASCADE] (c 는 DROP VIEW 뒤). 하나라도 없으면(IF EXISTS 제외) 아무것도 지우지 않는다
pub fn drop_view(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    let if_exists = c.accept_word(&["IF", "EXISTS"]);
    let names = object_name_list(c, st)?;
    let present: HashSet<&str> = st.model.views.iter().map(|v| v.name.as_str()).collect();
    let missing: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| !present.contains(n))
        .collect();
    if !missing.is_empty() && !if_exists {
        return fail(format!(
            "뷰 `{}` 이 없습니다 (MySQL 1051)",
            missing.join("`, `")
        ));
    }
    let dropped: HashSet<&str> = names.into_iter().collect();
    st.model
        .views
        .retain(|v| !dropped.contains(v.name.as_str()));
    Ok(())
}

#[cfg(test)]
mod tests;
