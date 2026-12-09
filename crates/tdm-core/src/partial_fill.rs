//! partial-fill.ts: partial(MD) 출처 TARGET 의 알 수 없는 속성을 BASE 값으로 보완한다.
//! 보완하지 못한 속성은 DDL 문장별 안내(notes)로 남기고, 생성 컬럼 표현식처럼 SQL 을 만들 수 없으면 수동 확인으로 돌린다
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::js::{cmp_utf16, regex};
use crate::lexer::quote_ident;
use crate::model::{
    Column, ColumnField, Generated, Index, IndexField, IndexKind, IndexPart, Table, literal,
};

/// `/^((var)?char|(tiny|medium|long)?text|enum|set)\b/i` (`\b`·`/i` 는 ASCII)
static STRING_TYPE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(?:(?:var)?char|(?:tiny|medium|long)?text|enum|set)\b"));
static SPATIAL_TYPE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:geometry|point|linestring|polygon|multipoint|multilinestring|multipolygon|geomcollection|geometrycollection)\b",
    )
});
/// 안내할 인덱스 속성 (InnoDB 에서 의미 없는 using, FULLTEXT 전용 parser 는 제외)
const INDEX_NOTE_FIELDS: [IndexField; 5] = [
    IndexField::Kind,
    IndexField::PartDetails,
    IndexField::PartOrder,
    IndexField::Comment,
    IndexField::Invisible,
];
pub const GENERATED_PLACEHOLDER: &str = "/* 표현식 미상 */";
pub const NOTE_PREFIX: &str = "[MD 기반 미확인]";

pub fn is_string_type(t: &str) -> bool {
    STRING_TYPE.is_match(t)
}

/// TS `x.unknown?.includes(f)`
pub(crate) fn lists<T: PartialEq>(unknown: &Option<Vec<T>>, f: T) -> bool {
    unknown.as_ref().is_some_and(|u| u.contains(&f))
}

/// MD 의 Normal: 0.1.19+(키 파트 상세를 출력)는 INDEX 와 UNIQUE 중 무엇인지만 모르므로 FULLTEXT·SPATIAL 과의 차이는 확실하다.
/// 그 이전(partDetails 미상)은 FULLTEXT·SPATIAL 도 Normal 로 출력해 계열도 알 수 없다. INDEX·UNIQUE 는 한 계열(BTREE)이다
fn kind_family(k: IndexKind) -> IndexKind {
    if k == IndexKind::Unique {
        IndexKind::Index
    } else {
        k
    }
}

fn is_family_known(i: &Index) -> bool {
    !lists(&i.unknown, IndexField::PartDetails)
}

pub fn is_other_kind_family(a: &Index, b: &Index) -> bool {
    is_family_known(a) && is_family_known(b) && kind_family(a.kind) != kind_family(b.kind)
}

