//! manual-review.ts: 생성 DDL 을 그대로 실행하면 실패하거나 의미가 바뀌는 테이블을 찾는다 (generateDdl 이 그 테이블 문장을 수동 확인으로 바꾼다)
use std::collections::HashSet;

use indexmap::IndexSet;
use serde::{Deserialize, Serialize};

use crate::auto_name::fk_auto_name_collides;
use crate::diff::{Op, TableDiff, has_text};
use crate::lexer::{TokenType, quote_ident, quoted_identifiers, tokenize};
use crate::model::{ForeignKey, Index, IndexField, IndexKind, IndexPart, SchemaModel, Table};
use crate::partial_fill::lists;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManualTable {
    /// 문장을 막을 테이블 (TARGET 이름, 삭제 테이블은 BASE 이름)
    pub table: String,
    pub reason: String,
    pub note: String,
}

pub fn find_manual_tables(
    base: &SchemaModel,
    target: &SchemaModel,
    tables: &[TableDiff],
) -> Vec<ManualTable> {
    let altered = tables
        .iter()
        .filter(|d| matches!(d.op, Op::Modify | Op::Rename) && d.from.is_some() && d.to.is_some());
    altered
        .flat_map(|d| {
            fk_name_collision(d)
                .into_iter()
                .chain(reused_name_dependents(base, tables, d))
                .chain(nondeterministic_defaults(d))
        })
        .chain(non_standard_fk_keys(target, tables))
        .collect()
}

/// 비결정 함수: 기존 테이블에 이 함수가 든 DEFAULT 식 컬럼을 ADD 하면 binlog 가 켜진 서버(8.4 기본 ROW 포맷 포함)에서
/// error 1674 로 실패한다 (8.4 실측 — uuid·uuid_short·rand·random_bytes·sysdate·user 계열. now()·curdate()·connection_id() 등은 성공).
/// CREATE TABLE·MODIFY·SET DEFAULT 는 해당하지 않는다
const NONDETERMINISTIC_FUNCTIONS: [&str; 9] = [
    "uuid",
    "uuid_short",
    "rand",
    "random_bytes",
    "sysdate",
    "user",
    "current_user",
    "session_user",
    "system_user",
];

/// 식이 부르는 첫 비결정 함수 (원문 표기). 토큰으로 나눌 수 없으면 없다 — TS 는 LexError 만 잡고, Rust 렉서의 오류는 LexError 뿐이다
fn calls_nondeterministic(expr: &str) -> Option<String> {
    tokenize(expr)
        .ok()?
        .into_iter()
        .find(|t| {
            t.t == TokenType::Word
                && NONDETERMINISTIC_FUNCTIONS.contains(&t.v.to_lowercase().as_str())
        })
        .map(|t| t.v)
}

fn nondeterministic_defaults(d: &TableDiff) -> Option<ManualTable> {
    let hits: Vec<String> = d
        .columns
        .iter()
        .filter(|c| c.op == Op::Add)
        .filter_map(|c| {
            let default = c.to.as_ref()?.default.as_deref()?;
            let function = calls_nondeterministic(default).filter(|_| default.starts_with('('))?;
            Some(format!("{}({})", c.name, function.to_lowercase()))
        })
        .collect();
    if hits.is_empty() {
        return None;
    }
    Some(ManualTable {
        table: d.name.clone(),
        reason: format!(
            "{}: 비결정 함수 DEFAULT 식 컬럼({})을 기존 테이블에 추가하면 binlog 가 켜진 서버에서 error 1674 로 실패합니다 — 컬럼을 DEFAULT 없이 추가하고 값을 채운 뒤 ALTER COLUMN … SET DEFAULT 로 바꾸는 등 직접 작성하세요",
            d.name,
            hits.join(", ")
        ),
        note: "비결정 함수(uuid·rand·sysdate·user 등) DEFAULT 식은 ADD COLUMN 때 행마다 다른 값이 되어 복제에 안전하지 않습니다 (error 1674)".to_owned(),
    })
}

