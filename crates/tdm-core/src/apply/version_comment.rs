//! apply/version-comment.ts: 실행 주석의 버전 번호 (리뷰 11회차 R11-2·Claude F3, 8.0.46·8.4.11 실측). MySQL 은 '/*!' 뒤의 다섯 자리 번호가 서버 버전 이하일 때만
//! 안의 글을 실행하고, 높으면 표지부터 첫 '*/' 까지를 주석으로 건너뛴다. 8.0/8.4 를 함께 따르므로 번호에 따라 셋으로 가른다:
//! - 번호가 없거나 80046 이하: 실행한다 (mysqldump 머리·꼬리의 /*!40101 …*/, 덤프의 /*!80023 INVISIBLE */)
//! - 80047~80499: 서버의 판에 따라 실행 여부가 갈려 거부한다 (8.0.46 은 건너뛰고 8.4.11 은 80411 까지 실행한다)
//! - 80500 이상: 8.0·8.4 의 어느 판도 실행하지 않는 주석이다. 문장을 통째로 감쌌으면 주석뿐인 문장이라 MySQL 도 오류 없이 지나간다
//!
//! 번호가 다섯 자리가 아니면 거부한다 (다섯 자리보다 짧은 숫자는 MySQL 이 실행할 글로 읽고, 여섯 자리는 8.0 과 8.4 가 다르게 읽는다). 렉서는 덤프 파서와 함께 쓰므로
//! 그대로 두고, 문장 나누기가 알려 준 표지(ApplyStatement.notes.marks)로 MySQL 이 실행하는 글을 만든다. 문장 앞 덩어리(leading)와 마지막 문장 뒤(trailing)의 표지도 본다.
//! 자리는 TS 와 같은 UTF-16 값이고, 원문을 다시 읽을 때는 같은 자리의 바이트 위치를 쓴다 (판정 12)
use std::collections::HashSet;

use crate::apply::object_stmt::is_create_routine;
use crate::apply::types::{RE_EXPORT, fail};
use crate::cursor::line_of;
use crate::error::CoreError;
use crate::js::{Pos, js_trim, js_trim_start, to_number, utf16_len};
use crate::lexer::{Token, TokenType};
use crate::parse_dump::{ApplyStatement, LexNotes, NestedComment, VersionMark};

const VERSION_DIGITS: usize = 5;
/// 8.0.46 이 실행하는 가장 높은 번호 (8.4 는 더 높은 번호도 실행한다)
const LAST_RUN_BY_BOTH: f64 = 80046.0;
/// 8.0·8.4 의 어느 판도 실행하지 않는 가장 낮은 번호
const FIRST_SKIPPED_BY_BOTH: f64 = 80500.0;
/// 실행 주석의 여는 표지 '/*!' 의 길이
const MARK_LEN: usize = 3;
/// 안내에 보이는 실행 주석 번호의 최대 길이
const MAX_DIGITS: usize = 32;

/// 건너뛰는 실행 주석이 차지하는 원문 자리 [start, end)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub start: Pos,
    pub end: Pos,
}

/// 마지막 문장 뒤에서 렉서가 뒤 DDL 을 삼켰을 수 있는 실행 주석: 표지의 원문 자리와 거부하는 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenComment {
    pub at: Pos,
    pub reason: String,
}

/// 거부 안내가 가리키는 자리 (리뷰 14회차 F2): 문장 안의 것은 서버·웹이 문장 번호와 그 줄을 붙여 앞말이 없고(script 없음), 문장 앞 덩어리의 것은
/// 표지가 있는 줄을 앞말로 밝힌다. until: 표지가 닫혀야 하는 곳 (안내 글)
struct Place<'s> {
    script: Option<&'s str>,
    until: &'static str,
}

impl Place<'_> {
    fn where_at(&self, at: Pos) -> String {
        self.script
            .map_or_else(String::new, |script| after_previous(script, at))
    }
}

const IN_STATEMENT: Place<'static> = Place {
    script: None,
    until: "문장 안에서",
};

fn before_statement<'s>(script: &'s str, until: &'static str) -> Place<'s> {
    Place {
        script: Some(script),
        until,
    }
}

