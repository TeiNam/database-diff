//! MySQL 이 키를 저장하는 순서 (sql_table.cc sort_keys, 8.0.46·8.4.11 실측): UNIQUE(PRIMARY 포함) 먼저 — 그 안에서 NULL 허용 파트가 없는 것, PRIMARY,
//! 길이 있는 파트가 없는 것, VIRTUAL 이 아닌 것 순 — 그다음 일반 인덱스: FULLTEXT 가 아닌 것, VIRTUAL 이 아닌 것 순. 같은 무리 안은 원래 순서.
//! VIRTUAL 키: VIRTUAL 생성 컬럼이나 함수 식 파트가 하나라도 든 키 (STORED 생성 컬럼은 일반 컬럼과 같다).
//! 함수 식 파트의 NULL 허용은 식에 따라 다르므로 짐작하지 않는다 (IFNULL(a,0) 은 NOT NULL, NULLIF(a,0) 은 NULL 허용 — 리뷰 1회차 F6): 컬럼 파트에 NULL 허용이
//! 있으면 NULL 허용이고, 아니면 모른다. 모르는 값에 따라 순서가 갈리는 두 키는 둘 다 문장 앞부터 있던 키이고 순서를 정하는 속성이 그대로면 원래 순서를 지킨다
//! (MySQL 이 정렬한 목록이다). 그 밖에는 MySQL 과 같은 순서를 정할 수 없어 RE_EXPORT 로 거부한다. ctx 가 없으면(CREATE TABLE) 모든 키가 새 키다.
//! 이 비교는 전순서가 아니어서 (원래 순서를 지키는 규칙이 추이적이지 않다) node 24 의 V8 정렬을 그대로 옮긴 v8_sort 로 정렬한다 (판정 9)
use std::cmp::Ordering;

use super::columns::ColumnLookup;
use super::expr_columns;
use super::v8_sort::v8_sort;
use crate::apply::auto_index::IndexRename;
use crate::apply::state::same_name;
use crate::apply::types::{RE_EXPORT, fail};
use crate::error::CoreError;
use crate::model::{Column, Index, IndexKind, Table};

/// ALTER TABLE 의 문장 앞 정보. TS 의 existing(키 객체 집합)은 자리로 센다: t.indexes 의 앞 existing 개가 문장 앞부터 있던 키다
/// (add_keys 는 plan 이 남긴 키 뒤에 붙이기만 한다 — 부르는 쪽은 plan.kept.len() 을 넘긴다)
#[derive(Debug, Clone, Copy)]
pub struct KeyOrderContext<'a> {
    /// 문장 앞 테이블
    pub before: &'a Table,
    /// 문장 앞 컬럼 (ALTER 는 컬럼 절이 없는 문장에서 컬럼을 옮겨 써 before.columns 가 비어 있다 — alter_table::check_keys)
    pub before_columns: &'a [Column],
    /// t.indexes 앞에서부터 문장 앞부터 있던 키의 수
    pub existing: usize,
    /// 이 문장의 RENAME INDEX (쓴 차례)
    pub renames: &'a [IndexRename],
}

/// 함수 식 파트만 있어 NULL 허용을 모르는 UNIQUE 키의 rank[1]
const UNKNOWN_NULL: i8 = -1;
type KeyRank = [i8; 5];

/// 키를 MySQL 이 저장하는 순서로 (입력 테이블은 그대로다). 제품 경로는 index_order + reorder_indexes 이고 이 함수는 시험에서만 쓴다
#[cfg(test)]
pub fn sort_indexes(t: &Table, ctx: Option<&KeyOrderContext<'_>>) -> Result<Vec<Index>, CoreError> {
    let at = index_order(t, ctx)?;
    Ok(at
        .into_iter()
        .filter_map(|k| t.indexes.get(k).cloned())
        .collect())
}

/// t 의 키를 order(index_order 의 자리) 차례로 옮겨 놓는다 — 문장마다 키를 복사하지 않는다
pub fn reorder_indexes(t: Table, order: &[usize]) -> Table {
    let mut slots: Vec<Option<Index>> = t.indexes.into_iter().map(Some).collect();
    let indexes = order
        .iter()
        .filter_map(|&k| slots.get_mut(k)?.take())
        .collect();
    Table { indexes, ..t }
}