/// 컬럼 타입에 해당하지 않는 속성(문자열이 아닌 컬럼의 charset 등)은 결과에 영향이 없다
fn is_relevant(col: &Column, f: ColumnField) -> bool {
    match f {
        ColumnField::Charset | ColumnField::Collation => is_string_type(&col.r#type),
        ColumnField::Srid => SPATIAL_TYPE.is_match(&col.r#type),
        ColumnField::Default
        | ColumnField::OnUpdate
        | ColumnField::Generated
        | ColumnField::Invisible => true,
    }
}

fn can_fill(f: ColumnField, from: &Column) -> bool {
    if lists(&from.unknown, f) {
        return false;
    }
    match f {
        ColumnField::Charset | ColumnField::Collation => is_string_type(&from.r#type),
        ColumnField::Generated => from.generated.is_some(),
        ColumnField::Default
        | ColumnField::OnUpdate
        | ColumnField::Invisible
        | ColumnField::Srid => true,
    }
}

/// filled 의 f 를 BASE 값으로 바꾼 새 컬럼 (TS `{ [f]: from[f] }`, 없는 값은 없음으로). generated 는 TARGET 의 stored 를 지킨다
fn filled_column(f: ColumnField, filled: Column, to: &Column, from: &Column) -> Column {
    match f {
        ColumnField::Charset => Column {
            charset: from.charset.clone(),
            ..filled
        },
        ColumnField::Collation => Column {
            collation: from.collation.clone(),
            ..filled
        },
        ColumnField::Default => Column {
            default: from.default.clone(),
            ..filled
        },
        ColumnField::OnUpdate => Column {
            on_update: from.on_update.clone(),
            ..filled
        },
        ColumnField::Invisible => Column {
            invisible: from.invisible,
            ..filled
        },
        ColumnField::Srid => Column {
            srid: from.srid,
            ..filled
        },
        ColumnField::Generated => Column {
            generated: from.generated.as_ref().map(|g| Generated {
                expr: g.expr.clone(),
                stored: to.generated.as_ref().map_or(g.stored, |t| t.stored),
            }),
            ..filled
        },
    }
}

/// TARGET 컬럼의 unknown 속성을 BASE 컬럼 값으로 채운 새 객체. 남은 unknown 은 의미 있는 속성만 둔다
pub fn fill_column(to: &Column, from: Option<&Column>) -> Column {
    let Some(unknown) = to.unknown.as_ref().filter(|u| !u.is_empty()) else {
        return to.clone();
    };
    let mut filled = to.clone();
    let mut remaining = Vec::new();
    for &f in unknown {
        match from.filter(|from| can_fill(f, from)) {
            Some(from) => filled = filled_column(f, filled, to, from),
            None if is_relevant(to, f) => remaining.push(f),
            None => {}
        }
    }
    Column {
        unknown: (!remaining.is_empty()).then_some(remaining),
        ..filled
    }
}

/// TS `p.column ?? p.expr ?? ''`
fn part_names(i: &Index) -> Vec<&str> {
    i.parts
        .iter()
        .map(|p| {
            p.column
                .as_deref()
                .or(p.expr.as_deref())
                .unwrap_or_default()
        })
        .collect()
}

/// 키 파트를 BASE 에서 가져온다: partOrder 는 같은 컬럼 집합, partDetails(prefix 길이·DESC)는 같은 컬럼 목록일 때.
/// 목록은 TS 처럼 '\n' 으로 이어 비교하고, 집합은 JS 기본 sort(UTF-16 순)로 정렬한다
fn filled_parts(f: IndexField, to: &Index, from: &Index) -> Option<Vec<IndexPart>> {
    let (mut a, mut b) = (part_names(to), part_names(from));
    if f == IndexField::PartOrder {
        a.sort_by(|x, y| cmp_utf16(x, y));
        b.sort_by(|x, y| cmp_utf16(x, y));
    }
    (a.join("\n") == b.join("\n")).then(|| from.parts.clone())
}

/// filled 의 f 를 BASE 값으로 바꾼 새 인덱스. 키 파트를 가져올 수 없으면 None
fn filled_index(f: IndexField, filled: &Index, from: &Index) -> Option<Index> {
    let i = filled.clone();
    match f {
        IndexField::Kind => Some(Index {
            kind: from.kind,
            ..i
        }),
        IndexField::Using => Some(Index {
            using: from.using.clone(),
            ..i
        }),
        IndexField::Parser => Some(Index {
            parser: from.parser.clone(),
            ..i
        }),
        IndexField::Comment => Some(Index {
            comment: from.comment.clone(),
            ..i
        }),
        IndexField::Invisible => Some(Index {
            invisible: from.invisible,
            ..i
        }),
        IndexField::PartOrder | IndexField::PartDetails => {
            filled_parts(f, filled, from).map(|parts| Index { parts, ..i })
        }
    }
}

pub fn fill_index(to: &Index, from: Option<&Index>) -> Index {
    let Some(unknown) = to.unknown.as_ref().filter(|u| !u.is_empty()) else {
        return to.clone();
    };
    let mut filled = to.clone();
    let mut remaining = Vec::new();
    for &f in unknown {
        // 종류가 다른 계열(FULLTEXT → Normal 등)이면 BASE 종류로 채우지 않는다
        let known = from.filter(|from| {
            !lists(&from.unknown, f) && !(f == IndexField::Kind && is_other_kind_family(to, from))
        });
        match known.and_then(|from| filled_index(f, &filled, from)) {
            Some(next) => filled = next,
            None => remaining.push(f),
        }
    }
    Index {
        unknown: (!remaining.is_empty()).then_some(remaining),
        ..filled
    }
}

pub fn has_unknown_generated(c: &Column) -> bool {
    lists(&c.unknown, ColumnField::Generated)
}

/// 생성 컬럼 표현식을 모르면 자리표시자로 출력한다 (수동 확인 문장 안에서만 쓴다)
pub fn printable(c: &Column) -> Column {
    if !has_unknown_generated(c) {
        return c.clone();
    }
    Column {
        generated: Some(Generated {
            expr: GENERATED_PLACEHOLDER.into(),
            stored: c.generated.as_ref().is_some_and(|g| g.stored),
        }),
        ..c.clone()
    }
}

/// `{NOTE_PREFIX} {what} {이름}: {속성, …}` (속성이 없으면 None)
fn note(what: &str, name: &str, fields: Vec<String>) -> Option<String> {
    let name = quote_ident(name);
    (!fields.is_empty()).then(|| format!("{NOTE_PREFIX} {what} {name}: {}", fields.join(", ")))
}

pub fn column_note(c: &Column) -> Option<String> {
    let fields = c.unknown.iter().flatten();
    let fields = fields
        .filter(|&&f| f != ColumnField::Generated)
        .map(literal);
    note("컬럼", &c.name, fields.collect())
}

pub fn index_note(i: &Index) -> Option<String> {
    // 단일 컬럼의 순서, PK 의 가시성(항상 VISIBLE)은 결과에 영향이 없다
    let irrelevant = |f: IndexField| {
        (f == IndexField::PartOrder && i.parts.len() < 2)
            || (f == IndexField::Invisible && i.kind == IndexKind::Primary)
    };
    let fields = i.unknown.iter().flatten();
    let fields = fields.filter(|&&f| INDEX_NOTE_FIELDS.contains(&f) && !irrelevant(f));
    note("인덱스", &i.name, fields.map(literal).collect())
}

pub fn table_note(t: &Table) -> Option<String> {
    let fields: Vec<String> = t.unknown.iter().flatten().map(literal).collect();
    note("테이블", &t.name, fields).map(|text| format!("{text} (DDL에 포함하지 않음)"))
}

/// 사유는 주석 줄(comment_line)에 들어가 블록 주석 표식이 무력화되므로 자리표시 주석을 그대로 쓰지 않고 이름으로 가리킨다 (12회차)
pub fn generated_reason(table: &str, columns: &[String]) -> String {
    let names: Vec<String> = columns.iter().map(|c| quote_ident(c)).collect();
    format!(
        "{table}: 생성 컬럼({})의 표현식을 알 수 없습니다. 아래 SQL 의 '표현식 미상' 주석 자리를 채운 뒤 실행하세요",
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(json: &str) -> Column {
        serde_json::from_str(json).unwrap()
    }

    fn idx(json: &str) -> Index {
        serde_json::from_str(json).unwrap()
    }

    /// `/^((var)?char|(tiny|medium|long)?text|enum|set)\b/i` — `\b`·`/i` 는 ASCII (값은 TS 탐침)
    #[test]
    fn string_type_is_ascii_word_prefix() {
        let cases = [
            ("VARCHAR(10)", true),
            ("char", true),
            ("character", false),
            ("TEXT", true),
            ("textual", false),
            ("longtext", true),
            ("ENUM('a')", true),
            ("settings", false),
            ("set('a')", true),
            ("tinytext é", true),
            ("nchar(2)", false),
            ("binary(2)", false),
            ("VarChar", true),
        ];
        for (t, expected) in cases {
            assert_eq!(is_string_type(t), expected, "{t:?}");
        }
    }

    /// srid 는 공간 타입일 때만 남는다 (BASE 없음). `\b` 뒤 ASCII 밖 글자는 경계다
    #[test]
    fn srid_is_relevant_only_for_spatial_types() {
        let cases = [
            ("POINT", true),
            ("geometry", true),
            ("geometrycollection", true),
            ("pointé", true),
            ("points", false),
            ("multipolygon", true),
            ("GEOMCOLLECTION", true),
            ("int", false),
        ];
        for (t, kept) in cases {
            let to = col(&format!(
                r#"{{"name":"a","type":"{t}","nullable":true,"invisible":false,"autoIncrement":false,"unknown":["srid"]}}"#
            ));
            let expected = kept.then(|| vec![ColumnField::Srid]);
            assert_eq!(fill_column(&to, None).unknown, expected, "{t:?}");
        }
    }

    /// BASE 가 알고 채울 수 있는 속성은 채우고(문자열이 아닌 BASE 의 charset 은 아니다), 남은 unknown 은 의미 있는 것만 둔다.
    /// generated 는 TARGET 의 stored 를 지킨다. unknown 이 비면 그대로 돌려준다 (값은 TS 탐침)
    #[test]
    fn fill_column_takes_relevant_base_values() {
        let md = r#""nullable":true,"invisible":false,"autoIncrement":false,"unknown":["charset","collation","srid"]"#;
        let cases = [
            (
                format!(r#"{{"name":"a","type":"varchar(10)",{md}}}"#),
                Some(r#"{"name":"a","type":"varchar(10)","nullable":true,"invisible":false,"autoIncrement":false,"charset":"utf8mb4","collation":"utf8mb4_bin"}"#),
                r#"{"name":"a","type":"varchar(10)","nullable":true,"invisible":false,"autoIncrement":false,"charset":"utf8mb4","collation":"utf8mb4_bin"}"#,
            ),
            (
                format!(r#"{{"name":"a","type":"varchar(10)",{md}}}"#),
                Some(r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"charset":"x"}"#),
                r#"{"name":"a","type":"varchar(10)","nullable":true,"invisible":false,"autoIncrement":false,"unknown":["charset","collation"]}"#,
            ),
            (
                format!(r#"{{"name":"a","type":"varchar(10)",{md}}}"#),
                None,
                r#"{"name":"a","type":"varchar(10)","nullable":true,"invisible":false,"autoIncrement":false,"unknown":["charset","collation"]}"#,
            ),
            (
                format!(r#"{{"name":"a","type":"point",{md}}}"#),
                Some(r#"{"name":"a","type":"point","nullable":true,"invisible":false,"autoIncrement":false,"srid":4326}"#),
                r#"{"name":"a","type":"point","nullable":true,"invisible":false,"autoIncrement":false,"srid":4326}"#,
            ),
            (
                format!(r#"{{"name":"a","type":"point",{md}}}"#),
                Some(r#"{"name":"a","type":"point","nullable":true,"invisible":false,"autoIncrement":false}"#),
                r#"{"name":"a","type":"point","nullable":true,"invisible":false,"autoIncrement":false}"#,
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"unknown":["generated","default"],"generated":{"expr":"/* x */","stored":true}}"#.to_owned(),
                Some(r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"generated":{"expr":"a+1","stored":false},"default":"'d'"}"#),
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"generated":{"expr":"a+1","stored":true},"default":"'d'"}"#,
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"unknown":["generated"]}"#.to_owned(),
                Some(r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"generated":{"expr":"a+1","stored":true}}"#),
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"generated":{"expr":"a+1","stored":true}}"#,
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"unknown":["generated","onUpdate","invisible"]}"#.to_owned(),
                Some(r#"{"name":"a","type":"int","nullable":true,"invisible":true,"autoIncrement":false,"unknown":["onUpdate"]}"#),
                r#"{"name":"a","type":"int","nullable":true,"invisible":true,"autoIncrement":false,"unknown":["generated","onUpdate"]}"#,
            ),
            (
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"unknown":[]}"#.to_owned(),
                Some(r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"charset":"x"}"#),
                r#"{"name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false,"unknown":[]}"#,
            ),
        ];
        for (to, from, expected) in cases {
            let from = from.map(col);
            assert_eq!(fill_column(&col(&to), from.as_ref()), col(expected), "{to}");
        }
    }

    const AB: &str = r#"[{"column":"a","desc":false},{"column":"b","desc":false}]"#;

    /// partOrder 는 같은 이름 집합(정렬 뒤 '\n' 으로 이어 비교 — 'a\nb' 하나와 [a, b] 가 같다), partDetails 는 같은 이름 목록일 때 BASE 키 파트를
    /// 가져온다. 다른 계열(FULLTEXT ↔ Normal)의 kind 는 채우지 않는다 (값은 TS 탐침)
    #[test]
    fn fill_index_takes_parts_and_same_family_kind() {
        let i = |parts: &str, extra: &str| {
            format!(r#"{{"name":"k","kind":"INDEX","parts":{parts},"invisible":false{extra}}}"#)
        };
        let ba = r#"[{"column":"b","desc":false},{"column":"a","desc":false}]"#;
        let a3b = r#"[{"column":"a","length":3,"desc":true},{"column":"b","desc":false}]"#;
        let emoji = r#"[{"column":"😀","desc":false},{"column":"￿","desc":false}]"#;
        let emoji_rev = r#"[{"column":"￿","desc":false},{"column":"😀","desc":false}]"#;
        let cases = [
            (
                i(ba, r#","unknown":["partOrder"]"#),
                Some(i(AB, "")),
                i(AB, ""),
            ),
            (
                i(ba, r#","unknown":["partOrder"]"#),
                Some(i(
                    r#"[{"column":"a","desc":false},{"column":"c","desc":false}]"#,
                    "",
                )),
                i(ba, r#","unknown":["partOrder"]"#),
            ),
            (
                i(emoji, r#","unknown":["partOrder"]"#),
                Some(i(emoji_rev, "")),
                i(emoji_rev, ""),
            ),
            (
                i(
                    r#"[{"column":"a\nb","desc":false}]"#,
                    r#","unknown":["partOrder"]"#,
                ),
                Some(i(AB, "")),
                i(AB, ""),
            ),
            (
                i(AB, r#","unknown":["partDetails","partOrder"]"#),
                Some(i(a3b, "")),
                i(a3b, ""),
            ),
            (
                i(ba, r#","unknown":["partOrder","partDetails"]"#),
                Some(i(a3b, "")),
                i(a3b, ""),
            ),
            (
                i(
                    AB,
                    r#","unknown":["kind","comment","invisible","using","parser"]"#,
                ),
                Some(format!(
                    r#"{{"name":"k","kind":"UNIQUE","parts":{AB},"invisible":true,"comment":"c","using":"BTREE","parser":"p"}}"#
                )),
                format!(
                    r#"{{"name":"k","kind":"UNIQUE","parts":{AB},"invisible":true,"comment":"c","using":"BTREE","parser":"p"}}"#
                ),
            ),
            (
                format!(
                    r#"{{"name":"k","kind":"FULLTEXT","parts":{AB},"invisible":false,"unknown":["kind"]}}"#
                ),
                Some(i(AB, "")),
                format!(
                    r#"{{"name":"k","kind":"FULLTEXT","parts":{AB},"invisible":false,"unknown":["kind"]}}"#
                ),
            ),
            (
                format!(
                    r#"{{"name":"k","kind":"FULLTEXT","parts":{AB},"invisible":false,"unknown":["kind","partDetails"]}}"#
                ),
                Some(i(AB, "")),
                i(AB, ""),
            ),
            (
                i(AB, r#","unknown":["kind","comment"]"#),
                Some(format!(
                    r#"{{"name":"k","kind":"UNIQUE","parts":{AB},"invisible":false,"unknown":["comment"]}}"#
                )),
                format!(
                    r#"{{"name":"k","kind":"UNIQUE","parts":{AB},"invisible":false,"unknown":["comment"]}}"#
                ),
            ),
            (
                i(AB, r#","unknown":["kind"]"#),
                None,
                i(AB, r#","unknown":["kind"]"#),
            ),
            (
                i(
                    r#"[{"expr":"lower(a)","desc":false},{"desc":false}]"#,
                    r#","unknown":["partDetails"]"#,
                ),
                Some(i(
                    r#"[{"expr":"lower(a)","desc":true},{"column":"","desc":false}]"#,
                    "",
                )),
                i(
                    r#"[{"expr":"lower(a)","desc":true},{"column":"","desc":false}]"#,
                    "",
                ),
            ),
        ];
        for (to, from, expected) in cases {
            let from = from.as_deref().map(idx);
            assert_eq!(fill_index(&idx(&to), from.as_ref()), idx(&expected), "{to}");
        }
    }

    /// INDEX·UNIQUE 는 한 계열(BTREE). 어느 쪽이든 partDetails 를 모르면 계열도 모른다 (값은 TS 탐침)
    #[test]
    fn other_kind_family_needs_known_part_details() {
        let i = |kind: &str, extra: &str| {
            idx(&format!(
                r#"{{"name":"k","kind":"{kind}","parts":{AB},"invisible":false{extra}}}"#
            ))
        };
        let cases = [
            (i("INDEX", ""), i("UNIQUE", ""), false),
            (i("PRIMARY", ""), i("UNIQUE", ""), true),
            (i("FULLTEXT", ""), i("SPATIAL", ""), true),
            (
                i("FULLTEXT", r#","unknown":["partDetails"]"#),
                i("INDEX", ""),
                false,
            ),
            (i("SPATIAL", ""), i("SPATIAL", ""), false),
        ];
        for (a, b, expected) in cases {
            assert_eq!(
                is_other_kind_family(&a, &b),
                expected,
                "{:?} {:?}",
                a.kind,
                b.kind
            );
        }
    }

    /// 안내는 결과에 영향이 있는 속성만 TS 이름으로 나열한다 (생성 컬럼·단일 컬럼의 순서·PK 가시성·using·parser 는 빼고) (값은 TS 탐침)
    #[test]
    fn notes_list_relevant_unknown_fields() {
        let c = |extra: &str| {
            col(&format!(
                r#"{{"name":"a`b","type":"int","nullable":true,"invisible":false,"autoIncrement":false{extra}}}"#
            ))
        };
        assert_eq!(
            column_note(&c(
                r#","unknown":["charset","generated","onUpdate","srid"]"#
            ))
            .as_deref(),
            Some("[MD 기반 미확인] 컬럼 `a``b`: charset, onUpdate, srid")
        );
        assert_eq!(column_note(&c(r#","unknown":["generated"]"#)), None);
        assert_eq!(column_note(&c("")), None);
        let all = r#","unknown":["kind","partDetails","partOrder","using","parser","comment","invisible"]"#;
        assert_eq!(
            index_note(&idx(&format!(
                r#"{{"name":"k","kind":"INDEX","parts":[{{"column":"a","desc":false}}],"invisible":false{all}}}"#
            )))
            .as_deref(),
            Some("[MD 기반 미확인] 인덱스 `k`: kind, partDetails, comment, invisible")
        );
        assert_eq!(
            index_note(&idx(&format!(
                r#"{{"name":"PRIMARY","kind":"PRIMARY","parts":{AB},"invisible":false,"unknown":["partOrder","invisible"]}}"#
            )))
            .as_deref(),
            Some("[MD 기반 미확인] 인덱스 `PRIMARY`: partOrder")
        );
        assert_eq!(
            index_note(&idx(
                r#"{"name":"PRIMARY","kind":"PRIMARY","parts":[{"column":"a","desc":false}],"invisible":false,"unknown":["partOrder","invisible","using"]}"#
            )),
            None
        );
        let t = |unknown: &str| {
            serde_json::from_str::<Table>(&format!(
                r#"{{"kind":"table","name":"t","columns":[],"indexes":[],"foreignKeys":[],"checks":[],"options":[],"fidelity":"partial","unknown":{unknown}}}"#
            ))
            .unwrap()
        };
        assert_eq!(
            table_note(&t(r#"["checks","partition"]"#)).as_deref(),
            Some("[MD 기반 미확인] 테이블 `t`: checks, partition (DDL에 포함하지 않음)")
        );
        assert_eq!(table_note(&t("[]")), None);
    }

    /// 사유는 이름을 인용해 나열하고, printable 은 모르는 생성 식만 자리표시 주석으로 바꾼다 (stored 는 지키고 없으면 false) (값은 TS 탐침)
    #[test]
    fn generated_reason_and_placeholder() {
        assert_eq!(
            generated_reason("`t`", &["a".into(), "b`c".into()]),
            "`t`: 생성 컬럼(`a`, `b``c`)의 표현식을 알 수 없습니다. 아래 SQL 의 '표현식 미상' 주석 자리를 채운 뒤 실행하세요"
        );
        assert_eq!(
            generated_reason("t", &[]),
            "t: 생성 컬럼()의 표현식을 알 수 없습니다. 아래 SQL 의 '표현식 미상' 주석 자리를 채운 뒤 실행하세요"
        );
        let base =
            r#""name":"a","type":"int","nullable":true,"invisible":false,"autoIncrement":false"#;
        let cases = [
            (
                format!(r#"{{{base},"unknown":["generated"]}}"#),
                format!(
                    r#"{{{base},"unknown":["generated"],"generated":{{"expr":"/* 표현식 미상 */","stored":false}}}}"#
                ),
            ),
            (
                format!(
                    r#"{{{base},"unknown":["generated"],"generated":{{"expr":"x","stored":true}}}}"#
                ),
                format!(
                    r#"{{{base},"unknown":["generated"],"generated":{{"expr":"/* 표현식 미상 */","stored":true}}}}"#
                ),
            ),
            (
                format!(r#"{{{base},"unknown":["charset"]}}"#),
                format!(r#"{{{base},"unknown":["charset"]}}"#),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(printable(&col(&input)), col(&expected), "{input}");
        }
        assert!(!has_unknown_generated(&col(&format!("{{{base}}}"))));
        assert!(has_unknown_generated(&col(&format!(
            r#"{{{base},"unknown":["generated"]}}"#
        ))));
    }
}
