//! TS apply/auto-index.ts: FK 가 자동으로 만든 인덱스 — 새 키가 자동 키를 버리는 규칙, 덤프에서 이름으로 가리기, 이 실행(applyScript) 안에서 아는 인덱스 출처(provenance) 추적
//!
//! 규칙 (MySQL 8.0.46·8.4.11 실측, sql_table.cc mysql_prepare_create_table·foreign_key_prefix): MySQL 은 FK 마다 "자동 키" 후보를 하나 만들고, 같은 컬럼으로 시작하는
//! 다른 키가 있으면 자동 키를 버린다. 키 목록은 [문장 뒤에 남은 기존 키] + [문장에서 더한 키·FK 의 자동 키, 절 순서] 이다. 자동 키 g 는 다른 키 n 이 앞쪽 파트(컬럼 이름·
//! prefix 길이·정렬 방향)를 g 와 똑같이 가지면 버려진다 (n 의 종류·가시성은 상관없고 FULLTEXT 도 받친다). 둘 다 자동 키면 짧은 쪽이, 길이가 같으면 앞선 쪽이 버려진다.
//! 직접 만든 인덱스는 버려지지 않는다. 자동 표시는 SHOW CREATE 에 나오지 않고 RENAME INDEX 만 표시를 지운다.
//!
//! 출처: 모델에는 표시가 없다. 이 실행 안에서 아는 출처는 st.origins.provenance 에 적는다 (auto: ensure_fk_indexes 가 만든 것, user: 직접 더한 것·RENAME INDEX 한 것).
//! 기준 덤프에서 온 인덱스는 출처를 모르므로 덤프의 이름으로 짐작한다 (classify_fk_indexes): FK 이름과 같은 이름이면 자동, 나머지는 직접 만든 것이다.
//! 한계: 이름 없는 FK(<테이블>_ibfk_N)가 첫 컬럼 이름으로 자동으로 만든 인덱스(KEY x0)도 직접 만든 것으로 본다 (사용자 결정 — 흔한 마이그레이션을 막지 않으려고)
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use crate::apply::limits::assert_key_count;
use crate::apply::state::{IndexProvenance, State, same_name};
use crate::apply::types::{ConstraintItem, fail};
use crate::error::CoreError;
use crate::model::{ForeignKey, Index, IndexKind, IndexPart, Table};

/// 자동 인덱스 이름 (소문자). generated: 자동으로 만든 것으로 본다 (아는 auto, 또는 덤프에서 이름이 FK 이름과 같다)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FkAutoIndexes {
    pub generated: IndexSet<String>,
}

/// 이 문장의 RENAME INDEX 한 번 (쓴 차례)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRename {
    pub old: String,
    pub to: String,
}

fn same_part(p: &IndexPart, q: &IndexPart) -> bool {
    match (&p.column, &q.column) {
        (Some(a), Some(b)) => same_name(a, b) && p.length == q.length && p.desc == q.desc,
        _ => false,
    }
}

/// short 의 키 파트가 long 의 앞쪽과 같다
fn starts_with_parts(long: &[IndexPart], short: &[IndexPart]) -> bool {
    short.len() <= long.len() && short.iter().zip(long).all(|(p, q)| same_part(p, q))
}

/// FK 컬럼 그대로인 일반 KEY (길이·DESC 없음) — 자동 인덱스의 모양
fn is_plain_key_on(i: &Index, columns: &[String]) -> bool {
    i.kind == IndexKind::Index
        && i.parts.len() == columns.len()
        && i.parts.iter().zip(columns).all(|(p, c)| {
            p.column.as_deref().is_some_and(|pc| same_name(pc, c)) && p.length.is_none() && !p.desc
        })
}

/// FK 의 자동 인덱스일 수 있는 인덱스: FK 컬럼 그대로인 일반 KEY 가 하나뿐이고 그 앞쪽을 가진 다른 인덱스가 없을 때만이다.
/// 테이블마다 한 번 만들어 FK 마다 쓴다: 일반 KEY 를 첫 컬럼(소문자)으로 묶어 두고 판정은 인덱스마다 한 번만 한다 (FK 수 + 키 수 × 키 수)
struct Candidates<'t> {
    t: &'t Table,
    by_first: HashMap<String, Vec<usize>>,
    /// 인덱스 자리 → 그 앞쪽을 가진 다른 인덱스가 없다
    is_sole: Vec<Option<bool>>,
}

impl<'t> Candidates<'t> {
    fn new(t: &'t Table) -> Self {
        let mut by_first: HashMap<String, Vec<usize>> = HashMap::new();
        for (k, i) in t.indexes.iter().enumerate() {
            let first = i.parts.first().and_then(|p| p.column.as_deref());
            if let (IndexKind::Index, Some(first)) = (i.kind, first) {
                by_first.entry(first.to_lowercase()).or_default().push(k);
            }
        }
        let is_sole = vec![None; t.indexes.len()];
        Self {
            t,
            by_first,
            is_sole,
        }
    }

