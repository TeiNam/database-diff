//! diff.ts 의 필드 비교: fieldDiff·columnFields·indexFields·checkChanges·optionChanges·partitionChange
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use indexmap::IndexSet;
use serde::Serialize;
use serde_json::{Map, Value};

use super::matching::match_by_name;
use super::{Change, OptionChange, PartitionChange, has_text, sorted_utf16};
use crate::auto_name::renamed_auto_name;
use crate::canonical::canonical_json;
use crate::js::StoredNum;
use crate::lexer::quote_ident;
use crate::model::{
    Check, Column, ColumnField, Index, IndexField, PartitionDef, Partitioning, Table, TableField,
};
use crate::partial_fill::{is_other_kind_family, lists};
use crate::partition_ddl::subpartition_key;

const COLUMN_FIELDS: [&str; 13] = [
    "type",
    "charset",
    "collation",
    "generated",
    "nullable",
    "srid",
    "storage",
    "columnFormat",
    "invisible",
    "default",
    "onUpdate",
    "autoIncrement",
    "comment",
];
const INDEX_FIELDS: [&str; 6] = [
    "kind",
    "using",
    "keyBlockSize",
    "parser",
    "comment",
    "invisible",
];
/// SHOW CREATE 에만 나오는 속성: partial(MD) 출처는 알 수 없으므로 한쪽이 partial 이면 값이 달라도 변경이 아니라 skipped 로 남긴다
const SQL_ONLY_FIELDS: [&str; 3] = ["storage", "columnFormat", "keyBlockSize"];
pub(super) const FK_FIELDS: [&str; 6] = [
    "columns",
    "refSchema",
    "refTable",
    "refColumns",
    "onDelete",
    "onUpdate",
];
const CHECK_FIELDS: [&str; 2] = ["expr", "enforced"];

/// 필드 값 비교 (TS `Equal`). 값은 TS 키 이름으로 직렬화한 것이고, 없는 필드는 None 이다
pub(super) type Equal = fn(&str, Option<&Value>, Option<&Value>) -> bool;

/// canonicalJson 이 같으면 같다. 없는 값은 TS canonicalJson(undefined) 처럼 'null' 이다
pub(super) fn same_json(_: &str, a: Option<&Value>, b: Option<&Value>) -> bool {
    canonical_json(a.unwrap_or(&Value::Null)) == canonical_json(b.unwrap_or(&Value::Null))
}

/// InnoDB 에서 RESTRICT, NO ACTION, 미지정은 같은 동작이다
fn fk_action(v: Option<&Value>) -> Option<&str> {
    match v.map(Value::as_str) {
        None | Some(Some("RESTRICT" | "NO ACTION")) => Some("RESTRICT"),
        Some(text) => text,
    }
}

pub(super) fn fk_equal(f: &str, a: Option<&Value>, b: Option<&Value>) -> bool {
    if f == "onDelete" || f == "onUpdate" {
        fk_action(a) == fk_action(b)
    } else {
        same_json(f, a, b)
    }
}

/// 비교용 JSON 객체 (TS 키 이름). 모델 타입은 늘 객체로 직렬화된다
pub(super) fn object_of<T: Serialize>(x: &T) -> Map<String, Value> {
    match serde_json::to_value(x) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// 비교용 canonicalJson. 모델 타입의 직렬화는 실패하지 않는다
pub(super) fn canonical<T: Serialize>(x: &T) -> String {
    serde_json::to_value(x).map_or_else(|_| "null".to_owned(), |v| canonical_json(&v))
}

/// SHOW CREATE 는 같은 컬럼을 `COLLATE x` 또는 `CHARACTER SET y COLLATE x` 로 찍는다(생성 방식에 따라 다름).
/// 콜레이션은 문자셋을 정하므로, 비교할 때만 빠진 문자셋을 콜레이션에서 채운다 (모델·출력은 그대로)
pub(super) fn with_implied_charset(col: &Column) -> Cow<'_, Column> {
    match col.collation.as_deref() {
        Some(collation) if !collation.is_empty() && !has_text(&col.charset) => {
            let charset = if collation == "binary" {
                collation
            } else {
                collation.split('_').next().unwrap_or(collation)
            };
            Cow::Owned(Column {
                charset: Some(charset.to_owned()),
                ..col.clone()
            })
        }
        _ => Cow::Borrowed(col),
    }
}

