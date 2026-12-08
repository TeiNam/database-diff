//! print.ts: 모델 → MySQL SHOW CREATE 형식 DDL (세미콜론 없음)
use std::sync::LazyLock;

use regex_lite::Regex;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::read_arg;
use crate::error::CoreError;
use crate::js::{StoredNum, number_to_string, regex};
use crate::lexer::{quote_ident as q, quote_string};
use crate::model::{
    Check, Column, ForeignKey, Index, IndexKind, IndexPart, Routine, RoutineKind, Table, View,
    literal,
};
use crate::normalize::{normalize_ddl, routine_lex_mode};
use crate::routine_defaults::is_default_characteristic;

static TIMESTAMP_TYPE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^timestamp\b"));

/// `printTable` 의 opts `{ foreignKeys?: boolean }`
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableOptions {
    foreign_keys: Option<bool>,
}

/// `printView` 의 opts `{ orReplace?: boolean }`
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewOptions {
    or_replace: Option<bool>,
}

/// `printRoutine` 의 opts `{ executable?: boolean }`
#[derive(Debug, Default, Deserialize)]
struct RoutineOptions {
    executable: Option<bool>,
}

pub fn dispatch(name: &str, args: &[Value]) -> Option<Result<Value, CoreError>> {
    match name {
        "printTable" => Some(print_call(name, args, |t: &Table, o: &TableOptions| {
            print_table(t, o.foreign_keys != Some(false))
        })),
        "printView" => Some(print_call(name, args, |v: &View, o: &ViewOptions| {
            print_view(v, o.or_replace == Some(true))
        })),
        "printRoutine" => Some(print_call(name, args, |r: &Routine, o: &RoutineOptions| {
            print_routine(r, o.executable == Some(true))
        })),
        _ => None,
    }
}

/// 객체와 선택 인자 opts 를 읽어 출력한다. opts 는 없거나 null 이면 TS 기본값 {}
fn print_call<T: DeserializeOwned, O: DeserializeOwned + Default>(
    name: &str,
    args: &[Value],
    print: impl Fn(&T, &O) -> String,
) -> Result<Value, CoreError> {
    let object: T = read_arg(name, args.first().unwrap_or(&Value::Null))?;
    let opts: Option<O> = read_arg(name, args.get(1).unwrap_or(&Value::Null))?;
    Ok(Value::String(print(&object, &opts.unwrap_or_default())))
}

const fn key_prefix(kind: IndexKind) -> &'static str {
    match kind {
        IndexKind::Primary => "PRIMARY KEY",
        IndexKind::Unique => "UNIQUE KEY",
        IndexKind::Index => "KEY",
        IndexKind::Fulltext => "FULLTEXT KEY",
        IndexKind::Spatial => "SPATIAL KEY",
    }
}

/// JS 참인 문자열 (없음·빈 문자열은 거짓)
fn truthy(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// 판정 4: TS 템플릿 `${x}` 의 `number | null` 표기. 없으면 None
pub(crate) fn stored_text(n: StoredNum) -> Option<String> {
    match n {
        StoredNum::Absent => None,
        StoredNum::Null => Some("null".into()),
        StoredNum::Num(x) => Some(number_to_string(x)),
    }
}

/// 있는 조각을 공백 하나로 잇는다 (TS 의 `s += ' …'` 이어 붙이기)
fn join_present<const N: usize>(parts: [Option<String>; N]) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// 파싱 실패 객체는 정규화한 원문을 그대로 낸다 (parseError·rawDdl 이 둘 다 참일 때)
fn unparsed<'a>(parse_error: &Option<String>, raw_ddl: &'a Option<String>) -> Option<&'a str> {
    truthy(parse_error)?;
    truthy(raw_ddl)
}

