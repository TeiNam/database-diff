//! suggest.ts: 업로드 파일의 형식과 Database/Schema 이름을 추정한다. 사용자가 확정하기 전 제안값이다
use std::sync::LazyLock;

use regex_lite::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{read_arg, to_json};
use crate::dialect::{Dialect, DumpKind, sniff_dump};
use crate::error::CoreError;
use crate::js::{DOT_CLASS, SPACE_CLASS, js_trim, js_trim_end, regex};

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "suggestTarget" => Some(suggest_target_call(name, args)),
        _ => None,
    }
}

fn suggest_target_call(name: &str, args: &[Value]) -> Result<Value, CoreError> {
    let arg = |i: usize| read_arg::<String>(name, args.get(i).unwrap_or(&Value::Null));
    to_json(name, &suggest_target(&arg(0)?, &arg(1)?))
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
    /// PostgreSQL 정의서일 때만 싣는다 (MySQL 응답에는 키가 없다)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialect: Option<Dialect>,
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
    let is_pg = sniff_dump(filename, text) != DumpKind::Mysql;
    let format = if ext.eq_ignore_ascii_case("sql") {
        SourceFormat::Sql
    } else {
        SourceFormat::Md
    };
    let from_text = match format {
        SourceFormat::Sql => sql_header(text),
        SourceFormat::Md => md_title(text),
    };
    TargetSuggestion {
        format: Some(format),
        database_name: with_endpoint.as_ref().map(|c| {
            if is_pg {
                pg_database_of(group(c, 2))
            } else {
                database_of(group(c, 2))
            }
        }),
        // TS `fromText || match[1]`
        schema_name: Some(
            from_text
                .filter(|t| !t.is_empty())
                .unwrap_or(name)
                .to_owned(),
        ),
        dialect: is_pg.then_some(Dialect::Postgresql),
    }
}

/// PG: `{endpoint}[_{port}]@{database}` → `{endpoint}[:{port}]/{database}`. `@` 가 없으면(--source-label) 괄호 안 값 그대로
fn pg_database_of(label: &str) -> String {
    label.split_once('@').map_or_else(
        || label.to_owned(),
        |(endpoint, db)| format!("{}/{db}", database_of(endpoint)),
    )
}

/// TS `SQL_HEADER.exec(text)?.[1]`. regex-lite 는 리터럴로 건너뛰지 못해 처음부터 찾으면 머리말 없는 큰 업로드를 끝까지 훑는다 (20 MB 에 0.8–1.4 s, 최종 리뷰 M-3).
/// 맞을 수 있는 첫 자리부터 찾으므로 결과는 같다.
/// shortcut: 머리말이 되지 못하는 '/* Database' 가 앞에 있으면 거기서부터 끝까지 정규식으로 훑는다, 그런 업로드가 흔하면 후보 자리마다 맞춰 본다
fn sql_header(text: &str) -> Option<&str> {
    let start = sql_header_start(text)?;
    SQL_HEADER.captures_at(text, start).map(|c| group(&c, 1))
}