    /// 후보 인덱스의 자리. FK 컬럼이 비면 TS 는 TypeError(`fk.columns[0]`) 다 — 손으로 고친 덤프의 `FOREIGN KEY ()` 로 닿으므로
    /// (parse-table.ts 가 0개로 받는다) 경계 오류(kind Error)로 낸다 (Task 11 리뷰 판정, 판정 2)
    fn of(&mut self, fk: &ForeignKey) -> Result<Option<usize>, CoreError> {
        let Some(first) = fk.columns.first() else {
            return Err(CoreError::error(format!(
                "FK `{}` 에 컬럼이 없습니다",
                fk.name
            )));
        };
        let Some(list) = self.by_first.get(&first.to_lowercase()) else {
            return Ok(None);
        };
        let exact: Vec<usize> = list
            .iter()
            .copied()
            .filter(|&k| is_plain_key_on(&self.t.indexes[k], &fk.columns))
            .collect();
        Ok(match exact[..] {
            [k] if self.sole(k) => Some(k),
            _ => None,
        })
    }

    fn sole(&mut self, k: usize) -> bool {
        if let Some(known) = self.is_sole[k] {
            return known;
        }
        let parts = &self.t.indexes[k].parts;
        let is_sole = !self
            .t
            .indexes
            .iter()
            .enumerate()
            .any(|(o, other)| o != k && starts_with_parts(&other.parts, parts));
        self.is_sole[k] = Some(is_sole);
        is_sole
    }
}

/// 이 테이블에서 자동(generated)으로 보는 인덱스. 이 실행이 아는 출처(known)가 먼저고 — FK 가 없는 남은 인덱스도 포함 —
/// 출처를 모르는 인덱스만 FK 이름으로 덤프에서 짐작한다 (인덱스 이름이 FK 이름과 같으면 자동)
pub fn classify_fk_indexes(
    t: &Table,
    known: Option<&IndexMap<String, IndexProvenance>>,
) -> Result<FkAutoIndexes, CoreError> {
    let provenance = |name: &str| known.and_then(|k| k.get(&name.to_lowercase()).copied());
    let mut generated: IndexSet<String> = t
        .indexes
        .iter()
        .filter(|i| provenance(&i.name) == Some(IndexProvenance::Auto))
        .map(|i| i.name.to_lowercase())
        .collect();
    if t.foreign_keys.is_empty() {
        return Ok(FkAutoIndexes { generated });
    }
    let mut candidates = Candidates::new(t);
    for fk in &t.foreign_keys {
        let Some(k) = candidates.of(fk)? else {
            continue;
        };
        let name = &t.indexes[k].name;
        if provenance(name).is_none() && same_name(name, &fk.name) {
            generated.insert(name.to_lowercase());
        }
    }
    Ok(FkAutoIndexes { generated })
}

struct KeyCandidate<'a> {
    parts: Cow<'a, [IndexPart]>,
    /// 자동 키
    auto: bool,
    /// 이 문장이 더했거나 DROP COLUMN 으로 파트를 줄인 키 (문장이 건드리지 않은 기존 키끼리는 서로 버리지 않는다)
    is_new: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Loser {
    Later,
    Earlier,
}

/// 뒤 키(later)와 앞 키(earlier) 중 버려지는 쪽: 자동 키가 아닌 상대가 앞쪽을 같게 가지면 자동 키, 둘 다 자동이면 짧은 쪽(같으면 앞선 쪽)
fn discarded(later: &KeyCandidate, earlier: &KeyCandidate) -> Option<Loser> {
    let (loser, other, side) = match (later.auto, earlier.auto) {
        (false, false) => return None,
        (false, true) => (earlier, later, Loser::Earlier),
        (true, false) => (later, earlier, Loser::Later),
        (true, true) if later.parts.len() < earlier.parts.len() => (later, earlier, Loser::Later),
        (true, true) => (earlier, later, Loser::Earlier),
    };
    starts_with_parts(&other.parts, &loser.parts).then_some(side)
}

/// 버려지는 키의 자리. 키마다 앞서 남은 키(alive, 순서대로)만 본다. 남은 키 수는 줄지 않으므로 64개를 넘으면 문장 끝 키도 넘어 1069 다
/// (그래서 FK 를 얼마나 더해도 비교는 키마다 64번 안쪽이다)
fn discarded_keys(list: &[KeyCandidate]) -> Result<HashSet<usize>, CoreError> {
    let mut out = HashSet::new();
    let mut alive: Vec<usize> = Vec::new();
    for (k, key) in list.iter().enumerate() {
        match first_loser(key, list, &alive) {
            Some((_, Loser::Later)) => {
                out.insert(k);
                continue;
            }
            Some((at, Loser::Earlier)) => {
                out.insert(alive.remove(at));
            }
            None => {}
        }
        alive.push(k);
        assert_key_count(alive.len())?;
    }
    Ok(out)
}