/// 문장 앞 덩어리의 거부 안내 앞말: 그 자리의 줄을 밝힌다 (delimiter_command·client_comment 도 쓴다)
pub fn after_previous(script: &str, at: Pos) -> String {
    format!("앞 문장 뒤(줄 {})의 ", line_of(script, at.utf16))
}

/// 이 문장의 덩어리에서 MySQL 이 건너뛰는 실행 주석의 자리. 실행 여부가 버전에 따라 갈리면 거부하고(표지를 모두 먼저 본다 — TS filter),
/// 실행하는 주석이 문장 끝까지 닫히지 않았으면 1064 다. 실행하는 주석 안의 일반 주석도 거부한다. script: 문장을 나눈 원문
pub fn skipped_comments(script: &str, s: &ApplyStatement) -> Result<Vec<Region>, CoreError> {
    let notes = &s.notes;
    let mut skip = Vec::new();
    for m in &notes.marks {
        if !runs(m)? {
            skip.push(m);
        }
    }
    let bound = s.offset.byte + s.statement.ddl.len();
    let regions = skip
        .into_iter()
        .map(|m| skipped_region(script, m, bound, &IN_STATEMENT))
        .collect::<Result<Vec<_>, _>>()?;
    assert_runs_closed(&notes.marks, &notes.closes, &IN_STATEMENT)?;
    assert_no_nested_comment(&notes.nested, &IN_STATEMENT)?;
    Ok(regions)
}

/// 문장 앞 덩어리(앞 문장 뒤의 문장 없이 끝난 덩어리·DELIMITER 줄)의 건너뛰는 실행 주석 자리 (리뷰 12회차 Claude F5). 그 덩어리에는 토큰이 없어 판에 따라 갈리는
/// 번호도 받는다 — 그 전제가 깨지는 것은 assert_same_either_way 가 거부한다. 번호를 다르게 읽는 것과 건너뛰는 것 안의 주석·줄 주석은 문장 안의 것처럼 거부한다.
/// 표지마다 그 덩어리를 끝낸 구분자 안에서 닫혀야 하고, 마지막 덩어리(DELIMITER 줄 앞)는 이 문장 앞까지 본다. 거부 안내는 표지가 있는 줄을 밝힌다
pub fn leading_skipped_comments(
    script: &str,
    s: &ApplyStatement,
) -> Result<Vec<Region>, CoreError> {
    let notes = &s.leading.notes;
    let ends = &s.leading.ends;
    let closes_of = by_chunk(&notes.closes, |at| at.utf16, ends);
    let chunks = by_chunk(&notes.marks, |m| m.at.utf16, ends);
    let delimited = before_statement(script, "구분자까지");
    let before_command = before_statement(script, "DELIMITER 줄 앞에서");
    let mut regions = Vec::new();
    for (i, (chunk, closes)) in chunks.iter().zip(&closes_of).enumerate() {
        let bound = ends.get(i).map_or(s.offset.byte, |end| end.byte);
        let place = if i < ends.len() {
            &delimited
        } else {
            &before_command
        };
        for m in *chunk {
            match gate_of(m, place)? {
                Gate::Either => assert_same_either_way(script, m, bound, place)?,
                Gate::Skip => regions.push(skipped_region(script, m, bound, place)?),
                Gate::Run => {}
            }
        }
        assert_runs_closed(chunk, closes, place)?;
    }
    assert_no_nested_comment(&notes.nested, &delimited)?;
    Ok(regions)
}

/// items(자리 순서)를 덩어리 끝(ends, 자리 순서)으로 나눈다: i 번째는 ends[i] 까지의 것, 마지막은 모든 끝 뒤의 것 (늘 ends.len() + 1 개)
fn by_chunk<'a, T>(items: &'a [T], at: impl Fn(&T) -> usize, ends: &[Pos]) -> Vec<&'a [T]> {
    let mut chunks = Vec::with_capacity(ends.len() + 1);
    let mut start = 0;
    for (i, item) in items.iter().enumerate() {
        while let Some(end) = ends.get(chunks.len())
            && end.utf16 < at(item)
        {
            chunks.push(items.get(start..i).unwrap_or_default());
            start = i;
        }
    }
    chunks.push(items.get(start..).unwrap_or_default());
    chunks.resize(ends.len() + 1, &[]);
    chunks
}

