//! apply/options.ts: 테이블 옵션 — 값 정규화와 SHOW CREATE 옵션 순서

use crate::apply::comment_length::{CommentOf, assert_comment_length};
use crate::apply::types::{RE_EXPORT, fail};
use crate::cursor::Cursor;
use crate::error::CoreError;
use crate::js::{number_to_string, to_number};
use crate::lexer::quote_string;
use crate::model::{Table, TableOption};

/// 엔진 이름(소문자) → SHOW CREATE 표기. 판정 13: 표라서 Object.prototype 이름을 키로 착각할 일이 없다
const ENGINES: [(&str, &str); 7] = [
    ("innodb", "InnoDB"),
    ("myisam", "MyISAM"),
    ("memory", "MEMORY"),
    ("heap", "MEMORY"),
    ("csv", "CSV"),
    ("archive", "ARCHIVE"),
    ("blackhole", "BLACKHOLE"),
];
const ROW_FORMATS: [&str; 6] = [
    "DEFAULT",
    "DYNAMIC",
    "FIXED",
    "COMPRESSED",
    "REDUNDANT",
    "COMPACT",
];
/// SHOW CREATE TABLE 의 옵션 순서 (모르는 키는 COLLATE 와 ROW_FORMAT 사이)
const ORDER: [&str; 6] = [
    "ENGINE",
    "DEFAULT CHARSET",
    "COLLATE",
    "ROW_FORMAT",
    "KEY_BLOCK_SIZE",
    "COMMENT",
];

pub fn engine_name(v: &str) -> Result<&'static str, CoreError> {
    let lower = v.to_lowercase();
    match ENGINES.iter().find(|(name, _)| *name == lower) {
        Some((_, shown)) => Ok(shown),
        None => fail(format!("지원하지 않는 엔진입니다: {v}")),
    }
}

/// InnoDB 테이블만 지원한다: 엔진마다 FK·인덱스 규칙이 달라 모델에서 MySQL 과 같게 재현할 수 없다 (예: MyISAM 은 FOREIGN KEY 를 조용히 버린다)
fn innodb_only<T>(detail: &str) -> Result<T, CoreError> {
    fail(format!(
        "InnoDB 테이블만 지원합니다 ({detail}) — {RE_EXPORT}"
    ))
}

/// CREATE·ALTER TABLE 의 ENGINE 값: InnoDB(대소문자 무시)만 받는다. 다른 값은 알려진 엔진이든 모르는 이름이든 1차 지원 범위 밖이다
pub fn innodb_engine_name(v: &str) -> Result<&'static str, CoreError> {
    if v.to_lowercase() == "innodb" {
        engine_name(v)
    } else {
        innodb_only(&format!("ENGINE={v}"))
    }
}

/// InnoDB 가 아닌 엔진의 기존 테이블에는 ALTER TABLE·CREATE INDEX·DROP INDEX 를 할 수 없다 (DROP·RENAME TABLE 은 된다). ENGINE 옵션이 없는 테이블은 InnoDB(MySQL 8 기본)로 본다
pub fn assert_inno_db_table(t: &Table) -> Result<(), CoreError> {
    match t.options.iter().find(|o| o.key == "ENGINE") {
        Some(o) if o.value != "InnoDB" => {
            innodb_only(&format!("테이블 `{}` 의 엔진은 {} 입니다", t.name, o.value))
        }
        _ => Ok(()),
    }
}

pub fn row_format_name(v: &str) -> Result<String, CoreError> {
    let f = v.to_uppercase();
    if ROW_FORMATS.contains(&f.as_str()) {
        Ok(f)
    } else {
        fail(format!("알 수 없는 ROW_FORMAT 입니다: {v}"))
    }
}

/// 옵션을 바꾸거나(value) 지운다(None). 있던 옵션은 그 자리에서 바꾸고, 새 옵션은 SHOW CREATE 순서에 맞는 자리에 넣는다
pub fn set_option(options: &[TableOption], key: &str, value: Option<&str>) -> Vec<TableOption> {
    let Some(value) = value else {
        return options.iter().filter(|o| o.key != key).cloned().collect();
    };
    let new = || TableOption {
        key: key.to_owned(),
        value: value.to_owned(),
    };
    if options.iter().any(|o| o.key == key) {
        return options
            .iter()
            .map(|o| if o.key == key { new() } else { o.clone() })
            .collect();
    }
    // 모르는 키의 자리는 2.5 (COLLATE 와 ROW_FORMAT 사이): 두 배로 세어 정수로 견준다
    let rank = |k: &str| ORDER.iter().position(|o| *o == k).map_or(5, |i| i * 2);
    let at = options
        .iter()
        .position(|o| rank(&o.key) > rank(key))
        .unwrap_or(options.len());
    let mut out = options.to_vec();
    out.insert(at, new());
    out
}

