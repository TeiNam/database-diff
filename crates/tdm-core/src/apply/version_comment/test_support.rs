//! 테스트 하네스: apply/index.ts 의 applyScript·applyStatement·applyTokens 가 이 모듈들(version_comment·client_comment·unicode_space·
//! delimiter_command·object_stmt)을 부르는 차례를 그대로 돈다. 다른 모듈의 검사(assertSameBackslashMode·assertModeIndependentText·assertOneStatement …)와
//! 처리기(ALTER·SET·CREATE TABLE …)는 빼고, 루틴·뷰 문장만 적용한다 (apply_objects). TS 쪽 같은 하네스는 /tmp/rust-core-t12/probe/harness.ts 다
use crate::apply::client_comment::{
    assert_comments_read_as_lexed, assert_hints_read_as_lexed, assert_no_command_in_skipped,
    hint_command_after_last,
};
use crate::apply::delimiter_command::{assert_client_delimiters, assert_commands_read_by_both};
use crate::apply::object_stmt::{create_routine, drop_routine, drop_view, is_create_routine};
use crate::apply::state::test_support::empty_state;
use crate::apply::state::{State, initial_state};
use crate::apply::types::{DEFAULT_SQL_MODE, MYSQL_DEFAULTS, RE_EXPORT};
use crate::apply::unicode_space::{assert_ascii_spaces, assert_leading_spaces};
use crate::apply::version_comment::{
    Region, after_previous, assert_no_stray_close, executed_text, hidden_after_last,
    is_joined_close, is_op, leading_skipped_comments, skipped_comments,
};
use crate::cursor::{Cursor, line_of};
use crate::error::CoreError;
use crate::js::{Pos, js_trim_end};
use crate::lexer::{Token, tokenize_with};
use crate::model::SchemaModel;
use crate::parse_dump::{ApplyStatement, parse_sql_dump, split_for_apply, string_rules};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// td-export-0152/shop.sql: 함수 tax, 프로시저 mark_paid, 뷰 paid_orders·big_paid
const SHOP_SQL: &str =
    include_str!("../../../../../packages/core/test/fixtures/td-export-0152/shop.sql");

/// TS ApplyResult 의 실패 (index: 문장 번호 — 0 은 특정 문장이 아니다, line: 그 줄)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub index: usize,
    pub line: usize,
    pub reason: String,
}

/// 문장 하나의 검사 결과: 앞 덩어리·문장의 건너뛰는 실행 주석 자리, MySQL 이 실행하는 글과 그 토큰
#[derive(Debug, Clone)]
pub struct Checked {
    pub leading: Vec<Region>,
    pub skipped: Vec<Region>,
    pub executed: String,
    pub tokens: Vec<Token>,
}

/// TS applyStatement 의 앞부분 (이 모듈들의 검사만, 같은 차례)
pub fn check_statement(script: &str, s: &ApplyStatement) -> Result<Checked, CoreError> {
    let leading = leading_skipped_comments(script, s)?;
    assert_commands_read_by_both(script, &s.leading.commands)?;
    assert_leading_spaces(script, s, &leading)?;
    assert_client_delimiters(script, &s.leading.commands)?;
    let after = |at: Pos| after_previous(script, at);
    let before = |at: Pos| {
        if at.utf16 < s.offset.utf16 {
            after_previous(script, at)
        } else {
            String::new()
        }
    };
    assert_hints_read_as_lexed(script, &s.leading.notes.hints, after)?;
    assert_comments_read_as_lexed(script, &s.leading.notes.comments, after)?;
    let skipped = skipped_comments(script, s)?;
    assert_hints_read_as_lexed(script, &s.notes.hints, before)?;
    assert_comments_read_as_lexed(script, &s.notes.comments, before)?;
    let executed = executed_text(s, &skipped);
    let nbe = s.statement.no_backslash_escapes;
    let written = tokenize_with(&s.statement.ddl, string_rules(nbe))?;
    assert_no_command_in_skipped(script, s, &written, &skipped)?;
    assert_no_stray_close(s, &written)?;
    let tokens = if executed == s.statement.ddl {
        written
    } else {
        tokenize_with(&executed, string_rules(nbe))?
    };
    assert_ascii_spaces(script, s, &skipped, &tokens)?;
    Ok(Checked {
        leading,
        skipped,
        executed,
        tokens,
    })
}

/// TS applyScript 의 원문 정리: 맨 앞 BOM 하나를 떼고 CRLF 를 '\n' 으로 읽는다
pub fn normalize(script: &str) -> String {
    script
        .strip_prefix('\u{FEFF}')
        .unwrap_or(script)
        .replace("\r\n", "\n")
}

