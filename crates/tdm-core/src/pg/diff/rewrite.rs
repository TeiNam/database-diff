//! 적용된 rename 을 BASE 정의 글에 반영한다 (비교용, 토큰 단위). PG 는 RENAME 때 제약·인덱스·생성식의 컬럼 참조와
//! 다른 테이블 FK 의 참조 테이블·컬럼을 따라 바꾸므로, 그렇게 고친 BASE 글이 TARGET 글과 같으면 바뀐 것이 아니다.
//! 새 이름을 PG 처럼 인용하려면 키워드 목록이 필요해, 대신 양쪽 글 모두 인용이 필요 없는 모양의 식별자는 인용을 푼다
use std::collections::HashMap;

use crate::pg::lexer::{Token, TokenKind, quote_ident, tokens};

/// 적용된 rename (BASE 이름 → TARGET 이름). TARGET 쪽은 빈 값으로 글 모양만 맞춘다
#[derive(Debug, Clone, Default)]
pub(super) struct Renames {
    /// 글 안의 `{schema}.{table}` 에서 알아볼 스키마 (그 글을 낸 모델의 이름)
    pub schema: String,
    pub tables: HashMap<String, String>,
    /// BASE 테이블 → (BASE 컬럼 → TARGET 컬럼)
    pub columns: HashMap<String, HashMap<String, String>>,
}

impl Renames {
    pub fn table_name(&self, table: &str) -> String {
        self.tables
            .get(table)
            .map_or(table, String::as_str)
            .to_owned()
    }

    pub fn column_name(&self, table: &str, column: &str) -> String {
        let renamed = self.columns.get(table).and_then(|m| m.get(column));
        renamed.map_or(column, String::as_str).to_owned()
    }

    /// 테이블 `table` 에 딸린 글(제약 정의·인덱스 정의·기본값·생성식·PARTITION BY)을 비교용 모양으로.
    /// 한정자·함수 이름·`::` 뒤 타입 이름 전체·`EXTRACT(` 의 필드는 그대로 두고, 맨 식별자는 그 테이블의 컬럼
    /// rename 을, FK 의 `REFERENCES {schema}.{t}(…)` 는 테이블 rename 과 `t` 의 컬럼 rename 을 따른다
    pub fn text(&self, table: &str, text: &str) -> String {
        let words: Vec<Token> = tokens(text)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Space | TokenKind::Comment))
            .collect();
        let piece = |k: usize| words.get(k).map(|t| &text[t.start..t.end]);
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        // FK 참조 테이블(BASE 이름), 바로 앞 토큰이 그 이름이었나, 그 뒤 컬럼 목록 괄호 안인가
        let mut referenced: Option<String> = None;
        let mut pending = false;
        let mut in_list = false;
        // `::` 뒤 타입 이름 안이면 그 typmod 괄호 깊이
        let mut cast: Option<usize> = None;
        for (k, t) in words.iter().enumerate() {
            out.push_str(&text[at..t.start]);
            at = t.end;
            let current = &text[t.start..t.end];
            let opens_list = std::mem::take(&mut pending) && current == "(";
            cast = cast.and_then(|depth| type_step(depth, t.kind, current));
            if current == "::" {
                cast = Some(0);
            }
            if cast.is_some() {
                out.push_str(current);
                continue;
            }
            if t.kind == TokenKind::Punct {
                if opens_list {
                    in_list = true;
                } else if current == ")" && in_list {
                    in_list = false;
                    referenced = None;
                }
                out.push_str(current);
                continue;
            }
            let Some(value) = ident_value(t.kind, current) else {
                out.push_str(current);
                continue;
            };
            let prev = k.checked_sub(1).and_then(piece);
            let next = piece(k + 1);
            // PG14+ 는 `EXTRACT(year FROM d)` 의 필드를 맨 소문자로 낸다
            let extract_field = prev == Some("(")
                && k.checked_sub(2)
                    .and_then(piece)
                    .is_some_and(|w| w.eq_ignore_ascii_case("EXTRACT"));
            let renames = if prev == Some(".") {
                // `{schema}.{이름}` 은 FK 참조 테이블일 때만 바꾼다
                if self.is_reference(&words, text, k) {
                    referenced = Some(value.clone());
                    pending = true;
                    Some(&self.tables)
                } else {
                    None
                }
            } else if next == Some(".") || next == Some("(") || extract_field {
                None
            } else if in_list {
                referenced.as_ref().and_then(|r| self.columns.get(r))
            } else {
                self.columns.get(table)
            };
            match (renames.and_then(|m| m.get(&value)), t.kind) {
                (Some(new), _) => out.push_str(&canonical(new)),
                (None, TokenKind::QuotedIdent) => out.push_str(&canonical(&value)),
                (None, _) => out.push_str(current),
            }
        }
        out.push_str(&text[at..]);
        out
    }

    /// `words[k]` 가 `REFERENCES {schema} . {이름}` 의 이름인가 (바로 앞이 `.` 인 것은 부르는 쪽이 확인했다)
    fn is_reference(&self, words: &[Token], text: &str, k: usize) -> bool {
        let back = |n: usize| k.checked_sub(n).and_then(|j| words.get(j));
        let qualifier = back(2).and_then(|t| ident_value(t.kind, &text[t.start..t.end]));
        let keyword = back(3).map(|t| &text[t.start..t.end]);
        qualifier.as_deref() == Some(self.schema.as_str())
            && keyword.is_some_and(|w| w.eq_ignore_ascii_case("REFERENCES"))
    }
}

/// `::` 뒤 타입 이름(`timestamp(3) with time zone`, `s."Mood"[]`)이 이 토큰까지 이어지면 다음 typmod 괄호 깊이.
/// PG 는 키워드를 대문자로 내므로 소문자 단어는 타입의 일부다 — 대문자 단어·연산자·`,`·짝 없는 `)` 에서 끝난다
fn type_step(depth: usize, kind: TokenKind, piece: &str) -> Option<usize> {
    match piece {
        "(" => Some(depth + 1),
        ")" => depth.checked_sub(1),
        _ if depth > 0 => Some(depth),
        "." | "[" | "]" => Some(0),
        _ => match kind {
            TokenKind::QuotedIdent => Some(0),
            TokenKind::Word if !piece.bytes().any(|b| b.is_ascii_uppercase()) => Some(0),
            _ => None,
        },
    }
}

/// 식별자 토큰의 값. 맨 단어는 글 그대로다 — PG 는 인용이 필요 없는 소문자 식별자만 맨 글로, 키워드는 대문자로 낸다
fn ident_value(kind: TokenKind, piece: &str) -> Option<String> {
    match kind {
        TokenKind::Word => Some(piece.to_owned()),
        TokenKind::QuotedIdent => piece
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .map(|s| s.replace("\"\"", "\"")),
        _ => None,
    }
}

/// 소문자·숫자·`_` 만이면 맨 글, 아니면 인용한다 (키워드도 맨 글이라 양쪽을 같은 규칙으로 맞춰야 한다)
fn canonical(name: &str) -> String {
    let mut chars = name.chars();
    let simple = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if simple {
        name.to_owned()
    } else {
        quote_ident(name)
    }
}