fn fk_name_collision(d: &TableDiff) -> Option<ManualTable> {
    let old_name = d.old_name.as_deref().filter(|n| !n.is_empty())?;
    let fks = &d.from.as_ref()?.foreign_keys;
    if !fk_auto_name_collides(fks, old_name, &d.name) {
        return None;
    }
    let names: Vec<&str> = fks.iter().map(|f| f.name.as_str()).collect();
    Some(ManualTable {
        table: d.name.clone(),
        reason: format!(
            "{name}: rename 뒤 FK 자동 이름({old_name}_ibfk_N → {name}_ibfk_N)이 다른 FK 이름과 겹쳐 FK 를 식별할 수 없습니다 — 직접 작성하세요",
            name = d.name
        ),
        note: format!(
            "FK 자동 이름 보정이 기존 FK 이름과 겹쳐 보정하지 않았습니다 ({})",
            names.join(", ")
        ),
    })
}

/// 식이 컬럼 중 하나를 쓰는지: 따옴표 식별자로 판정한다 (문자열 안의 `이름` 은 빼고, 컬럼 이름은 대소문자 무시). 토큰으로 못 나누면 포함 여부로
fn uses_any(expr: Option<&str>, columns: &[&str]) -> bool {
    let Some(expr) = expr else {
        return false;
    };
    let idents: Option<Vec<String>> =
        quoted_identifiers(expr).map(|ids| ids.iter().map(|v| v.to_lowercase()).collect());
    columns.iter().any(|n| match &idents {
        Some(ids) => ids.contains(&n.to_lowercase()),
        None => expr.contains(&quote_ident(n)),
    })
}

/// 삭제되는 컬럼 이름을 rename 이 재사용할 때(겹침 허용), 그 컬럼을 쓰던 식 인덱스·생성 컬럼 식·다른 테이블 FK 는
/// 생성 DDL 이 다시 만들지 않으므로 DROP COLUMN 이 실패하거나 새 컬럼을 가리키게 된다. 테이블과 바뀌는 자식 테이블을 막는다
fn reused_name_dependents(
    base: &SchemaModel,
    tables: &[TableDiff],
    d: &TableDiff,
) -> Vec<ManualTable> {
    let Some(from) = &d.from else {
        return vec![];
    };
    let renamed_to: HashSet<&str> = d
        .columns
        .iter()
        .filter(|c| c.op == Op::Rename)
        .map(|c| c.name.as_str())
        .collect();
    let reused: Vec<&str> = d
        .columns
        .iter()
        .filter(|c| c.op == Op::Drop && renamed_to.contains(c.name.as_str()))
        .map(|c| c.name.as_str())
        .collect();
    if reused.is_empty() {
        return vec![];
    }
    let base_name = d.old_name.as_deref().unwrap_or(&d.name);
    let indexes = from
        .indexes
        .iter()
        .filter(|i| i.parts.iter().any(|p| uses_any(p.expr.as_deref(), &reused)))
        .map(|i| format!("인덱스 {}", i.name));
    let generated = from
        .columns
        .iter()
        .filter(|c| uses_any(c.generated.as_ref().map(|g| g.expr.as_str()), &reused))
        .map(|c| format!("생성 컬럼 {}", c.name));
    let expr_users: Vec<String> = indexes.chain(generated).collect();
    let children: Vec<&Table> = base
        .tables
        .iter()
        .filter(|t| references_columns(t, base_name, &reused))
        .collect();
    if expr_users.is_empty() && children.is_empty() {
        return vec![];
    }
    let child_users = children.iter().map(|t| format!("{} 의 FK", t.name));
    let users = expr_users
        .into_iter()
        .chain(child_users)
        .collect::<Vec<_>>()
        .join(", ");
    let reused = reused.join(", ");
    let reason = format!(
        "{}: 삭제되는 컬럼({reused}) 이름을 rename 이 다시 쓰는데 {users} 가 그 컬럼을 참조합니다 — 직접 작성하세요",
        d.name
    );
    let note = format!("삭제 컬럼 {reused} 을 참조하는 {users} 는 새 컬럼으로 옮겨지지 않습니다");
    let changed_children = children
        .iter()
        .map(|t| {
            tables
                .iter()
                .find(|x| x.old_name.as_deref() == Some(t.name.as_str()))
                .map_or(t.name.as_str(), |x| x.name.as_str())
        })
        .filter(|n| *n != d.name && tables.iter().any(|x| x.name == *n && x.op != Op::Add));
    std::iter::once(d.name.as_str())
        .chain(changed_children)
        .map(|table| ManualTable {
            table: table.to_owned(),
            reason: if table == d.name {
                reason.clone()
            } else {
                format!(
                    "{table}: 참조하는 {} 의 컬럼 rename 이 수동 확인이라 실행하지 않습니다 — 직접 작성하세요",
                    d.name
                )
            },
            note: note.clone(),
        })
        .collect()
}

