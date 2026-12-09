//! apply/delimiter-command.ts: DELIMITER 줄 앞의 mysql 클라이언트 버퍼 (리뷰 14회차·15회차 F1·F2, 8.0.46·8.4.11 에서 mysql 클라이언트로 실측). 클라이언트는
//! DELIMITER 줄을 버퍼가 빌 때만 명령으로 읽고, 아니면 그 줄을 문장의 글로 보내 MySQL 이 1064 로 멈춘다. 문장 나누기는 줄 맨 앞의 DELIMITER 를 늘 명령으로 읽으므로,
//! 앞 경계(앞 구분자·DELIMITER 줄·스크립트 처음) 뒤에서 그 줄 앞까지 클라이언트가 버퍼에 남기는 것을 본다 — 그 사이에는 토큰이 없어 공백과 주석뿐이다:
//! - 8.0 (--skip-comments 가 기본): 일반 블록 주석·줄 주석을 지우고 실행 주석('/*!')·힌트('/*+')는 버퍼에 남긴다
//! - 8.4 (--comments 가 기본): 주석을 남기되, 버퍼가 공백과 블록 주석(실행 주석·힌트도)뿐이면 버리고 명령으로 읽는다. 다만 블록 주석 안에 '*'·'/' 가 있으면
//!   (첫 글자의 '/' 는 빼고) 건너뛰지 못하고, 버퍼가 비었을 때의 줄 주석만 따로 보내 공백·블록 주석 뒤의 줄 주석은 버퍼에 남는다 (앞 구분자와 같은 줄에서 그 뒤의
//!   공백·줄 주석은 앞 문장과 함께 보낸다)
//!
//! 판에 따라 갈리거나 둘 다 읽지 않으면 RE_EXPORT 로 거부한다. DELIMITER 의 인자도 클라이언트처럼 읽어 문장 나누기와 다르면 거부한다 (assert_client_delimiters)
use crate::apply::types::{RE_EXPORT, fail};
use crate::apply::version_comment::{after_previous, find_from, shown_digits};
use crate::error::CoreError;
use crate::js::{Pos, byte_to_utf16, is_js_space};
use crate::parse_dump::CommandLine;

/// 클라이언트가 DELIMITER 줄을 명령으로 읽지 않게 하는 것: Mark·Hint 는 8.0 이 남기는 실행 주석·힌트, Block 은 8.4 가 건너뛰지 못하는 블록 주석,
/// Line 은 8.4 가 남기는 줄 주석, Other 는 그 밖의 글 (토큰이 없는 자리라 앞 검사가 먼저 거부한다 — 보수적)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mark,
    Hint,
    Block,
    Line,
    Other,
}

/// 문장 앞의 DELIMITER 줄마다 두 클라이언트가 모두 명령으로 읽는지 본다. 마지막 문장 뒤의 것은 앞 DDL 을 모두 적용한 뒤라 보지 않는다
pub fn assert_commands_read_by_both(
    script: &str,
    commands: &[CommandLine],
) -> Result<(), CoreError> {
    for line in commands {
        if let Some((at, kind)) = first_blocker(script, line) {
            return fail(blocked_reason(script, at, kind));
        }
    }
    Ok(())
}

