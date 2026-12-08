//! apply/comment-length.ts: 한도를 넘는 COMMENT (리뷰 11회차 Claude F1, 8.0.46·8.4.11 실측). MySQL 은 컬럼·인덱스(PRIMARY KEY 포함) COMMENT 를 1024자,
//! 테이블 COMMENT 를 2048자까지 받는다 — 글자 수다. 엄격 SQL_MODE 세션은 넘으면 1629·1688·1628 로 거부하고, 엄격하지 않은 세션은 경고만 남기고 한도까지 잘라 저장한다.
//! 잘린 값은 재현하지 않고 거부한다. 정의 파서는 세션을 모르므로 LongComment 를 던지고, 문장을 적용하는 쪽(apply/mod.rs)이 세션 SQL_MODE 에 맞는 안내로 바꾼다.
//! LongComment 는 Rust 안의 오류 종류다 — 경계로 나가지 않는다 (나가면 runtime.ts 가 모르는 종류로 던진다)

use serde_json::Value;

use crate::apply::state::State;
use crate::apply::types::RE_EXPORT;
use crate::error::CoreError;

/// LongComment 의 CoreError 종류 이름 (is_apply_failure 는 ApplyFailure 로 본다)
pub const LONG_COMMENT_KIND: &str = "LongComment";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentOf {
    Column,
    Index,
    Table,
}

impl CommentOf {
    /// (글자 수 한도, 엄격한 세션의 MySQL 오류 번호): ER_TOO_LONG_FIELD_COMMENT·ER_TOO_LONG_INDEX_COMMENT·ER_TOO_LONG_TABLE_COMMENT
    const fn limit(self) -> (usize, u32) {
        match self {
            Self::Column => (1024, 1629),
            Self::Index => (1024, 1688),
            Self::Table => (2048, 1628),
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Column => "column",
            Self::Index => "index",
            Self::Table => "table",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Self::Column, Self::Index, Self::Table]
            .into_iter()
            .find(|of| of.name() == name)
    }
}

/// 정의 파서가 던지는 긴 COMMENT. 메시지는 세션을 모를 때의 안내다 — 문장을 적용하는 쪽이 long_comment_reason 으로 바꾼다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LongComment {
    pub of: CommentOf,
    pub subject: String,
}

impl LongComment {
    /// CoreError 가 LongComment 면 그 내용 (TS `e instanceof LongComment`)
    pub fn from_error(e: &CoreError) -> Option<Self> {
        if e.kind != LONG_COMMENT_KIND {
            return None;
        }
        let text = |key: &str| e.extra.get(key).and_then(Value::as_str);
        Some(Self {
            of: CommentOf::from_name(text("of")?)?,
            subject: text("subject")?.to_owned(),
        })
    }
}

impl From<LongComment> for CoreError {
    fn from(e: LongComment) -> Self {
        let (chars, _) = e.of.limit();
        let mut error = Self::apply_failure(format!(
            "{} 가 {chars}자를 넘습니다 — {RE_EXPORT}",
            e.subject
        ));
        error.kind = LONG_COMMENT_KIND;
        error.extra.insert("of".into(), e.of.name().into());
        error.extra.insert("subject".into(), e.subject.into());
        error
    }
}

/// 이름 있는 대상의 안내 주어 ('컬럼 `c` 의 COMMENT', 이름 없는 인덱스는 '인덱스의 COMMENT', 테이블은 '테이블 COMMENT')
fn subject_of(of: CommentOf, name: &str) -> String {
    let what = match of {
        CommentOf::Table => return "테이블 COMMENT".into(),
        CommentOf::Column => "컬럼",
        CommentOf::Index => "인덱스",
    };
    if name.is_empty() {
        format!("{what}의 COMMENT")
    } else {
        format!("{what} `{name}` 의 COMMENT")
    }
}

/// COMMENT 가 한도 안인가 (글자 수 — TS `[...text].length`, 코드 포인트로 센다). 넘으면 LongComment. name: 컬럼·인덱스 이름 (모르면 '')
pub fn assert_comment_length(of: CommentOf, name: &str, text: &str) -> Result<(), CoreError> {
    let (chars, _) = of.limit();
    if text.len() > chars && text.chars().count() > chars {
        return Err(LongComment {
            of,
            subject: subject_of(of, name),
        }
        .into());
    }
    Ok(())
}

/// TS `/(^|,)STRICT_(TRANS|ALL)_TABLES(,|$)/`
fn is_strict(sql_mode: &str) -> bool {
    sql_mode
        .split(',')
        .any(|m| m == "STRICT_TRANS_TABLES" || m == "STRICT_ALL_TABLES")
}