/// 옵션 값: [=] 값 (따옴표 값도 받는다)
pub fn option_value<'a>(c: &mut Cursor<'a>) -> Result<&'a str, CoreError> {
    c.accept_op("=");
    Ok(c.next()?.v.as_str())
}

/// TS `{ key, value }`: value None 은 옵션을 지운다 (COMMENT=''·ROW_FORMAT=DEFAULT·KEY_BLOCK_SIZE=0)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonOption {
    pub key: String,
    pub value: Option<String>,
}

/// COMMENT·ROW_FORMAT·KEY_BLOCK_SIZE 옵션 하나 (ALTER TABLE·CREATE TABLE 공용). 이 셋이 아니면 소비하지 않고 None
pub fn parse_common_option(c: &mut Cursor) -> Result<Option<CommonOption>, CoreError> {
    let option = |key: &str, value: Option<String>| {
        Ok(Some(CommonOption {
            key: key.to_owned(),
            value,
        }))
    };
    if c.accept_word(&["COMMENT"]) {
        c.accept_op("=");
        let v = c.string()?;
        assert_comment_length(CommentOf::Table, "", v)?; // 2048자 (리뷰 11회차 Claude F1)
        return option("COMMENT", (!v.is_empty()).then(|| quote_string(v)));
    }
    if c.accept_word(&["ROW_FORMAT"]) {
        let v = row_format_name(option_value(c)?)?;
        return option("ROW_FORMAT", (v != "DEFAULT").then_some(v));
    }
    if c.accept_word(&["KEY_BLOCK_SIZE"]) {
        let v = option_value(c)?;
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
            return fail(format!("KEY_BLOCK_SIZE 는 숫자여야 합니다: {v}"));
        }
        let n = to_number(v);
        return option("KEY_BLOCK_SIZE", (n != 0.0).then(|| number_to_string(n)));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::comment_length::{CommentOf, LongComment};
    use crate::lexer::tokenize;

    fn option(key: &str, value: &str) -> TableOption {
        TableOption {
            key: key.into(),
            value: value.into(),
        }
    }

    fn base() -> Vec<TableOption> {
        vec![
            option("ENGINE", "InnoDB"),
            option("DEFAULT CHARSET", "utf8mb4"),
            option("COLLATE", "utf8mb4_0900_ai_ci"),
            option("COMMENT", "'주문'"),
        ]
    }

    #[test]
    fn set_option_replaces_in_place_inserts_in_show_create_order_and_removes() {
        let base = base();
        let values = |o: &[TableOption]| o.iter().map(|o| o.value.clone()).collect::<Vec<_>>();
        let keys = |o: &[TableOption]| o.iter().map(|o| o.key.clone()).collect::<Vec<_>>();
        assert_eq!(
            values(&set_option(&base, "COMMENT", Some("'새'"))),
            ["InnoDB", "utf8mb4", "utf8mb4_0900_ai_ci", "'새'"]
        );
        assert_eq!(
            keys(&set_option(&base, "ROW_FORMAT", Some("DYNAMIC"))),
            [
                "ENGINE",
                "DEFAULT CHARSET",
                "COLLATE",
                "ROW_FORMAT",
                "COMMENT"
            ]
        );
        assert_eq!(
            keys(&set_option(&base, "COMMENT", None)),
            ["ENGINE", "DEFAULT CHARSET", "COLLATE"]
        );
        assert_eq!(base.len(), 4); // 입력은 그대로
        // 모르는 키는 COLLATE 와 ROW_FORMAT 사이, 맨 뒤 자리도 된다
        assert_eq!(
            keys(&set_option(&base, "STATS_PERSISTENT", Some("1"))),
            [
                "ENGINE",
                "DEFAULT CHARSET",
                "COLLATE",
                "STATS_PERSISTENT",
                "COMMENT"
            ]
        );
        assert_eq!(
            keys(&set_option(&base[..2], "KEY_BLOCK_SIZE", Some("8"))),
            ["ENGINE", "DEFAULT CHARSET", "KEY_BLOCK_SIZE"]
        );
    }

    #[test]
    fn engine_and_row_format_names_follow_mysql_and_unknown_values_are_refused() {
        assert_eq!(engine_name("innodb").unwrap(), "InnoDB");
        assert_eq!(engine_name("HEAP").unwrap(), "MEMORY");
        assert_eq!(row_format_name("dynamic").unwrap(), "DYNAMIC");
        assert_eq!(engine_name("foo").unwrap_err().kind, "ApplyFailure");
        assert_eq!(row_format_name("weird").unwrap_err().kind, "ApplyFailure");
        // 위험: JS toUpperCase 는 합자 ﬁ 를 FI 로 펼친다
        assert_eq!(row_format_name("ﬁxed").unwrap(), "FIXED");
    }

    /// Object.prototype 에 있는 이름을 엔진으로 착각하면 안 된다
    #[test]
    fn prototype_names_are_unknown_engines() {
        for name in [
            "constructor",
            "toString",
            "__proto__",
            "hasOwnProperty",
            "valueOf",
        ] {
            let e = engine_name(name).unwrap_err();
            assert_eq!(e.kind, "ApplyFailure");
            assert!(e.message.contains("지원하지 않는 엔진입니다"), "{name}");
            assert_eq!(row_format_name(name).unwrap_err().kind, "ApplyFailure");
        }
    }

    #[test]
    fn only_innodb_is_supported() {
        assert_eq!(innodb_engine_name("INNODB").unwrap(), "InnoDB");
        assert_eq!(
            innodb_engine_name("MyISAM").unwrap_err().message,
            format!("InnoDB 테이블만 지원합니다 (ENGINE=MyISAM) — {RE_EXPORT}")
        );
        assert_eq!(
            innodb_engine_name("nope").unwrap_err().message,
            format!("InnoDB 테이블만 지원합니다 (ENGINE=nope) — {RE_EXPORT}")
        );
        let table = |options: Vec<TableOption>| Table {
            kind: crate::model::TableKind::Table,
            name: "t".into(),
            columns: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            checks: Vec::new(),
            options,
            partition: None,
            fidelity: crate::model::Fidelity::Full,
            unknown: None,
            comparable_options: None,
            parse_error: None,
            raw_ddl: None,
        };
        assert!(assert_inno_db_table(&table(Vec::new())).is_ok());
        assert!(assert_inno_db_table(&table(vec![option("ENGINE", "InnoDB")])).is_ok());
        assert_eq!(
            assert_inno_db_table(&table(vec![option("ENGINE", "MyISAM")]))
                .unwrap_err()
                .message,
            format!(
                "InnoDB 테이블만 지원합니다 (테이블 `t` 의 엔진은 MyISAM 입니다) — {RE_EXPORT}"
            )
        );
    }

    fn common(src: &str) -> Result<(Option<CommonOption>, usize), CoreError> {
        let toks = tokenize(src)?;
        let mut c = Cursor::new(&toks, src);
        let option = parse_common_option(&mut c)?;
        Ok((option, c.i))
    }

    fn common_value(src: &str) -> (String, Option<String>) {
        let (option, _) = common(src).unwrap();
        let option = option.unwrap();
        (option.key, option.value)
    }

    #[test]
    fn common_options_are_normalized_and_removed() {
        assert_eq!(
            common_value("COMMENT = 'it''s'"),
            ("COMMENT".into(), Some("'it''s'".into()))
        );
        assert_eq!(common_value("COMMENT ''"), ("COMMENT".into(), None));
        assert_eq!(
            common_value("ROW_FORMAT=compact"),
            ("ROW_FORMAT".into(), Some("COMPACT".into()))
        );
        assert_eq!(
            common_value("ROW_FORMAT DEFAULT"),
            ("ROW_FORMAT".into(), None)
        );
        assert_eq!(
            common_value("KEY_BLOCK_SIZE=08"),
            ("KEY_BLOCK_SIZE".into(), Some("8".into()))
        );
        assert_eq!(
            common_value("KEY_BLOCK_SIZE = 0"),
            ("KEY_BLOCK_SIZE".into(), None)
        );
        // 위험(String(Number)): 큰 수는 JS 표기 그대로 남는다
        assert_eq!(
            common_value("KEY_BLOCK_SIZE=123456789012345678901234567890"),
            (
                "KEY_BLOCK_SIZE".into(),
                Some("1.2345678901234568e+29".into())
            )
        );
        // 세 옵션이 아니면 소비하지 않는다
        assert_eq!(common("ENGINE=InnoDB").unwrap(), (None, 0));
    }

    #[test]
    fn key_block_size_needs_ascii_digits_and_comment_is_bounded() {
        // 위험: JS \d 는 ASCII 숫자뿐이라 전각 숫자는 숫자가 아니다
        let e = common("KEY_BLOCK_SIZE='１６'").unwrap_err();
        assert_eq!(e.message, "KEY_BLOCK_SIZE 는 숫자여야 합니다: １６");
        let e = common("KEY_BLOCK_SIZE=abc").unwrap_err();
        assert_eq!(
            (e.kind, e.message.as_str()),
            ("ApplyFailure", "KEY_BLOCK_SIZE 는 숫자여야 합니다: abc")
        );
        let long = format!("COMMENT '{}'", "가".repeat(2049));
        let e = common(&long).unwrap_err();
        assert_eq!(
            LongComment::from_error(&e),
            Some(LongComment {
                of: CommentOf::Table,
                subject: "테이블 COMMENT".into()
            })
        );
        assert!(common(&format!("COMMENT '{}'", "가".repeat(2048))).is_ok());
    }
}