/// t 의 FK 가 같은 스키마의 table 컬럼 중 하나를 참조하는지
fn references_columns(t: &Table, table: &str, columns: &[&str]) -> bool {
    t.foreign_keys.iter().any(|f| {
        f.ref_schema.is_none()
            && f.ref_table == table
            && f.ref_columns.iter().any(|c| columns.contains(&c.as_str()))
    })
}

/// FK 가 참조할 수 있는 표준 키: 참조 컬럼과 같은 컬럼(같은 순서)으로만 된 전체 길이 PRIMARY/UNIQUE.
/// MD(partial) 인덱스는 종류(Normal = INDEX|UNIQUE)·키 파트 상세를 모를 수 있어, 컬럼이 같으면 표준 키일 수 있다고 본다 (판정 불가 → 막지 않음)
fn is_standard_key(i: &Index, columns: &[String]) -> bool {
    let vague = lists(&i.unknown, IndexField::Kind) || lists(&i.unknown, IndexField::PartDetails);
    let is_key_kind = matches!(i.kind, IndexKind::Primary | IndexKind::Unique)
        || (vague && i.kind == IndexKind::Index);
    // `!p.length`: 없음·0·NaN 은 전체 길이다
    let is_full = |p: &IndexPart| vague || p.length.is_none_or(|l| l == 0.0 || l.is_nan());
    is_key_kind
        && i.parts.len() == columns.len()
        && i.parts
            .iter()
            .zip(columns)
            .all(|(p, c)| p.expr.is_none() && is_full(p) && p.column.as_deref() == Some(c.as_str()))
}

fn index_columns(i: Option<&Index>) -> impl Iterator<Item = &str> {
    i.into_iter()
        .flat_map(|i| i.parts.iter().filter_map(|p| p.column.as_deref()))
}

/// MySQL 8.4 기본값 restrict_fk_on_non_standard_key=ON 에서는 부모에 참조 컬럼과 정확히 같은 PRIMARY/UNIQUE 가 없으면 FK 추가가
/// error 6125 로, 그런 FK 가 쓰는 부모 인덱스 삭제가 error 1553 으로 실패한다 (8.0 은 둘 다 실행된다 — 8.4 실측).
/// TARGET 에 존재할 모든 FK(유지·재생성·신규) 중 TARGET 부모에 표준 키가 없는 것을, 생성 DDL 이 그 FK 를 추가(새 테이블·새·바뀐·
/// 재생성 FK)하거나 부모의 참조 컬럼 인덱스를 바꾸면 자식(바뀌는 경우)과 부모(바뀌는 경우)의 문장 전체를 수동 확인으로 묶는다
fn non_standard_fk_keys(target: &SchemaModel, tables: &[TableDiff]) -> Vec<ManualTable> {
    target
        .tables
        .iter()
        .flat_map(|child| child.foreign_keys.iter().map(move |fk| (child, fk)))
        .flat_map(|(child, fk)| non_standard_fk_key(target, tables, child, fk))
        .collect()
}