/// key 와 앞서 남은 키 중 처음으로 한쪽이 버려지는 짝: (alive 안의 자리, 버려지는 쪽)
fn first_loser(
    key: &KeyCandidate,
    list: &[KeyCandidate],
    alive: &[usize],
) -> Option<(usize, Loser)> {
    alive.iter().enumerate().find_map(|(at, &e)| {
        let earlier = &list[e];
        if !key.is_new && !earlier.is_new {
            return None;
        }
        discarded(key, earlier).map(|side| (at, side))
    })
}

/// 인덱스 이름(소문자, 처음 것) → 파트 수. ALTER 는 문장 앞 키를 옮기기 전에 세어 shrunk_indexes 에 넘긴다 (alter_table::apply_clauses)
pub fn index_parts(t: &Table) -> HashMap<String, usize> {
    let mut parts: HashMap<String, usize> = HashMap::new();
    for i in &t.indexes {
        parts.entry(i.name.to_lowercase()).or_insert(i.parts.len());
    }
    parts
}

/// DROP COLUMN 이 파트를 지운 기존 인덱스(소문자 이름): 문장 앞 같은 인덱스(이름을 바꿨으면 옛 이름)보다 파트가 줄었다 (parts_before: 문장 앞 index_parts).
/// 컬럼 이름 변경·인덱스 이름 변경만으로는 줄어든 것이 아니다
pub fn shrunk_indexes(
    parts_before: &HashMap<String, usize>,
    t: &Table,
    renames: &[IndexRename],
) -> IndexSet<String> {
    // 소문자 이름 → 처음 것
    let mut old_name: HashMap<String, String> = HashMap::new();
    for r in renames {
        old_name
            .entry(r.to.to_lowercase())
            .or_insert_with(|| r.old.to_lowercase());
    }
    t.indexes
        .iter()
        .filter(|i| {
            let lower = i.name.to_lowercase();
            let was = parts_before.get(old_name.get(&lower).unwrap_or(&lower));
            was.is_some_and(|&was| i.parts.len() < was)
        })
        .map(|i| i.name.to_lowercase())
        .collect()
}

/// 자동 분류에서 이름을 뺀다 (RENAME INDEX 가 건드린 옛 이름·새 이름 — 이름을 바꾸면 자동 표시가 지워진다)
pub fn without_names(flagged: &FkAutoIndexes, names: &[&str]) -> FkAutoIndexes {
    let drop: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let generated = flagged
        .generated
        .iter()
        .filter(|n| !drop.contains(*n))
        .cloned()
        .collect();
    FkAutoIndexes { generated }
}

/// 이 문장이 더하는 키가 자동 키를 버리는 계획. kept: 버려지지 않은 기존 인덱스의 t.indexes 자리 (차례대로),
/// skipped: 자동 키가 버려져 만들지 않는 FK 의 items 자리 (TS 는 객체 집합)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoKeyPlan {
    pub kept: Vec<usize>,
    pub skipped: HashSet<usize>,
}

impl AutoKeyPlan {
    /// kept 의 인덱스 (TS `plan.kept`). indexes: plan 을 만든 테이블의 인덱스 — 옮겨 담는다 (문장마다 키를 복사하지 않는다)
    pub fn kept_indexes(&self, indexes: Vec<Index>) -> Vec<Index> {
        let mut slots: Vec<Option<Index>> = indexes.into_iter().map(Some).collect();
        self.kept
            .iter()
            .filter_map(|&k| slots.get_mut(k)?.take())
            .collect()
    }
}

/// 자동(generated)으로 보는 인덱스 이름인가 — 새 키가 버릴 수 있는 기존 인덱스다
pub fn is_flagged(auto: &FkAutoIndexes, name: &str) -> bool {
    auto.generated.contains(&name.to_lowercase())
}