/// MySQL 이 저장하는 차례로 놓은 t.indexes 의 자리
pub fn index_order(t: &Table, ctx: Option<&KeyOrderContext<'_>>) -> Result<Vec<usize>, CoreError> {
    // 키 파트마다 컬럼 목록을 훑지 않는다 (리뷰 4회차 M-2)
    let mut columns = ColumnLookup::new(&t.name, &t.columns);
    let ranks: Vec<KeyRank> = t
        .indexes
        .iter()
        .map(|i| key_rank(&mut columns, i))
        .collect();
    let count = ranks.len();
    let unknown: Vec<usize> = (0..count)
        .filter(|&a| ranks[a][1] == UNKNOWN_NULL)
        .collect();
    let mut keys = KeyOrder {
        t,
        ctx: ctx.copied(),
        ranks,
        columns,
        before: None,
        stable: vec![None; count],
    };
    // 모르는 값이 든 키는 모든 키와 먼저 견준다 — 거부 여부가 정렬이 어떤 쌍을 견주는지에 달리지 않게. 거부는 대칭이라 정렬 중에는 거부가 없다
    for a in unknown {
        for b in (0..count).filter(|&b| b != a) {
            keys.order(a, b)?;
        }
    }
    let mut at: Vec<usize> = (0..count).collect();
    v8_sort(&mut at, |a, b| {
        Ok::<bool, CoreError>(keys.order(a, b)? == Ordering::Less)
    })?;
    Ok(at)
}

struct KeyOrder<'a> {
    t: &'a Table,
    ctx: Option<KeyOrderContext<'a>>,
    ranks: Vec<KeyRank>,
    columns: ColumnLookup<'a>,
    /// 문장 앞 테이블의 컬럼 조회 (원래 순서를 따질 때만 만든다)
    before: Option<ColumnLookup<'a>>,
    /// 키 자리 → 원래 순서를 지킬 수 있는가 (TS memo)
    stable: Vec<Option<bool>>,
}

impl KeyOrder<'_> {
    /// 키 자리 a·b 의 순서 (TS 비교 함수의 부호). 같은 무리 안은 원래 순서다
    fn order(&mut self, a: usize, b: usize) -> Result<Ordering, CoreError> {
        let (ra, rb) = (self.ranks[a], self.ranks[b]);
        let by_rank = |x: KeyRank, y: KeyRank| x.cmp(&y).then(a.cmp(&b));
        // 모르는 값이 없으면 결과가 하나다
        if ra[1] != UNKNOWN_NULL && rb[1] != UNKNOWN_NULL {
            return Ok(by_rank(ra, rb));
        }
        let outcomes: Vec<Ordering> = rank_options(ra)
            .into_iter()
            .flat_map(|x| rank_options(rb).into_iter().map(move |y| by_rank(x, y)))
            .collect();
        if outcomes.iter().all(|o| *o == outcomes[0]) {
            return Ok(outcomes[0]);
        }
        if self.is_stable(a) && self.is_stable(b) {
            return Ok(a.cmp(&b));
        }
        let (name_a, name_b) = (&self.t.indexes[a].name, &self.t.indexes[b].name);
        fail(format!(
            "UNIQUE 키 `{name_a}`·`{name_b}` 의 순서가 함수 식의 NULL 허용 여부에 달려 MySQL 과 같은 키 순서를 정할 수 없습니다 (식의 NULL 허용은 짐작하지 않습니다) — {RE_EXPORT}"
        ))
    }

    fn is_stable(&mut self, k: usize) -> bool {
        if let Some(known) = self.stable[k] {
            return known;
        }
        let known = self.keeps_order(k);
        self.stable[k] = Some(known);
        known
    }

    /// 문장 앞부터 있던 키이고 순서를 정하는 속성이 문장 앞과 같다
    fn keeps_order(&mut self, k: usize) -> bool {
        let Some(ctx) = self.ctx.filter(|c| k < c.existing) else {
            return false;
        };
        let t = self.t;
        let i = &t.indexes[k];
        let Some(old) = index_before(&ctx, i) else {
            return false;
        };
        let before = self
            .before
            .get_or_insert_with(|| ColumnLookup::new(&ctx.before.name, ctx.before_columns));
        order_shape(before, old) == order_shape(&mut self.columns, i)
    }
}

