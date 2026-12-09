//! 넣은 차례를 지키며 O(1) 로 지우는 이름 표 (Origins 의 테이블 키 표). IndexMap 의 차례를 지키는 삭제(shift_remove)는 뒤 항목을 모두 당겨 O(n) 이라
//! 테이블 수천 개짜리 표에서 이름 바꾸기·지우기를 되풀이하면 O(n²) 이 된다 (판정 12). 지운 자리는 비워 두고, 빈자리가 산 항목보다 많아지면 한 번에 당긴다.
//! JS Map 과 같다: 있는 키에 넣으면 제자리에서 값만 바꾸고, 새 키·지웠다 다시 넣은 키는 맨 뒤로 간다
use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Default)]
pub struct OrderedMap<V> {
    /// 넣은 차례. None 은 지운 자리다
    entries: Vec<Option<(String, V)>>,
    /// 키 → entries 안의 자리 (산 항목만)
    slots: HashMap<String, usize>,
}

impl<V> OrderedMap<V> {
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.slots.contains_key(key)
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        let at = *self.slots.get(key)?;
        self.entries.get(at)?.as_ref().map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        let at = *self.slots.get(key)?;
        self.entries.get_mut(at)?.as_mut().map(|(_, v)| v)
    }

    /// 있는 키면 제자리에서 값을 바꾸고 앞 값을 돌려준다. 없으면 맨 뒤에 넣는다
    pub fn insert(&mut self, key: String, value: V) -> Option<V> {
        if let Some(old) = self.get_mut(&key) {
            return Some(std::mem::replace(old, value));
        }
        self.slots.insert(key.clone(), self.entries.len());
        self.entries.push(Some((key, value)));
        None
    }

    /// 차례를 지키며 지운다 (IndexMap::shift_remove 와 같은 뜻). 빈자리가 산 항목보다 많아지면 당겨서 지우기·훑기 모두 산 항목 수에 비례한다
    pub fn shift_remove(&mut self, key: &str) -> Option<V> {
        let at = self.slots.remove(key)?;
        let (_, value) = self.entries.get_mut(at)?.take()?;
        if self.entries.len() > 2 * self.slots.len() {
            self.compact();
        }
        Some(value)
    }

    fn compact(&mut self) {
        self.entries.retain(Option::is_some);
        for (at, (key, _)) in self.entries.iter().flatten().enumerate() {
            if let Some(slot) = self.slots.get_mut(key) {
                *slot = at;
            }
        }
    }

    pub fn iter(&self) -> Iter<'_, V> {
        Iter(self.entries.iter())
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(k, _)| k)
    }
}

/// 산 항목을 넣은 차례로
pub struct Iter<'a, V>(std::slice::Iter<'a, Option<(String, V)>>);

impl<'a, V> Iterator for Iter<'a, V> {
    type Item = (&'a String, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.find_map(|e| e.as_ref().map(|(k, v)| (k, v)))
    }
}

impl<'a, V> IntoIterator for &'a OrderedMap<V> {
    type Item = (&'a String, &'a V);
    type IntoIter = Iter<'a, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// IndexMap 처럼 차례는 보지 않는다
impl<V: PartialEq> PartialEq for OrderedMap<V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl<V: fmt::Debug> fmt::Debug for OrderedMap<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(m: &OrderedMap<u32>) -> Vec<&str> {
        m.keys().map(String::as_str).collect()
    }

    #[test]
    fn keeps_js_map_order_through_removals_and_compaction() {
        let mut m = OrderedMap::default();
        for (k, v) in [("a", 1), ("b", 2), ("c", 3), ("d", 4)] {
            assert_eq!(m.insert(k.into(), v), None);
        }
        assert_eq!(m.insert("b".into(), 20), Some(2)); // 있는 키는 제자리
        assert_eq!(m.shift_remove("a"), Some(1));
        assert_eq!(m.shift_remove("a"), None);
        assert_eq!(m.insert("a".into(), 10), None); // 지웠다 넣으면 맨 뒤
        assert_eq!(keys(&m), ["b", "c", "d", "a"]);
        assert_eq!(m.entries.len(), 5);
        // 빈자리 셋 > 산 항목 둘 → 당긴다. 자리를 다시 매겨도 찾기·차례가 그대로다
        assert_eq!(
            (m.shift_remove("c"), m.shift_remove("d")),
            (Some(3), Some(4))
        );
        assert_eq!(m.entries.len(), 2);
        *m.get_mut("b").unwrap() += 1;
        m.insert("e".into(), 5);
        let pairs: Vec<(&str, u32)> = m.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(pairs, [("b", 21), ("a", 10), ("e", 5)]);
        assert_eq!(
            (m.get("a"), m.len(), m.contains_key("c")),
            (Some(&10), 3, false)
        );
    }

    #[test]
    fn equality_ignores_order_like_index_map() {
        let mut x = OrderedMap::default();
        let mut y = OrderedMap::default();
        for (k, v) in [("a", 1), ("b", 2)] {
            x.insert(k.to_owned(), v);
        }
        for (k, v) in [("b", 2), ("a", 1)] {
            y.insert(k.to_owned(), v);
        }
        assert_eq!(x, y);
        y.insert("a".into(), 3);
        assert_ne!(x, y);
    }
}
