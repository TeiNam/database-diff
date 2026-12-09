//! apply/index.ts: ALTER 스크립트 → 새 모델. 문장마다 MySQL 과 같은 결과를 만들고, 받을 수 없는 문장에서 멈춘다 (부분 적용하지 않는다)
pub mod alter_table;
pub mod auto_index;
pub mod client_charset;
pub mod client_comment;
pub mod comment_length;
pub mod def_parser;
pub mod delimiter_command;
pub mod enum_member;
pub mod float_default;
pub mod keys;
pub mod limits;
pub mod lists;
pub mod native_functions;
pub mod no_op;
pub mod normalize_mysql;
pub mod object_stmt;
pub mod options;
pub mod print_dump;
pub mod session;
pub mod state;
pub mod stored_call;
pub mod table_stmt;
pub mod temporal_default;
pub mod types;
pub mod unicode_space;
pub mod unknown_session;
pub mod version_comment;

use std::sync::LazyLock;

use regex_lite::Regex;
use serde_json::{Map, Value};

use crate::api::{read_arg, to_json};
use crate::apply::alter_table::{alter_table, create_index, drop_index_on};
use crate::apply::client_charset::assert_utf8_session;
use crate::apply::client_comment::{
    assert_comments_read_as_lexed, assert_hints_read_as_lexed, assert_no_command_in_skipped,
    hint_command_after_last,
};
use crate::apply::comment_length::{LongComment, long_comment_reason};
use crate::apply::delimiter_command::{assert_client_delimiters, assert_commands_read_by_both};
use crate::apply::no_op::no_op_handler;
use crate::apply::normalize_mysql::{
    assert_bmp_text, canonical_charset, canonical_collation, charset_of_collation,
    primary_collation,
};
use crate::apply::object_stmt::{create_routine, drop_routine, drop_view, is_create_routine};
use crate::apply::print_dump::print_sql_dump;
use crate::apply::session::{apply_set, resolve_sql_mode};
use crate::apply::state::{State, initial_state};
use crate::apply::table_stmt::{create_table, drop_table, rename_tables};
use crate::apply::types::{
    ApplyDefaults, ApplyError, ApplyOptions, ApplyResult, DEFAULT_SQL_MODE, LiteralBool,
    MYSQL_DEFAULTS, PartialApplyDefaults, RE_EXPORT, fail, is_apply_failure,
};
use crate::apply::unicode_space::{assert_ascii_spaces, assert_leading_spaces};
use crate::apply::unknown_session::{assert_known_real_type, assert_mode_independent_text};
use crate::apply::version_comment::{
    HiddenComment, after_previous, assert_no_stray_close, executed_text, hidden_after_last,
    is_joined_close, is_op, leading_skipped_comments, skipped_comments,
};
use crate::cursor::{Cursor, line_of};
use crate::diff::{RenameKind, RenameMapping};
use crate::error::CoreError;
use crate::js::{NOT_SPACE_CLASS, Pos, SPACE_CLASS, is_js_space, js_trim_end, regex, utf16_slice};
use crate::lexer::{Token, TokenType, tokenize_with};
use crate::model::SchemaModel;
use crate::normalize::routine_lex_mode;
use crate::parse_dump::{ApplySplit, ApplyStatement, split_for_apply, string_rules};