fn non_standard_fk_key(
    target: &SchemaModel,
    tables: &[TableDiff],
    child: &Table,
    fk: &ForeignKey,
) -> Vec<ManualTable> {
    let changed = |name: &str| {
        tables
            .iter()
            .find(|d| d.name == name && d.op != Op::Drop && !d.unparsed)
    };
    let parent = (fk.ref_schema.is_none() && !has_text(&child.parse_error))
        .then(|| target.tables.iter().find(|t| t.name == fk.ref_table))
        .flatten();
    let Some(parent) = parent else {
        return vec![];
    };
    if has_text(&parent.parse_error)
        || parent
            .indexes
            .iter()
            .any(|i| is_standard_key(i, &fk.ref_columns))
    {
        return vec![];
    }
    let c = changed(&child.name);
    let p = changed(&parent.name);
    let adds_fk = c.is_some_and(|c| {
        c.op == Op::Add
            || c.foreign_keys
                .iter()
                .any(|f| f.name == fk.name && matches!(f.op, Op::Add | Op::Modify))
    });
    let touches_key = p.is_some_and(|p| {
        matches!(p.op, Op::Modify | Op::Rename)
            && p.indexes.iter().any(|i| {
                (i.op != Op::Rename || !i.fields.is_empty())
                    && index_columns(i.from.as_ref())
                        .chain(index_columns(i.to.as_ref()))
                        .any(|col| fk.ref_columns.iter().any(|r| r == col))
            })
    });
    if !adds_fk && !touches_key {
        return vec![];
    }
    let label = format!("{}.{}", child.name, fk.name);
    let ref_columns = fk.ref_columns.join(", ");
    let note = format!(
        "8.4 restrict_fk_on_non_standard_key: FK {label} 는 참조 컬럼과 같은 UNIQUE/PRIMARY 키가 필요합니다 (8.0 은 실행 가능)"
    );
    let blocked: IndexSet<&str> = c
        .map(|_| child.name.as_str())
        .into_iter()
        .chain(touches_key.then_some(parent.name.as_str()))
        .collect();
    blocked
        .into_iter()
        .map(|table| ManualTable {
            table: table.to_owned(),
            reason: format!(
                "{table}: FK({label})가 참조하는 {}({ref_columns}) 에 TARGET 에서 같은 컬럼의 UNIQUE/PRIMARY 키가 없습니다. MySQL 8.4 restrict_fk_on_non_standard_key=ON(기본)에서 실패하고(FK 추가 error 6125, 부모 인덱스 삭제 error 1553), 8.0 은 실행 가능합니다 — FK 와 부모 키를 함께 확인해 직접 작성하세요",
                parent.name
            ),
            note: note.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::diff::diff_schemas;
    use crate::diff::tests::{col, fk, idx, model, renames, same, table, with};

    /// 조사 §5.2 LexError 포획 :27: 토큰으로 못 나누는 DEFAULT 식은 걸리지 않는다. 함수 이름은 toLowerCase 로 찍는다 (TS 탐침 I)
    #[test]
    fn nondeterministic_defaults_skip_lex_errors_and_lowercase() {
        let default =
            |name: &str, ty: &str, expr: &str| with(col(name, ty), json!({"default": expr}));
        let base = table(json!({"columns": [col("id", "int")]}));
        let target = table(json!({"columns": [
            col("id", "int"),
            default("u", "char(36)", "(UUID())"),
            default("r", "double", "(Rand() * `id`)"),
            default("s", "varchar(9)", "('unterminated"),
            default("n", "datetime", "(now())"),
            default("w", "varchar(9)", "uuid()"),
        ]}));
        same(
            &diff_schemas(&model(&[base]), &model(&[target]), &[]).manual_tables,
            r#"[{"table":"t","reason":"t: 비결정 함수 DEFAULT 식 컬럼(u(uuid), r(rand))을 기존 테이블에 추가하면 binlog 가 켜진 서버에서 error 1674 로 실패합니다 — 컬럼을 DEFAULT 없이 추가하고 값을 채운 뒤 ALTER COLUMN … SET DEFAULT 로 바꾸는 등 직접 작성하세요",
            "note":"비결정 함수(uuid·rand·sysdate·user 등) DEFAULT 식은 ADD COLUMN 때 행마다 다른 값이 되어 복제에 안전하지 않습니다 (error 1674)"}]"#,
        );
    }

    /// 표준 키(같은 컬럼의 PRIMARY/UNIQUE)가 없는 부모를 참조하는 새 FK 는 자식 문장을 막는다 (TS 탐침 J)
    #[test]
    fn non_standard_fk_key_blocks_new_child() {
        let parent = table(
            json!({"name": "p", "columns": [col("a", "int")], "indexes": [idx("ia", "INDEX", &["a"])]}),
        );
        let child = table(
            json!({"name": "c", "columns": [col("a", "int")], "foreignKeys": [fk("c_ibfk_1", &["a"], "p", &["a"])]}),
        );
        same(
            &diff_schemas(
                &model(std::slice::from_ref(&parent)),
                &model(&[parent, child]),
                &[],
            )
            .manual_tables,
            r#"[{"table":"c","reason":"c: FK(c.c_ibfk_1)가 참조하는 p(a) 에 TARGET 에서 같은 컬럼의 UNIQUE/PRIMARY 키가 없습니다. MySQL 8.4 restrict_fk_on_non_standard_key=ON(기본)에서 실패하고(FK 추가 error 6125, 부모 인덱스 삭제 error 1553), 8.0 은 실행 가능합니다 — FK 와 부모 키를 함께 확인해 직접 작성하세요",
            "note":"8.4 restrict_fk_on_non_standard_key: FK c.c_ibfk_1 는 참조 컬럼과 같은 UNIQUE/PRIMARY 키가 필요합니다 (8.0 은 실행 가능)"}]"#,
        );
    }

    /// rename 뒤 FK 자동 이름이 다른 FK 이름과 겹치면 수동 확인이다 (TS 탐침 K)
    #[test]
    fn fk_auto_name_collision_blocks_renamed_table() {
        let t = |name: &str| {
            table(
                json!({"name": name, "columns": [col("a", "int"), col("b", "int")],
                "foreignKeys": [fk("c_ibfk_1", &["a"], "p", &["a"]), fk("c2_ibfk_1", &["b"], "p", &["a"])]}),
            )
        };
        let mapping = renames(r#"[{"kind":"table","from":"c","to":"c2"}]"#);
        same(
            &diff_schemas(&model(&[t("c")]), &model(&[t("c2")]), &mapping).manual_tables,
            r#"[{"table":"c2","reason":"c2: rename 뒤 FK 자동 이름(c_ibfk_N → c2_ibfk_N)이 다른 FK 이름과 겹쳐 FK 를 식별할 수 없습니다 — 직접 작성하세요",
            "note":"FK 자동 이름 보정이 기존 FK 이름과 겹쳐 보정하지 않았습니다 (c_ibfk_1, c2_ibfk_1)"}]"#,
        );
    }

    /// 표준 키: prefix 길이는 0·없음만 전체 길이다(`!p.length`). MD 인덱스의 종류·키 파트 미상(vague)은 INDEX 도 표준 키일 수 있다고 본다
    #[test]
    fn standard_key_rules() {
        let key = |extra: serde_json::Value| {
            serde_json::from_value(with(idx("k", "UNIQUE", &["a"]), extra)).unwrap()
        };
        let columns = ["a".to_owned()];
        assert!(super::is_standard_key(&key(json!({})), &columns));
        assert!(super::is_standard_key(
            &key(json!({"parts": [{"column": "a", "length": 0, "desc": false}]})),
            &columns
        ));
        assert!(!super::is_standard_key(
            &key(json!({"parts": [{"column": "a", "length": 10, "desc": false}]})),
            &columns
        ));
        assert!(!super::is_standard_key(
            &key(json!({"kind": "INDEX"})),
            &columns
        ));
        assert!(super::is_standard_key(
            &key(json!({"kind": "INDEX", "unknown": ["kind"]})),
            &columns
        ));
        assert!(super::is_standard_key(
            &key(
                json!({"unknown": ["partDetails"], "parts": [{"column": "a", "length": 10, "desc": false}]})
            ),
            &columns
        ));
        assert!(!super::is_standard_key(&key(json!({})), &["b".to_owned()]));
    }
}
