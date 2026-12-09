//! 서버 메모리 캐시 (services/cache.ts). diff 의 값 타입은 diff 를 옮기는 Task 10 이 정한다.
//! 값은 `Arc` 로 둔다: 꺼낼 때 복제하는 것은 포인터뿐이다
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tdm_core::migration_flow::MigrationFlow;

use crate::services::migration_service::ParsedMigration;

/// 캐시에 보관하는 최대 항목 수
const DIFF_CACHE_SIZE: usize = 50;
const MIGRATION_CACHE_SIZE: usize = 20;

/// 최근에 쓴 항목을 남기는 LRU. 꺼낼 때 맨 뒤로 옮기고, 넘치면 가장 오래 안 쓴 것부터 버린다.
/// 항목이 수십 개뿐이라 순서는 Vec 하나로 둔다 (앞이 가장 오래 안 쓴 것)
pub struct LruCache<V> {
    max: usize,
    entries: Mutex<Vec<(String, V)>>,
}

impl<V: Clone> LruCache<V> {
    pub fn new(max: usize) -> Self {
        Self {
            max,
            entries: Mutex::new(Vec::new()),
        }
    }

    pub fn get(&self, key: &str) -> Option<V> {
        let mut entries = self.lock();
        let at = entries.iter().position(|(k, _)| k == key)?;
        let entry = entries.remove(at);
        let value = entry.1.clone();
        entries.push(entry);
        Some(value)
    }

    pub fn set(&self, key: String, value: V) {
        let mut entries = self.lock();
        entries.retain(|(k, _)| *k != key);
        entries.push((key, value));
        if entries.len() > self.max {
            entries.remove(0);
        }
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    /// 앞서 잡은 쪽이 panic 했어도 쓴다 (항목 목록은 늘 온전하다)
    fn lock(&self) -> MutexGuard<'_, Vec<(String, V)>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 서버 메모리 캐시 묶음. 버전·매핑·Schema·DB 를 지우거나 매핑을 올리면 clear() 로 한꺼번에 비운다(SQLite rowid 재사용 대비)
pub struct AppCache {
    /// 키: base·target 버전, 전환 매핑 방향·id, 수동 rename 매핑
    pub diff: LruCache<Value>,
    /// 키: 전환 매핑 id. 원문 파싱 결과(mapping + warnings)
    pub parsed: LruCache<Arc<ParsedMigration>>,
    /// 키: 전환 매핑 id + As-Is 버전 + To-Be 버전
    pub flows: LruCache<Arc<MigrationFlow>>,
}

impl Default for AppCache {
    fn default() -> Self {
        Self {
            diff: LruCache::new(DIFF_CACHE_SIZE),
            parsed: LruCache::new(MIGRATION_CACHE_SIZE),
            flows: LruCache::new(DIFF_CACHE_SIZE),
        }
    }
}

impl AppCache {
    pub fn clear(&self) {
        self.diff.clear();
        self.parsed.clear();
        self.flows.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// diff.test.ts `LruCache`: 가장 오래 쓰지 않은 항목부터 버린다
    #[test]
    fn evicts_least_recently_used_first() {
        let cache = LruCache::new(2);
        cache.set("a".into(), 1);
        cache.set("b".into(), 2);
        cache.get("a");
        cache.set("c".into(), 3);
        assert_eq!(cache.get("b"), None);
        assert_eq!(cache.get("a"), Some(1));
        cache.clear();
        assert_eq!(cache.get("a"), None);
    }
}
