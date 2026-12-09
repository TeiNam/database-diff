//! card-bundle.ts: 객체 카드 복사 묶음. 그 객체의 문장과, 그 문장들이 새 BASE DB 에서 단독으로 성공하는 데 필요한 다른 객체 문장이다
//! (전체 DDL 순서의 부분 집합). TS 의 `Set<Statement>`(객체 동일성)는 입력 배열의 자리로 가른다 (조사 §5.2)
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{read_arg, to_json};
use crate::ddl::{Kind, Statement};
use crate::diff::{Change, Op, SchemaDiff, TableDiff, has_text, routine_name_key, sorted_utf16};
use crate::error::CoreError;
use crate::model::{Column, Table};

/// 테이블과 뷰는 같은 이름 공간을 쓴다 (함수·프로시저는 각자 별개). PG 는 MV·시퀀스도 같은 이름 공간(pg_class)이다
fn is_relation(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Table | Kind::View | Kind::MaterializedView | Kind::Sequence
    )
}

fn lists(names: &Option<Vec<String>>, name: &str) -> bool {
    names
        .as_ref()
        .is_some_and(|names| names.iter().any(|n| n == name))
}

/// 다른 테이블을 바꾸거나 지우는 문장: 그 테이블을 참조하는 FK 가 먼저 풀려야 성공한다 (error 3780·3730).
/// 들어오는 FK 가 쓰는 컬럼·키를 건드리지 않는 변경(keeps_incoming_fks — 컬럼 추가 등)은 빼서, 부모 카드가 자식 FK 만 지우지 않게 한다
fn blocks_incoming_fks(st: &Statement) -> bool {
    st.kind == Kind::Table
        && st.op != Op::Add
        && st.fk_drops.is_none()
        && st.fk_adds.is_none()
        && st.keeps_incoming_fks != Some(true)
}

/// 들어오는 FK(카드에 해제 문장이 생기는 FK: 삭제되는 테이블의 FK 전부, 바뀌는 테이블의 삭제·변경 FK)와 충돌하지 않는 변경 테이블 (TARGET 이름).
/// rename 된 테이블도 본 ALTER 는 같은 규칙으로 본다 — 들어오는 FK 의 참조 테이블은 BASE 이름이라 그 테이블의 BASE 이름(old_name)으로
/// 찾는다 (맞바꾸기면 물리 테이블을 따라간다). RENAME TABLE 자체는 MySQL 이 FK 참조를 옮기므로 충돌이 아니다 (15·16회차, 17회차 4).
/// 충돌: 테이블 삭제, 파싱 실패, 파티션·옵션(COMMENT 제외 — 엔진·문자셋 변환 등) 변경, 참조 컬럼의 삭제와 FK 를 유지할 수 없는
/// 변경(타입·문자셋·콜레이션·NULL 성 등 FK_KEEPING_FIELDS 밖), 참조 컬럼을 담은 인덱스의 삭제·변경·rename. 참조 컬럼의 단순 rename·
/// COMMENT·DEFAULT 변경·위치 이동은 InnoDB 가 자식 FK 를 유지·따라 옮긴다 (8.4 실측, 14회차 2). fk-retype 묶음은 depends 로 따로 묶인다
pub fn incoming_fk_safe_tables(diff: &SchemaDiff) -> HashSet<String> {
    // BASE 테이블 → 들어오는 FK 의 참조 컬럼
    let mut referenced: HashMap<&str, HashSet<&str>> = HashMap::new();
    for d in &diff.tables {
        let fks: Vec<_> = if d.op == Op::Drop {
            d.from.iter().flat_map(|t| &t.foreign_keys).collect()
        } else {
            let changed = d
                .foreign_keys
                .iter()
                .filter(|f| matches!(f.op, Op::Drop | Op::Modify));
            changed.filter_map(|f| f.from.as_ref()).collect()
        };
        for fk in fks.into_iter().filter(|fk| fk.ref_schema.is_none()) {
            let cols = referenced.entry(&fk.ref_table).or_default();
            cols.extend(fk.ref_columns.iter().map(String::as_str));
        }
    }
    diff.tables
        .iter()
        .filter(|d| matches!(d.op, Op::Modify | Op::Rename))
        .filter(|d| {
            let base = d.old_name.as_deref().unwrap_or(&d.name);
            !conflicts_with_incoming(d, referenced.get(base))
        })
        .map(|d| d.name.clone())
        .collect()
}

/// 참조 컬럼에서 바뀌어도 자식 FK 가 유지되는 속성 (rename 은 op 로 따로 본다)
const FK_KEEPING_FIELDS: [&str; 2] = ["comment", "default"];

fn keeps_fk(c: &Change<Column>) -> bool {
    matches!(c.op, Op::Modify | Op::Rename)
        && c.fields
            .iter()
            .all(|f| FK_KEEPING_FIELDS.contains(&f.as_str()))
}

