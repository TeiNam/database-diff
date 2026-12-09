//! 컬럼 이름(소문자) → 자리 표. TS columnsByName 은 컬럼 배열마다 만든 표를 다시 쓴다 (WeakMap — 컬럼 배열은 늘 새로 만드므로 컬럼을 바꾸지 않는
//! 문장이 이어지면 문장마다 컬럼을 다시 훑지 않는다, 리뷰 4회차 M-2). Rust 모델에는 배열의 정체성이 없어 테이블 이름마다 자리 표를 두고, 찾을 때마다 그 자리
//! 컬럼의 이름을 견줘 표가 맞는지 본다. 맞지 않거나 없으면 이 조회에서 한 번만 다시 만든다 (다시 만든 뒤의 없음은 정말 없다).
//! 컬럼이 그대로인 문장은 조회마다 O(1), 컬럼을 바꾼 문장만 O(컬럼) 한 번이다 (판정 12. state::columns_by_name 은 부를 때마다 만든다)
//! 표는 apply_script 호출마다 처음에 비운다 (clear_positions): 앞 호출 — 서버에서는 다른 사용자의 요청 — 의 표가 다음 호출의 결과를 바꾸지 않게 한다 (최종 리뷰 M-1)
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use crate::model::Column;

/// 자리 표를 둘 테이블 수 한도 (넘으면 비우고 다시 쌓는다 — 메모리를 묶어 두지 않는다)
const MAX_TABLES: usize = 64;

type Positions = Rc<HashMap<String, usize>>;

thread_local! {
    static POSITIONS: RefCell<HashMap<String, Positions>> = RefCell::new(HashMap::new());
}

/// 한 테이블 정의의 컬럼 조회 (state::columns_by_name 과 같이 같은 이름이 둘이면 앞의 것)
pub struct ColumnLookup<'c> {
    table: &'c str,
    columns: &'c [Column],
    positions: Option<Positions>,
    is_fresh: bool,
}

impl<'c> ColumnLookup<'c> {
    pub fn new(table: &'c str, columns: &'c [Column]) -> Self {
        let positions = POSITIONS.with(|p| p.borrow().get(table).cloned());
        Self {
            table,
            columns,
            positions,
            is_fresh: false,
        }
    }

    /// 이름(대소문자 무시)이 같은 첫 컬럼의 자리.
    /// shortcut: 표를 만든 뒤 같은 이름 컬럼이 앞에 더 생기면(MySQL 1060 이라 모델에 없다) 뒤의 것을 준다, 중복 컬럼을 받게 되면 늘 다시 만든다
    pub fn position(&mut self, name: &str) -> Option<usize> {
        let key = lower(name);
        if let Some(at) = self.cached(name, &key) {
            return Some(at);
        }
        if self.is_fresh {
            return None;
        }
        self.rebuild();
        self.cached(name, &key)
    }

    pub fn get(&mut self, name: &str) -> Option<&'c Column> {
        let at = self.position(name)?;
        self.columns.get(at)
    }

    /// 표의 자리에 그 이름의 컬럼이 그대로 있을 때만 믿는다 (컬럼을 더하거나 지우면 자리가 밀린다). 찾는 이름(name)과 글자까지 같으면 소문자로 바꿔 보지 않는다
    fn cached(&self, name: &str, key: &str) -> Option<usize> {
        let at = *self.positions.as_ref()?.get(key)?;
        let column = self.columns.get(at)?;
        (column.name == name || lower(&column.name) == key).then_some(at)
    }

    fn rebuild(&mut self) {
        let mut positions = HashMap::with_capacity(self.columns.len());
        let mut has_duplicate = false;
        for (at, c) in self.columns.iter().enumerate() {
            match positions.entry(c.name.to_lowercase()) {
                Entry::Vacant(e) => {
                    e.insert(at);
                }
                Entry::Occupied(_) => has_duplicate = true,
            }
        }
        let positions = Rc::new(positions);
        // 같은 이름이 둘인 정의(모델에 없다)는 다른 문장과 나누지 않는다
        if !has_duplicate {
            store(self.table, &positions);
        }
        self.positions = Some(positions);
        self.is_fresh = true;
    }
}

