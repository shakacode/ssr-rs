use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use lru::LruCache;
use parking_lot::Mutex;

struct CacheEntry {
    value: String,
    inserted_at: Instant,
}

pub(crate) struct RenderCache {
    inner: Mutex<LruCache<(String, u64), CacheEntry>>,
    ttl: Option<Duration>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl RenderCache {
    pub fn new(capacity: usize, ttl: Option<Duration>) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).unwrap();
        Self {
            inner: Mutex::new(LruCache::new(cap)),
            ttl,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    pub fn get(&self, key: &(String, u64)) -> Option<String> {
        let mut cache = self.inner.lock();
        match cache.get(key) {
            Some(entry) => {
                if let Some(ttl) = self.ttl {
                    if entry.inserted_at.elapsed() > ttl {
                        cache.pop(key);
                        self.misses.fetch_add(1, Ordering::Relaxed);
                        return None;
                    }
                }
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(entry.value.clone())
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn insert(&self, key: (String, u64), value: String) {
        let mut cache = self.inner.lock();
        cache.put(
            key,
            CacheEntry {
                value,
                inserted_at: Instant::now(),
            },
        );
    }

    pub fn stats(&self) -> (u64, u64) {
        (
            self.hits.load(Ordering::Relaxed),
            self.misses.load(Ordering::Relaxed),
        )
    }
}