fn key_rank(columns: &mut ColumnLookup<'_>, i: &Index) -> KeyRank {
    // 식 파트는 None — 키 파트마다 컬럼을 한 번만 찾는다
    let part_columns: Vec<Option<&Column>> = i
        .parts
        .iter()
        .map(|p| p.column.as_deref().and_then(|n| columns.get(n)))
        .collect();
    let is_virtual = i.parts.iter().zip(&part_columns).any(|(p, c)| {
        p.column.is_none()
            || c.and_then(|c| c.generated.as_ref())
                .is_some_and(|g| !g.stored)
    });
    if !matches!(i.kind, IndexKind::Primary | IndexKind::Unique) {
        return [
            1,
            i8::from(i.kind == IndexKind::Fulltext),
            i8::from(is_virtual),
            0,
            0,
        ];
    }
    let nullable = match part_columns.iter().any(|c| c.is_some_and(|c| c.nullable)) {
        true => 1,
        false if i.parts.iter().any(|p| p.column.is_none()) => UNKNOWN_NULL,
        false => 0,
    };
    let has_length = i.parts.iter().any(|p| p.length.is_some());
    [
        0,
        nullable,
        i8::from(i.kind != IndexKind::Primary),
        i8::from(has_length),
        i8::from(is_virtual),
    ]
}

/// 모르는 NULL 허용을 0·1 로 채운 경우들
fn rank_options(r: KeyRank) -> Vec<KeyRank> {
    if r[1] != UNKNOWN_NULL {
        return vec![r];
    }
    [0, 1]
        .into_iter()
        .map(|nullable| {
            let mut option = r;
            option[1] = nullable;
            option
        })
        .collect()
}

/// 순서를 정하는 키 속성: 파트마다 컬럼의 타입·NULL 허용·생성 컬럼 여부·길이, 식 파트는 식과 식이 쓰는 컬럼의 정의 (식의 NULL 허용은 그 컬럼에 달렸다).
/// 함수 인덱스가 쓰는 컬럼은 지우거나 이름을 바꿀 수 없어 (3837) 같은 이름으로 찾는다. TS 는 JSON 문자열로 견주는데 이 구조와 같은 것을 가른다
#[derive(PartialEq)]
struct Shape<'c> {
    kind: IndexKind,
    parts: Vec<PartShape<'c>>,
}

#[derive(PartialEq)]
enum PartShape<'c> {
    /// 식과 식이 쓰는 컬럼 (expr_columns 차례, 없는 컬럼은 None)
    Expr(Option<&'c str>, Vec<Option<ColumnShape<'c>>>),
    /// 컬럼 (없으면 None) 과 길이를 썼는가
    Column(Option<ColumnShape<'c>>, bool),
}

#[derive(PartialEq)]
struct ColumnShape<'c> {
    r#type: &'c str,
    nullable: bool,
    /// 생성 컬럼이면 STORED 인가 (TS `generated?.stored ?? null`)
    stored: Option<bool>,
}

fn order_shape<'c>(columns: &mut ColumnLookup<'c>, i: &'c Index) -> Shape<'c> {
    let mut column = |name: &str| {
        columns.get(name).map(|c| ColumnShape {
            r#type: &c.r#type,
            nullable: c.nullable,
            stored: c.generated.as_ref().map(|g| g.stored),
        })
    };
    let mut parts = Vec::with_capacity(i.parts.len());
    for p in &i.parts {
        let part = match &p.column {
            Some(name) => PartShape::Column(column(name), p.length.is_some()),
            None => {
                let used = expr_columns(p.expr.as_deref().unwrap_or_default());
                PartShape::Expr(p.expr.as_deref(), used.iter().map(|n| column(n)).collect())
            }
        };
        parts.push(part);
    }
    Shape {
        kind: i.kind,
        parts,
    }
}

/// 지금 키의 문장 앞 정의: RENAME INDEX 를 거꾸로 따라가 문장 앞 이름으로 찾는다
fn index_before<'a>(ctx: &KeyOrderContext<'a>, i: &Index) -> Option<&'a Index> {
    let mut name = i.name.as_str();
    for r in ctx.renames.iter().rev() {
        if same_name(&r.to, name) {
            name = &r.old;
        }
    }
    ctx.before.indexes.iter().find(|b| same_name(&b.name, name))
}