/// to_lowercase 와 같다. ASCII 대문자가 없는 ASCII 이름은 빌려 쓴다 — 키 파트마다 찾을 때 문자열을 만들지 않는다
fn lower(name: &str) -> Cow<'_, str> {
    match name
        .bytes()
        .any(|b| !b.is_ascii() || b.is_ascii_uppercase())
    {
        true => Cow::Owned(name.to_lowercase()),
        false => Cow::Borrowed(name),
    }
}

/// 자리 표를 모두 비운다. 표는 테이블 이름으로 찾으므로 남아 있으면 같은 이름 컬럼이 둘인 정의(손으로 고친 덤프)에서 고르는 컬럼이 앞 호출에 따라 달라진다
pub fn clear_positions() {
    POSITIONS.with(|p| p.borrow_mut().clear());
}

fn store(table: &str, positions: &Positions) {
    POSITIONS.with(|p| {
        let mut tables = p.borrow_mut();
        if tables.len() >= MAX_TABLES && !tables.contains_key(table) {
            tables.clear();
        }
        tables.insert(table.to_owned(), Rc::clone(positions));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js::StoredNum;

    fn col(name: &str) -> Column {
        Column {
            name: name.to_owned(),
            r#type: "int".into(),
            charset: None,
            collation: None,
            generated: None,
            nullable: true,
            srid: StoredNum::Absent,
            storage: None,
            column_format: None,
            invisible: false,
            default: None,
            on_update: None,
            auto_increment: false,
            comment: None,
            unknown: None,
        }
    }

    fn columns(names: &[&str]) -> Vec<Column> {
        names.iter().map(|n| col(n)).collect()
    }

    fn cached_tables() -> usize {
        POSITIONS.with(|p| p.borrow().len())
    }

    /// 대소문자를 무시하고 같은 이름이면 앞의 것, 없으면 None
    #[test]
    fn finds_the_first_column_ignoring_case() {
        let list = columns(&["Id", "name", "NAME"]);
        let mut lookup = ColumnLookup::new("dup_table", &list);
        assert_eq!(lookup.position("id"), Some(0));
        assert_eq!(lookup.position("Name"), Some(1));
        assert_eq!(lookup.position("nope"), None);
    }

    /// 컬럼을 더하거나 지워 자리가 밀린 정의도 맞게 찾는다 (낡은 표는 자리의 이름으로 알아본다)
    #[test]
    fn stale_positions_are_rebuilt() {
        let before = columns(&["a", "b", "c"]);
        assert_eq!(ColumnLookup::new("t", &before).position("c"), Some(2));
        let after = columns(&["x", "a", "b", "c", "d"]);
        let mut lookup = ColumnLookup::new("t", &after);
        assert_eq!(lookup.position("c"), Some(3));
        assert_eq!(lookup.position("d"), Some(4));
        assert_eq!(lookup.position("x"), Some(0));
        let dropped = columns(&["a", "c"]);
        let mut lookup = ColumnLookup::new("t", &dropped);
        assert_eq!(lookup.position("b"), None);
        assert_eq!(lookup.get("C").map(|c| c.name.as_str()), Some("c"));
    }

    /// İ 의 소문자는 두 글자다 (JS toLowerCase 와 같다)
    #[test]
    fn lowercases_like_js() {
        let list = columns(&["İd"]);
        assert_eq!(ColumnLookup::new("u", &list).position("i\u{307}D"), Some(0));
    }

    /// 표는 테이블 64개까지만 둔다
    #[test]
    fn keeps_at_most_max_tables() {
        let list = columns(&["a"]);
        for k in 0..MAX_TABLES + 5 {
            ColumnLookup::new(&format!("table_{k}"), &list).position("a");
        }
        assert!(cached_tables() <= MAX_TABLES);
    }
}
