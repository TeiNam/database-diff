//! diff.ts matchByName·acceptRenames: 이름으로 짝을 맞춘다. 결과는 입력을 빌린 채로 두고, 출력에 실을 때만 사본을 만든다
use std::collections::{HashMap, HashSet};

use super::{Change, Op};
use crate::model::{Check, Column, ForeignKey, Index, Table, View};

/// 이름으로 짝지을 객체
pub(crate) trait Named {
    fn name(&self) -> &str;
}

macro_rules! named {
    ($($t:ty),*) => {
        $(impl Named for $t {
            fn name(&self) -> &str {
                &self.name
            }
        })*
    };
}

named!(Table, Column, Index, ForeignKey, Check, View);

/// 짝짓기 결과 하나 (TS `Change<T>` 의 빌린 판)
pub(crate) struct Matched<'a, T> {
    pub op: Op,
    pub from: Option<&'a T>,
    pub to: Option<&'a T>,
    pub fields: Vec<String>,
}

impl<'a, T: Named> Matched<'a, T> {
    /// TARGET 이름 (drop 은 BASE 이름)
    pub fn name(&self) -> &'a str {
        self.to.or(self.from).map_or("", |x| x.name())
    }

    /// rename 만 옛 이름(BASE 이름)을 단다
    pub fn old_name(&self) -> Option<String> {
        self.from
            .filter(|_| self.op == Op::Rename)
            .map(|x| x.name().to_owned())
    }
}

impl<T: Named + Clone> Matched<'_, T> {
    fn into_change(self) -> Change<T> {
        Change {
            op: self.op,
            name: self.name().to_owned(),
            old_name: self.old_name(),
            from: self.from.cloned(),
            to: self.to.cloned(),
            fields: self.fields,
        }
    }
}

pub(crate) struct Matching<'a, T> {
    pub changes: Vec<Matched<'a, T>>,
    pub pairs: Vec<(&'a T, &'a T)>,
}

impl<T: Named + Clone> Matching<'_, T> {
    pub fn into_changes(self) -> Vec<Change<T>> {
        self.changes.into_iter().map(Matched::into_change).collect()
    }
}

/// 이름으로 짝을 맞춘다. rename 매핑을 먼저 짝짓고 나머지를 같은 이름끼리 맞춘다.
/// rename 은 같은 대상이 아직 짝지어지지 않았을 때만 적용한다. 같은 이름의 TARGET 이 여럿이면 TS Map 처럼 마지막 것이 이긴다.
/// BASE 순서대로 drop·rename·modify 를 내고, 그다음 짝이 없는 TARGET 을 TARGET 순서대로 add 로 낸다
pub(crate) fn match_by_name<'a, T: Named>(
    base: &'a [T],
    target: &'a [T],
    renames: &HashMap<&str, &str>,
    overlap: &HashSet<&str>,
    mut fields: impl FnMut(&T, &T) -> Vec<String>,
) -> Matching<'a, T> {
    let target_by_name: HashMap<&str, &T> = target.iter().map(|x| (x.name(), x)).collect();
    let base_names: Vec<&str> = base.iter().map(|x| x.name()).collect();
    let accepted = accept_renames(&base_names, &target_by_name, renames, overlap);
    let rename_targets: HashSet<&str> = accepted.values().copied().collect();
    let mut consumed = rename_targets.clone();
    let mut changes = vec![];
    let mut pairs = vec![];
    for b in base {
        let renamed = accepted.get(b.name()).copied();
        let paired = match renamed {
            Some(name) => target_by_name.get(name),
            None if rename_targets.contains(b.name()) => None,
            None => target_by_name.get(b.name()),
        };
        let Some(&t) = paired else {
            changes.push(Matched {
                op: Op::Drop,
                from: Some(b),
                to: None,
                fields: vec![],
            });
            continue;
        };
        consumed.insert(t.name());
        pairs.push((b, t));
        let f = fields(b, t);
        let op = if renamed.is_some() {
            Op::Rename
        } else if !f.is_empty() {
            Op::Modify
        } else {
            continue;
        };
        changes.push(Matched {
            op,
            from: Some(b),
            to: Some(t),
            fields: f,
        });
    }
    let added = target
        .iter()
        .filter(|t| !consumed.contains(t.name()))
        .map(|t| Matched {
            op: Op::Add,
            from: None,
            to: Some(t),
            fields: vec![],
        });
    Matching {
        changes: changes.into_iter().chain(added).collect(),
        pairs,
    }
}

/// 적용할 rename(BASE 이름 → TARGET 이름)을 고른다. 새 이름이 BASE 에 있으면 그 BASE 객체도 다른 이름으로 옮겨지고,
/// 옛 이름이 TARGET 에 있으면 그 TARGET 객체도 다른 rename 으로 채워질 때만 적용한다 (맞바꾸기·연쇄·교체).
/// 겹침 허용 매핑은 이 검사를 건너뛴다. 조건을 못 맞춘 매핑을 빼면 다른 매핑이 무너질 수 있어 안정될 때까지 반복한다
/// (돌 때마다 금지가 하나 이상 늘어 BASE 이름 수만큼 돌면 끝난다)
fn accept_renames<'n, V>(
    base_names: &[&'n str],
    target_names: &HashMap<&str, V>,
    renames: &HashMap<&str, &'n str>,
    overlap: &HashSet<&str>,
) -> HashMap<&'n str, &'n str> {
    let in_base: HashSet<&str> = base_names.iter().copied().collect();
    let mut banned: HashSet<&str> = HashSet::new();
    loop {
        let picked = pick_renames(base_names, target_names, renames, &banned);
        let used: HashSet<&str> = picked.values().copied().collect();
        let bad: Vec<&str> = picked
            .iter()
            .filter(|&(b, t)| {
                !overlap.contains(b)
                    && ((in_base.contains(t) && !picked.contains_key(t))
                        || (target_names.contains_key(b) && !used.contains(b)))
            })
            .map(|(b, _)| *b)
            .collect();
        if bad.is_empty() {
            return picked;
        }
        banned.extend(bad);
    }
}

/// BASE 순서대로, 금지되지 않았고 목적지가 TARGET 에 있으며 아직 쓰이지 않은 rename 을 고른다
fn pick_renames<'n, V>(
    base_names: &[&'n str],
    target_names: &HashMap<&str, V>,
    renames: &HashMap<&str, &'n str>,
    banned: &HashSet<&str>,
) -> HashMap<&'n str, &'n str> {
    let mut used = HashSet::new();
    let mut picked = HashMap::new();
    for &b in base_names {
        let Some(&t) = renames.get(b) else {
            continue;
        };
        if t == b || banned.contains(b) || !target_names.contains_key(t) || !used.insert(t) {
            continue;
        }
        picked.insert(b, t);
    }
    picked
}
