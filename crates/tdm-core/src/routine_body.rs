//! routine-body.ts: 루틴 본문(특성 뒤 첫 토큰부터)이 서버 기준으로 문장 하나인지 본다 (스펙 4.6, 12회차).
//! mysql 클라이언트는 DELIMITER ;; 로 감싼 본문을 한 번에 보내고, 서버는 다중 문장으로 실행한다: `BEGIN … END; DROP TABLE x`
//! 나 `RETURN 1; DROP TABLE x` 는 CREATE 뒤에 DROP 을 실행한다 (8.4 실측). 그래서 본문은 다음 둘 중 하나여야 한다
//!  - BEGIN … END 복합문 하나(앞 라벨, 뒤 라벨 허용) — 안쪽 ';' 는 복합문 깊이 안에서만
//!  - ';' 없는 단일 문장 (RETURN 식, SELECT …)
//!
//! 깊이는 BEGIN·CASE 로 열고 END 로 닫는다. BEGIN 은 서버가 복합문으로 읽는 자리(문장 맨 앞, 라벨 뒤, THEN·ELSE 뒤, WHILE … DO
//! 뒤, LOOP·REPEAT 뒤, 핸들러 조건 뒤)에서만 열고, 그 밖의 begin(식별자로 쓸 수 있다)은 거부한다 — 식별자 begin 을 복합문으로 세면
//! 우리 깊이가 서버보다 깊어져 서버의 바깥 ';' 를 안쪽으로 오판한다. 반대로 얕게 세는 쪽(END 를 일찍 닫음)은 뒤 토큰을 거부하므로
//! 안전하다. 판단할 수 없는 모양(단일 문장 IF·LOOP 본문, 식별자 begin/end 등)은 거부해 수동 확인으로 돌린다

use crate::lexer::{Token, TokenType};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    Begin,
    CaseStmt,
    CaseExpr,
}

const CONSTRUCT_END: &[&str] = &["IF", "LOOP", "WHILE", "REPEAT"];
/// 핸들러 조건 값 자리 (이 뒤의 begin 은 조건 이름이다)
const HANDLER_CONDITION: &[&str] = &["FOR", ",", "SQLSTATE", "VALUE", "NOT"];

/// 단어는 toUpperCase, 기호는 그대로, 그 밖(식별자·문자열·숫자·없음)은 None
fn upper(t: Option<&Token>) -> Option<String> {
    let t = t?;
    match t.t {
        TokenType::Word => Some(t.v.to_uppercase()),
        TokenType::Op => Some(t.v.clone()),
        TokenType::Ident | TokenType::String | TokenType::Number => None,
    }
}

fn is_name(t: Option<&Token>) -> bool {
    t.is_some_and(|t| matches!(t.t, TokenType::Word | TokenType::Ident))
}

/// TS 의 for 문(`i++` 와 `continue`)을 while 로 옮긴다: `continue` 앞의 `i++` 는 한 칸 더 간다
pub fn is_single_routine_body(toks: &[Token]) -> bool {
    let mut stack: Vec<Frame> = Vec::new();
    let mut paren = 0i64;
    let mut stmt_start = 0;
    let mut i = 0;
    while i < toks.len() {
        let w = upper(toks.get(i));
        let top = stack.last().copied();
        // 라벨: 문장 맨 앞 이름 + ':' (':=' 대입 제외)
        if i == stmt_start
            && paren == 0
            && is_name(toks.get(i))
            && upper(toks.get(i + 1)).as_deref() == Some(":")
            && upper(toks.get(i + 2)).as_deref() != Some("=")
        {
            stmt_start = i + 2;
            i += 2;
            continue;
        }
        match w.as_deref() {
            Some("(") => paren += 1,
            Some(")") => {
                paren -= 1;
                if paren < 0 {
                    return false;
                }
            }
            Some(";") => {
                if paren > 0 || top.is_none() || top == Some(Frame::CaseExpr) {
                    return false;
                }
                stmt_start = i + 1;
            }
            Some("BEGIN") => {
                let opens = i == stmt_start || is_handler_body(toks, stmt_start, i);
                if paren > 0 || top == Some(Frame::CaseExpr) || !opens {
                    return false;
                }
                stack.push(Frame::Begin);
                stmt_start = i + 1;
            }
            Some("CASE") => {
                let is_stmt = i == stmt_start && paren == 0 && top != Some(Frame::CaseExpr);
                stack.push(if is_stmt {
                    Frame::CaseStmt
                } else {
                    Frame::CaseExpr
                });
            }
            Some("END") => {
                let next = upper(toks.get(i + 1));
                if next.as_deref().is_some_and(|n| CONSTRUCT_END.contains(&n)) {
                    if top == Some(Frame::CaseExpr) {
                        return false;
                    }
                    i += 2;
                    continue;
                }
                if next.as_deref() == Some("CASE") {
                    if top != Some(Frame::CaseStmt) {
                        return false;
                    }
                    stack.pop();
                    i += 2;
                    continue;
                }
                if top == Some(Frame::CaseExpr) {
                    stack.pop();
                    i += 1;
                    continue;
                }
                // 복합문 END 는 ';' 나 빈 BEGIN 바로 뒤에만 온다
                let prev = upper(i.checked_sub(1).and_then(|k| toks.get(k)));
                if top != Some(Frame::Begin) || !matches!(prev.as_deref(), Some("BEGIN" | ";")) {
                    return false;
                }
                stack.pop();
                // 뒤 라벨
                if is_name(toks.get(i + 1))
                    && (i + 2 == toks.len() || upper(toks.get(i + 2)).as_deref() == Some(";"))
                {
                    i += 1;
                }
                // 바깥 복합문을 닫았으면 본문이 끝나야 한다
                if stack.is_empty() {
                    return i + 1 == toks.len();
                }
            }
            _ => {
                if paren == 0
                    && top != Some(Frame::CaseExpr)
                    && is_statement_lead(toks, stmt_start, i, w.as_deref())
                {
                    stmt_start = i + 1;
                }
            }
        }
        i += 1;
    }
    stack.is_empty() && paren == 0
}