/// SQL_HEADER 가 맞을 수 있는 첫 자리. 맞는 곳은 모두 '/*' + JS 공백 + 글자 그대로 'Database' 로 시작한다 (TS 원본에도 i 플래그가 없다) —
/// 그 시작은 'Database' 마다 하나뿐이므로, 앞이 JS 공백과 '/*' 인 첫 'Database' 의 '/*' 보다 앞에서는 맞지 않는다
fn sql_header_start(text: &str) -> Option<usize> {
    text.match_indices("Database")
        .find_map(|(at, _)| js_trim_end(&text[..at]).strip_suffix("/*").map(str::len))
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
            dialect: None,
        }
    }

    const PG_HEAD: &str = "/* Database : sales */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nSET check_function_bodies = false;\n";

    fn pg(schema: &str, database: &str) -> TargetSuggestion {
        TargetSuggestion {
            dialect: Some(Dialect::Postgresql),
            ..suggestion(SourceFormat::Sql, schema, Some(database))
        }
    }

    #[test]
    fn suggests_postgresql_names() {
        let sales = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/pg/td-export-0.1.59/pg18/v2/sales(127.0.0.1_55418@shop).sql"
        ))
        .unwrap();
        let cases = [
            (
                "sales(127.0.0.1_55418@shop).sql",
                sales.as_str(),
                "sales",
                "127.0.0.1:55418/shop",
            ),
            ("public(db.local@app).sql", PG_HEAD, "sales", "db.local/app"),
            ("public(prod-main).sql", PG_HEAD, "sales", "prod-main"),
        ];
        for (filename, text, schema, database) in cases {
            assert_eq!(
                suggest_target(filename, text),
                pg(schema, database),
                "{filename}"
            );
        }
        let json = serde_json::to_string(&suggest_target("a(h@d).sql", PG_HEAD)).unwrap();
        assert!(json.contains(r#""dialect":"postgresql""#), "{json}");
    }

    /// 최종 리뷰 A-I1: 라벨에 `@` 가 든 MySQL Markdown 은 MySQL 제안 규칙 그대로이고 응답에 `dialect` 키가 없다
    #[test]
    fn mysql_markdown_with_at_label_stays_mysql() {
        let md = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/core/test/fixtures/td-export-0152/shop.md"
        ))
        .unwrap();
        let got = suggest_target("app(ops@prod).md", &md);
        assert_eq!(got.dialect, None);
        assert_eq!(got.database_name.as_deref(), Some("ops@prod"));
        let json = serde_json::to_value(&got).unwrap();
        assert!(json.get("dialect").is_none(), "{json}");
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

    /// 처음부터 끝까지 훑는 원래 찾기 (TS `SQL_HEADER.exec(text)?.[1]`)
    fn full_scan(text: &str) -> Option<&str> {
        SQL_HEADER.captures(text).map(|c| group(&c, 1))
    }

    /// 최종 리뷰 M-3: 머리말 없는 큰 업로드는 머리말 정규식을 돌리지 않는다 — 앞이 '/*' 와 JS 공백인 'Database' 가 없다.
    /// mysqldump 머리말의 'Database:' 와 대문자 DATABASE 는 머리말이 될 수 없다
    #[test]
    fn headerless_big_upload_skips_the_header_regex() {
        let dump = "CREATE TABLE `t` (\n  `id` int NOT NULL\n) ENGINE=InnoDB;\n\n".repeat(20_000);
        let mysqldump = format!(
            "-- Host: localhost    Database: shop\n-- Current Database: `shop`\nCREATE DATABASE /*!32312 IF NOT EXISTS*/ `shop`;\n{dump}"
        );
        for text in [&dump, &mysqldump] {
            assert_eq!(sql_header_start(text), None);
            assert_eq!(full_scan(text), None);
            let expected = suggestion(SourceFormat::Sql, "dump", None);
            assert_eq!(suggest_target("dump.sql", text), expected);
        }
    }

    /// 머리말이 있으면 그 '/*' 부터 찾고, 결과는 처음부터 훑을 때와 같다: 앞의 'Database' 가 머리말이 아니거나, 첫 '/* Database' 가 맞지 않거나,
    /// 소문자 'database' (TS 원본에도 i 플래그가 없다) 여도
    #[test]
    fn header_search_from_the_first_possible_header_matches_a_full_scan() {
        let dump = "CREATE TABLE `t` (`id` int);\n".repeat(1000);
        let cases = [
            (
                format!("/* Database : shop */\n{dump}"),
                Some(0),
                Some("shop"),
            ),
            (
                format!(
                    "-- Host: h    Database: x\n/* database : low */\n//*\u{A0}\nDatabase\u{2028}:\u{3000}real\u{FEFF}*/\n{dump}"
                ),
                Some(48),
                Some("real"),
            ),
            (
                "/* Database */ /* Database : two */".into(),
                Some(0),
                Some("two"),
            ),
            (
                "x /* Database : a\nb */ /* Database : c */".into(),
                Some(2),
                Some("c"),
            ),
            (
                "/* Database : Database */".into(),
                Some(0),
                Some("Database"),
            ),
            ("/**Database : x */ Database".into(), None, None),
            ("/* database : x */".into(), None, None),
        ];
        for (text, start, header) in &cases {
            assert_eq!(sql_header_start(text), *start, "{text:?}");
            assert_eq!(full_scan(text), *header, "{text:?}");
            let expected = suggestion(SourceFormat::Sql, header.unwrap_or("f"), None);
            assert_eq!(suggest_target("f.sql", text), expected, "{text:?}");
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