/// 더한 키도 줄어든 키도 없으면 버려지는 키가 없다 (키를 견주지 않고 돌려준다, 리뷰 4회차 M-2)
pub fn plan_auto_keys(
    t: &Table,
    items: &[ConstraintItem],
    auto: &FkAutoIndexes,
    shrunk: &IndexSet<String>,
) -> Result<AutoKeyPlan, CoreError> {
    let count = t.indexes.len();
    if items.is_empty() && shrunk.is_empty() {
        assert_key_count(count)?;
        return Ok(AutoKeyPlan {
            kept: (0..count).collect(),
            skipped: HashSet::new(),
        });
    }
    let existing = t.indexes.iter().map(|index| KeyCandidate {
        parts: Cow::Borrowed(&index.parts),
        auto: is_flagged(auto, &index.name),
        is_new: shrunk.contains(&index.name.to_lowercase()),
    });
    let added = items.iter().map(|item| match item {
        ConstraintItem::Index(i) => KeyCandidate {
            parts: Cow::Borrowed(&i.index.parts),
            auto: false,
            is_new: true,
        },
        ConstraintItem::Fk(f) => KeyCandidate {
            parts: Cow::Owned(f.fk.columns.iter().map(|c| plain_part(c)).collect()),
            auto: true,
            is_new: true,
        },
    });
    let list: Vec<KeyCandidate> = existing.chain(added).collect();
    let dropped = discarded_keys(&list)?;
    Ok(AutoKeyPlan {
        kept: (0..count).filter(|k| !dropped.contains(k)).collect(),
        skipped: (0..items.len())
            .filter(|k| dropped.contains(&(count + k)))
            .collect(),
    })
}

/// 길이·DESC 없는 컬럼 파트
pub(crate) fn plain_part(column: &str) -> IndexPart {
    IndexPart {
        column: Some(column.to_owned()),
        expr: None,
        length: None,
        desc: false,
    }
}

/// ALTER INDEX … VISIBLE|INVISIBLE 의 대상이 같은 문장이 버린 자동 인덱스면 1176: 자동 키가 먼저 버려져 대상이 없다. t: 키를 더한 뒤의 테이블
pub fn assert_targets_kept(t: &Table, names: &[&str]) -> Result<(), CoreError> {
    match names
        .iter()
        .find(|n| !t.indexes.iter().any(|i| same_name(&i.name, n)))
    {
        Some(lost) => fail(format!(
            "인덱스 `{lost}` 이 없습니다 — 같은 문장이 더하는 키가 FK 의 자동 인덱스 `{lost}` 를 먼저 버립니다 (MySQL 1176)"
        )),
        None => Ok(()),
    }
}

// ── 출처 표 (st.origins.provenance: 테이블 → 인덱스 이름 소문자 → 출처). 바깥 표는 get·insert 만 쓴다 (Task 9 의 OrderedMap) ──

fn table_provenance(st: &State, table: &str) -> IndexMap<String, IndexProvenance> {
    st.origins
        .provenance
        .get(table)
        .cloned()
        .unwrap_or_default()
}

/// 이 인덱스들의 출처를 적는다 (이미 적힌 값은 덮어쓰고 차례는 그대로다 — JS Map 과 같다)
pub fn mark_provenance(st: &mut State, table: &str, names: &[&str], provenance: IndexProvenance) {
    let mut next = table_provenance(st, table);
    for n in names {
        next.insert(n.to_lowercase(), provenance);
    }
    st.origins.provenance.insert(table.to_owned(), next);
}

/// RENAME INDEX: MySQL 은 자동 표시를 지운다. 옛 이름은 빼고 새 이름은 user
pub fn rename_provenance(st: &mut State, table: &str, from: &str, to: &str) {
    let mut next = table_provenance(st, table);
    next.shift_remove(&from.to_lowercase());
    st.origins.provenance.insert(table.to_owned(), next);
    mark_provenance(st, table, &[to], IndexProvenance::User);
}

/// 문장이 끝난 테이블(t)의 출처 표를 다시 만든다: 남은 인덱스만 두고, 이 문장이 정한 값이 먼저며, 없으면 문장 시작에 가린 분류(flagged)를 굳힌다.
/// 그래도 모르는 채 FK 를 받치는 인덱스는 user 로 적는다 (이미 있던 인덱스가 받쳐 자동 키를 만들지 않았다면 FK 가 만든 것으로 오해하지 않게)
pub fn sync_provenance(
    st: &mut State,
    table: &str,
    t: &Table,
    flagged: &FkAutoIndexes,
) -> Result<(), CoreError> {
    let current = table_provenance(st, table);
    let mut known: IndexMap<String, IndexProvenance> = IndexMap::new();
    for i in &t.indexes {
        let key = i.name.to_lowercase();
        let guessed = flagged
            .generated
            .contains(&key)
            .then_some(IndexProvenance::Auto);
        if let Some(provenance) = current.get(&key).copied().or(guessed) {
            known.insert(key, provenance);
        }
    }
    if !t.foreign_keys.is_empty() {
        let mut candidates = Candidates::new(t);
        for fk in &t.foreign_keys {
            let Some(k) = candidates.of(fk)? else {
                continue;
            };
            let key = t.indexes[k].name.to_lowercase();
            if !known.contains_key(&key) {
                known.insert(key, IndexProvenance::User);
            }
        }
    }
    st.origins.provenance.insert(table.to_owned(), known);
    Ok(())
}

#[cfg(test)]
mod tests;