/// SHOW CREATE 속성 순서 (8.4 실측): 타입, 문자셋, 콜레이션, GENERATED, NULL, SRID, STORAGE, COLUMN_FORMAT, DEFAULT, ON UPDATE,
/// AUTO_INCREMENT, INVISIBLE, COMMENT. ALTER 용(versioned=false)은 버전 주석을 쓰지 않는다
pub fn print_column(c: &Column, versioned: bool) -> String {
    let in_version = |version: &str, text: String| {
        if versioned {
            format!("/*!{version} {text} */")
        } else {
            text
        }
    };
    let null = if !c.nullable {
        Some("NOT NULL")
    } else {
        TIMESTAMP_TYPE.is_match(&c.r#type).then_some("NULL")
    };
    let generated = c.generated.as_ref().map(|g| {
        let kind = if g.stored { "STORED" } else { "VIRTUAL" };
        format!("GENERATED ALWAYS AS ({}) {kind}", g.expr)
    });
    join_present([
        Some(format!("{} {}", q(&c.name), c.r#type)),
        truthy(&c.charset).map(|v| format!("CHARACTER SET {v}")),
        truthy(&c.collation).map(|v| format!("COLLATE {v}")),
        generated,
        null.map(str::to_owned),
        stored_text(c.srid).map(|v| in_version("80003", format!("SRID {v}"))),
        c.storage
            .map(|v| in_version("50606", format!("STORAGE {}", literal(&v)))),
        c.column_format
            .map(|v| in_version("50606", format!("COLUMN_FORMAT {}", literal(&v)))),
        c.default.as_ref().map(|v| format!("DEFAULT {v}")),
        truthy(&c.on_update).map(|v| format!("ON UPDATE {v}")),
        c.auto_increment.then(|| "AUTO_INCREMENT".to_owned()),
        c.invisible.then(|| in_version("80023", "INVISIBLE".into())),
        c.comment
            .as_ref()
            .map(|v| format!("COMMENT {}", quote_string(v))),
    ])
}

/// 키 파트 목록. length 는 참(0·NaN 이 아닌 수)일 때만 쓴다
pub fn print_index_parts(parts: &[IndexPart]) -> String {
    let item = |p: &IndexPart| {
        let base = match &p.expr {
            Some(expr) => format!("({expr})"),
            None => {
                let length = p.length.filter(|n| *n != 0.0 && !n.is_nan());
                let length = length.map_or(String::new(), |n| format!("({})", number_to_string(n)));
                format!("{}{length}", q(p.column.as_deref().unwrap_or_default()))
            }
        };
        let desc = if p.desc { " DESC" } else { "" };
        format!("{base}{desc}")
    };
    let items: Vec<String> = parts.iter().map(item).collect();
    format!("({})", items.join(","))
}

pub fn print_index(i: &Index) -> String {
    let name = if i.kind == IndexKind::Primary {
        String::new()
    } else {
        format!(" {}", q(&i.name))
    };
    let head = format!(
        "{}{name} {}",
        key_prefix(i.kind),
        print_index_parts(&i.parts)
    );
    join_present([
        Some(head),
        truthy(&i.using).map(|v| format!("USING {v}")),
        stored_text(i.key_block_size).map(|v| format!("KEY_BLOCK_SIZE={v}")),
        truthy(&i.parser).map(|v| format!("/*!50100 WITH PARSER {} */", q(v))),
        i.comment
            .as_ref()
            .map(|v| format!("COMMENT {}", quote_string(v))),
        i.invisible.then(|| "/*!80000 INVISIBLE */".to_owned()),
    ])
}

pub fn print_foreign_key(f: &ForeignKey) -> String {
    let list = |names: &[String]| names.iter().map(|n| q(n)).collect::<Vec<_>>().join(", ");
    let schema = truthy(&f.ref_schema).map_or(String::new(), |s| format!("{}.", q(s)));
    let (name, table) = (q(&f.name), q(&f.ref_table));
    let (columns, refs) = (list(&f.columns), list(&f.ref_columns));
    join_present([
        Some(format!(
            "CONSTRAINT {name} FOREIGN KEY ({columns}) REFERENCES {schema}{table} ({refs})"
        )),
        truthy(&f.on_delete).map(|v| format!("ON DELETE {v}")),
        truthy(&f.on_update).map(|v| format!("ON UPDATE {v}")),
    ])
}

pub fn print_check(c: &Check, versioned: bool) -> String {
    let enforced = match (c.enforced, versioned) {
        (true, _) => "",
        (false, true) => " /*!80016 NOT ENFORCED */",
        (false, false) => " NOT ENFORCED",
    };
    format!("CONSTRAINT {} CHECK ({}){enforced}", q(&c.name), c.expr)
}

/// include_fks=false 는 TS `opts.foreignKeys === false`
pub fn print_table(t: &Table, include_fks: bool) -> String {
    if let Some(raw) = unparsed(&t.parse_error, &t.raw_ddl) {
        return normalize_ddl(raw);
    }
    let fks = if include_fks {
        t.foreign_keys.as_slice()
    } else {
        &[]
    };
    let items: Vec<String> = (t.columns.iter().map(|c| print_column(c, true)))
        .chain(t.indexes.iter().map(print_index))
        .chain(fks.iter().map(print_foreign_key))
        .chain(t.checks.iter().map(|c| print_check(c, true)))
        .map(|item| format!("  {item}"))
        .collect();
    let mut s = format!("CREATE TABLE {} (\n{}\n)", q(&t.name), items.join(",\n"));
    if !t.options.is_empty() {
        let options: Vec<String> = t
            .options
            .iter()
            .map(|o| format!("{}={}", o.key, o.value))
            .collect();
        s = format!("{s} {}", options.join(" "));
    }
    match &t.partition {
        Some(p) => format!("{s}\n/*!{} {} */", p.version, p.clause),
        None => s,
    }
}

pub fn print_view(v: &View, or_replace: bool) -> String {
    if let Some(raw) = unparsed(&v.parse_error, &v.raw_ddl) {
        return normalize_ddl(raw);
    }
    let create = if or_replace {
        "CREATE OR REPLACE"
    } else {
        "CREATE"
    };
    join_present([
        Some(create.to_owned()),
        truthy(&v.algorithm).map(|a| format!("ALGORITHM={a}")),
        truthy(&v.security).map(|s| format!("SQL SECURITY {s}")),
        Some(format!("VIEW {}", q(&v.name))),
        truthy(&v.column_list).map(|c| format!("({c})")),
        Some(format!("AS {}", v.body)),
        truthy(&v.check_option).map(|c| format!("WITH {c} CHECK OPTION")),
    ])
}

/// routine-defaults 는 특성을 JSON 값으로 판정한다 (TS `ch[name]`)
fn shown(name: &str, value: impl Into<Value>) -> bool {
    !is_default_characteristic(name, &value.into())
}

/// SHOW CREATE FUNCTION/PROCEDURE 형식 (DEFINER 없이). 특성 순서는 MySQL sp.cc 와 같고 기본값 특성은 찍지 않는다 (routine-defaults).
/// executable: 루틴의 SQL_MODE 로 실행할 생성 문장. NO_BACKSLASH_ESCAPES 면 COMMENT 의 백슬래시를 이스케이프하지 않고 ' 만 두 배로 쓴다
/// (SHOW CREATE 처럼 'C:\\new' 로 쓰면 그 모드에서는 백슬래시 두 개로 저장된다)
pub fn print_routine(r: &Routine, executable: bool) -> String {
    if let Some(raw) = unparsed(&r.parse_error, &r.raw_ddl) {
        return normalize_ddl(raw);
    }
    let ch = &r.characteristics;
    let kind = match r.kind {
        RoutineKind::Function => "FUNCTION",
        RoutineKind::Procedure => "PROCEDURE",
    };
    let returns = match (&r.kind, &r.returns) {
        (RoutineKind::Function, Some(returns)) => format!(" RETURNS {returns}"),
        _ => String::new(),
    };
    let mut lines = vec![format!(
        "CREATE {kind} {}({}){returns}",
        q(&r.name),
        r.params
    )];
    if let Some(access) = ch.data_access.map(|v| literal(&v))
        && shown("dataAccess", access.as_str())
    {
        lines.push(format!("    {access}"));
    }
    if shown("deterministic", ch.deterministic) {
        lines.push("    DETERMINISTIC".into());
    }
    if let Some(security) = ch.security.map(|v| literal(&v))
        && shown("security", security.as_str())
    {
        lines.push(format!("    SQL SECURITY {security}"));
    }
    if let Some(comment) = &ch.comment
        && shown("comment", comment.as_str())
    {
        let raw = executable && routine_lex_mode(r.sql_mode.as_deref()).no_backslash_escapes;
        lines.push(format!(
            "    COMMENT {}",
            quote_routine_comment(comment, raw)
        ));
    }
    lines.push(r.body.clone());
    lines.join("\n")
}

fn quote_routine_comment(value: &str, no_backslash_escapes: bool) -> String {
    if no_backslash_escapes {
        format!("'{}'", value.replace('\'', "''"))
    } else {
        quote_string(value)
    }
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;

    use super::*;
    use crate::api::call;
    use crate::js::StoredNum;

    fn read<T: DeserializeOwned>(json: &str) -> T {
        serde_json::from_str(json).unwrap()
    }

    /// TS: printColumn › 'ALTER용(versioned=false)은 버전 주석을 쓰지 않는다'
    #[test]
    fn unversioned_column_has_no_version_comments() {
        let col: Column = read(
            r#"{"name":"a","type":"int","nullable":false,"invisible":true,"autoIncrement":false}"#,
        );
        assert_eq!(
            print_column(&col, true),
            "`a` int NOT NULL /*!80023 INVISIBLE */"
        );
        assert_eq!(print_column(&col, false), "`a` int NOT NULL INVISIBLE");
    }

    /// TS: printColumn › 'SHOW CREATE 순서: … SRID, STORAGE, COLUMN_FORMAT, DEFAULT, ON UPDATE, AUTO_INCREMENT, INVISIBLE, COMMENT (9회차 8·9)'
    #[test]
    fn column_attributes_follow_show_create_order() {
        let col: Column = read(
            r#"{"name":"a","type":"int","nullable":true,"invisible":true,"autoIncrement":false,"default":"NULL","comment":"c","storage":"DISK","columnFormat":"FIXED"}"#,
        );
        assert_eq!(
            print_column(&col, true),
            "`a` int /*!50606 STORAGE DISK */ /*!50606 COLUMN_FORMAT FIXED */ DEFAULT NULL /*!80023 INVISIBLE */ COMMENT 'c'"
        );
        assert_eq!(
            print_column(&col, false),
            "`a` int STORAGE DISK COLUMN_FORMAT FIXED DEFAULT NULL INVISIBLE COMMENT 'c'"
        );
    }

    /// TS: printColumn › 'nullable timestamp는 NULL을 명시한다'
    #[test]
    fn nullable_timestamp_prints_null() {
        let col: Column = read(
            r#"{"name":"t","type":"timestamp","nullable":true,"invisible":false,"autoIncrement":false,"default":"NULL"}"#,
        );
        assert_eq!(print_column(&col, true), "`t` timestamp NULL DEFAULT NULL");
    }

    /// 조사 §2.3 참·거짓 판정 — 빈 문자열은 없음(charset·collation·onUpdate)이지만 `!== undefined` 인 default·comment 는 찍는다.
    /// 판정 4 — srid 는 없음·null·수를 가른다 (null 은 'null', NaN 은 'NaN'). `/^timestamp\b/i` 는 ASCII (값은 TS 탐침)
    #[test]
    fn column_truthiness_and_stored_numbers() {
        let cases = [
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"charset":"","collation":"","onUpdate":"","default":"","comment":""}"#,
                "`a` int DEFAULT  COMMENT ''",
                "`a` int DEFAULT  COMMENT ''",
            ),
            (
                r#"{"name":"a","type":"point","nullable":true,"invisible":false,"autoIncrement":false,"srid":null}"#,
                "`a` point /*!80003 SRID null */",
                "`a` point SRID null",
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"generated":{"expr":"","stored":false}}"#,
                "`a` int GENERATED ALWAYS AS () VIRTUAL",
                "`a` int GENERATED ALWAYS AS () VIRTUAL",
            ),
            (
                r#"{"name":"a","type":"int","nullable":false,"invisible":true,"autoIncrement":true,"generated":{"expr":"a+1","stored":true},"charset":"utf8mb4","collation":"utf8mb4_bin","storage":"MEMORY","columnFormat":"DYNAMIC","default":"'x'","onUpdate":"CURRENT_TIMESTAMP","comment":"it's\n\\"}"#,
                "`a` int CHARACTER SET utf8mb4 COLLATE utf8mb4_bin GENERATED ALWAYS AS (a+1) STORED NOT NULL /*!50606 STORAGE MEMORY */ /*!50606 COLUMN_FORMAT DYNAMIC */ DEFAULT 'x' ON UPDATE CURRENT_TIMESTAMP AUTO_INCREMENT /*!80023 INVISIBLE */ COMMENT 'it''s\\n\\\\'",
                "`a` int CHARACTER SET utf8mb4 COLLATE utf8mb4_bin GENERATED ALWAYS AS (a+1) STORED NOT NULL STORAGE MEMORY COLUMN_FORMAT DYNAMIC DEFAULT 'x' ON UPDATE CURRENT_TIMESTAMP AUTO_INCREMENT INVISIBLE COMMENT 'it''s\\n\\\\'",
            ),
            (
                r#"{"name":"a","type":"TIMESTAMP(6)","nullable":true,"invisible":false,"autoIncrement":false}"#,
                "`a` TIMESTAMP(6) NULL",
                "`a` TIMESTAMP(6) NULL",
            ),
            (
                r#"{"name":"a","type":"timestamps","nullable":true,"invisible":false,"autoIncrement":false}"#,
                "`a` timestamps",
                "`a` timestamps",
            ),
            (
                r#"{"name":"a","type":"timestamp é","nullable":true,"invisible":false,"autoIncrement":false}"#,
                "`a` timestamp é NULL",
                "`a` timestamp é NULL",
            ),
            (
                r#"{"name":"a","type":"datetime","nullable":true,"invisible":false,"autoIncrement":false}"#,
                "`a` datetime",
                "`a` datetime",
            ),
            (
                r#"{"name":"a","type":"timestamp","nullable":false,"invisible":false,"autoIncrement":false}"#,
                "`a` timestamp NOT NULL",
                "`a` timestamp NOT NULL",
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"srid":4326}"#,
                "`a` int /*!80003 SRID 4326 */",
                "`a` int SRID 4326",
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"srid":0}"#,
                "`a` int /*!80003 SRID 0 */",
                "`a` int SRID 0",
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"srid":1e+21}"#,
                "`a` int /*!80003 SRID 1e+21 */",
                "`a` int SRID 1e+21",
            ),
        ];
        for (json, versioned, plain) in cases {
            let col: Column = read(json);
            assert_eq!(print_column(&col, true), versioned, "{json}");
            assert_eq!(print_column(&col, false), plain, "{json}");
        }
        let nan: Column = read(
            r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false}"#,
        );
        let nan = Column {
            srid: StoredNum::Num(f64::NAN),
            ..nan
        };
        assert_eq!(print_column(&nan, true), "`a` int /*!80003 SRID NaN */");
    }

    /// 조사 §5.2 `KEY_PREFIX[kind]`, 판정 4 keyBlockSize, 키 파트의 length 는 참일 때만(0 은 없음) (값은 TS 탐침)
    #[test]
    fn index_key_prefix_and_truthiness() {
        let cases = [
            (
                r#"{"name":"PRIMARY","kind":"PRIMARY","parts":[{"column":"a","desc":false}],"invisible":false}"#,
                "PRIMARY KEY (`a`)",
            ),
            (
                r#"{"name":"k","kind":"UNIQUE","parts":[{"column":"a","desc":false}],"invisible":false}"#,
                "UNIQUE KEY `k` (`a`)",
            ),
            (
                r#"{"name":"k","kind":"INDEX","parts":[{"column":"a","desc":false}],"invisible":false}"#,
                "KEY `k` (`a`)",
            ),
            (
                r#"{"name":"k","kind":"FULLTEXT","parts":[{"column":"a","desc":false}],"invisible":false}"#,
                "FULLTEXT KEY `k` (`a`)",
            ),
            (
                r#"{"name":"k","kind":"SPATIAL","parts":[{"column":"a","desc":false}],"invisible":false}"#,
                "SPATIAL KEY `k` (`a`)",
            ),
            (
                r#"{"name":"k","kind":"INDEX","parts":[{"column":"a","desc":false}],"invisible":false,"using":"","parser":"","comment":"","keyBlockSize":null}"#,
                "KEY `k` (`a`) KEY_BLOCK_SIZE=null COMMENT ''",
            ),
            (
                r#"{"name":"k","kind":"INDEX","parts":[{"column":"a","desc":false}],"invisible":true,"using":"BTREE","parser":"ngram","comment":"c","keyBlockSize":8}"#,
                "KEY `k` (`a`) USING BTREE KEY_BLOCK_SIZE=8 /*!50100 WITH PARSER `ngram` */ COMMENT 'c' /*!80000 INVISIBLE */",
            ),
            (
                r#"{"name":"k","kind":"INDEX","parts":[{"column":"a","desc":false}],"invisible":false,"keyBlockSize":0}"#,
                "KEY `k` (`a`) KEY_BLOCK_SIZE=0",
            ),
            (
                r#"{"name":"k","kind":"INDEX","parts":[{"column":"a","length":0,"desc":false},{"column":"b","length":10,"desc":true},{"expr":"","desc":false},{"expr":"lower(`c`)","length":5,"desc":true},{"desc":false},{"column":"é`","length":2.5,"desc":false}],"invisible":false}"#,
                "KEY `k` (`a`,`b`(10) DESC,(),(lower(`c`)) DESC,``,`é```(2.5))",
            ),
            (
                r#"{"name":"k","kind":"INDEX","parts":[],"invisible":false}"#,
                "KEY `k` ()",
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(print_index(&read(json)), expected, "{json}");
        }
        let nan: Index = read(cases[2].0);
        let nan = Index {
            key_block_size: StoredNum::Num(f64::NAN),
            ..nan
        };
        assert_eq!(print_index(&nan), "KEY `k` (`a`) KEY_BLOCK_SIZE=NaN");
    }

    /// FK 의 refSchema·onDelete·onUpdate 와 CHECK 의 NOT ENFORCED (값은 TS 탐침)
    #[test]
    fn foreign_key_and_check() {
        let fks = [
            (
                r#"{"name":"fk","columns":["a","b"],"refSchema":"","refTable":"r","refColumns":["x","y"],"onDelete":"","onUpdate":""}"#,
                "CONSTRAINT `fk` FOREIGN KEY (`a`, `b`) REFERENCES `r` (`x`, `y`)",
            ),
            (
                r#"{"name":"f`k","columns":["a"],"refSchema":"other","refTable":"r","refColumns":["x"],"onDelete":"CASCADE","onUpdate":"SET NULL"}"#,
                "CONSTRAINT `f``k` FOREIGN KEY (`a`) REFERENCES `other`.`r` (`x`) ON DELETE CASCADE ON UPDATE SET NULL",
            ),
            (
                r#"{"name":"fk","columns":[],"refTable":"r","refColumns":[]}"#,
                "CONSTRAINT `fk` FOREIGN KEY () REFERENCES `r` ()",
            ),
        ];
        for (json, expected) in fks {
            assert_eq!(print_foreign_key(&read(json)), expected, "{json}");
        }
        let enforced: Check = read(r#"{"name":"c","expr":"a > 0","enforced":true}"#);
        assert_eq!(print_check(&enforced, true), "CONSTRAINT `c` CHECK (a > 0)");
        assert_eq!(
            print_check(&enforced, false),
            "CONSTRAINT `c` CHECK (a > 0)"
        );
        let loose: Check = read(r#"{"name":"c","expr":"a > 0","enforced":false}"#);
        assert_eq!(
            print_check(&loose, true),
            "CONSTRAINT `c` CHECK (a > 0) /*!80016 NOT ENFORCED */"
        );
        assert_eq!(
            print_check(&loose, false),
            "CONSTRAINT `c` CHECK (a > 0) NOT ENFORCED"
        );
    }

    const TABLE: &str = r#""kind":"table","name":"t","columns":[{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false}],"indexes":[{"name":"PRIMARY","kind":"PRIMARY","parts":[{"column":"a","desc":false}],"invisible":false}],"foreignKeys":[{"name":"fk","columns":["a"],"refTable":"r","refColumns":["x"]}],"checks":[{"name":"c","expr":"a > 0","enforced":false}],"options":[{"key":"ENGINE","value":"InnoDB"},{"key":"COMMENT","value":"'주문'"}],"fidelity":"full""#;
    const PRINTED: &str = "CREATE TABLE `t` (\n  `a` int,\n  PRIMARY KEY (`a`),\n  CONSTRAINT `fk` FOREIGN KEY (`a`) REFERENCES `r` (`x`),\n  CONSTRAINT `c` CHECK (a > 0) /*!80016 NOT ENFORCED */\n) ENGINE=InnoDB COMMENT='주문'";
    const WITHOUT_FK: &str = "CREATE TABLE `t` (\n  `a` int,\n  PRIMARY KEY (`a`),\n  CONSTRAINT `c` CHECK (a > 0) /*!80016 NOT ENFORCED */\n) ENGINE=InnoDB COMMENT='주문'";

    /// 항목 순서·옵션·파티션, foreignKeys=false, 파싱 실패는 parseError·rawDdl 이 둘 다 참일 때만 정규화한 원문 (값은 TS 탐침)
    #[test]
    fn table_prints_items_options_partition_and_parse_failure() {
        let partition = r#","partition":{"version":"50100","clause":"PARTITION BY HASH (`a`)\nPARTITIONS 2","method":"HASH","expr":"`a`","partitions":[]}"#;
        let tail = "\n/*!50100 PARTITION BY HASH (`a`)\nPARTITIONS 2 */";
        let cases = [
            (String::new(), PRINTED.to_owned(), WITHOUT_FK.to_owned()),
            (
                partition.to_owned(),
                format!("{PRINTED}{tail}"),
                format!("{WITHOUT_FK}{tail}"),
            ),
            (
                r#","parseError":"x","rawDdl":"CREATE TABLE `t` (\r\n  `a` int(11) \r\n) AUTO_INCREMENT=3;""#.to_owned(),
                "CREATE TABLE `t` (\n  `a` int\n)".to_owned(),
                "CREATE TABLE `t` (\n  `a` int\n)".to_owned(),
            ),
            (
                r#","parseError":"","rawDdl":"CREATE TABLE x""#.to_owned(),
                PRINTED.to_owned(),
                WITHOUT_FK.to_owned(),
            ),
            (
                r#","parseError":"x","rawDdl":"""#.to_owned(),
                PRINTED.to_owned(),
                WITHOUT_FK.to_owned(),
            ),
        ];
        for (extra, with_fk, without_fk) in cases {
            let t: Table = read(&format!("{{{TABLE}{extra}}}"));
            assert_eq!(print_table(&t, true), with_fk, "{extra}");
            assert_eq!(print_table(&t, false), without_fk, "{extra}");
        }
        let empty: Table = read(
            r#"{"kind":"table","name":"t","columns":[],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"fidelity":"full"}"#,
        );
        assert_eq!(print_table(&empty, true), "CREATE TABLE `t` (\n\n)");
    }

    /// 뷰의 선택 절은 참일 때만 찍는다 (값은 TS 탐침)
    #[test]
    fn view_prints_truthy_clauses() {
        let view = r#""kind":"view","name":"v","body":"select 1 AS `a`","fidelity":"full""#;
        let cases = [
            ("", "CREATE VIEW `v` AS select 1 AS `a`"),
            (
                r#","algorithm":"","security":"","columnList":"","checkOption":"""#,
                "CREATE VIEW `v` AS select 1 AS `a`",
            ),
            (
                r#","algorithm":"MERGE","security":"INVOKER","columnList":"`x`","checkOption":"LOCAL""#,
                "CREATE ALGORITHM=MERGE SQL SECURITY INVOKER VIEW `v` (`x`) AS select 1 AS `a` WITH LOCAL CHECK OPTION",
            ),
        ];
        for (extra, expected) in cases {
            let v: View = read(&format!("{{{view}{extra}}}"));
            assert_eq!(print_view(&v, false), expected, "{extra}");
            let replaced = expected.replacen("CREATE", "CREATE OR REPLACE", 1);
            assert_eq!(print_view(&v, true), replaced, "{extra}");
        }
        let failed: View = read(&format!(
            r#"{{{view},"parseError":"x","rawDdl":"CREATE ALGORITHM=UNDEFINED DEFINER=`r`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1;"}}"#
        ));
        let normalized = "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1";
        assert_eq!(print_view(&failed, false), normalized);
        assert_eq!(print_view(&failed, true), normalized);
    }

    /// 기본값 특성은 찍지 않는다(routine-defaults). executable 이고 NO_BACKSLASH_ESCAPES 면 COMMENT 의 ' 만 두 번 쓴다 (값은 TS 탐침)
    #[test]
    fn routine_prints_shown_characteristics() {
        let rich = "CREATE FUNCTION `f`(`a` int) RETURNS int\n    NO SQL\n    DETERMINISTIC\n    SQL SECURITY INVOKER\n    COMMENT 'C:\\\\new it''s'\nSELECT 1";
        let cases = [
            (
                r#"{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"SELECT 1"}"#,
                "CREATE PROCEDURE `p`()\nSELECT 1",
                "CREATE PROCEDURE `p`()\nSELECT 1",
            ),
            (
                r#"{"kind":"function","name":"f","params":"`a` int","characteristics":{"deterministic":true,"dataAccess":"NO SQL","security":"INVOKER","comment":"C:\\new it's","language":"SQL"},"body":"SELECT 1","returns":"int"}"#,
                rich,
                rich,
            ),
            (
                r#"{"kind":"procedure","name":"p","params":"","characteristics":{"deterministic":false,"dataAccess":"CONTAINS SQL","security":"DEFINER","comment":""},"body":"SELECT 1"}"#,
                "CREATE PROCEDURE `p`()\nSELECT 1",
                "CREATE PROCEDURE `p`()\nSELECT 1",
            ),
            (
                r#"{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"SELECT 1","returns":"int"}"#,
                "CREATE PROCEDURE `p`()\nSELECT 1",
                "CREATE PROCEDURE `p`()\nSELECT 1",
            ),
            (
                r#"{"kind":"function","name":"f","params":"","characteristics":{},"body":"SELECT 1"}"#,
                "CREATE FUNCTION `f`()\nSELECT 1",
                "CREATE FUNCTION `f`()\nSELECT 1",
            ),
            (
                r#"{"kind":"procedure","name":"p","params":"","characteristics":{"comment":"C:\\new it's"},"body":"SELECT 1","sqlMode":"STRICT_TRANS_TABLES,NO_BACKSLASH_ESCAPES"}"#,
                "CREATE PROCEDURE `p`()\n    COMMENT 'C:\\\\new it''s'\nSELECT 1",
                "CREATE PROCEDURE `p`()\n    COMMENT 'C:\\new it''s'\nSELECT 1",
            ),
            (
                r#"{"kind":"procedure","name":"p","params":"","characteristics":{"comment":"C:\\new it's"},"body":"SELECT 1","sqlMode":"STRICT_TRANS_TABLES"}"#,
                "CREATE PROCEDURE `p`()\n    COMMENT 'C:\\\\new it''s'\nSELECT 1",
                "CREATE PROCEDURE `p`()\n    COMMENT 'C:\\\\new it''s'\nSELECT 1",
            ),
            (
                r#"{"kind":"procedure","name":"p","params":"","characteristics":{},"body":"SELECT 1","parseError":"x","rawDdl":"CREATE DEFINER=`r`@`%` PROCEDURE `p`() SELECT 1;"}"#,
                "CREATE PROCEDURE `p`() SELECT 1",
                "CREATE PROCEDURE `p`() SELECT 1",
            ),
        ];
        for (json, shown, executable) in cases {
            let r: Routine = read(json);
            assert_eq!(print_routine(&r, false), shown, "{json}");
            assert_eq!(print_routine(&r, true), executable, "{json}");
        }
    }

    /// 경계: 선택 인자 opts 는 없거나 null 이면 TS 기본값이고, foreignKeys 는 false 일 때만, executable 은 true 일 때만 바꾼다
    #[test]
    fn dispatch_reads_optional_opts() {
        let table = format!("{{{TABLE}}}");
        let printed = |text: &str| format!(r#"{{"ok":{}}}"#, serde_json::to_string(text).unwrap());
        assert_eq!(call("printTable", &format!("[{table}]")), printed(PRINTED));
        assert_eq!(
            call("printTable", &format!("[{table},null]")),
            printed(PRINTED)
        );
        assert_eq!(
            call(
                "printTable",
                &format!(r#"[{table},{{"foreignKeys":false}}]"#)
            ),
            printed(WITHOUT_FK)
        );
        assert_eq!(
            call(
                "printTable",
                &format!(r#"[{table},{{"foreignKeys":true}}]"#)
            ),
            printed(PRINTED)
        );
        let view = r#"{"kind":"view","name":"v","body":"select 1","fidelity":"full"}"#;
        assert_eq!(
            call("printView", &format!(r#"[{view},{{"orReplace":true}}]"#)),
            printed("CREATE OR REPLACE VIEW `v` AS select 1")
        );
        assert_eq!(
            call("printView", &format!("[{view},{{}}]")),
            printed("CREATE VIEW `v` AS select 1")
        );
        let routine = r#"{"kind":"procedure","name":"p","params":"","characteristics":{"comment":"a\\b"},"body":"SELECT 1","sqlMode":"NO_BACKSLASH_ESCAPES"}"#;
        assert_eq!(
            call(
                "printRoutine",
                &format!(r#"[{routine},{{"executable":true}}]"#)
            ),
            printed("CREATE PROCEDURE `p`()\n    COMMENT 'a\\b'\nSELECT 1")
        );
        assert_eq!(
            call("printRoutine", &format!("[{routine}]")),
            printed("CREATE PROCEDURE `p`()\n    COMMENT 'a\\\\b'\nSELECT 1")
        );
        // 판정 2: TS 타입에 없는 값(모르는 kind)은 경계 오류
        assert!(
            call("printView", r#"[{"kind":"table","name":"v","body":"","fidelity":"full"}]"#)
                .starts_with(r#"{"err":{"kind":"Error","message":"core 인자 JSON 을 읽을 수 없습니다: printView: "#)
        );
    }
}