/// 다음 토큰부터 새 문장이 시작되는 자리: THEN·ELSE, 문장 맨 앞 LOOP·REPEAT, WHILE 문의 DO (문장 맨 앞 DO 는 DO 식 문장이다)
fn is_statement_lead(toks: &[Token], stmt_start: usize, i: usize, w: Option<&str>) -> bool {
    match w {
        Some("THEN" | "ELSE") => true,
        Some("LOOP" | "REPEAT") => i == stmt_start,
        Some("DO") => i != stmt_start && upper(toks.get(stmt_start)).as_deref() == Some("WHILE"),
        _ => false,
    }
}

/// DECLARE … HANDLER FOR 조건[, 조건] 뒤의 핸들러 문장 자리
fn is_handler_body(toks: &[Token], stmt_start: usize, i: usize) -> bool {
    if upper(toks.get(stmt_start)).as_deref() != Some("DECLARE") {
        return false;
    }
    let statement = toks.get(stmt_start..i).unwrap_or_default();
    let Some(handler) = statement
        .iter()
        .position(|t| upper(Some(t)).as_deref() == Some("HANDLER"))
    else {
        return false;
    };
    let before = upper(i.checked_sub(1).and_then(|k| toks.get(k)));
    upper(toks.get(stmt_start + handler + 1)).as_deref() == Some("FOR")
        && !HANDLER_CONDITION.contains(&before.as_deref().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;

    /// 복합문 하나·';' 없는 단일 문장만 받는다. 단어는 toUpperCase 로 읽는다 (begın → BEGIN, bEGİN 은 아니다)
    #[test]
    fn accepts_one_compound_or_simple_statement() {
        let cases = [
            ("BEGIN SELECT 1; END", true),
            ("lbl: BEGIN SELECT 1; END lbl", true),
            ("RETURN 1", true),
            ("RETURN 1; DROP TABLE x", false),
            ("BEGIN SELECT 1; END; DROP TABLE x", false),
            (
                "BEGIN DECLARE CONTINUE HANDLER FOR SQLEXCEPTION BEGIN END; SELECT 1; END",
                true,
            ),
            ("BEGIN IF a THEN SELECT 1; END IF; END", true),
            ("BEGIN CASE WHEN a THEN SELECT 1; END CASE; END", true),
            ("BEGIN SELECT CASE WHEN a THEN 1 END; END", true),
            ("begın SELECT 1; END", true),
            ("bEGİN SELECT 1; END", false),
            ("BEGIN SELECT (1; END", false),
            ("x := 1", true),
            ("WHILE a DO BEGIN END; END WHILE", false),
            ("BEGIN END", true),
            ("END", false),
            ("", true),
        ];
        for (body, expected) in cases {
            assert_eq!(
                is_single_routine_body(&tokenize(body).unwrap()),
                expected,
                "{body}"
            );
        }
    }
}