/// fields 중 값이 다른 것. 한쪽의 unknown 목록에 있는 필드는 비교하지 않고 skipped 에 `prefix + 필드` 로 남긴다.
/// SQL_ONLY 필드는 한쪽이라도 unknown 목록이 있으면(partial) 값이 다를 때 skipped 로만 남긴다
pub(super) fn field_diff<T: Serialize>(
    a: &T,
    b: &T,
    fields: &[&str],
    skipped: &mut HashSet<String>,
    prefix: &str,
    eq: Equal,
) -> Vec<String> {
    let (a, b) = (object_of(a), object_of(b));
    let lists_field = |x: &Map<String, Value>, f: &str| {
        x.get("unknown")
            .and_then(Value::as_array)
            .is_some_and(|u| u.iter().any(|v| v.as_str() == Some(f)))
    };
    let is_partial = a.contains_key("unknown") || b.contains_key("unknown");
    fields
        .iter()
        .filter(|&&f| {
            let differs = !eq(f, a.get(f), b.get(f));
            if SQL_ONLY_FIELDS.contains(&f) && is_partial {
                if differs {
                    skipped.insert(format!("{prefix}{f}"));
                }
                return false;
            }
            if lists_field(&a, f) || lists_field(&b, f) {
                skipped.insert(format!("{prefix}{f}"));
                return false;
            }
            differs
        })
        .map(|f| (*f).to_owned())
        .collect()
}

/// 생성식을 모르는 쪽(MD)이 있어도 생성 여부·저장 방식(VIRTUAL/STORED)은 비교한다. 표현식만 skipped 로 남긴다
pub(super) fn column_fields(a: &Column, b: &Column, skipped: &mut HashSet<String>) -> Vec<String> {
    let fields = field_diff(a, b, &COLUMN_FIELDS, skipped, "column.", same_json);
    let is_partial =
        lists(&a.unknown, ColumnField::Generated) || lists(&b.unknown, ColumnField::Generated);
    let storage = |c: &Column| {
        c.generated
            .as_ref()
            .map_or("", |g| if g.stored { "STORED" } else { "VIRTUAL" })
    };
    if !is_partial || storage(a) == storage(b) {
        return fields;
    }
    COLUMN_FIELDS
        .iter()
        .filter(|&&f| f == "generated" || fields.iter().any(|x| x == f))
        .map(|f| (*f).to_owned())
        .collect()
}

pub(super) fn index_fields(a: &Index, b: &Index, skipped: &mut HashSet<String>) -> Vec<String> {
    let has = |f: IndexField| lists(&a.unknown, f) || lists(&b.unknown, f);
    let known = field_diff(a, b, &INDEX_FIELDS, skipped, "index.", same_json);
    // 종류 미상(Normal)이어도 계열이 다르면(INDEX/UNIQUE ↔ FULLTEXT/SPATIAL) 종류 차이로 본다
    let fields: Vec<String> = if has(IndexField::Kind) && is_other_kind_family(a, b) {
        std::iter::once("kind".to_owned()).chain(known).collect()
    } else {
        known
    };
    let (details, order) = (has(IndexField::PartDetails), has(IndexField::PartOrder));
    if details {
        skipped.insert("index.partDetails".to_owned());
    }
    if order {
        skipped.insert("index.partOrder".to_owned());
    }
    // partOrder 정렬은 비교에만 쓴다 (두 쪽을 같은 순서로 정렬한다)
    let key = |i: &Index| {
        if !details && !order {
            return canonical(&i.parts);
        }
        let names: Vec<&str> = i
            .parts
            .iter()
            .map(|p| p.column.as_deref().or(p.expr.as_deref()).unwrap_or(""))
            .collect();
        canonical(&if order { sorted_utf16(names) } else { names })
    };
    if key(a) == key(b) {
        fields
    } else {
        fields.into_iter().chain(["parts".to_owned()]).collect()
    }
}