fn conflicts_with_incoming(d: &TableDiff, cols: Option<&HashSet<&str>>) -> bool {
    let Some(cols) = cols else {
        return false;
    };
    let parse_failed = |t: &Option<Table>| t.as_ref().is_some_and(|t| has_text(&t.parse_error));
    if d.unparsed || parse_failed(&d.from) || parse_failed(&d.to) || d.partition.is_some() {
        return true;
    }
    if d.options.iter().any(|o| o.key != "COMMENT") {
        return true;
    }
    let hits = |name: Option<&str>| name.is_some_and(|n| cols.contains(n));
    let column_hit = d
        .columns
        .iter()
        .any(|c| c.op != Op::Add && hits(c.from.as_ref().map(|f| f.name.as_str())) && !keeps_fk(c));
    column_hit
        || d.indexes.iter().any(|i| {
            let parts = i.from.iter().flat_map(|f| &f.parts);
            i.op != Op::Add && parts.into_iter().any(|p| hits(p.column.as_deref()))
        })
}

/// objectStatements 의 결과: 고른 문장의 입력 자리(오름차순)와 함께 들어간 다른 객체 이름 (이름순).
/// TS 래퍼(packages/core/src/rust/ddl.ts)가 자리로 입력 문장 객체를 되찾는다
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bundle {
    pub indices: Vec<usize>,
    pub dependencies: Vec<String>,
}

/// stmts: 전체 DDL. 카드 객체 이름은 대소문자를 구분한다 (판정 8). 문장은 자리로 가른다 — 값이 같은 두 문장도 다른 문장이다.
/// 의존 매칭은 문장이 다루는 모든 이름(Statement::names — 얽힌 rename 은 related 로 여러 테이블을 묶는다)으로 한다
pub fn object_statements(stmts: &[Statement], kind: Kind, name: &str) -> Bundle {
    let card = Card { stmts };
    let is_own = |st: &Statement| {
        st.kind == kind && (st.object == name || st.names().iter().any(|n| n == name))
    };
    let mut picked = vec![false; stmts.len()];
    let mut queue: Vec<usize> = vec![];
    let own = (0..stmts.len()).filter(|&i| is_own(&stmts[i])).collect();
    pick(own, &mut picked, &mut queue);
    // TS 처럼 나중에 넣은 문장부터 꺼낸다 (고르는 문장의 집합은 꺼내는 순서와 무관하다)
    while let Some(i) = queue.pop() {
        for list in card.needed(i) {
            pick(list, &mut picked, &mut queue);
        }
    }
    let indices: Vec<usize> = (0..stmts.len()).filter(|&i| picked[i]).collect();
    let mut seen = HashSet::new();
    let others = indices
        .iter()
        .map(|&i| &stmts[i])
        .filter(|st| !is_own(st))
        .map(|st| st.object.clone())
        .filter(|o| seen.insert(o.clone()))
        .collect();
    Bundle {
        indices,
        dependencies: sorted_utf16(others),
    }
}

/// objectStatementsMany 의 대상 카드 하나 (TS `{ kind, name }`, 다른 키는 읽지 않는다)
#[derive(Debug, Deserialize)]
struct CardTarget {
    kind: Kind,
    name: String,
}

/// `objectStatementsMany(stmts, targets)` (ddl.rs dispatch): 문장 배열을 한 번만 읽고 대상마다 object_statements 를 부른다 — 결과는 대상 차례다.
/// 웹 diff 화면이 카드마다 objectStatements 를 부르면 문장 배열 전체가 카드 수만큼 경계를 넘어 카드 × 문장이 든다 (최종 리뷰 I-1)
pub fn object_statements_many_call(
    name: &str,
    stmts: &Value,
    targets: &Value,
) -> Result<Value, CoreError> {
    let stmts: Vec<Statement> = read_arg(name, stmts)?;
    let targets: Vec<CardTarget> = read_arg(name, targets)?;
    let bundles: Vec<Bundle> = targets
        .iter()
        .map(|t| object_statements(&stmts, t.kind, &t.name))
        .collect();
    to_json(name, &bundles)
}

/// 아직 고르지 않은 문장을 고르고 반복 대기열에 넣는다 (TS pick)
fn pick(list: Vec<usize>, picked: &mut [bool], queue: &mut Vec<usize>) {
    for i in list {
        if !picked[i] {
            picked[i] = true;
            queue.push(i);
        }
    }
}

struct Card<'a> {
    stmts: &'a [Statement],
}