/// 긴 COMMENT 의 안내: 엄격한 세션이면 MySQL 오류 번호, 엄격하지 않으면 MySQL 이 잘라 저장한다고 밝히고, 세션 SQL_MODE 를 모르면 그 까닭을 밝힌다
pub fn long_comment_reason(st: &State, e: &LongComment) -> String {
    let (chars, errno) = e.of.limit();
    let over = format!("{} 가 {chars}자를 넘습니다", e.subject);
    if let Some(unknown) = &st.sql_mode_unknown {
        return format!(
            "{over} — MySQL 은 엄격한 SQL_MODE 면 {errno} 로 거부하고 아니면 {chars}자로 잘라 저장하는데, 세션 SQL_MODE 를 알 수 없습니다 — {unknown} — {RE_EXPORT}"
        );
    }
    if is_strict(&st.sql_mode) {
        return format!("{over} (MySQL {errno})");
    }
    format!(
        "{over} — 엄격하지 않은 SQL_MODE 세션에서 MySQL 은 경고만 남기고 {chars}자로 잘라 저장하는데, 잘린 값은 재현하지 않습니다 — {RE_EXPORT}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::state::test_support::empty_state;
    use crate::apply::types::is_apply_failure;

    fn long(of: CommentOf, name: &str, text: &str) -> Option<LongComment> {
        assert_comment_length(of, name, text)
            .err()
            .map(|e| LongComment::from_error(&e).expect("LongComment"))
    }

    #[test]
    fn limits_count_characters() {
        assert_eq!(long(CommentOf::Column, "c", &"a".repeat(1024)), None);
        assert_eq!(long(CommentOf::Column, "c", &"한".repeat(1024)), None);
        // 4바이트 글자는 UTF-16 으로 두 단위지만 글자 하나다
        assert_eq!(long(CommentOf::Index, "", &"\u{1F600}".repeat(1024)), None);
        assert_eq!(long(CommentOf::Table, "", &"a".repeat(2048)), None);
        assert_eq!(
            long(CommentOf::Column, "c", &"a".repeat(1025)),
            Some(LongComment {
                of: CommentOf::Column,
                subject: "컬럼 `c` 의 COMMENT".into()
            })
        );
        assert_eq!(
            long(CommentOf::Index, "", &"\u{1F600}".repeat(1025)).map(|e| e.subject),
            Some("인덱스의 COMMENT".into())
        );
        assert_eq!(
            long(CommentOf::Column, "", &"a".repeat(1025)).map(|e| e.subject),
            Some("컬럼의 COMMENT".into())
        );
        assert_eq!(
            long(CommentOf::Index, "k", &"a".repeat(1025)).map(|e| e.subject),
            Some("인덱스 `k` 의 COMMENT".into())
        );
        assert_eq!(
            long(CommentOf::Table, "ignored", &"a".repeat(2049)).map(|e| e.subject),
            Some("테이블 COMMENT".into())
        );
    }

    #[test]
    fn long_comment_is_an_apply_failure_with_the_unknown_session_message() {
        let e = assert_comment_length(CommentOf::Table, "", &"a".repeat(2049)).unwrap_err();
        assert!(is_apply_failure(&e));
        assert_eq!(
            e.message,
            format!("테이블 COMMENT 가 2048자를 넘습니다 — {RE_EXPORT}")
        );
        // 다른 오류는 LongComment 가 아니다
        assert_eq!(
            LongComment::from_error(&CoreError::apply_failure("x")),
            None
        );
    }

    #[test]
    fn reason_follows_the_session_sql_mode() {
        let e = LongComment {
            of: CommentOf::Column,
            subject: "컬럼 `c` 의 COMMENT".into(),
        };
        let mut st = empty_state();
        assert_eq!(
            long_comment_reason(&st, &e),
            "컬럼 `c` 의 COMMENT 가 1024자를 넘습니다 (MySQL 1629)"
        );
        st.sql_mode = "ANSI,STRICT_ALL_TABLES".into();
        assert_eq!(
            long_comment_reason(&st, &e),
            "컬럼 `c` 의 COMMENT 가 1024자를 넘습니다 (MySQL 1629)"
        );
        for loose in [
            "",
            "ANSI",
            "XSTRICT_TRANS_TABLES",
            "STRICT_TRANS_TABLESX",
            " STRICT_TRANS_TABLES",
        ] {
            st.sql_mode = loose.into();
            assert_eq!(
                long_comment_reason(&st, &e),
                format!(
                    "컬럼 `c` 의 COMMENT 가 1024자를 넘습니다 — 엄격하지 않은 SQL_MODE 세션에서 MySQL 은 경고만 남기고 1024자로 잘라 저장하는데, 잘린 값은 재현하지 않습니다 — {RE_EXPORT}"
                ),
                "{loose:?}"
            );
        }
        st.sql_mode_unknown = Some("앞 문장".into());
        let index = LongComment {
            of: CommentOf::Index,
            subject: "인덱스의 COMMENT".into(),
        };
        assert_eq!(
            long_comment_reason(&st, &index),
            format!(
                "인덱스의 COMMENT 가 1024자를 넘습니다 — MySQL 은 엄격한 SQL_MODE 면 1688 로 거부하고 아니면 1024자로 잘라 저장하는데, 세션 SQL_MODE 를 알 수 없습니다 — 앞 문장 — {RE_EXPORT}"
            )
        );
        st.sql_mode_unknown = None;
        st.sql_mode = crate::apply::types::DEFAULT_SQL_MODE.into();
        let table = LongComment {
            of: CommentOf::Table,
            subject: "테이블 COMMENT".into(),
        };
        assert_eq!(
            long_comment_reason(&st, &table),
            "테이블 COMMENT 가 2048자를 넘습니다 (MySQL 1628)"
        );
    }
}
