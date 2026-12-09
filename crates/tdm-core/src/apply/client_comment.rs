//! apply/client-comment.ts: mysql 클라이언트가 주석·힌트 안을 렉서·서버와 다르게 읽는 꼴 (리뷰 15회차 F4·후속, 8.0.46·8.4.11 에서 mysql 클라이언트로 실측).
//! 렉서와 서버는 힌트를 첫 '*/' 까지의 주석으로, 건너뛰는 실행 주석은 지울 글로 읽는데, 클라이언트는 줄마다 상태를 새로 시작하고(add_line 의 ss_comment)
//! 따옴표·일반 주석 밖의 '\' 는 어디서나 클라이언트 명령으로 읽는다:
//! - 여러 줄 힌트: '/*+' 를 연 줄에서만 그 안을 힌트로 보고 다음 줄부터는 힌트 밖의 글로 읽는다 — 지금 구분자에서 문장을 끊고, 따옴표에서 문자열을 열고,
//!   '#'·'-- ' 를 줄 주석으로(8.0 은 지우고 8.4 는 남긴다), '/*' 를 주석으로(8.0 은 지운다) 읽는다. 따옴표는 뒤의 DELIMITER 줄까지 문자열로 묶을 수 있어 함께 거부한다 (보수적)
//! - '\': '\g'·'\G' 는 거기서 문장을 끊어 보내고(1064), '\c' 는 버퍼를 비우고, '\.' 은 파일을 읽어 그 안의 DDL 을 실행하고, 모르는 명령은 오류로 멈춘다. '\N' 만 그대로 둔다
//! - 일반 주석 안의 '/*': 닫는 '*/' 와 겹친 '/*/' 의 '/*' 를 새 주석의 시작으로 읽어 그 '*/' 를 놓치고, 안의 '/*!'·'/*+' 는 그 뒤의 첫 '*/' 를 표지의 닫힘으로 보아
//!   주석을 다음 '*/' 까지 이어 읽는다 — 8.0 은 그 글을 지우고 8.4 는 그대로 보내 판에 따라 갈린다. 힌트 안의 '/*!' 는 그 뒤를 실행 주석으로 읽는다 (구분자에서 끊는다)
//!
//! 마지막 문장 뒤의 것은 앞 DDL 을 모두 적용한 뒤라 '\' 만 본다 ('\.' 이 DDL 을 실행한다). 찾는 글자는 모두 ASCII 라 바이트로 훑고, 자리는 TS 와 같은 UTF-16 값이다
use crate::apply::types::{RE_EXPORT, fail};
use crate::apply::version_comment::{
    HiddenComment, Region, find_from, has_line_comment, is_op, shown_digits,
};
use crate::delimiter_search::contains_within;
use crate::error::CoreError;
use crate::js::{Pos, utf16_len};
use crate::lexer::Token;
use crate::parse_dump::{ApplyStatement, Hint};

/// 힌트·실행 주석의 여는 표지('/*+'·'/*!')의 길이
const MARK_LEN: usize = 3;

/// hints 를 클라이언트가 렉서와 다르게 읽으면 거부한다. where_at: 거부 안내의 앞말 (문장 안의 것은 없다). 힌트마다 그 안만 훑는다 — 힌트는 서로 겹치지 않아
/// 원문 길이에 비례한다
pub fn assert_hints_read_as_lexed(
    script: &str,
    hints: &[Hint],
    where_at: impl Fn(Pos) -> String,
) -> Result<(), CoreError> {
    for h in hints {
        let end = hint_end(script, h);
        let reason = multiline_reason(script, h, end)
            .or_else(|| command_reason(script, h.at, end))
            .or_else(|| conditional_reason(script, h, end));
        if let Some(reason) = reason {
            return fail(format!("{}{reason}", where_at(h.at)));
        }
    }
    Ok(())
}

/// 마지막 문장 뒤의 힌트 가운데 클라이언트 명령('\')이 든 첫 것 (없으면 None)
pub fn hint_command_after_last(script: &str, hints: &[Hint]) -> Option<HiddenComment> {
    hints.iter().find_map(|h| {
        command_reason(script, h.at, hint_end(script, h))
            .map(|reason| HiddenComment { at: h.at, reason })
    })
}