/// line 앞(from 부터)에서 어느 클라이언트든 그 줄을 명령으로 읽지 않게 하는 첫 것의 바이트 자리와 종류 (없으면 None). 원문을 한 번만 훑는다 — 줄마다 앞 경계
/// 뒤부터 보므로 서로 겹치지 않는다
fn first_blocker(script: &str, line: &CommandLine) -> Option<(usize, Kind)> {
    let mut filled = false; // 8.4 클라이언트의 버퍼에 공백·블록 주석이 있다 — 그 뒤의 줄 주석도 버퍼에 남는다
    let mut trailing = line.from.byte > 0; // 앞 구분자와 같은 줄: 8.4 클라이언트는 그 뒤의 공백·줄 주석을 앞 문장과 함께 보낸다
    let mut i = line.from.byte;
    while i < line.at.byte {
        let rest = script.get(i..).unwrap_or_default();
        let Some(c) = rest.chars().next() else {
            // 글자 경계가 아니거나 원문 끝이다 (문장 나누기의 불변식이 깨졌다): 막는 것이 없다고 보지 않고 거부한다 (fail closed, 최종 리뷰 F-3)
            return Some((i, Kind::Other));
        };
        if is_js_space(c) {
            if c == '\n' {
                trailing = false;
            } else if !trailing {
                filled = true;
            }
            i += c.len_utf8();
        } else if rest.starts_with("/*") {
            let end = find_from(script, i + 2, "*/");
            if let Some(kind) = block_kind(script, i, end) {
                return Some((i, kind));
            }
            // 닫지 않은 주석은 block_kind 가 Other 로 돌려주므로 end 는 늘 있다. 없으면 위처럼 거부한다
            let Some(end) = end else {
                return Some((i, Kind::Other));
            };
            filled = true;
            trailing = false;
            i = end + 2;
        } else if !is_client_line_comment(rest) {
            return Some((i, Kind::Other));
        } else if filled {
            return Some((i, Kind::Line));
        } else {
            i = find_from(script, i, "\n").unwrap_or(line.at.byte);
        }
    }
    None
}

/// mysql 클라이언트가 줄 주석으로 읽는 것: '#', 또는 공백이 뒤따르거나 원문이 끝나는 '--' (TS /^(?:#|--(?:[\t-\r ]|$))/ 를 세 글자에 — 렉서는 제어 문자가 뒤따르는
/// '--' 도 줄 주석으로 읽는다, 그것은 Other 로 거부한다). rest: 그 자리부터의 원문
fn is_client_line_comment(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    bytes.first() == Some(&b'#')
        || (bytes.starts_with(b"--")
            && bytes
                .get(2)
                .is_none_or(|c| matches!(c, b'\t'..=b'\r' | b' ')))
}

/// i 자리에서 end(첫 '*/', 없으면 None)까지의 블록 주석을 클라이언트가 버퍼에 남겨 DELIMITER 줄을 명령으로 읽지 않게 하는가 (아니면 None): 실행 주석·힌트는
/// 8.0 이 남기고, 안에 '*'·'/' 가 든 것은 8.4 가 건너뛰지 못한다 — 첫 글자의 '/' 는 8.4 가 건너뛰지만 '/*/*/' 는 8.0 이 닫지 않아 함께 거부한다 (보수적)
fn block_kind(script: &str, i: usize, end: Option<usize>) -> Option<Kind> {
    match script.as_bytes().get(i + 2) {
        Some(b'!') => return Some(Kind::Mark),
        Some(b'+') => return Some(Kind::Hint),
        _ => {}
    }
    let Some(end) = end else {
        return Some(Kind::Other);
    };
    script
        .get(i + 2..end)
        .is_some_and(|inner| inner.contains(['*', '/']))
        .then_some(Kind::Block)
}

/// 거부 안내: 그 줄을 밝히고, 판마다 무엇을 하는지와 고치는 법을 적는다. at: 막는 것의 바이트 자리
fn blocked_reason(script: &str, at: usize, kind: Kind) -> String {
    let at = Pos {
        utf16: byte_to_utf16(script, at),
        byte: at,
    };
    let (name, why, fix) = reasons(kind);
    let digits = if kind == Kind::Mark {
        shown_digits(script, at)
    } else {
        ""
    };
    format!(
        "{}{name}{digits} 뒤에 구분자 없이 둔 DELIMITER 줄은 mysql 클라이언트의 판에 따라 명령으로 읽지 않습니다 — {why} ({fix}) — {RE_EXPORT}",
        after_previous(script, at)
    )
}

