//! 테이블 밖 객체 비교: 뷰·MV, 함수·프로시저, 시퀀스, 타입, 확장. rename 매핑이 없어 이름 그대로 짝짓는다
//! (함수·프로시저 이름은 `fname(identity 인자 타입)` 이라 오버로드끼리 따로 짝지어진다)
use std::collections::{HashMap, HashSet};

use super::rewrite::Renames;
use super::{changed, object_fields, sorted};
use crate::diff::{Change, Named, match_by_name};
use crate::pg::model::{
    PgExtension, PgOwnedBy, PgRoutine, PgSequence, PgType, PgTypeVariant, PgView,
};

fn by_name<T: Named + Clone>(
    base: &[T],
    target: &[T],
    fields: impl FnMut(&T, &T) -> Vec<String>,
) -> Vec<Change<T>> {
    match_by_name(base, target, &HashMap::new(), &HashSet::new(), fields).into_changes()
}

/// 컬럼 코멘트·MV 인덱스는 순서를 비교하지 않는다
pub(super) fn diff_views(base: &[PgView], target: &[PgView]) -> Vec<Change<PgView>> {
    let comments = |v: &PgView| {
        let list = v.column_comments.iter();
        sorted(
            list.map(|c| (c.column.clone(), c.comment.clone()))
                .collect(),
        )
    };
    let indexes = |v: &PgView| {
        let list = v.indexes.iter();
        sorted(
            list.map(|i| (i.name.clone(), i.table.clone(), i.def.clone()))
                .collect(),
        )
    };
    by_name(base, target, |a, b| {
        object_fields(
            (&a.parse_error, &a.raw_ddl),
            (&b.parse_error, &b.raw_ddl),
            || {
                changed(&[
                    ("kind", a.kind != b.kind),
                    ("options", a.options != b.options),
                    ("checkOption", a.check_option != b.check_option),
                    ("body", a.body != b.body),
                    ("comment", a.comment != b.comment),
                    ("columnComments", comments(a) != comments(b)),
                    ("indexes", indexes(a) != indexes(b)),
                ])
            },
        )
    })
}

pub(super) fn diff_routines(base: &[PgRoutine], target: &[PgRoutine]) -> Vec<Change<PgRoutine>> {
    by_name(base, target, |a, b| {
        object_fields(
            (&a.parse_error, &a.raw_ddl),
            (&b.parse_error, &b.raw_ddl),
            || changed(&[("def", a.def != b.def)]),
        )
    })
}

/// `ownedBy` 는 BASE 쪽에 테이블·컬럼 rename 을 반영해 견준다. 시퀀스 이름 자체는 고치지 않는다 —
/// PG 는 테이블·컬럼 RENAME 때 시퀀스(identity·serial) 이름을 바꾸지 않는다
pub(super) fn diff_sequences(
    base: &[PgSequence],
    target: &[PgSequence],
    renames: &Renames,
) -> Vec<Change<PgSequence>> {
    by_name(base, target, |a, b| {
        object_fields(
            (&a.parse_error, &a.raw_ddl),
            (&b.parse_error, &b.raw_ddl),
            || {
                let owned_by = a.owned_by.as_ref().map(|o| PgOwnedBy {
                    table: renames.table_name(&o.table),
                    column: renames.column_name(&o.table, &o.column),
                });
                changed(&[
                    ("dataType", a.data_type != b.data_type),
                    ("start", a.start != b.start),
                    ("increment", a.increment != b.increment),
                    ("min", a.min != b.min),
                    ("max", a.max != b.max),
                    ("cache", a.cache != b.cache),
                    ("cycle", a.cycle != b.cycle),
                    ("ownedBy", owned_by != b.owned_by),
                ])
            },
        )
    })
}

/// enum 끼리는 라벨(순서 포함)만, 그 밖에는 정의 글과 뒤따르는 문장(순서 무시)을 견준다
pub(super) fn diff_types(base: &[PgType], target: &[PgType]) -> Vec<Change<PgType>> {
    let is_enum = |t: &PgType| t.type_kind == PgTypeVariant::Enum;
    by_name(base, target, |a, b| {
        object_fields(
            (&a.parse_error, &a.raw_ddl),
            (&b.parse_error, &b.raw_ddl),
            || {
                if is_enum(a) && is_enum(b) {
                    changed(&[("labels", a.labels != b.labels)])
                } else {
                    changed(&[
                        ("def", a.def != b.def),
                        ("extra", sorted(a.extra.clone()) != sorted(b.extra.clone())),
                    ])
                }
            },
        )
    })
}

pub(super) fn diff_extensions(
    base: &[PgExtension],
    target: &[PgExtension],
) -> Vec<Change<PgExtension>> {
    by_name(base, target, |a, b| {
        changed(&[("schema", a.schema != b.schema)])
    })
}