impl Card<'_> {
    fn where_(&self, keep: impl Fn(&Statement) -> bool) -> Vec<usize> {
        (0..self.stmts.len())
            .filter(|&i| keep(&self.stmts[i]))
            .collect()
    }

    fn of_table(&self, t: &str) -> Vec<usize> {
        self.where_(|st| {
            st.kind == Kind::Table && (st.object == t || st.names().iter().any(|n| n == t))
        })
    }

    /// 포함 관계 닫힘: 카드에 테이블 문장이 하나라도 들어가면 그 테이블의 문장 전부(FK 해제·재추가 포함, DROP TABLE 제외)를 넣는다.
    /// FK 해제 없이 FK 컬럼을 바꾸는 ALTER 는 실패하고(error 1828·1553), 생성만 넣고 FK 추가를 빼면 TARGET 과 다른 테이블이 된다.
    /// 넣은 문장의 의존(FK 부모, fk-retype 묶음, 들어오는 FK 해제 …)은 고정점 반복이 다시 넓힌다
    fn closure(&self, t: &str) -> Vec<usize> {
        let of = self.of_table(t);
        of.into_iter()
            .filter(|&i| !is_plain_drop(&self.stmts[i]))
            .collect()
    }

    fn closure_all(&self, names: &[String]) -> Vec<usize> {
        names.iter().flat_map(|t| self.closure(t)).collect()
    }

    /// 이 테이블을 참조하는 다른 테이블의 FK 해제. 삭제되는 테이블은 해제 문장만, 남는 테이블은 재추가까지 그 테이블 문장 전부
    fn incoming(&self, t: &str) -> Vec<usize> {
        let releasing = self.where_(|st| {
            st.kind == Kind::Table && !st.names().iter().any(|n| n == t) && lists(&st.fk_drops, t)
        });
        releasing
            .into_iter()
            .flat_map(|i| {
                let st = &self.stmts[i];
                if st.op == Op::Drop {
                    vec![i]
                } else {
                    self.of_table(&st.object)
                }
            })
            .collect()
    }

    /// 뷰 본문이 참조하는 객체의 생성·변경 문장. 참조는 뷰 생성 순서와 같은 토큰 기반 판정이다 (object_references). FROM/JOIN 참조(reads)는
    /// 테이블·뷰 문장만, 함수 호출(calls, 대소문자 무시)은 함수 문장만 묶는다 — 함수 f() 만 부르는 뷰에 테이블 f 의 DROP COLUMN 을 넣지 않는다.
    /// 자기 자신(같은 종류·이름)만 빼므로 같은 이름의 함수를 부르는 뷰는 그 함수 생성을 포함한다
    fn used(&self, view: &Statement) -> Vec<usize> {
        let reads: HashSet<&str> = view.reads.iter().flatten().map(String::as_str).collect();
        let calls: HashSet<String> = view
            .calls
            .iter()
            .flatten()
            .map(|c| routine_name_key(c))
            .collect();
        let is_used = |st: &Statement| {
            if is_relation(st.kind) {
                st.names().iter().any(|n| reads.contains(n.as_str()))
            } else {
                st.kind == Kind::Function && calls.contains(&routine_name_key(&st.object))
            }
        };
        let users = self.where_(|st| {
            !(st.kind == view.kind && st.object == view.object) && st.op != Op::Drop && is_used(st)
        });
        users
            .into_iter()
            .flat_map(|i| {
                let st = &self.stmts[i];
                if st.kind == Kind::Table {
                    self.closure_all(st.names())
                } else {
                    vec![i]
                }
            })
            .collect()
    }

    /// 이름 N 을 차지하는(생성·rename into) 문장 앞에 N 을 비워야 하는 문장: 같은 이름 공간(테이블·뷰는 공유, 함수·프로시저는 별개)의
    /// 다른 종류 객체 삭제(테이블↔뷰 교체)와 N 을 다른 이름으로 옮기는 테이블 rename. 빠지면 단독 실행 때 'already exists'·'is not VIEW'
    /// 로 실패한다. 다른 이름 공간의 삭제를 넣으면 무관한 객체를 지운다 (테이블 p 삭제 + 프로시저 p 추가). TS `o !== st` 는 자리로 가른다
    fn freeing(&self, at: usize) -> Vec<usize> {
        let st = &self.stmts[at];
        if !is_relation(st.kind) {
            return vec![];
        }
        let names = st.names();
        (0..self.stmts.len())
            .filter(|&i| i != at)
            .filter(|&i| {
                let o = &self.stmts[i];
                is_relation(o.kind)
                    && names.iter().any(|n| {
                        (o.op == Op::Drop && o.kind != st.kind && o.names().contains(n))
                            || lists(&o.frees, n)
                    })
            })
            .collect()
    }

    /// TS 고정점 반복 본문의 규칙 6개 (같은 순서로 고른다)
    fn needed(&self, at: usize) -> Vec<Vec<usize>> {
        let st = &self.stmts[at];
        let mut out = vec![];
        if let Some(depends) = &st.depends {
            out.extend(depends.iter().map(|t| self.of_table(t)));
        }
        if st.kind == Kind::Table && !is_plain_drop(st) {
            out.push(self.closure_all(st.names()));
        }
        if let Some(adds) = &st.fk_adds {
            out.push(self.closure_all(adds));
        }
        if blocks_incoming_fks(st) {
            out.push(st.names().iter().flat_map(|t| self.incoming(t)).collect());
        }
        if matches!(st.kind, Kind::View | Kind::MaterializedView)
            && st.op != Op::Drop
            && !st.body.comment
        {
            out.push(self.used(st));
        }
        if st.op != Op::Drop {
            out.push(self.freeing(at));
        }
        out
    }
}

