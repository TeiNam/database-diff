//! 라우트별 rate limit (@fastify/rate-limit 10, `global: false, hook: 'preHandler'`, 정찰 §2.6).
//! 라우트마다 LocalStore 하나: 키마다 고정 창이고, 키는 최근에 쓴 5000개만 기억한다(toad-cache LRU)
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};

use axum::http::{HeaderName, HeaderValue};

use crate::json_body::Json;

/// LocalStore 의 LRU 크기 (기본 `cache: 5000`)
const CACHE_SIZE: usize = 5000;
const MS_PER_SECOND: u64 = 1000;
/// 키 하나의 최대 바이트. 신뢰하는 프록시의 X-Forwarded-For 에서 온 ip 는 파싱하지 않은 문자열이라 길이가 제각각이다
const MAX_KEY_BYTES: usize = 512;

/// 라우트 하나의 제한 (`config.rateLimit`)
#[derive(Debug, Clone, Copy)]
pub struct RateLimitRule {
    /// 창 하나에 받는 요청 수
    pub max: u32,
    pub window_ms: i64,
    /// `keyGenerator(req)`: `req.ip` 와 읽은 본문으로 키를 만든다
    pub key: fn(&str, Option<&Json>) -> String,
}

/// 키 하나의 창 (LocalStore `{current, ttl, iterationStartMs}`)
#[derive(Debug, Clone, Copy)]
struct Window {
    current: u32,
    ttl: i64,
    start: i64,
}

/// 키 → (창, 마지막으로 쓴 차례). `order` 는 차례 → 키라 가장 오래 쓰지 않은 키를 바로 찾는다
#[derive(Default)]
struct Store {
    entries: HashMap<String, (Window, u64)>,
    order: BTreeMap<u64, String>,
    tick: u64,
}

impl Store {
    /// LocalStore `incr`: 창이 지났으면 1 부터 다시 센다
    fn incr(&mut self, key: String, window_ms: i64, now: i64) -> Window {
        let window = match self.entries.get(&key) {
            Some((w, _)) if w.start + window_ms > now => Window {
                current: w.current.saturating_add(1),
                ttl: window_ms - (now - w.start),
                start: w.start,
            },
            _ => Window {
                current: 1,
                ttl: window_ms,
                start: now,
            },
        };
        self.set(key, window);
        window
    }

    /// LRU `set`: 새 키로 크기를 넘으면 가장 오래 쓰지 않은 키를 버린다
    fn set(&mut self, key: String, window: Window) {
        self.tick += 1;
        match self.entries.insert(key.clone(), (window, self.tick)) {
            Some((_, old)) => {
                self.order.remove(&old);
            }
            None if self.entries.len() > CACHE_SIZE => {
                if let Some((_, oldest)) = self.order.pop_first() {
                    self.entries.remove(&oldest);
                }
            }
            None => {}
        }
        self.order.insert(self.tick, key);
    }
}

/// 라우트 하나의 제한기
pub(crate) struct RateLimiter {
    rule: RateLimitRule,
    store: Mutex<Store>,
}

impl RateLimiter {
    pub(crate) fn new(rule: RateLimitRule) -> Self {
        Self {
            rule,
            store: Mutex::new(Store::default()),
        }
    }

    /// 요청 하나를 센다. 응답에 붙일 헤더와 한도를 넘었는지 (넘으면 429 이고 `retry-after` 는 같은 reset 이다)
    pub(crate) fn hit(
        &self,
        ip: &str,
        body: Option<&Json>,
        now_ms: i64,
    ) -> (Vec<(HeaderName, HeaderValue)>, bool) {
        let key = capped((self.rule.key)(ip, body));
        let window = self
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .incr(key, self.rule.window_ms, now_ms);
        // Math.ceil(ttl / 1000)
        let reset = u64::try_from(window.ttl)
            .unwrap_or(0)
            .div_ceil(MS_PER_SECOND);
        let exceeded = window.current > self.rule.max;
        let remaining = self.rule.max.saturating_sub(window.current);
        let mut headers = vec![
            (header("x-ratelimit-limit"), self.rule.max.into()),
            (header("x-ratelimit-remaining"), remaining.into()),
            (header("x-ratelimit-reset"), reset.into()),
        ];
        if exceeded {
            headers.push((header("retry-after"), reset.into()));
        }
        (headers, exceeded)
    }
}