/// 실패 안내에 싣는 문장 글의 길이 (UTF-16 단위)
const MAX_STATEMENT_TEXT: usize = 500;
/// `/^(?:CREATE\s+(?:OR\s+REPLACE\s+)?|ALTER\s+)(?:ALGORITHM\s*=\s*\w+\s+)?(?:DEFINER\s*=\s*\S+\s+)?(?:SQL\s+SECURITY\s+\w+\s+)?VIEW\b/i`
static VIEW_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, ns) = (SPACE_CLASS, NOT_SPACE_CLASS);
    regex(&format!(
        r"(?i)^(?:CREATE{s}+(?:OR{s}+REPLACE{s}+)?|ALTER{s}+)(?:ALGORITHM{s}*={s}*\w+{s}+)?(?:DEFINER{s}*={s}*{ns}+{s}+)?(?:SQL{s}+SECURITY{s}+\w+{s}+)?VIEW\b"
    ))
});
/// 계정 문장 (리뷰 4회차 M-3): 스키마를 바꾸지 않지만 비밀번호를 담을 수 있다. 적용한 스크립트는 버전 이력에 원문 그대로 남으므로 무시하지 않고 지우라고 안내한다
/// (비밀번호가 없는 DROP·RENAME USER 는 무시한다 — no_op.rs). 안내에 문장 글자는 넣지 않는다. `/^(?:CREATE|ALTER)\s+USER\b/i`
static ACCOUNT_RE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i)^(?:CREATE|ALTER){SPACE_CLASS}+USER\b")));
const ACCOUNT_STATEMENT: &str = concat!(
    "계정 문장(CREATE USER·ALTER USER·SET PASSWORD)은 비밀번호를 담을 수 있어 받지 않습니다 — 적용한 스크립트는 버전 이력에 원문 그대로 남으므로, ",
    "비밀번호가 든 계정 문장은 지우고 다시 넣어 주세요 (계정 문장은 스키마를 바꾸지 않습니다)"
);

