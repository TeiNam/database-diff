//! apply/unicode-space.ts: 따옴표·주석 밖의 ASCII 가 아닌 공백 (리뷰 11회차 Claude F5, 8.0.46·8.4.11 실측). 렉서는 JS 의 \s 인 NBSP(U+00A0)·U+3000·U+FEFF … 를
//! 토큰 사이에서는 공백으로 건너뛰고 단어 안에서는 단어의 글자로 읽는데, MySQL(utf8mb4)은 ASCII 밖 글자를 늘 이름의 글자로 읽는다: 'ADD <NBSP>nick INT' 의
//! 컬럼 이름은 NBSP 로 시작하고, 문장 맨 앞이나 '(' 앞에서는 1064 다. 웹·위키에서 복사한 스크립트에 흔하다. 문자열·백틱·주석 안의 것은 MySQL 도 그 글자로 읽어 받는다.
//! 덤프 파서와 함께 쓰는 렉서는 그대로 두고 적용 쪽에서 문장을 거부한다
use crate::apply::types::{RE_EXPORT, fail};
use crate::apply::version_comment::{Region, after_previous};
use crate::error::CoreError;
use crate::js::{Pos, is_js_space};
use crate::lexer::{Token, TokenType};
use crate::parse_dump::ApplyStatement;

/// s 의 덩어리에서 렉서가 공백으로 건너뛴 것(건너뛰는 실행 주석 skipped 안은 빼고 — MySQL 에는 주석이다)과 실행하는 글의 단어 토큰(toks) 안의 것을 거부한다.
/// script: 문장을 나눈 원문
pub fn assert_ascii_spaces(
    script: &str,
    s: &ApplyStatement,
    skipped: &[Region],
    toks: &[Token],
) -> Result<(), CoreError> {
    let found = match first_outside(&s.notes.spaces, skipped) {
        Some(at) => char_at(script, at),
        None => toks
            .iter()
            .filter(|t| t.t == TokenType::Word)
            .find_map(|t| t.v.chars().find(|&c| is_unicode_space(c))),
    };
    let Some(c) = found else {
        return Ok(());
    };
    fail(format!(
        "따옴표·주석 밖에 ASCII 가 아닌 공백(U+{})이 있습니다 — MySQL 은 이 글자를 공백으로 보지 않고 이름의 글자로 읽어, 이름이 그 글자로 시작하거나 끝나는 컬럼·테이블을 만들거나 문장을 거부합니다 (실행한 스크립트가 보통 공백이었다면 그 글로 바꿔 넣어 주세요) — {RE_EXPORT}",
        code_unit(c)
    ))
}

/// 문장 앞 덩어리(s.leading — 앞 문장 뒤의 문장 없이 끝난 덩어리·DELIMITER 줄)에서 렉서가 공백으로 건너뛴 것 (리뷰 12회차 Claude F5, 8.0.46·8.4.11 에서 mysql
/// 클라이언트로 실측): mysql 클라이언트는 이 글자를 공백으로 보지 않아 그 글을 문장으로 보내 MySQL 이 1064 로 멈추고('<NBSP>;'), 버퍼가 비지 않아 뒤의 DELIMITER
/// 줄을 명령으로 읽지 않는다. 건너뛰는 실행 주석(skipped) 안의 것은 MySQL 에 주석이라 받는다. 마지막 문장 뒤의 것은 앞 DDL 을 모두 적용한 뒤라 모델이 같아 보지 않는다
pub fn assert_leading_spaces(
    script: &str,
    s: &ApplyStatement,
    skipped: &[Region],
) -> Result<(), CoreError> {
    let Some(at) = first_outside(&s.leading.notes.spaces, skipped) else {
        return Ok(());
    };
    let code = char_at(script, at).map(code_unit).unwrap_or_default();
    fail(format!(
        "{}따옴표·주석 밖에 ASCII 가 아닌 공백(U+{code})이 있습니다 — mysql 클라이언트는 이 글자를 공백으로 보지 않아 그 글을 문장으로 보내 MySQL 이 1064 로 멈추거나, 뒤의 DELIMITER 줄을 명령으로 읽지 않습니다 (보통 공백이었다면 그 글로 바꿔 넣어 주세요) — {RE_EXPORT}",
        after_previous(script, at)
    ))
}

/// TS UNICODE_SPACE: JS \s 가운데 ASCII 밖의 것 (U+0085 는 없고 U+FEFF 는 있다)
fn is_unicode_space(c: char) -> bool {
    !c.is_ascii() && is_js_space(c)
}

fn char_at(script: &str, at: Pos) -> Option<char> {
    script.get(at.byte..)?.chars().next()
}

/// 안내의 글자 코드: 첫 UTF-16 단위를 네 자리 이상 대문자 16진수로 (TS charCodeAt(0))
fn code_unit(c: char) -> String {
    let mut units = [0; 2];
    format!("{:04X}", c.encode_utf16(&mut units)[0])
}

/// regions(건너뛰는 실행 주석) 밖의 첫 공백 자리 (없으면 None). 두 배열은 원문 자리 순서이고 regions 는 겹치지 않아 한 번에 훑는다 (리뷰 12회차 Claude F2 —
/// 공백마다 주석을 모두 훑으면 NBSP 50만 개·건너뛰는 주석 5만 개인 1,000,000자 문장 하나가 28 초였다)
fn first_outside(spaces: &[Pos], regions: &[Region]) -> Option<Pos> {
    let mut k = 0;
    spaces.iter().copied().find(|at| {
        while regions.get(k).is_some_and(|r| r.end.utf16 <= at.utf16) {
            k += 1;
        }
        regions.get(k).is_none_or(|r| at.utf16 < r.start.utf16)
    })
}

#[cfg(test)]
mod tests;