/// TS applyScript 의 차례: 나누고, 문장마다 검사한 뒤 apply 로 적용하고, 마지막 문장 뒤의 숨은 실패를 본다
pub fn run_script(
    script: &str,
    mut apply: impl FnMut(&ApplyStatement, &Checked) -> Result<(), CoreError>,
) -> Result<Vec<Checked>, Failure> {
    let text = normalize(script);
    let split = split_for_apply(&text).map_err(|e| Failure {
        index: 0,
        line: 1,
        reason: format!("스크립트를 문장으로 나누지 못했습니다: {}", e.message),
    })?;
    let mut checked = Vec::with_capacity(split.statements.len());
    for (i, s) in split.statements.iter().enumerate() {
        let one = check_statement(&text, s)
            .and_then(|c| apply(s, &c).map(|()| c))
            .map_err(|e| Failure {
                index: i + 1,
                line: s.statement.line,
                reason: e.message,
            })?;
        checked.push(one);
    }
    let hidden = hidden_after_last(&text, &split.trailing)
        .or_else(|| hint_command_after_last(&text, &split.trailing.hints));
    if let Some(h) = hidden {
        let line = line_of(&text, h.at.utf16);
        let place = if split.statements.is_empty() {
            "스크립트"
        } else {
            "마지막 문장 뒤"
        };
        return Err(Failure {
            index: 0,
            line,
            reason: format!("{place}(줄 {line})의 {}", h.reason),
        });
    }
    Ok(checked)
}

/// TS withoutCommentEnd: 문장 끝에 붙은 '*' '/' 는 문장을 감싼 실행 주석의 끝으로 보고 토큰과 원문에서 함께 뗀다
fn without_comment_end<'a>(statement: &'a str, toks: &'a [Token]) -> (&'a str, &'a [Token]) {
    if let [rest @ .., star, slash] = toks
        && is_joined_close(star, slash)
    {
        return (
            js_trim_end(statement.get(..star.bs).unwrap_or_default()),
            rest,
        );
    }
    (statement, toks)
}

/// TS applyTokens 의 루틴·뷰 문장 (DROP VIEW·DROP FUNCTION·PROCEDURE·CREATE FUNCTION·PROCEDURE). 다른 문장은 다른 모듈의 처리기라 건너뛴다
pub fn apply_objects(st: &mut State, s: &ApplyStatement, c: &Checked) -> Result<(), CoreError> {
    if c.tokens.is_empty() {
        return Ok(());
    }
    let nbe = s.statement.no_backslash_escapes;
    let (routine, _) = without_comment_end(&c.executed, &c.tokens);
    if is_create_routine(routine) {
        return create_routine(st, routine, nbe);
    }
    let end = c
        .tokens
        .iter()
        .rposition(|t| !is_op(t, ";"))
        .map_or(0, |k| k + 1);
    let (ddl, toks) = without_comment_end(&c.executed, c.tokens.get(..end).unwrap_or_default());
    let mut cur = Cursor::new(toks, ddl);
    if cur.accept_word(&["DROP", "VIEW"]) {
        return drop_view(st, &mut cur);
    }
    if cur.is_word(&["DROP", "FUNCTION"]) || cur.is_word(&["DROP", "PROCEDURE"]) {
        cur.next()?;
        return drop_routine(st, &mut cur);
    }
    Ok(())
}

pub fn shop_model() -> SchemaModel {
    parse_sql_dump(SHOP_SQL).unwrap().model
}

/// shop 픽스처의 처음 상태 (스키마 shop)
pub fn shop_state() -> State {
    initial_state(
        &shop_model(),
        "shop",
        MYSQL_DEFAULTS.clone(),
        DEFAULT_SQL_MODE,
    )
}

/// st 에 스크립트를 적용한다 (루틴·뷰 문장만)
pub fn apply_to(st: &mut State, script: &str) -> Result<Vec<Checked>, Failure> {
    run_script(script, |s, c| apply_objects(st, s, c))
}

/// 받는 스크립트: 문장마다 MySQL 이 실행하는 글
pub fn executed(script: &str) -> Vec<String> {
    let mut st = empty_state();
    apply_to(&mut st, script)
        .unwrap_or_else(|f| panic!("{script:?} → {f:?}"))
        .into_iter()
        .map(|c| c.executed)
        .collect()
}

/// TS 하네스가 받은 스크립트와 그 실행하는 글 (probe/gen.ts 가 찍은 표)
pub fn assert_executed(table: &[(&str, &[&str])]) {
    for (script, want) in table {
        assert_eq!(executed(script), *want, "{script:?}");
    }
}

/// 거부하는 스크립트의 실패 (루틴·뷰도 적용한다)
pub fn rejected(script: &str) -> Failure {
    let mut st = empty_state();
    match apply_to(&mut st, script) {
        Ok(c) => panic!(
            "{script:?} 를 받았다: {:?}",
            c.iter().map(|c| &c.executed).collect::<Vec<_>>()
        ),
        Err(f) => f,
    }
}