/// TS `(st, c) => void` 처리기 (no_op::NoOp 와 같은 꼴)
type Handler = fn(&mut State, &mut Cursor<'_>) -> Result<(), CoreError>;

/// ALTER 스크립트를 base 에 적용한다. 받을 수 없는 문장이면 Ok(ApplyResult::Err) 로 멈추고(부분 적용하지 않는다), TS 가 잡지 않는 오류(TypeError 등 — 판정 2)는 Err 다.
/// CRLF 는 '\n' 으로 읽는다 (리뷰 15회차 F3, 8.0.46·8.4.11 에서 mysql 클라이언트로 실측): mysql 클라이언트는 줄마다 끝의 '\r' 하나를 떼고 '\n' 으로 이어 보내, 여러 줄 문자열의
/// '\r\n' 도 MySQL 은 '\n' 으로 저장한다 (COMMENT·DEFAULT·루틴 본문). 줄 번호는 그대로다. 덤프 업로드는 원문 그대로 읽는다
pub fn apply_script(
    base: &SchemaModel,
    script: &str,
    opts: &ApplyOptions,
) -> Result<ApplyResult, CoreError> {
    keys::clear_positions();
    let text = normalize_script(script);
    let (split, defaults, sql_mode) = match prepare(&text, opts) {
        Ok(prepared) => prepared,
        Err(e) if e.kind == "LexError" => {
            let reason = format!("스크립트를 문장으로 나누지 못했습니다: {}", e.message);
            return Ok(failure(0, 1, "", reason));
        }
        Err(e) if is_apply_failure(&e) => return Ok(failure(0, 1, "", e.message)),
        Err(e) => return Err(e),
    };
    let mut st = initial_state(base, &opts.schema_name, defaults.clone(), &sql_mode);
    let mut applied = 0usize;
    for (i, s) in split.statements.iter().enumerate() {
        match apply_statement(&mut st, s, &text) {
            Ok(is_ddl) => applied += usize::from(is_ddl),
            Err(e) if is_stop(&e) => {
                return Ok(failure(
                    i + 1,
                    s.statement.line,
                    &s.statement.ddl,
                    e.message,
                ));
            }
            Err(e) => return Err(e),
        }
    }
    // 마지막 문장 뒤에서 렉서가 뒤 DDL 을 삼켰을 수 있는 실행 주석 (리뷰 12회차 R12-3·13회차 F2)과 클라이언트 명령이 든 힌트 (리뷰 15회차 후속 — '\.' 이 DDL 을 실행한다)
    let hidden = hidden_after_last(&text, &split.trailing)
        .or_else(|| hint_command_after_last(&text, &split.trailing.hints));
    if let Some(hidden) = hidden {
        return Ok(hidden_failure(&text, &hidden, !split.statements.is_empty()));
    }
    if applied == 0 {
        return Ok(failure(0, 1, "", "적용할 DDL 문장이 없습니다"));
    }
    let renames = collect_renames(&st);
    Ok(ApplyResult::Ok {
        ok: LiteralBool,
        model: st.model,
        applied: applied as f64,
        renames,
        defaults,
    })
}

/// 맨 앞 BOM 하나를 떼고 CRLF 를 '\n' 으로 읽는다
fn normalize_script(script: &str) -> String {
    script
        .strip_prefix('\u{FEFF}')
        .unwrap_or(script)
        .replace("\r\n", "\n")
}

/// 문장 나누기, 스키마 기본값, 처음 세션 SQL_MODE (TS 의 차례 — 앞의 것이 먼저 실패한다)
fn prepare(
    text: &str,
    opts: &ApplyOptions,
) -> Result<(ApplySplit, ApplyDefaults, String), CoreError> {
    let split = split_for_apply(text)?;
    let defaults = resolve_defaults(
        opts.defaults
            .as_ref()
            .unwrap_or(&PartialApplyDefaults::default()),
    )?;
    let sql_mode = initial_sql_mode(opts.sql_mode.as_deref())?;
    Ok((split, defaults, sql_mode))
}

/// index: 1부터 센 문장 번호 (0: 특정 문장이 아님). 문장 글은 앞 500 UTF-16 단위만 싣는다
fn failure(index: usize, line: usize, statement: &str, reason: impl Into<String>) -> ApplyResult {
    ApplyResult::Err {
        ok: LiteralBool,
        error: ApplyError {
            index: index as f64,
            line: line as f64,
            statement: utf16_slice(statement, 0, MAX_STATEMENT_TEXT),
            reason: reason.into(),
        },
    }
}

/// 마지막 문장 뒤의 거부는 문장 번호가 없어(0) 서버·웹이 줄을 붙이지 않는다 — 안내 글에 그 줄을 밝힌다 (리뷰 13회차 F3). 문장이 없으면 스크립트의 줄이다
fn hidden_failure(text: &str, hidden: &HiddenComment, after_statement: bool) -> ApplyResult {
    let line = line_of(text, hidden.at.utf16);
    let place = if after_statement {
        "마지막 문장 뒤"
    } else {
        "스크립트"
    };
    let rest = text.get(hidden.at.byte..).unwrap_or_default();
    failure(
        0,
        line,
        rest,
        format!("{place}(줄 {line})의 {}", hidden.reason),
    )
}

/// 스키마 기본 문자셋·콜레이션: 이름을 MySQL 표기로 맞춘다. 안 준 값은 MySQL 기본값으로 채우되,
/// 문자셋만 주면 그 문자셋의 기본 콜레이션을, 콜레이션만 주면 그 콜레이션의 문자셋을 쓴다. 둘 다 주면 서로 맞는지 본다
pub fn resolve_defaults(given: &PartialApplyDefaults) -> Result<ApplyDefaults, CoreError> {
    let collation = given
        .collation
        .as_deref()
        .map(canonical_collation)
        .transpose()?;
    let Some(charset) = &given.charset else {
        return match collation {
            None => Ok(MYSQL_DEFAULTS.clone()),
            Some(collation) => Ok(ApplyDefaults {
                charset: charset_of_collation(&collation)?.to_owned(),
                collation,
            }),
        };
    };
    let charset = canonical_charset(charset)?;
    let collation = match collation {
        None => primary_collation(charset)?.to_owned(),
        Some(c) if charset_of_collation(&c)? != charset => {
            return fail(format!(
                "스키마 기본 콜레이션 {c} 은 문자셋 {charset} 의 콜레이션이 아닙니다 (MySQL 1253)"
            ));
        }
        Some(c) => c,
    };
    Ok(ApplyDefaults {
        charset: charset.to_owned(),
        collation,
    })
}

/// 처음 세션 SQL_MODE (ApplyOptions.sql_mode). 안 주면 MySQL 8.0/8.4 기본 모드이고, 주면 SET SQL_MODE = '…' 의 값처럼 검사하고 MySQL 순서로 맞춘다
fn initial_sql_mode(given: Option<&str>) -> Result<String, CoreError> {
    let Some(given) = given else {
        return Ok(DEFAULT_SQL_MODE.to_owned());
    };
    resolve_sql_mode(given).map_err(|e| match is_apply_failure(&e) {
        true => CoreError::apply_failure(format!(
            "처음 세션 SQL_MODE(스크립트를 실행한 서버의 sql_mode)를 쓸 수 없습니다: {}",
            e.message
        )),
        false => e,
    })
}

/// check_statement 가 만든 것: MySQL 이 이 문장에서 실행하는 글과 그 토큰
struct Checked {
    executed: String,
    tokens: Vec<Token>,
}

/// TS applyStatement 의 앞부분 (테스트 하네스 version_comment::test_support 도 부른다): 문장 나누기·mysql 클라이언트가 MySQL 과 같게 읽는지 보고 MySQL 이 실행하는 글을 만든다.
/// script: 문장을 나눈 원문 (실행 주석의 표지는 문장 앞에 있을 수 있다). 모드 검사는 쓴 글 그대로 본다 — 건너뛰는 실행 주석 안의 글도 문장 나누기는 읽었다 (보수적)
fn check_statement(st: &State, script: &str, s: &ApplyStatement) -> Result<Checked, CoreError> {
    let nbe = s.statement.no_backslash_escapes;
    let leading = leading_skipped_comments(script, s)?; // 앞 문장 뒤의 문장 없는 덩어리·DELIMITER 줄의 건너뛰는 실행 주석 (리뷰 12회차 Claude F5)
    assert_commands_read_by_both(script, &s.leading.commands)?; // DELIMITER 줄 앞의 클라이언트 버퍼 (리뷰 15회차 F1·F2)
    assert_leading_spaces(script, s, &leading)?;
    assert_client_delimiters(script, &s.leading.commands)?; // 클라이언트가 다르게 읽는 DELIMITER 인자 (리뷰 15회차 후속)
    let after = |at: Pos| after_previous(script, at);
    // 문장 앞의 것은 그 줄을 밝힌다
    let before = |at: Pos| match at.utf16 < s.offset.utf16 {
        true => after_previous(script, at),
        false => String::new(),
    };
    assert_hints_read_as_lexed(script, &s.leading.notes.hints, after)?; // 여러 줄 힌트·힌트 안의 '\'·'/*!' (리뷰 15회차 F4·후속)
    assert_comments_read_as_lexed(script, &s.leading.notes.comments, after)?; // 일반 주석 안의 '/*' (리뷰 15회차 후속)
    let skipped = skipped_comments(script, s)?; // 실행 주석의 버전 번호 (리뷰 11회차 R11-2)
    assert_hints_read_as_lexed(script, &s.notes.hints, before)?;
    assert_comments_read_as_lexed(script, &s.notes.comments, before)?;
    let executed = executed_text(s, &skipped);
    let ddl = &s.statement.ddl;
    assert_same_backslash_mode(st, ddl, nbe)?;
    let written = tokenize_with(ddl, string_rules(nbe))?;
    assert_no_command_in_skipped(script, s, &written, &skipped)?; // 건너뛰는 실행 주석 안의 '\' (리뷰 15회차 후속)
    assert_no_stray_close(s, &written)?; // 짝 없는 '*/' — apply_tokens 는 문장 끝의 '*/' 를 감싼 주석의 닫힘으로 뗀다 (리뷰 14회차)
    assert_mode_independent_text(st, ddl, &written)?; // 세션 SQL_MODE 를 모르면 모드에 따라 달리 읽히는 백슬래시·큰따옴표 (리뷰 10회차)
    let tokens = match executed == *ddl {
        true => written,
        false => tokenize_with(&executed, string_rules(nbe))?,
    };
    assert_ascii_spaces(script, s, &skipped, &tokens)?; // 따옴표·주석 밖의 NBSP 등 (리뷰 11회차 Claude F5)
    Ok(Checked { executed, tokens })
}

/// DDL 을 적용했으면 true, 세션 문장(SET·USE)과 무시하는 문장(no_op.rs), 건너뛰는 실행 주석뿐인 문장이면 false
fn apply_statement(st: &mut State, s: &ApplyStatement, script: &str) -> Result<bool, CoreError> {
    let Checked { executed, tokens } = check_statement(st, script, s)?;
    if tokens.is_empty() {
        return Ok(false); // 주석뿐인 문장은 MySQL 도 오류 없이 지나간다
    }
    apply_tokens(st, &executed, &tokens, s.statement.no_backslash_escapes)
}

/// 루틴은 본문 안의 ';' 와 덩어리의 경계를 assert_one_routine 이 가르고, 그 밖의 문장은 끝의 ';' 를 뗀 덩어리에 문장이 하나만 있어야 한다
/// (assert_one_statement — 지원하지 않는 문장은 그보다 먼저 지원 범위 안내로 거부한다)
fn apply_tokens(
    st: &mut State,
    statement: &str,
    tokens: &[Token],
    nbe: bool,
) -> Result<bool, CoreError> {
    let (routine, _) = without_comment_end(statement, tokens);
    if is_create_routine(routine) {
        assert_utf8_session(st, statement, tokens)?; // UTF-8 이 아닌 세션 문자셋 (리뷰 11회차 Claude F4)
        create_routine(st, routine, nbe)?;
        return Ok(true);
    }
    // 끝의 ';' 를 먼저 떼고 실행 주석의 닫는 '*/' 를 찾는다: 구분자를 바꾼 동안의 '/*!40101 ALTER … */;' 도 안의 문장이다 (리뷰 3회차 M-2)
    let (ddl, toks) = without_comment_end(statement, without_trailing_semicolons(tokens));
    let mut c = Cursor::new(toks, ddl);
    let session = session_handler(&c)?;
    let Some(handler) = session.or_else(|| ddl_handler(&mut c)) else {
        return fail(unsupported(ddl));
    };
    assert_one_statement(c.toks)?;
    if session.is_none() {
        assert_bmp_strings(c.toks)?;
        assert_utf8_session(st, ddl, c.toks)?;
        assert_known_real_type(st, c.toks)?;
        if nbe {
            assert_no_backslash_type_values(c.toks, ddl)?;
        }
    }
    run_handler(st, handler, &mut c)?;
    Ok(session.is_none())
}

/// 처리기를 부른다. 정의 파서가 던진 긴 COMMENT(LongComment)는 세션 SQL_MODE 에 맞는 안내로 바꾼다 — 파서는 세션을 모른다 (comment_length.rs, 리뷰 11회차 Claude F1)
fn run_handler(st: &mut State, handler: Handler, c: &mut Cursor) -> Result<(), CoreError> {
    handler(st, c).map_err(|e| match LongComment::from_error(&e) {
        Some(long) => CoreError::apply_failure(long_comment_reason(st, &long)),
        None => e,
    })
}

/// 문장 종류에 맞는 DDL 처리기 (지원하지 않는 문장이면 None). c 는 처리기가 읽기 시작할 자리로 옮긴다
fn ddl_handler(c: &mut Cursor) -> Option<Handler> {
    if c.accept_word(&["ALTER", "TABLE"]) {
        return Some(alter_table);
    }
    if c.accept_word(&["DROP", "INDEX"]) {
        return Some(drop_index_on);
    }
    let creates_index = c.is_word(&["CREATE", "INDEX"])
        || ["UNIQUE", "FULLTEXT", "SPATIAL"]
            .iter()
            .any(|w| c.is_word(&["CREATE", w, "INDEX"]));
    if creates_index {
        c.i += 1; // CREATE 뒤부터 읽는다
        return Some(create_index);
    }
    if c.accept_word(&["CREATE", "TABLE"]) {
        return Some(create_table);
    }
    if c.accept_word(&["DROP", "TABLE"]) {
        return Some(drop_table);
    }
    if c.accept_word(&["RENAME", "TABLE"]) {
        return Some(rename_tables);
    }
    if c.accept_word(&["DROP", "VIEW"]) {
        return Some(drop_view);
    }
    if c.is_word(&["DROP", "FUNCTION"]) || c.is_word(&["DROP", "PROCEDURE"]) {
        c.i += 1; // DROP 뒤부터 읽는다
        return Some(drop_routine);
    }
    None
}

/// SET·USE 와 무시하는 문장(no_op.rs)의 처리기 — 적용한 DDL 이 아니다. 아니면 None
fn session_handler(c: &Cursor) -> Result<Option<Handler>, CoreError> {
    if c.is_word(&["SET", "PASSWORD"]) {
        return fail(ACCOUNT_STATEMENT);
    }
    if c.is_word(&["SET"]) {
        return Ok(Some(apply_set));
    }
    Ok(match c.is_word(&["USE"]) {
        true => Some(use_schema),
        false => no_op_handler(c),
    })
}

fn use_schema(st: &mut State, c: &mut Cursor) -> Result<(), CoreError> {
    c.expect_word(&["USE"])?;
    let db = c.ident()?;
    if db != st.schema_name || !c.done() {
        return fail(format!("다른 스키마로 USE 할 수 없습니다: {db}"));
    }
    Ok(())
}

/// 덩어리 끝의 ';' 들은 문장을 끝낼 뿐이라 뗀다: 구분자를 바꾼 동안 'ALTER TABLE …;' 로 끝낸 마지막 문장도 mysql 클라이언트가 그대로 보내고 MySQL 이 받는다 (8.0.46·8.4.11 실측, ';;' 도 같다)
fn without_trailing_semicolons(toks: &[Token]) -> &[Token] {
    let end = toks
        .iter()
        .rposition(|t| !is_op(t, ";"))
        .map_or(0, |k| k + 1);
    toks.get(..end).unwrap_or_default()
}

/// 구분자 덩어리 하나에는 문장 하나만 받는다 (리뷰 1회차 I-1·2회차 I-1). 구분자를 바꾼 동안(DELIMITER $$)에는 ';' 가 문장을 끝내지 않고 mysql 클라이언트 명령 '\g'·'\G' 는
/// 덩어리 가운데서 문장을 끝내므로 한 덩어리에 문장이 여럿 들 수 있다. mysql 클라이언트는 그 문장을 모두 실행하는데 (8.0.46·8.4.11 실측: 이미 있는 테이블의
/// CREATE TABLE IF NOT EXISTS 뒤의 ALTER·DROP 도 실행된다), 첫 문장만 읽거나 무시하면 뒤 DDL 이 조용히 사라진다. 루틴이 아닌 문장에는 문자열 밖의 ';'·백슬래시가 올 수 없다
fn assert_one_statement(toks: &[Token]) -> Result<(), CoreError> {
    if !toks.iter().any(|t| is_op(t, ";") || is_op(t, "\\")) {
        return Ok(());
    }
    fail(format!(
        "한 문장 뒤에 다른 문장이 이어져 있습니다 (DELIMITER 로 바꾼 구분자 대신 ';' 로 끝냈거나, DELIMITER 를 ';' 로 되돌리지 않았거나, '\\g' 를 썼습니다) — 뒤 문장이 버려지지 않도록 받지 않습니다 — {RE_EXPORT}"
    ))
}

/// 문장 나누기(split_dump)는 SET SQL_MODE = '…' 꼴만 따라가 NO_BACKSLASH_ESCAPES 를 켜고 끈다 (처음에는 꺼져 있다). 세션 SQL_MODE 와 어긋나면
/// (SET 문이 @@sql_mode·:=·@변수·큰따옴표·SET GLOBAL 꼴로 바꿨거나, 처음 세션 SQL_MODE 에 있다) 이 문장의 문자열을 MySQL 과 다른 이스케이프 규칙으로 읽었으므로,
/// 백슬래시가 든 문장은 받지 않는다 (백슬래시가 없으면 두 규칙이 같다). 세션 SQL_MODE 를 모르면 assert_mode_independent_text 가 같은 규칙으로 까닭을 밝혀 거부한다
fn assert_same_backslash_mode(st: &State, ddl: &str, nbe: bool) -> Result<(), CoreError> {
    if st.sql_mode_unknown.is_some()
        || routine_lex_mode(Some(&st.sql_mode)).no_backslash_escapes == nbe
        || !ddl.contains('\\')
    {
        return Ok(());
    }
    fail(format!(
        "앞의 SET 문이 바꾼 SQL_MODE 나 서버 SQL_MODE(SET 전의 세션 값)의 NO_BACKSLASH_ESCAPES 를 문장 나누기와 다르게 읽어 백슬래시가 든 이 문장을 MySQL 과 같게 읽을 수 없습니다 (그 앞에서 SET SQL_MODE = '…' 꼴로 정하면 됩니다) — {RE_EXPORT}"
    ))
}

/// NO_BACKSLASH_ESCAPES 세션에서 ENUM·SET 값에 백슬래시가 있으면 거부한다: 타입 정규화가 타입 원문을 보통 이스케이프 규칙으로 다시 읽어 값이 바뀐다.
/// 같은 세션의 COMMENT·DEFAULT 는 토큰 값을 그대로 써서 백슬래시가 MySQL 과 같게 남는다 (8.4.11 실측). 토큰을 한 번만 돌며 열린 괄호마다 ENUM·SET 인자 괄호인지 기억해,
/// 그런 괄호 안(더 깊이 중첩된 괄호 안 포함)의 문자열만 본다 — ENUM( 마다 짝 괄호까지 다시 훑으면 중첩 괄호에서 제곱 시간이다 (리뷰 1회차 M-2).
/// JS `/^(ENUM|SET)$/i` 는 ASCII 로만 접는다
fn assert_no_backslash_type_values(toks: &[Token], ddl: &str) -> Result<(), CoreError> {
    let is_type_word = |t: &Token| {
        t.t == TokenType::Word
            && (t.v.eq_ignore_ascii_case("ENUM") || t.v.eq_ignore_ascii_case("SET"))
    };
    let mut opened: Vec<bool> = Vec::new(); // 열린 괄호마다: ENUM·SET 바로 뒤의 괄호인가
    let mut type_args = 0usize; // 열린 ENUM·SET 인자 괄호 수
    for (k, t) in toks.iter().enumerate() {
        if is_op(t, "(") {
            let is_type_args = k
                .checked_sub(1)
                .and_then(|p| toks.get(p))
                .is_some_and(is_type_word);
            opened.push(is_type_args);
            type_args += usize::from(is_type_args);
        } else if is_op(t, ")") {
            if opened.pop() == Some(true) {
                type_args = type_args.saturating_sub(1);
            }
        } else if type_args > 0
            && t.t == TokenType::String
            && ddl.get(t.bs..t.be).is_some_and(|raw| raw.contains('\\'))
        {
            return fail(format!(
                "NO_BACKSLASH_ESCAPES 세션에서 백슬래시가 든 ENUM·SET 값은 받을 수 없습니다 — {RE_EXPORT}"
            ));
        }
    }
    Ok(())
}

/// 문장의 문자열 리터럴에 4바이트 문자가 있으면 거부한다 (DEFAULT·COMMENT·ENUM 값). 루틴은 본문이 쓴 그대로 찍히므로 COMMENT 만 object_stmt 가 본다
fn assert_bmp_strings(toks: &[Token]) -> Result<(), CoreError> {
    toks.iter()
        .filter(|t| t.t == TokenType::String)
        .try_for_each(|t| assert_bmp_text(&t.v, "문자열"))
}

/// 실행 주석(/*!NNNNN … */)으로 감싼 문장 ('/*!40101 SET … */;' — mysqldump 머리·꼬리): 문장 나누기가 여는 표지만 떼고 닫는 '*/' 를 문장 끝에 남긴다.
/// 문장 끝에 붙은 '*' '/' 는 올바른 문장에 있을 수 없으므로 실행 주석의 끝으로 보고 토큰과 원문에서 함께 뗀다 (원문은 JS trimEnd — 루틴 본문이 된다, 리뷰 1회차 F2).
/// 안의 문장은 MySQL 이 그대로 실행한다
fn without_comment_end<'a>(statement: &'a str, toks: &'a [Token]) -> (&'a str, &'a [Token]) {
    match toks {
        [rest @ .., star, slash] if is_joined_close(star, slash) => {
            let ddl = js_trim_end(statement.get(..star.bs).unwrap_or_default());
            (ddl, rest)
        }
        _ => (statement, toks),
    }
}