/// assert_runs_closed 가 '*/' 를 차례로 짝짓는 상태: open 은 서버가 안의 글을 실행하는 주석을 연 표지(닫혔으면 None), skipping 은 건너뛰는 주석을 열고
/// 아직 닫지 않았다는 것 — 다음 '*/' 는 그 주석만 닫는다
struct Closing<'a> {
    closes: &'a [Pos],
    k: usize,
    open: Option<&'a VersionMark>,
    skipping: bool,
}

impl Closing<'_> {
    /// at(UTF-16) 앞의 '*/' 를 짝짓는다. 닫을 주석이 없는 '*/' 는 거부한다
    fn close_before(&mut self, at: usize, place: &Place) -> Result<(), CoreError> {
        while let Some(close) = self.closes.get(self.k)
            && close.utf16 < at
        {
            if self.skipping {
                self.skipping = false;
            } else if self.open.is_some() {
                self.open = None;
            } else {
                return fail(format!(
                    "{}{STRAY_CLOSE} — 실행 주석은 처음 만난 '*/' 에서 안에서 연 실행 주석과 함께 닫힙니다 (MySQL 1064)",
                    place.where_at(*close)
                ));
            }
            self.k += 1;
        }
        Ok(())
    }
}

/// 실행하는 실행 주석(번호 없음, 80046 이하)이 덩어리 끝까지 닫혔는가 (리뷰 13·14회차 실측): mysql 클라이언트는 '/*!' 안의 구분자에서도 문장을 끊어, 닫히지
/// 않은 채 보낸 주석을 MySQL 은 1064 로 거부한다. 서버는 처음 만난 '*/' 에서 주석을 닫고(안에서 연 실행하는 주석도 함께 닫힌다), 건너뛰는 주석의 '*/' 는 그 주석만
/// 닫는다. 렉서는 표지마다 하나씩 닫아 함께 닫힌 뒤의 '*/' 도 닫힘으로 읽는데, 서버는 닫을 주석이 없어 '*' '/' 로 읽고 1064 다.
/// marks·closes: 한 덩어리의 표지와 렉서가 실행 주석을 닫은 '*/' 의 자리 (자리 순서)
fn assert_runs_closed(
    marks: &[VersionMark],
    closes: &[Pos],
    place: &Place,
) -> Result<(), CoreError> {
    let mut closing = Closing {
        closes,
        k: 0,
        open: None,
        skipping: false,
    };
    for m in marks {
        closing.close_before(m.at.utf16, place)?;
        if gate_of(m, &IN_STATEMENT)? == Gate::Run {
            closing.open = Some(m);
        } else {
            closing.skipping = true;
        }
    }
    closing.close_before(usize::MAX, place)?;
    match closing.open {
        Some(open) => fail(format!(
            "{}실행 주석 /*!{} 가 {} 닫히지 않았습니다 (MySQL 1064)",
            place.where_at(open.at),
            open.digits,
            place.until
        )),
        None => Ok(()),
    }
}

/// 짝 없는 '*/' 의 안내 앞부분: MySQL 은 닫을 실행 주석이 없는 '*/' 를 '*' '/' 로 읽는다
const STRAY_CLOSE: &str =
    "짝 없는 '*/' 가 있습니다 — MySQL 은 닫을 실행 주석이 없는 '*/' 를 '*' '/' 로 읽습니다";

/// 렉서가 실행 주석의 닫힘으로 읽지 않은 '*/' (리뷰 14회차 실측 — 'ALTER TABLE t ADD c INT */;' 는 1064): written(ddl 을 따로 나눈 토큰)의 붙은 '*' '/' 는
/// 문장 앞에서 연 실행 주석의 닫힘이거나(렉서가 그 자리를 알렸다, notes.closes) 짝이 없는 것이다
pub fn assert_no_stray_close(s: &ApplyStatement, written: &[Token]) -> Result<(), CoreError> {
    let pairs: Vec<&Token> = written
        .windows(2)
        .filter_map(|w| match w {
            [star, slash] if is_joined_close(star, slash) => Some(star),
            _ => None,
        })
        .collect();
    if pairs.is_empty() {
        return Ok(());
    }
    let closes: HashSet<usize> = s.notes.closes.iter().map(|at| at.utf16).collect();
    if pairs
        .iter()
        .any(|t| !closes.contains(&(s.offset.utf16 + t.s)))
    {
        return fail(format!("{STRAY_CLOSE} (MySQL 1064)"));
    }
    Ok(())
}

