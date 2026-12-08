//! suggest.ts: 업로드 파일의 형식과 Database/Schema 이름을 추정한다. 사용자가 확정하기 전 제안값이다
use std::sync::LazyLock;

use regex_lite::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::read_arg;
use crate::error::CoreError;
use crate::js::{DOT_CLASS, SPACE_CLASS, js_trim};

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "suggestTarget" => Some(suggest_target_call(name, args)),
        _ => None,
    }
}

fn suggest_target_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let arg = |i: usize| read_arg::<String>(name, args.get(i).unwrap_or(&Value::Null));
    serde_json::to_value(suggest_target(&arg(0)?, &arg(1)?))
        .map_err(|e| CoreError::error(format!("core 결과를 JSON 으로 쓸 수 없습니다: {name}: {e}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceFormat {
    Sql,
    Md,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetSuggestion {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<SourceFormat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_name: Option<String>,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("상수 정규식")
}

/// td-export: {schema}({endpoint}).sql|md
static WITH_ENDPOINT: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)^({DOT_CLASS}+)\(({DOT_CLASS}+)\)\.(sql|md)$"
    ))
});
static PLAIN: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i)^({DOT_CLASS}+)\.(sql|md)$")));
/// td-export 0.1.20+: 기본 포트가 아니면 endpoint 뒤에 _{port}를 붙인다 (':'는 파일명에 못 써서 '_').
/// 100 미만은 실제 DB 포트가 아니므로 'db_2' 같은 호스트명 꼬리로 본다
static ENDPOINT_PORT: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^({DOT_CLASS}+)_([1-9]\d{{2,4}})$")));
const MAX_PORT: u32 = 65535;
static SQL_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"/\*{s}*Database{s}*:{s}*({DOT_CLASS}+?){s}*\*/"))
});

/// 묶음 i 의 글자 (모든 묶음이 필수라 맞으면 늘 있다)
fn group<'h>(c: &Captures<'h>, i: usize) -> &'h str {
    c.get(i).map_or("", |m| m.as_str())
}

pub fn suggest_target(filename: &str, text: &str) -> TargetSuggestion {
    let base = filename.rsplit(['\\', '/']).next().unwrap_or(filename);
    let with_endpoint = WITH_ENDPOINT.captures(base);
    // 마지막 묶음이 확장자다
    let matched = with_endpoint
        .as_ref()
        .map(|c| (group(c, 1), group(c, 3)))
        .or_else(|| PLAIN.captures(base).map(|c| (group(&c, 1), group(&c, 2))));
    let Some((name, ext)) = matched else {
        return TargetSuggestion::default();
    };
    let format = if ext.eq_ignore_ascii_case("sql") {
        SourceFormat::Sql
    } else {
        SourceFormat::Md
    };
    let from_text = match format {
        SourceFormat::Sql => SQL_HEADER.captures(text).map(|c| group(&c, 1)),
        SourceFormat::Md => md_title(text),
    };
    TargetSuggestion {
        format: Some(format),
        database_name: with_endpoint.as_ref().map(|c| database_of(group(c, 2))),
        // TS `fromText || match[1]`
        schema_name: Some(
            from_text
                .filter(|t| !t.is_empty())
                .unwrap_or(name)
                .to_owned(),
        ),
    }
}

/// Database는 물리 엔진 인스턴스 하나다 → host와 port로 식별해 'host:port'로 제안한다
fn database_of(endpoint: &str) -> String {
    ENDPOINT_PORT
        .captures(endpoint)
        .filter(|c| {
            group(c, 2)
                .parse::<u32>()
                .is_ok_and(|port| port <= MAX_PORT)
        })
        .map_or_else(
            || endpoint.to_owned(),
            |c| format!("{}:{}", group(&c, 1), group(&c, 2)),
        )
}

/// 첫 줄(`split(/\r?\n/, 1)`)을 trim 한 값. 줄 끝 '\r' 은 trim 이 지우므로 '\n' 으로만 자른다
fn md_title(text: &str) -> Option<&str> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let first = js_trim(text.split('\n').next().unwrap_or_default());
    (!first.is_empty()).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::call;

    fn suggestion(
        format: SourceFormat,
        schema_name: &str,
        database_name: Option<&str>,
    ) -> TargetSuggestion {
        TargetSuggestion {
            format: Some(format),
            database_name: database_name.map(String::from),
            schema_name: Some(schema_name.into()),
        }
    }

    /// 조사 §5.2: `.` 은 줄 끝 4자를 빼고, `/i` 는 ASCII 만 접고(ſql 은 sql 이 아니다), `\s`·`trim` 은 JS 공백이다 (U+0085 는 글자)
    #[test]
    fn follows_js_regex_and_trim_semantics() {
        use SourceFormat::{Md, Sql};
        let cases = [
            ("a\u{2028}b.sql", "", TargetSuggestion::default()),
            ("x.SQL", "", suggestion(Sql, "x", None)),
            ("x.ſql", "", TargetSuggestion::default()),
            ("db1(shop).sql", "", suggestion(Sql, "db1", Some("shop"))),
            (
                "f.md",
                "\u{85}shop\u{85}\n",
                suggestion(Md, "\u{85}shop\u{85}", None),
            ),
            (
                "f.md",
                "\u{3000}shop\u{3000}\r\nx",
                suggestion(Md, "shop", None),
            ),
            (
                "f.sql",
                "/*\u{A0}Database\u{A0}:\u{A0}shop\u{A0}*/",
                suggestion(Sql, "shop", None),
            ),
            (
                "f.sql",
                "/* Database :\u{85}shop */",
                suggestion(Sql, "\u{85}shop", None),
            ),
            ("s(h_65535).sql", "", suggestion(Sql, "s", Some("h:65535"))),
            ("s(h_65536).sql", "", suggestion(Sql, "s", Some("h_65536"))),
            ("f.sql", "/* Database :  */", suggestion(Sql, " ", None)),
            (
                "a\\b/c(d)(e).SQL",
                "x\n/* Database : x\n*/",
                suggestion(Sql, "x", Some("e")),
            ),
            ("f.md", "a\r\r\nb", suggestion(Md, "a", None)),
            ("f.md", "", suggestion(Md, "f", None)),
            ("f.sql", "/* Database : a\nb */", suggestion(Sql, "f", None)),
        ];
        for (filename, text, expected) in cases {
            assert_eq!(
                suggest_target(filename, text),
                expected,
                "{filename:?} {text:?}"
            );
        }
    }

    #[test]
    fn dispatches_suggest_target() {
        assert_eq!(
            call("suggestTarget", r#"["db1(h_3306).md","\uFEFFshop \n"]"#),
            r#"{"ok":{"format":"md","databaseName":"h:3306","schemaName":"shop"}}"#
        );
        assert_eq!(call("suggestTarget", r#"["x.txt",""]"#), r#"{"ok":{}}"#);
    }
}