fn unsupported(ddl: &str) -> String {
    if VIEW_RE.is_match(ddl) {
        return format!(
            "CREATE·ALTER VIEW 는 1차 지원 범위가 아닙니다 (MySQL 이 뷰 본문을 다시 써서 저장합니다) — {RE_EXPORT}"
        );
    }
    if ACCOUNT_RE.is_match(ddl) {
        return ACCOUNT_STATEMENT.to_owned();
    }
    format!(
        "지원하지 않는 문장입니다: {} — 1차 지원 범위는 ALTER·CREATE·DROP·RENAME TABLE, CREATE·DROP INDEX, CREATE·DROP FUNCTION·PROCEDURE, DROP VIEW 이고, 스키마를 바꾸지 않는 문장(트랜잭션 제어·LOCK·데이터 문장·권한·FLUSH PRIVILEGES·TABLES·테이블 점검·조회)은 무시합니다 — {RE_EXPORT}",
        head_words(ddl)
    )
}

/// TS `ddl.split(/\s+/).slice(0, 3).join(' ')`: JS 공백이 이어진 곳마다 나눈 앞 세 조각. 앞·뒤 공백은 빈 조각이 된다 (H15). 앞 세 조각까지만 훑는다
fn head_words(ddl: &str) -> String {
    const HEAD: usize = 3;
    let mut pieces: Vec<&str> = Vec::with_capacity(HEAD);
    let mut rest = ddl;
    while pieces.len() < HEAD {
        let Some(at) = rest.find(is_js_space) else {
            pieces.push(rest);
            break;
        };
        let (piece, spaces) = rest.split_at(at);
        pieces.push(piece);
        rest = spaces.trim_start_matches(is_js_space);
        if rest.is_empty() {
            if pieces.len() < HEAD {
                pieces.push(""); // 끝의 공백 뒤 빈 조각
            }
            break;
        }
    }
    pieces.join(" ")
}