/// 힌트를 닫는 '*/' 의 자리 (닫지 않았으면 원문 끝 — 렉서가 먼저 거부한다)
fn hint_end(script: &str, h: &Hint) -> Pos {
    let byte = find_from(script, h.at.byte + 2, "*/").unwrap_or(script.len());
    Pos {
        utf16: h.at.utf16 + utf16_len(script.get(h.at.byte..byte).unwrap_or_default()),
        byte,
    }
}

/// 줄을 넘는 힌트의 둘째 줄부터(닫는 '*/' 앞까지) 클라이언트가 달리 다루는 글이 있으면 그 까닭
fn multiline_reason(script: &str, h: &Hint, end: Pos) -> Option<String> {
    let inner = script.get(h.at.byte..end.byte)?;
    let line_break = inner.find('\n')?;
    let rest = Pos {
        utf16: h.at.utf16 + utf16_len(inner.get(..line_break)?) + 1,
        byte: h.at.byte + line_break + 1,
    };
    reads_differently(script, h, rest, end).then(|| format!("{MULTILINE_REASON} — {RE_EXPORT}"))
}

/// 힌트 안의 '/*!' 뒤(닫는 '*/' 앞까지)에 클라이언트가 실행 주석의 글로 달리 다루는 것이 있으면 그 까닭 — 클라이언트는 '/*!' 부터 힌트를 실행 주석으로 본다
fn conditional_reason(script: &str, h: &Hint, end: Pos) -> Option<String> {
    let content = h.at.byte + MARK_LEN;
    let inner = script.get(content..end.byte)?.find("/*!")?;
    let from = Pos {
        utf16: h.at.utf16 + MARK_LEN + utf16_len(script.get(content..content + inner)?) + MARK_LEN,
        byte: content + inner + MARK_LEN,
    };
    reads_differently(script, h, from, end).then(|| format!("{CONDITIONAL_REASON} — {RE_EXPORT}"))
}

/// [from, end) 에 클라이언트가 달리 다루는 글이나 그 힌트 때의 구분자가 있는가
fn reads_differently(script: &str, h: &Hint, from: Pos, end: Pos) -> bool {
    has_client_special(script.get(from.byte..end.byte).unwrap_or_default())
        || contains_within(script, &h.delimiter, from, end.utf16)
}

/// 힌트 밖의 글로 읽는 줄에서 mysql 클라이언트가 달리 다루는 것 (구분자는 따로 본다): 따옴표, 줄 주석(렉서처럼 제어 문자가 뒤따르는 '--' 도 — 보수적),
/// 주석, 클라이언트 명령 (TS /['"`#\\]|--[\x00-\x20\x7f]|\/\*/)
fn has_client_special(text: &str) -> bool {
    text.contains(['\'', '"', '`', '\\']) || text.contains("/*") || has_line_comment(text)
}

/// 클라이언트 명령으로 읽는 '\' 가 있는가 — '\N' 만 그대로 둔다 (TS /\\[^N]/: 뒤에 글자가 있어야 한다)
fn has_client_command(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|w| matches!(w, [b'\\', next] if *next != b'N'))
}

/// 힌트 안(닫는 '*/' 의 '*' 까지)의 클라이언트 명령
fn command_reason(script: &str, at: Pos, end: Pos) -> Option<String> {
    let inner = script.get(at.byte + MARK_LEN..(end.byte + 1).min(script.len()))?;
    has_client_command(inner).then(|| {
        format!("힌트 /*+ 안의 '\\' 는 받지 않습니다 — {CLIENT_COMMAND_TEXT} — {RE_EXPORT}")
    })
}

/// 일반 블록 주석(comments — '/*' 의 원문 자리)을 클라이언트가 렉서·서버와 다르게 닫으면 거부한다: 닫는 '*/' 와 겹친 '/*/', 안의 '/*!'·'/*+'.
/// where_at 은 거부 안내의 앞말. 주석마다 그 안만 훑는다
pub fn assert_comments_read_as_lexed(
    script: &str,
    comments: &[Pos],
    where_at: impl Fn(Pos) -> String,
) -> Result<(), CoreError> {
    for &at in comments {
        // 닫지 않은 주석은 렉서가 먼저 거부한다
        let Some(close) = find_from(script, at.byte + 2, "*/") else {
            continue;
        };
        if close > at.byte + 2 && script.as_bytes().get(close - 1) == Some(&b'/') {
            return fail(format!("{}{OVERLAP_REASON} — {RE_EXPORT}", where_at(at)));
        }
        let inner = script.get(at.byte + 2..close).unwrap_or_default();
        if inner.contains("/*!") || inner.contains("/*+") {
            return fail(format!("{}{MARKER_REASON} — {RE_EXPORT}", where_at(at)));
        }
    }
    Ok(())
}