pub(crate) fn is_op(t: &Token, v: &str) -> bool {
    t.t == TokenType::Op && t.v == v
}

/// 붙은 '*' '/' 토큰: 렉서가 실행 주석의 닫힘으로 읽지 않은 '*/' (object_stmt·하네스도 쓴다)
pub(crate) fn is_joined_close(star: &Token, slash: &Token) -> bool {
    is_op(star, "*") && is_op(slash, "/") && star.e == slash.s
}

/// MySQL 이 이 문장에서 실행하는 글: 건너뛰는 실행 주석(skipped)을 공백으로 지운 ddl (없으면 ddl 그대로, 주석뿐이면 ''). 루틴 정의 안의 것은 지우지 않는다 —
/// create_routine 이 루틴 정의 안의 실행 주석을 받지 않는다 (MySQL 은 본문에서 그 글을 지워 저장한다)
pub fn executed_text(s: &ApplyStatement, skipped: &[Region]) -> String {
    if skipped.is_empty() {
        return s.statement.ddl.clone();
    }
    // 문장이 그 안에서 시작한 주석 (ddl 앞에서 열었다)
    let opened_before = skipped.iter().filter(|r| r.start.utf16 < s.offset.utf16);
    let lead = blank(s, opened_before);
    let lead = js_trim_start(&lead);
    if is_create_routine(lead) {
        return lead.to_owned();
    }
    js_trim(&blank(s, skipped)).to_owned()
}

/// 표지의 번호를 8.0·8.4 가 어떻게 읽는가: Run 은 모두 실행, Skip 은 모두 건너뜀, Either 는 판에 따라 갈림 (80047~80499)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    Run,
    Skip,
    Either,
}

/// 번호를 다르게 읽으면(다섯 자리가 아니면) 거부한다
fn gate_of(m: &VersionMark, place: &Place) -> Result<Gate, CoreError> {
    if m.digits.is_empty() {
        return Ok(Gate::Run);
    }
    if m.digits.len() != VERSION_DIGITS {
        return fail(format!(
            "{}실행 주석 /*!{} 의 버전 번호가 다섯 자리가 아닙니다 — MySQL 은 다섯 자리보다 짧은 숫자를 실행할 글로 읽고, 여섯 자리는 8.0 과 8.4 가 다르게 읽습니다 — {RE_EXPORT}",
            place.where_at(m.at),
            m.digits
        ));
    }
    let version = to_number(&m.digits);
    if version <= LAST_RUN_BY_BOTH {
        return Ok(Gate::Run);
    }
    Ok(if version >= FIRST_SKIPPED_BY_BOTH {
        Gate::Skip
    } else {
        Gate::Either
    })
}

/// 표지의 번호를 8.0·8.4 가 모두 실행하는가 (모두 건너뛰면 false). 판에 따라 갈리거나 번호를 다르게 읽으면 거부한다
fn runs(m: &VersionMark) -> Result<bool, CoreError> {
    match gate_of(m, &IN_STATEMENT)? {
        Gate::Run => Ok(true),
        Gate::Skip => Ok(false),
        Gate::Either => fail(format!(
            "실행 주석 /*!{} 는 서버 버전에 따라 실행 여부가 갈립니다 — MySQL 은 서버 버전이 그 번호 이상일 때만 안의 글을 실행하는데 8.0.46 은 건너뛰고 8.4 는 판에 따라 실행합니다 (8.4.11 은 80411 까지) — {RE_EXPORT}",
            m.digits
        )),
    }
}

/// 8.0·8.4 가 모두 건너뛰는 표지인가 (다섯 자리 80500 이상) — 거부하지 않고 가른다
fn skipped_by_both(m: &VersionMark) -> bool {
    m.digits.len() == VERSION_DIGITS && to_number(&m.digits) >= FIRST_SKIPPED_BY_BOTH
}

/// 어느 판이든 건너뛸 수 있는 표지인가 (거부하지 않고 가른다): 다섯 자리 80047 이상과 여섯 자리 이상 (8.4 는 공백이 뒤따르는 여섯 자리를 번호로 읽는다)
fn skippable(m: &VersionMark) -> bool {
    m.digits.len() > VERSION_DIGITS
        || (m.digits.len() == VERSION_DIGITS && to_number(&m.digits) > LAST_RUN_BY_BOTH)
}