/// 상한을 넘는 키는 글자 경계에서 자른다. 잘려 겹치는 키는 모두 엉터리 ip 라 함께 세어도 된다
fn capped(key: String) -> String {
    if key.len() <= MAX_KEY_BYTES {
        return key;
    }
    let end = (0..=MAX_KEY_BYTES)
        .rev()
        .find(|&i| key.is_char_boundary(i))
        .unwrap_or(0);
    // truncate 는 용량을 줄이지 않아 큰 헤더 값의 메모리가 저장소에 남는다. 앞부분만 새로 할당한다
    key[..end].to_owned()
}

fn header(name: &'static str) -> HeaderName {
    HeaderName::from_static(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_ip(ip: &str, _: Option<&Json>) -> String {
        ip.to_owned()
    }

    const RULE: RateLimitRule = RateLimitRule {
        max: 2,
        window_ms: 60_000,
        key: by_ip,
    };

    fn values(hit: &(Vec<(HeaderName, HeaderValue)>, bool)) -> Vec<String> {
        hit.0
            .iter()
            .map(|(name, value)| format!("{name}={}", value.to_str().unwrap()))
            .collect()
    }

    /// 고정 창: 첫 요청의 reset 은 60, 남은 시간은 올림, 창이 지나면 다시 1 부터
    #[test]
    fn fixed_window_counts_and_resets() {
        let limiter = RateLimiter::new(RULE);
        let first = limiter.hit("a", None, 1_000);
        assert_eq!(
            values(&first),
            [
                "x-ratelimit-limit=2",
                "x-ratelimit-remaining=1",
                "x-ratelimit-reset=60"
            ]
        );
        assert!(!limiter.hit("a", None, 1_001).1);
        let third = limiter.hit("a", None, 31_500);
        assert!(third.1);
        assert_eq!(
            values(&third)[2..],
            ["x-ratelimit-reset=30", "retry-after=30"]
        );
        let after = limiter.hit("a", None, 61_000);
        assert_eq!(values(&after)[1], "x-ratelimit-remaining=1");
    }

    /// 키 함수가 긴 문자열(헤더에서 온 ip)을 돌려줘도 저장소에는 상한만큼만 남는다
    #[test]
    fn oversized_keys_are_capped_on_a_char_boundary() {
        assert_eq!(capped("a".repeat(MAX_KEY_BYTES + 1)).len(), MAX_KEY_BYTES);
        let wide = "\u{1F600}".repeat(MAX_KEY_BYTES);
        assert_eq!(capped(wide).len(), MAX_KEY_BYTES);
        assert_eq!(capped("short".into()), "short");
        // 저장소에 남는 것은 상한만큼의 메모리다 (16 KiB 헤더 값의 할당을 그대로 쥐지 않는다)
        assert!(capped("a".repeat(16 * 1024)).capacity() <= MAX_KEY_BYTES);
    }

    /// 키는 최근에 쓴 5000개만 기억한다: 가장 오래 쓰지 않은 키가 먼저 빠진다
    #[test]
    fn lru_forgets_least_recently_used_key() {
        let mut store = Store::default();
        for i in 0..CACHE_SIZE {
            store.incr(format!("k{i}"), 60_000, 0);
        }
        store.incr("k0".into(), 60_000, 0);
        store.incr("new".into(), 60_000, 0);
        assert_eq!(store.entries.len(), CACHE_SIZE);
        assert!(store.entries.contains_key("k0"));
        assert!(!store.entries.contains_key("k1"));
        assert_eq!(store.order.len(), CACHE_SIZE);
    }
}