/// TS `e instanceof ApplyFailure || ParseError || LexError || UnsafeValueError`: 문장을 멈추는 오류 (LongComment·DigitLeadingNameError 는 그 하위 종류). 그 밖은 경계 오류다 (판정 2)
fn is_stop(e: &CoreError) -> bool {
    is_apply_failure(e)
        || matches!(
            e.kind,
            "ParseError" | "DigitLeadingNameError" | "LexError" | "UnsafeValueError"
        )
}

/// 기준 → 결과 이름 대응 (diff 의 rename 매핑 형식): 테이블, 컬럼, 인덱스(PRIMARY 는 빼고) 차례. 새로 만든 객체·지운 객체는 들어가지 않는다
fn collect_renames(st: &State) -> Vec<RenameMapping> {
    let mapping = |kind, table: Option<&String>, from: &String, to: &String| RenameMapping {
        kind,
        table: table.cloned(),
        from: from.clone(),
        to: to.clone(),
        allow_overlap: None,
        extra: Map::new(),
    };
    let moved =
        |to: &String, from: &Option<String>| from.as_ref().filter(|from| *from != to).cloned();
    let mut out = Vec::new();
    for (to, from) in &st.origins.tables {
        if let Some(from) = moved(to, from) {
            out.push(mapping(RenameKind::Table, None, &from, to));
        }
    }
    for (kind, origins) in [
        (RenameKind::Column, &st.origins.columns),
        (RenameKind::Index, &st.origins.indexes),
    ] {
        for (table, names) in origins {
            for (to, from) in names {
                if let Some(from) =
                    moved(to, from).filter(|_| kind != RenameKind::Index || to != "PRIMARY")
                {
                    out.push(mapping(kind, Some(table), &from, to));
                }
            }
        }
    }
    out
}

/// applyScript(base, script, opts): 인자가 모자라거나 타입에 맞지 않으면 경계 오류다 (판정 2)
fn apply_script_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
    let base: SchemaModel = read_arg(name, arg(0))?;
    let script: String = read_arg(name, arg(1))?;
    let opts: ApplyOptions = read_arg(name, arg(2))?;
    to_json(name, &apply_script(&base, &script, &opts)?)
}

/// 경계 분기: applyScript(base, script, opts)·resolveDefaults(given = {})·printSqlDump(model). resolveDefaults 는 인자가 없거나 null 이면 TS 기본값 {} 로 읽는다
pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    let arg = args.first().unwrap_or(&Value::Null);
    match name {
        "resolveDefaults" => Some(
            read_arg::<Option<PartialApplyDefaults>>(name, arg)
                .and_then(|given| resolve_defaults(&given.unwrap_or_default()))
                .and_then(|defaults| to_json(name, &defaults)),
        ),
        "printSqlDump" => Some(
            read_arg::<SchemaModel>(name, arg)
                .and_then(|model| print_sql_dump(&model))
                .map(Value::String),
        ),
        "applyScript" => Some(apply_script_call(name, args)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