/// 표지 뒤 내용이 시작하는 원문 자리 ('/*!' 와 번호 다음 — 번호는 ASCII 숫자다)
fn content_start(m: &VersionMark) -> Pos {
    let len = MARK_LEN + m.digits.len();
    Pos {
        utf16: m.at.utf16 + len,
        byte: m.at.byte + len,
    }
}

/// 안내에 쓰는 실행 주석의 이름: 8.0·8.4 가 모두 건너뛰는 것과, 서버 버전에 따라 건너뛰는 것(80047~80499, 여섯 자리 이상)
fn comment_name(m: &VersionMark) -> String {
    let either = if skipped_by_both(m) {
        ""
    } else {
        "서버 버전에 따라 "
    };
    format!("{either}건너뛰는 실행 주석 /*!{}", m.digits)
}

/// 바이트 자리 from 부터 pat 이 처음 나오는 바이트 자리 (TS indexOf(pat, from) — client_comment·delimiter_command 도 쓴다)
pub(crate) fn find_from(text: &str, from: usize, pat: &str) -> Option<usize> {
    text.get(from..)?.find(pat).map(|i| from + i)
}

/// 표지가 연 실행 주석 안의 글: 내용부터 첫 '*/' 앞까지 (MySQL 은 건너뛸 때 그 안의 따옴표를 보지 않는다). bound(문장·덩어리 끝의 바이트 자리) 안에서 닫히지 않으면
/// MySQL 은 닫히지 않은 주석으로 1064 다. 그 안의 주석은 받지 않는다 (opens_comment). place: 거부 안내의 자리
fn skipped_text<'s>(
    script: &'s str,
    m: &VersionMark,
    bound: usize,
    place: &Place,
) -> Result<&'s str, CoreError> {
    let content = content_start(m);
    let close = find_from(script, content.byte, "*/");
    let Some(end) = close.filter(|&close| close + 2 <= bound) else {
        return fail(format!(
            "{}{} 가 {} 닫히지 않았습니다 (MySQL 1064)",
            place.where_at(m.at),
            comment_name(m),
            place.until
        ));
    };
    if opens_comment(script, content.byte, close) {
        return fail(format!(
            "{}{}",
            place.where_at(m.at),
            inner_comment_reason(m)
        ));
    }
    Ok(script.get(content.byte..end).unwrap_or_default())
}

/// 건너뛰는 실행 주석의 자리: 표지부터 첫 '*/' 까지. 그 안의 줄 주석은 mysql 클라이언트가 떼고 보내는지에 따라 건너뛰는 글이 갈려 받지 않는다
fn skipped_region(
    script: &str,
    m: &VersionMark,
    bound: usize,
    place: &Place,
) -> Result<Region, CoreError> {
    let inner = skipped_text(script, m, bound, place)?;
    if has_line_comment(inner) {
        return fail(format!(
            "{}{}",
            place.where_at(m.at),
            line_comment_reason(m)
        ));
    }
    let content = content_start(m);
    Ok(Region {
        start: m.at,
        end: Pos {
            utf16: content.utf16 + utf16_len(inner) + 2,
            byte: content.byte + inner.len() + 2,
        },
    })
}

/// 판에 따라 갈리는 번호(80047~80499)의 문장 없는 덩어리 (리뷰 13회차 F2·R13-2 실측): 받는 전제(8.0.46 이 건너뛰든 8.4 가 실행하든 같다)가 깨지는 것 —
/// 덩어리 안에서 닫히지 않은 것(1064), 안의 주석, 첫 '*/' 를 가린 줄 주석 — 은 거부한다. 줄 주석이 '*/' 앞 줄에서 끝나면 받는다
fn assert_same_either_way(
    script: &str,
    m: &VersionMark,
    bound: usize,
    place: &Place,
) -> Result<(), CoreError> {
    if hides_close(skipped_text(script, m, bound, place)?) {
        return fail(format!(
            "{}{}",
            place.where_at(m.at),
            line_comment_reason(m)
        ));
    }
    Ok(())
}

