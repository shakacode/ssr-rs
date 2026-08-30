use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[derive(Debug, Default)]
pub(crate) struct WorkerStats {
    pub id: usize,
    pub render_count: u64,
    pub error_count: u64,
    pub consecutive_errors: u64,
    pub last_render_at: Option<Instant>,
}

impl WorkerStats {
    pub fn new(id: usize) -> Self {
        Self {
            id,
            ..Default::default()
        }
    }

    pub fn record_success(&mut self) {
        self.render_count += 1;
        self.consecutive_errors = 0;
        self.last_render_at = Some(Instant::now());
    }

    pub fn record_error(&mut self) {
        self.error_count += 1;
        self.consecutive_errors += 1;
    }
}

pub(crate) struct HealthTracker {
    pub cache_hits: AtomicU64,
    pub cache_stale_hits: AtomicU64,
    pub cache_misses: AtomicU64,
    pub timeouts: AtomicU64,
}

impl HealthTracker {
    pub fn new() -> Self {
        Self {
            cache_hits: AtomicU64::new(0),
            cache_stale_hits: AtomicU64::new(0),
            cache_misses: AtomicU64::new(0),
            timeouts: AtomicU64::new(0),
        }
    }

    pub fn record_cache_hit(&self) {
        self.cache_hits.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_stale_hit(&self) {
        self.cache_stale_hits.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_cache_miss(&self) {
        self.cache_misses.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_timeout(&self) {
        self.timeouts.fetch_add(1, Ordering::Relaxed);
    }
}

/// Health status of the SSR system.
pub struct SsrHealth {
    /// Per-worker health info.
    pub workers: Vec<WorkerHealth>,
    /// Total fresh cache hits since startup.
    pub cache_hits: u64,
    /// Total stale cache hits since startup (served stale, background re-render triggered).
    pub cache_stale_hits: u64,
    /// Total cache misses since startup.
    pub cache_misses: u64,
    /// Total render timeouts since startup.
    pub timeouts: u64,
}

/// Health status of a single JS worker.
pub struct WorkerHealth {
    /// Worker ID.
    pub id: usize,
    /// Total successful renders.
    pub render_count: u64,
    /// Total render errors.
    pub error_count: u64,
    /// Time of last successful render, if any.
    pub last_render_at: Option<Instant>,
    /// Whether the worker is considered healthy (< 5 consecutive errors).
    pub is_healthy: bool,
}