/// 건너뛰는 실행 주석(skipped) 안의 '\' 토큰 (written — ddl 을 나눈 토큰, 따옴표 안의 것은 문자열이다): 클라이언트는 그 '\' 를 명령으로 읽는다.
/// 두 배열은 자리 순서라 한 번에 훑는다. 실행하는 글의 '\' 는 assertOneStatement 가 거부한다
pub fn assert_no_command_in_skipped(
    script: &str,
    s: &ApplyStatement,
    written: &[Token],
    skipped: &[Region],
) -> Result<(), CoreError> {
    let mut k = 0;
    for t in written.iter().filter(|t| is_op(t, "\\")) {
        let at = s.offset.utf16 + t.s;
        while skipped.get(k).is_some_and(|r| r.end.utf16 <= at) {
            k += 1;
        }
        let Some(region) = skipped.get(k) else {
            return Ok(());
        };
        // '\' 는 ASCII 라 다음 바이트가 다음 글자의 처음이다 (TS script[at + 1])
        if at < region.start.utf16 || script.as_bytes().get(s.offset.byte + t.bs + 1) == Some(&b'N')
        {
            continue;
        }
        return fail(format!(
            "건너뛰는 실행 주석 /*!{} 안의 '\\' 는 받지 않습니다 — {CLIENT_COMMAND_TEXT} — {RE_EXPORT}",
            shown_digits(script, region.start)
        ));
    }
    Ok(())
}

const CLIENT_COMMAND_TEXT: &str = concat!(
    "mysql 클라이언트는 따옴표·일반 주석 밖의 '\\' 를 클라이언트 명령으로 읽어, '\\g'·'\\G' 는 거기서 문장을 끊어 보내고 '\\c' 는 버퍼를 비우며 '\\.' 은 ",
    "파일을 읽어 실행하고 모르는 명령은 오류로 멈춥니다 ('\\N' 만 그대로 둡니다)"
);
const CONDITIONAL_REASON: &str = concat!(
    "힌트 /*+ 안의 '/*!' 뒤에 구분자·따옴표·주석('#'·'-- '·'/*')·'\\' 가 있습니다 — mysql 클라이언트는 힌트 안의 '/*!' 부터 그 힌트를 실행 주석으로 보아 ",
    "그 자리에서 문장을 끊거나 문자열·주석을 열어 MySQL 이 1064 로 멈춥니다 (힌트 안에 '/*!' 를 쓰지 말아 주세요)"
);
const OVERLAP_REASON: &str = concat!(
    "주석의 닫는 '*/' 앞에 '/' 가 붙어 있습니다('/*/') — mysql 클라이언트는 그 '/*' 를 새 주석의 시작으로 읽어 닫는 '*/' 를 놓치고 뒤 글을 주석으로 보아, 8.0 은 ",
    "지우고 8.4 는 MySQL 에 그대로 보내 판에 따라 실행하는 글이 갈립니다 ('/' 와 '*/' 사이에 공백을 두어 주세요)"
);
const MARKER_REASON: &str = concat!(
    "주석 안에 실행 주석·힌트 표지('/*!'·'/*+')가 있습니다 — mysql 클라이언트는 그 뒤의 첫 '*/' 를 표지의 닫힘으로 보고 주석을 다음 '*/' 까지 이어 읽어, 8.0 은 그 사이의 ",
    "글을 지우고 8.4 는 MySQL 에 그대로 보내 판에 따라 실행하는 글이 갈립니다"
);
const MULTILINE_REASON: &str = concat!(
    "여러 줄에 걸친 힌트 /*+ 의 둘째 줄부터 구분자·따옴표·주석('#'·'-- '·'/*')·'\\' 가 있습니다 — mysql 클라이언트는 '/*+' 를 연 줄에서만 그 안을 힌트로 보고 ",
    "다음 줄부터는 힌트 밖의 글로 읽어, 그 자리에서 문장을 끊거나 문자열·주석을 열거나 클라이언트 명령을 실행해 MySQL 이 1064 로 멈추거나 판에 따라 다른 글을 실행합니다 ",
    "(힌트는 한 줄에 쓰고, 메모라면 '/*+' 대신 '/*' 로 써 주세요)"
);

#[cfg(test)]
mod tests;