/// 줄 주석의 시작이 있는가: '#', 또는 공백·제어 문자가 뒤따르는 '--' (TS /#|--[\x00-\x20\x7f]/ — 셋째 글자가 있어야 한다). 따옴표 안의 것도 함께 본다 (보수적)
pub(crate) fn has_line_comment(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.iter().enumerate().any(|(i, &c)| {
        c == b'#'
            || (c == b'-'
                && bytes.get(i + 1) == Some(&b'-')
                && bytes.get(i + 2).is_some_and(|&n| n <= 0x20 || n == 0x7f))
    })
}

/// 실행 주석 안의 글(inner — 첫 '*/' 앞까지)에서 줄 주석이 그 '*/' 를 가리는가: 마지막 줄에서 줄 주석이 열렸다 (TS lastIndexOf('\n'))
fn hides_close(inner: &str) -> bool {
    let last_line = inner
        .rfind('\n')
        .map_or(inner, |i| inner.get(i + 1..).unwrap_or_default());
    has_line_comment(last_line)
}

/// 실행 주석 안에서 주석이 열렸는가: 내용 자리(content)부터 첫 '*/'(close, 닫히지 않았으면 None) 앞에서 '/*' 가 시작한다. 첫 '*/' 와 겹친 '/*/' 도 주석이다.
/// close 의 '*' 까지만 훑는다 — TS 는 다음 '/*' 까지 훑는데, 그보다 뒤에 있으면 답이 같다 (닫히지 않았으면 원문 끝까지 훑는다)
fn opens_comment(script: &str, content: usize, close: Option<usize>) -> bool {
    match close {
        Some(close) => script
            .get(content..close + 1)
            .is_some_and(|inner| inner.contains("/*")),
        None => find_from(script, content, "/*").is_some(),
    }
}

fn inner_comment_reason(m: &VersionMark) -> String {
    format!(
        "{} 안의 주석은 받지 않습니다 — {RE_EXPORT}",
        comment_name(m)
    )
}

/// 실행하는 실행 주석(어느 판이든 건너뛸 수 있는 번호가 아닌 것) 안에서 연 일반 주석 (리뷰 14회차 F1 실측): mysql 클라이언트가 판과 설정에 따라 둘째 '*/' 까지
/// 지우고 보내거나 그대로 보내 MySQL 이 실행하는 글이 달라진다. 건너뛰는 실행 주석 안의 것은 원문으로 보는 opens_comment 가 거부한다
fn assert_no_nested_comment(nested: &[NestedComment], place: &Place) -> Result<(), CoreError> {
    match nested.iter().find(|n| !skippable(&n.mark)) {
        Some(found) => fail(format!(
            "{}{}",
            place.where_at(found.mark.at),
            nested_reason(&found.mark)
        )),
        None => Ok(()),
    }
}

fn nested_reason(m: &VersionMark) -> String {
    format!(
        "실행 주석 /*!{} 안의 주석('/* … */')은 받지 않습니다 — mysql 클라이언트가 판과 설정(--comments)에 따라 실행 주석과 같은 줄에서 연 주석을 둘째 '*/' 까지 지우고 보내거나 그대로 보내 MySQL 이 실행하는 글이 달라집니다 — {RE_EXPORT}",
        m.digits
    )
}

/// 건너뛰는 실행 주석 안의 줄 주석 (리뷰 12회차 R12-3·Claude F3 실측): 서버는 첫 '*/' 까지 건너뛰지만 mysql 클라이언트는 판과 설정에 따라 줄 주석을 떼고 보내거나
/// 그대로 보내 같은 스크립트가 1064 이거나 다른 DDL 을 실행한다. 렉서는 줄 주석으로 읽어 닫는 '*/' 와 뒤 DDL 을 삼킬 수 있다
fn line_comment_reason(m: &VersionMark) -> String {
    format!(
        "{} 안의 줄 주석('#'·'-- ')은 받지 않습니다 — mysql 클라이언트가 판과 설정(--comments)에 따라 줄 주석을 떼고 보내거나 그대로 보내 MySQL 이 건너뛰는 글이 달라집니다 (줄 주석이 닫는 '*/' 와 뒤 문장을 가릴 수 있습니다) — {RE_EXPORT}",
        comment_name(m)
    )
}