/// TS expectReExport: 문장 번호, 안내에 든 말, RE_EXPORT 로 끝나는지
pub fn assert_re_export(f: &Failure, index: usize, parts: &[&str]) {
    assert_eq!(f.index, index, "{f:?}");
    for part in parts {
        assert!(f.reason.contains(part), "{part:?} 가 없다: {f:?}");
    }
    assert!(f.reason.ends_with(RE_EXPORT), "{f:?}");
}

/// TS helpers.ts tdExport: td-export 0.1.52 의 머리·꼬리로 감싼 덤프 (스키마 shop)
pub fn td_export(body: &str) -> String {
    const HEADER: &str = "SET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\nSET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\n";
    const TRAILER: &str =
        "\n\nSET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\nSET SQL_MODE = @OLD_SQL_MODE;\n";
    format!("/* Database : shop */\n{HEADER}{body}{TRAILER}")
}

/// 받는 스크립트가 만든 루틴 이름 (빈 스키마에 적용)
pub fn routine_names(script: &str) -> Vec<String> {
    let mut st = empty_state();
    apply_to(&mut st, script).unwrap_or_else(|f| panic!("{script:?} → {f:?}"));
    st.model.routines.iter().map(|r| r.name.clone()).collect()
}

fn regions_json(regions: &[Region]) -> Value {
    regions
        .iter()
        .map(|r| json!([r.start.utf16, r.end.utf16]))
        .collect()
}

/// TS 탐침(probe/harness.ts probe)과 같은 모양: 나누기 실패, 또는 문장마다(멈추지 않고) 검사 결과와 마지막 문장 뒤의 숨은 실패. 자리는 UTF-16 이다
pub fn probe_json(script: &str) -> Value {
    let text = normalize(script);
    let split = match split_for_apply(&text) {
        Ok(split) => split,
        Err(e) => return json!({ "split": [e.kind, e.message] }),
    };
    let statements: Vec<Value> = split
        .statements
        .iter()
        .map(|s| match check_statement(&text, s) {
            Ok(c) => json!({ "ok": {
                "leading": regions_json(&c.leading),
                "skipped": regions_json(&c.skipped),
                "executed": c.executed,
            } }),
            Err(e) => json!({ "err": [e.kind, e.message] }),
        })
        .collect();
    let hidden = hidden_after_last(&text, &split.trailing)
        .or_else(|| hint_command_after_last(&text, &split.trailing.hints))
        .map(|h| json!([h.at.utf16, h.reason]));
    json!({ "statements": statements, "hidden": hidden })
}

/// TS 탐침 값 표 (probe/risk.ts 가 찍었다): 스크립트마다 probe_json 이 TS 결과(JSON)와 같다 (객체 키 차례는 보지 않는다 — 판정 1)
pub fn assert_probe(table: &[(&str, &str)]) {
    for (script, want) in table {
        let want: Value = serde_json::from_str(want).unwrap();
        assert_eq!(probe_json(script), want, "{script:?}");
    }
}

/// TS checkCase (perf-cases.ts) 의 이 모듈들 몫: 600,000자보다 길고 1,000,000자(UTF-16) 안의 스크립트를 3 초 안에 검사한다 (판정 12).
/// failure: None 은 받는다, Some(i) 는 i 번 문장(0 은 마지막 문장 뒤)을 RE_EXPORT 로 거부한다
pub fn assert_fast(script: &str, failure: Option<usize>) {
    let len = crate::js::utf16_len(script);
    assert!(len <= 1_000_000 && len > 600_000, "{len}");
    let mut st = empty_state();
    let started = Instant::now();
    let result = apply_to(&mut st, script);
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
    match (result, failure) {
        (Ok(_), None) => {}
        (Err(f), Some(index)) => assert_re_export(&f, index, &[]),
        (Ok(_), Some(index)) => panic!("{index} 번 문장을 거부해야 한다"),
        (Err(f), None) => panic!("받아야 한다: {f:?}"),
    }
}

/// TS fill (perf-cases.ts): make(i) 를 이어 붙여 max 자(UTF-16)를 넘지 않는 가장 긴 스크립트
pub fn fill(make: impl Fn(usize) -> String, sep: &str, head: &str, tail: &str) -> String {
    use crate::js::utf16_len;
    let max = 1_000_000;
    let mut parts = Vec::new();
    let mut size = utf16_len(head) + utf16_len(tail);
    for i in 1.. {
        let part = make(i);
        if size + utf16_len(&part) + utf16_len(sep) > max {
            break;
        }
        size += utf16_len(&part) + utf16_len(sep);
        parts.push(part);
    }
    format!("{head}{}{tail}", parts.join(sep))
}
