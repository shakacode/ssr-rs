use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use lru::LruCache;
use parking_lot::Mutex;

pub(crate) type CacheKey = (String, Option<String>, u64);

struct CacheEntry {
    value: String,
    inserted_at: Instant,
}

pub(crate) enum CacheResult {
    Fresh(String),
    Stale(String),
    Miss,
}

pub(crate) struct RenderCache {
    inner: Mutex<LruCache<CacheKey, CacheEntry>>,
    fresh_ttl: Option<Duration>,
    stale_ttl: Option<Duration>,
    hits: AtomicU64,
    stale_hits: AtomicU64,
    misses: AtomicU64,
}

impl RenderCache {
    pub fn new(capacity: usize, fresh_ttl: Option<Duration>, stale_ttl: Option<Duration>) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).unwrap();
        Self {
            inner: Mutex::new(LruCache::new(cap)),
            fresh_ttl,
            stale_ttl,
            hits: AtomicU64::new(0),
            stale_hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    pub fn get(&self, key: &CacheKey) -> CacheResult {
        let mut cache = self.inner.lock();
        match cache.get(key) {
            Some(entry) => {
                let age = entry.inserted_at.elapsed();

                if let Some(fresh_ttl) = self.fresh_ttl {
                    if age <= fresh_ttl {
                        self.hits.fetch_add(1, Ordering::Relaxed);
                        return CacheResult::Fresh(entry.value.clone());
                    }
                } else {
                    self.hits.fetch_add(1, Ordering::Relaxed);
                    return CacheResult::Fresh(entry.value.clone());
                }

                let total_ttl =
                    self.fresh_ttl.unwrap() + self.stale_ttl.unwrap_or(Duration::from_secs(0));
                if age <= total_ttl {
                    self.stale_hits.fetch_add(1, Ordering::Relaxed);
                    return CacheResult::Stale(entry.value.clone());
                }

                cache.pop(key);
                self.misses.fetch_add(1, Ordering::Relaxed);
                CacheResult::Miss
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                CacheResult::Miss
            }
        }
    }

    pub fn insert(&self, key: CacheKey, value: String) {
        let mut cache = self.inner.lock();
        cache.put(
            key,
            CacheEntry {
                value,
                inserted_at: Instant::now(),
            },
        );
    }

    pub fn get_stale(&self, key: &CacheKey) -> Option<String> {
        let cache = self.inner.lock();
        cache.peek(key).map(|entry| entry.value.clone())
    }

    pub fn stats(&self) -> (u64, u64, u64) {
        (
            self.hits.load(Ordering::Relaxed),
            self.stale_hits.load(Ordering::Relaxed),
            self.misses.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(path: &str, hash: u64) -> CacheKey {
        (path.to_string(), None, hash)
    }

    fn key_with_query(path: &str, query: &str, hash: u64) -> CacheKey {
        (path.to_string(), Some(query.to_string()), hash)
    }

    #[test]
    fn test_cache_miss() {
        let cache = RenderCache::new(10, None, None);
        match cache.get(&key("/test", 1)) {
            CacheResult::Miss => {}
            _ => panic!("expected miss"),
        }
        assert_eq!(cache.stats(), (0, 0, 1));
    }

    #[test]
    fn test_cache_insert_and_fresh_hit() {
        let cache = RenderCache::new(10, None, None);
        cache.insert(key("/test", 1), "<html>test</html>".into());
        match cache.get(&key("/test", 1)) {
            CacheResult::Fresh(val) => assert_eq!(val, "<html>test</html>"),
            _ => panic!("expected fresh hit"),
        }
        assert_eq!(cache.stats(), (1, 0, 0));
    }

    #[test]
    fn test_cache_different_keys() {
        let cache = RenderCache::new(10, None, None);
        cache.insert(key("/a", 1), "a".into());
        cache.insert(key("/b", 2), "b".into());
        match cache.get(&key("/a", 1)) {
            CacheResult::Fresh(val) => assert_eq!(val, "a"),
            _ => panic!("expected fresh hit for /a"),
        }
        match cache.get(&key("/b", 2)) {
            CacheResult::Fresh(val) => assert_eq!(val, "b"),
            _ => panic!("expected fresh hit for /b"),
        }
        assert_eq!(cache.stats(), (2, 0, 0));
    }

    #[test]
    fn test_cache_eviction() {
        let cache = RenderCache::new(2, None, None);
        cache.insert(key("/a", 1), "a".into());
        cache.insert(key("/b", 2), "b".into());
        cache.insert(key("/c", 3), "c".into()); // evicts /a
        match cache.get(&key("/a", 1)) {
            CacheResult::Miss => {}
            _ => panic!("expected /a to be evicted"),
        }
        match cache.get(&key("/c", 3)) {
            CacheResult::Fresh(val) => assert_eq!(val, "c"),
            _ => panic!("expected fresh hit for /c"),
        }
    }

    #[test]
    fn test_cache_stale_while_revalidate() {
        let cache = RenderCache::new(
            10,
            Some(Duration::from_millis(50)),
            Some(Duration::from_millis(100)),
        );
        cache.insert(key("/test", 1), "stale-content".into());

        // Wait for fresh TTL to expire but within stale window
        std::thread::sleep(Duration::from_millis(60));

        match cache.get(&key("/test", 1)) {
            CacheResult::Stale(val) => assert_eq!(val, "stale-content"),
            other => panic!(
                "expected stale hit, got {:?}",
                match other {
                    CacheResult::Fresh(_) => "Fresh",
                    CacheResult::Stale(_) => "Stale",
                    CacheResult::Miss => "Miss",
                }
            ),
        }
        assert_eq!(cache.stats(), (0, 1, 0));
    }

    #[test]
    fn test_cache_expired() {
        let cache = RenderCache::new(
            10,
            Some(Duration::from_millis(30)),
            Some(Duration::from_millis(30)),
        );
        cache.insert(key("/test", 1), "expired".into());

        // Wait for both fresh + stale TTL to expire
        std::thread::sleep(Duration::from_millis(80));

        match cache.get(&key("/test", 1)) {
            CacheResult::Miss => {}
            _ => panic!("expected miss after full expiry"),
        }
    }

    #[test]
    fn test_get_stale_returns_any_entry() {
        let cache = RenderCache::new(10, Some(Duration::from_millis(10)), None);
        cache.insert(key("/test", 1), "content".into());
        std::thread::sleep(Duration::from_millis(20));

        // get_stale should return the entry even if it's past fresh TTL
        assert_eq!(cache.get_stale(&key("/test", 1)), Some("content".into()));
    }

    #[test]
    fn test_get_stale_returns_none_for_missing() {
        let cache = RenderCache::new(10, None, None);
        assert_eq!(cache.get_stale(&key("/missing", 99)), None);
    }

    #[test]
    fn test_cache_separates_query_strings() {
        let cache = RenderCache::new(10, None, None);
        cache.insert(key_with_query("/page", "mode=a", 1), "response-a".into());
        cache.insert(key_with_query("/page", "mode=b", 1), "response-b".into());

        match cache.get(&key_with_query("/page", "mode=a", 1)) {
            CacheResult::Fresh(val) => assert_eq!(val, "response-a"),
            _ => panic!("expected fresh hit for mode=a"),
        }
        match cache.get(&key_with_query("/page", "mode=b", 1)) {
            CacheResult::Fresh(val) => assert_eq!(val, "response-b"),
            _ => panic!("expected fresh hit for mode=b"),
        }
        // Same path and data but no query should be a miss
        match cache.get(&key("/page", 1)) {
            CacheResult::Miss => {}
            _ => panic!("expected miss for no query"),
        }
    }
}
