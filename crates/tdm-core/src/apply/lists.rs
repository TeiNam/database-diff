//! apply/lists.ts: 쉼표 목록. split_top_level(덤프 파서와 공용)은 끝 쉼표를 조용히 버리고 빈 항목을 남긴다 — 사람이 쓴 스크립트에서는 MySQL 처럼 1064 로 거부한다

use crate::apply::types::fail;
use crate::cursor::split_top_level;
use crate::error::CoreError;
use crate::lexer::{Token, TokenType};

/// 괄호 밖 쉼표로 나눈 항목들. 비었거나 쉼표로 끝나거나 빈 항목이 있으면 1064 (what: 안내에 쓰는 목록 이름)
pub fn split_list<'t>(toks: &'t [Token], what: &str) -> Result<Vec<&'t [Token]>, CoreError> {
    let Some(last) = toks.last() else {
        return fail(format!("{what} 목록이 비었습니다 (MySQL 1064)"));
    };
    if last.t == TokenType::Op && last.v == "," {
        return fail(format!("{what} 목록이 쉼표로 끝납니다 (MySQL 1064)"));
    }
    let items = split_top_level(toks);
    if items.iter().any(|item| item.is_empty()) {
        return fail(format!("{what} 목록에 빈 항목이 있습니다 (MySQL 1064)"));
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;

    fn items(src: &str) -> Result<Vec<String>, CoreError> {
        let toks = tokenize(src)?;
        let list = split_list(&toks, "테스트")?;
        Ok(list
            .iter()
            .map(|toks| {
                toks.iter()
                    .map(|t| t.v.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect())
    }

    #[test]
    fn splits_on_top_level_commas() {
        assert_eq!(
            items("a INT, b VARCHAR(10, 2), c").unwrap(),
            ["a INT", "b VARCHAR ( 10 , 2 )", "c"]
        );
    }

    /// lists.test.ts: '' · 'a,' · 'a,,b' · ',a' 는 1064 (ApplyFailure)
    #[test]
    fn empty_list_trailing_comma_and_empty_items_are_1064() {
        for (src, message) in [
            ("", "테스트 목록이 비었습니다 (MySQL 1064)"),
            ("a,", "테스트 목록이 쉼표로 끝납니다 (MySQL 1064)"),
            ("a,,b", "테스트 목록에 빈 항목이 있습니다 (MySQL 1064)"),
            (",a", "테스트 목록에 빈 항목이 있습니다 (MySQL 1064)"),
        ] {
            let e = items(src).unwrap_err();
            assert_eq!(
                (e.kind, e.message.as_str()),
                ("ApplyFailure", message),
                "{src:?}"
            );
        }
    }
}