const KEPT_BY_80: &str = concat!(
    "8.0 클라이언트는 실행 주석·힌트를 지우지 않고 버퍼에 남겨 DELIMITER 줄을 문장으로 보내 1064 이고, 8.4 클라이언트는 그 앞이 공백과 블록 주석('*'·'/' 가 ",
    "없는 것)뿐이면 주석을 버리고 명령으로 읽습니다"
);
const SEMICOLON: &str = "주석 뒤에 ';' 를 두어 주세요";
const MOVE: &str = "주석 뒤에 ';' 를 두거나 주석을 DELIMITER 줄 뒤로 옮겨 주세요";

/// 종류마다 (이름, 판마다 하는 것, 고치는 법)
fn reasons(kind: Kind) -> (&'static str, &'static str, &'static str) {
    match kind {
        Kind::Mark => ("실행 주석 /*!", KEPT_BY_80, SEMICOLON),
        Kind::Hint => ("힌트 /*+", KEPT_BY_80, SEMICOLON),
        Kind::Block => (
            "'*'·'/' 가 든 블록 주석",
            concat!(
                "8.0 클라이언트는 주석을 지우고 명령으로 읽는데, 8.4 클라이언트는 주석을 남겨 두고 그 앞이 공백과 '*'·'/' 가 없는 블록 주석뿐일 때만 ",
                "명령으로 읽어 DELIMITER 줄을 그 주석과 함께 문장으로 보내 1064 입니다"
            ),
            MOVE,
        ),
        Kind::Line => (
            "공백·블록 주석 다음의 줄 주석",
            concat!(
                "8.0 클라이언트는 주석을 지우고 명령으로 읽는데, 8.4 클라이언트는 버퍼가 비었을 때의 줄 주석만 따로 보내고 공백·블록 주석 뒤의 것은 ",
                "버퍼에 남겨 DELIMITER 줄을 문장으로 보내 1064 입니다"
            ),
            "줄 주석 앞의 공백·블록 주석을 지우거나 주석을 DELIMITER 줄 뒤로 옮겨 주세요",
        ),
        Kind::Other => (
            "글",
            "mysql 클라이언트는 그 글을 버퍼에 남겨 DELIMITER 줄을 문장으로 보냅니다",
            SEMICOLON,
        ),
    }
}

/// DELIMITER 의 인자 (리뷰 15회차 후속, 8.0.46·8.4.11 에서 mysql 클라이언트로 실측): 클라이언트는 첫 낱말(공백·탭 앞까지)이 DELIMITER 인 줄만 명령으로 읽고
/// '\g' 가 든 줄은 문장의 글로 보낸다 (find_command). 인자는 그 줄의 앞 255바이트에서 읽는다 (com_delimiter·get_arg): 앞 공백을 건너뛰고, 따옴표로 시작하면 짝
/// 따옴표 앞까지, 아니면 첫 공백(' ') 앞까지다. 따옴표 밖의 백슬래시는 지우고, 남은 백슬래시와 빈 인자는 오류로 거부해 구분자를 바꾸지 않으며, 구분자는 앞 15바이트만
/// 쓴다 (delimiter[16]). 문장 나누기가 읽은 구분자와 다르면 RE_EXPORT 로 거부한다. 구분자가 ';' 일 때의 빈 DELIMITER 줄처럼 결과가 같으면 받는다
pub fn assert_client_delimiters(script: &str, commands: &[CommandLine]) -> Result<(), CoreError> {
    for c in commands {
        // TS lastIndexOf('\n', c.at - 1) + 1: 그 줄의 처음 (원문 맨 앞이면 0)
        let start = script
            .get(..c.at.byte)
            .and_then(|head| head.rfind('\n'))
            .map_or(0, |k| k + 1);
        let line = script.get(start..c.end.byte).unwrap_or_default();
        let problem = match client_delimiter(line, &c.previous) {
            Err(problem) => problem,
            Ok((delimiter, _)) if delimiter == c.delimiter => continue,
            Ok((_, true)) => MISSING,
            Ok((_, false)) => DIFFER,
        };
        return fail(format!(
            "{}DELIMITER 줄은 mysql 클라이언트가 다르게 읽습니다 — {problem} — {RE_EXPORT}",
            after_previous(script, c.at)
        ));
    }
    Ok(())
}