/// 마지막 문장 뒤(trailing)의 실행 주석 가운데 렉서가 뒤 DDL 을 삼켰을 수 있는 것 (없으면 None, 리뷰 12·13·14회차). 어느 판이든 건너뛸 수 있는 번호만 보고,
/// 실행하는 실행 주석 안의 일반 주석도 거부한다. 둘 다 있으면 앞의 표지의 것이다. 표지마다 첫 '*/' 까지만 훑어 원문을 한 번만 훑는다 (리뷰 13회차 F1·R13-1)
pub fn hidden_after_last(script: &str, trailing: &LexNotes) -> Option<HiddenComment> {
    let hidden = hidden_skipped(script, &trailing.marks);
    if let Some(n) = trailing.nested.iter().find(|n| !skippable(&n.mark))
        && hidden.as_ref().is_none_or(|h| n.mark.at.utf16 < h.at.utf16)
    {
        return Some(HiddenComment {
            at: n.mark.at,
            reason: nested_reason(&n.mark),
        });
    }
    hidden
}

/// 마지막 문장 뒤의 어느 판이든 건너뛸 수 있는 표지 가운데 렉서가 뒤 DDL 을 삼켰을 수 있는 첫 것: 안의 주석, 그리고 줄 주석 — 8.0·8.4 가 모두 건너뛰는 것이면
/// 어디에 있든(닫히지 않았으면 원문 끝까지), 판에 따라 갈리는 것이면 첫 '*/' 를 가릴 때만
fn hidden_skipped(script: &str, marks: &[VersionMark]) -> Option<HiddenComment> {
    for m in marks.iter().filter(|m| skippable(m)) {
        let content = content_start(m);
        let close = find_from(script, content.byte, "*/");
        if opens_comment(script, content.byte, close) {
            return Some(HiddenComment {
                at: m.at,
                reason: inner_comment_reason(m),
            });
        }
        let inner = script
            .get(content.byte..close.unwrap_or(script.len()))
            .unwrap_or_default();
        let hides = if skipped_by_both(m) {
            has_line_comment(inner)
        } else {
            close.is_some() && hides_close(inner)
        };
        if hides {
            return Some(HiddenComment {
                at: m.at,
                reason: line_comment_reason(m),
            });
        }
    }
    None
}

/// ddl 에서 regions(원문 자리 — 자리 순서이고 겹치지 않는다)에 든 글자를 공백으로 바꾼다. 줄바꿈은 남기고 UTF-16 길이는 그대로다 (TS /[^\n]/g 는 UTF-16
/// 단위마다 공백 하나 — 대리 쌍은 둘). 조각을 한 번에 잇는다 (리뷰 12회차 Claude F2)
fn blank<'r>(s: &ApplyStatement, regions: impl IntoIterator<Item = &'r Region>) -> String {
    let ddl = s.statement.ddl.as_str();
    let mut out = String::with_capacity(ddl.len());
    let mut at = 0; // ddl 에서 아직 옮기지 않은 첫 바이트 자리
    for r in regions {
        let from = r.start.byte.saturating_sub(s.offset.byte).max(at);
        let to = r.end.byte.saturating_sub(s.offset.byte).min(ddl.len());
        if to <= from {
            continue;
        }
        out.push_str(ddl.get(at..from).unwrap_or_default());
        for c in ddl.get(from..to).unwrap_or_default().chars() {
            if c == '\n' {
                out.push('\n');
            } else {
                out.extend(std::iter::repeat_n(' ', c.len_utf16()));
            }
        }
        at = to;
    }
    out.push_str(ddl.get(at..).unwrap_or_default());
    out
}

/// 안내에 보이는 실행 주석 번호: 표지('/*!', 자리 at) 뒤의 숫자를 앞 32자리까지 (TS /^\d*/.exec(script.slice(at + 3, at + 3 + 32)) — client_comment·
/// delimiter_command 가 쓴다)
pub(crate) fn shown_digits(script: &str, at: Pos) -> &str {
    let rest = script.get(at.byte + MARK_LEN..).unwrap_or_default();
    let len = rest
        .bytes()
        .take(MAX_DIGITS)
        .take_while(u8::is_ascii_digit)
        .count();
    rest.get(..len).unwrap_or_default()
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests;