/// FK 해제가 없는 삭제 문장 (DROP TABLE): 포함 관계 닫힘에서 뺀다
fn is_plain_drop(st: &Statement) -> bool {
    st.op == Op::Drop && st.fk_drops.is_none()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn table(object: &str, op: &str) -> serde_json::Value {
        json!({"object": object, "kind": "table", "op": op, "sql": format!("CREATE TABLE `{object}` (`id` int)"), "comment": false})
    }

    fn statements(values: Vec<serde_json::Value>) -> Vec<Statement> {
        serde_json::from_value(serde_json::Value::Array(values)).unwrap()
    }

    /// 탐침 risk.out card: 표·함수 셋과 그것을 읽고 부르는 뷰
    fn view_case() -> Vec<Statement> {
        statements(vec![
            table("｡", "add"),
            table("😀", "add"),
            json!({"object": "f", "kind": "function", "op": "add", "sql": "CREATE FUNCTION `f`() RETURNS int RETURN 1", "comment": false}),
            json!({"object": "v", "kind": "view", "op": "add", "sql": "CREATE OR REPLACE VIEW `v` AS select 1", "comment": false, "reads": ["｡", "😀"], "calls": ["F"]}),
        ])
    }

    /// 조사 §5.2 card-bundle.ts:95: dependencies 는 기본 sort() — UTF-16 코드 단위 순서다 ('😀' U+D83D… 가 '｡' U+FF61 보다 앞, TS 탐침 card sort)
    #[test]
    fn dependencies_sort_by_utf16() {
        let bundle = object_statements(&view_case(), Kind::View, "v");
        assert_eq!(bundle.indices, [0, 1, 2, 3]);
        assert_eq!(bundle.dependencies, ["f", "😀", "｡"]);
    }

    /// 판정 8 (조사 §7-10): 카드 객체 이름은 대소문자를 구분한다. 뷰의 함수 호출(calls)만 대소문자를 무시한다 (TS 탐침 card case)
    #[test]
    fn own_name_is_case_sensitive() {
        let stmts = view_case();
        let upper = object_statements(&stmts, Kind::Function, "F");
        assert!(upper.indices.is_empty() && upper.dependencies.is_empty());
        let lower = object_statements(&stmts, Kind::Function, "f");
        assert_eq!(lower.indices, [2]);
        assert!(lower.dependencies.is_empty());
    }

    /// 조사 §5.2 `Set<Statement>`: 값이 같은 두 문장도 자리가 다르면 다른 문장이다 — 둘 다 고르고 입력 순서를 지킨다 (TS 탐침 card dup)
    #[test]
    fn equal_statements_are_kept_by_position() {
        let stmts = statements(vec![
            table("a", "modify"),
            table("b", "add"),
            table("a", "modify"),
        ]);
        let bundle = object_statements(&stmts, Kind::Table, "a");
        assert_eq!(bundle.indices, [0, 2]);
        assert!(bundle.dependencies.is_empty());
    }

    /// objectStatementsMany: 대상마다 objectStatements 와 같은 묶음을 대상 차례로 낸다 — 없는 이름은 빈 묶음, 대상의 다른 키는 읽지 않는다 (최종 리뷰 I-1)
    #[test]
    fn many_targets_match_one_call_each() {
        let stmts = serde_json::to_value(view_case()).unwrap();
        let targets = json!([{"kind": "view", "name": "v", "key": "x"}, {"kind": "table", "name": "nope"}, {"kind": "function", "name": "f"}]);
        let many = object_statements_many_call("objectStatementsMany", &stmts, &targets).unwrap();
        let one =
            |kind, name| serde_json::to_value(object_statements(&view_case(), kind, name)).unwrap();
        let each = [
            one(Kind::View, "v"),
            one(Kind::Table, "nope"),
            one(Kind::Function, "f"),
        ];
        assert_eq!(many, json!(each));
        assert_eq!(many[1], json!({"indices": [], "dependencies": []}));
        let bad = object_statements_many_call(
            "objectStatementsMany",
            &stmts,
            &json!([{"kind": "index", "name": "v"}]),
        );
        assert_eq!(bad.unwrap_err().kind, "Error");
    }
}