/// com_delimiter 가 읽는 줄의 앞부분 (char buff[256])
const LINE_BYTES: usize = 255;
/// 클라이언트가 쓰는 구분자의 앞부분 (char delimiter[16])
const DELIMITER_BYTES: usize = 15;

/// my_isspace (TS /^[\t\n\v\f\r ]*/)
fn is_client_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ')
}

/// mysql 클라이언트가 DELIMITER 줄(line — 줄바꿈은 빼고)에서 정하는 구분자와 kept(인자가 없어 오류를 내고 앞 구분자 previous 를 그대로 쓴다), 또는 다르게 읽는
/// 까닭 (Err). 바이트로 센다 — 클라이언트도 바이트로 세고, 가르는 글자는 모두 ASCII 다
fn client_delimiter<'l>(line: &'l str, previous: &'l str) -> Result<(&'l str, bool), &'static str> {
    if line.contains("\\g") {
        return Err(G);
    }
    let start = line.len() - line.trim_start_matches(is_client_space).len();
    let after_start = line.get(start..).unwrap_or_default();
    let word_len = after_start.find([' ', '\t']).unwrap_or(after_start.len());
    // ASCII 만 대소문자를 가린다 — 렉서의 toUpperCase 는 'ı' 를 'I' 로 읽는다 (TS /^delimiter$/i)
    if !after_start
        .get(..word_len)
        .is_some_and(|word| word.eq_ignore_ascii_case("delimiter"))
    {
        return Err(WORD);
    }
    let after_word = after_start.get(word_len..).unwrap_or_default();
    let from = start
        + word_len
        + (after_word.len() - after_word.trim_start_matches(is_client_space).len());
    let quote = line
        .get(from..)
        .and_then(|rest| rest.chars().next())
        .filter(|c| matches!(c, '\'' | '"' | '`'));
    let begin = from + usize::from(quote.is_some());
    let end = line
        .get(begin..)
        .and_then(|rest| rest.find(quote.unwrap_or(' ')))
        .map_or(line.len(), |k| begin + k);
    if end > LINE_BYTES {
        return Err(CUT);
    }
    let arg = line.get(begin..end).unwrap_or_default();
    if arg.contains('\\') {
        return Err(BACKSLASH);
    }
    if arg.is_empty() {
        return Ok((previous, true));
    }
    if arg.len() > DELIMITER_BYTES {
        return Err(LONG);
    }
    Ok((arg, false))
}

const G: &str = "'\\g' 가 든 줄은 DELIMITER 명령으로 읽지 않고 문장의 글로 보냅니다";
const WORD: &str = concat!(
    "첫 낱말(공백·탭 앞까지)이 DELIMITER 인 줄만 명령으로 읽어, 'DELIMITER;;' 처럼 구분자를 붙여 쓰거나 공백·탭이 아닌 글자로 띄운 줄은 문장의 글로 보냅니다 ",
    "(DELIMITER 와 구분자 사이에 공백을 두어 주세요)"
);
const CUT: &str =
    "줄의 앞 255바이트만 읽어, 줄 처음부터 255바이트 뒤까지 이어지는 구분자를 자릅니다";
const BACKSLASH: &str =
    "구분자의 따옴표 밖 백슬래시는 지우고, 남은 백슬래시는 오류로 거부해 구분자를 바꾸지 않습니다";
const LONG: &str = "구분자의 앞 15바이트만 써, 15바이트를 넘는 구분자를 (글자 가운데서도) 자릅니다";
const MISSING: &str = "구분자가 없는 DELIMITER 줄은 오류를 내고 앞 구분자를 그대로 씁니다";
const DIFFER: &str = "구분자를 문장 나누기와 다르게 읽습니다 (따옴표 밖 인자는 첫 공백 앞까지이고 줄 끝의 글자도 구분자에 듭니다)";

#[cfg(test)]
mod tests;