pub(super) fn check_changes(
    a: &Table,
    b: &Table,
    skipped: &mut HashSet<String>,
    dropped: &HashSet<&str>,
) -> Vec<Change<Check>> {
    if lists(&a.unknown, TableField::Checks) || lists(&b.unknown, TableField::Checks) {
        skipped.insert("checks".to_owned());
        return vec![];
    }
    let checks: Vec<Check> = a
        .checks
        .iter()
        .map(|c| Check {
            name: renamed_auto_name(&c.name, &a.name, &b.name, "chk"),
            ..c.clone()
        })
        .collect();
    // 삭제되는 컬럼을 쓰는 CHECK 는 MySQL 이 함께 지우거나(그 컬럼만 쓸 때) 컬럼 삭제를 거부한다(error 3959)
    let quoted: Vec<String> = dropped.iter().map(|n| quote_ident(n)).collect();
    let uses_dropped = |c: &Check| quoted.iter().any(|q| c.expr.contains(q.as_str()));
    match_by_name(
        &checks,
        &b.checks,
        &HashMap::new(),
        &HashSet::new(),
        |x, y| {
            let fields = field_diff(x, y, &CHECK_FIELDS, skipped, "check.", same_json);
            if uses_dropped(x) && !fields.iter().any(|f| f == "expr") {
                std::iter::once("expr".to_owned()).chain(fields).collect()
            } else {
                fields
            }
        },
    )
    .into_changes()
}

pub(super) fn option_changes(
    a: &Table,
    b: &Table,
    skipped: &mut HashSet<String>,
) -> Vec<OptionChange> {
    let limit: Option<Vec<&str>> = match (&a.comparable_options, &b.comparable_options) {
        (Some(x), Some(y)) => Some(
            x.iter()
                .filter(|&k| y.contains(k))
                .map(String::as_str)
                .collect(),
        ),
        (x, y) => x
            .as_ref()
            .or(y.as_ref())
            .map(|keys| keys.iter().map(String::as_str).collect()),
    };
    if limit.is_some() {
        skipped.insert("options".to_owned());
    }
    let value = |t: &Table, key: &str| {
        t.options
            .iter()
            .find(|o| o.key == key)
            .map(|o| o.value.clone())
    };
    let keys: IndexSet<&str> = a
        .options
        .iter()
        .chain(&b.options)
        .map(|o| o.key.as_str())
        .collect();
    keys.into_iter()
        .filter(|k| limit.as_ref().is_none_or(|l| l.contains(k)))
        .filter_map(|key| {
            let (from, to) = (value(a, key), value(b, key));
            (from != to).then(|| OptionChange {
                key: key.to_owned(),
                from,
                to,
            })
        })
        .collect()
}

/// 파티션 비교 키 (TS `canonicalJson({ method, expr, count, sub, partitions })`). 없는 count·sub 는 키도 없다
#[derive(Serialize)]
struct PartitionKey<'a> {
    method: &'a str,
    expr: &'a str,
    #[serde(skip_serializing_if = "StoredNum::is_absent")]
    count: StoredNum,
    #[serde(skip_serializing_if = "Option::is_none")]
    sub: Option<String>,
    partitions: &'a [PartitionDef],
}

fn partition_key(p: Option<&Partitioning>) -> String {
    p.map_or_else(String::new, |p| {
        canonical(&PartitionKey {
            method: &p.method,
            expr: &p.expr,
            count: p.count,
            sub: subpartition_key(p),
            partitions: &p.partitions,
        })
    })
}

pub(super) fn partition_change(
    a: &Table,
    b: &Table,
    skipped: &mut HashSet<String>,
) -> Option<PartitionChange> {
    if lists(&a.unknown, TableField::Partition) || lists(&b.unknown, TableField::Partition) {
        skipped.insert("partition".to_owned());
        return None;
    }
    (partition_key(a.partition.as_ref()) != partition_key(b.partition.as_ref())).then(|| {
        PartitionChange {
            from: a.partition.clone(),
            to: b.partition.clone(),
        }
    })
}
