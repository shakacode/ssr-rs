use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use lru::LruCache;
use parking_lot::Mutex;

pub(crate) type CacheKey = (String, u64);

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

                let total_ttl = self.fresh_ttl.unwrap()
                    + self.stale_ttl.unwrap_or(Duration::from_secs(0));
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
