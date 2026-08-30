use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use http::Uri;
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::oneshot;

use crate::cache::{CacheKey, CacheResult, RenderCache};
use crate::error::{InitializationError, RenderingError};
use crate::health::{HealthTracker, SsrHealth, WorkerHealth};
use crate::runtime::WorkerPool;
use crate::streaming::ChunkStream;

/// Enum that instructs which JS renderer to use when [`Ssr::render`] gets called.
pub enum JsRenderer {
    /// Global JS renderer that was passed to [`Ssr::new`] during initialization via
    /// [`SsrConfig::global_js_renderer`].
    Global,
    /// JS renderer specific to the current request.
    PerRequest {
        /// A path to JS renderer
        path: PathBuf,
    },
}

/// Sets log verbosity of the SSR system.
pub enum JsWorkerLog {
    /// Logs only warnings and errors.
    Minimal,
    /// Logs all debugging information.
    Verbose,
}

/// Configuration for the SSR system.
pub struct SsrConfig {
    /// Number of JS worker contexts in the pool. Default: number of CPUs.
    pub num_workers: usize,
    /// Log verbosity.
    pub js_worker_log: JsWorkerLog,
    /// Path to a global JS renderer loaded once per worker at startup.
    pub global_js_renderer: Option<PathBuf>,
    /// Maximum number of rendered pages to cache. Default: 1000.
    pub cache_size: usize,
    /// Time before a cached entry is considered stale. Default: None (never stale).
    pub cache_ttl: Option<Duration>,
    /// Time after `cache_ttl` during which stale entries are still served
    /// while a background re-render is triggered. Default: None (no stale serving).
    pub stale_ttl: Option<Duration>,
    /// Maximum time to wait for a render before timing out. Default: 30s.
    pub render_timeout: Duration,
    /// Per-worker JS memory limit in bytes. None = unlimited.
    pub memory_limit: Option<usize>,
}

impl Default for SsrConfig {
    fn default() -> Self {
        Self {
            num_workers: num_cpus::get(),
            js_worker_log: JsWorkerLog::Minimal,
            global_js_renderer: None,
            cache_size: 1000,
            cache_ttl: None,
            stale_ttl: None,
            render_timeout: Duration::from_secs(30),
            memory_limit: None,
        }
    }
}

/// The main struct of the crate. Manages an embedded QuickJS worker pool and handles rendering.
#[derive(Clone)]
pub struct Ssr {
    pool: Arc<WorkerPool>,
    cache: Arc<RenderCache>,
    inflight: Arc<Mutex<HashMap<CacheKey, Vec<oneshot::Sender<String>>>>>,
    render_timeout: Duration,
    health: Arc<HealthTracker>,
}

impl Ssr {
    /// Creates a new [`Ssr`] instance with the given configuration.
    pub async fn new(cfg: SsrConfig) -> Result<Self, InitializationError> {
        let global_renderer_path = match &cfg.global_js_renderer {
            Some(path) => {
                let canonical = std::fs::canonicalize(path).map_err(|e| {
                    InitializationError::ModuleLoadError {
                        path: path.display().to_string(),
                        message: e.to_string(),
                    }
                })?;
                Some(canonical)
            }
            None => None,
        };

        let pool = WorkerPool::new(
            cfg.num_workers,
            global_renderer_path.as_deref(),
            cfg.memory_limit,
        )?;

        let cache = RenderCache::new(cfg.cache_size, cfg.cache_ttl, cfg.stale_ttl);
        let health = HealthTracker::new();

        log::info!("SSR system initialized with {} workers", cfg.num_workers);

        Ok(Self {
            pool: Arc::new(pool),
            cache: Arc::new(cache),
            inflight: Arc::new(Mutex::new(HashMap::new())),
            render_timeout: cfg.render_timeout,
            health: Arc::new(health),
        })
    }

    /// Renders a response to an incoming request.
    ///
    /// Checks the render cache first:
    /// - **Fresh hit**: returned immediately.
    /// - **Stale hit**: returned immediately, background re-render triggered.
    /// - **Miss**: renders with timeout, caches result.
    pub async fn render<D: Serialize>(
        &self,
        uri: &Uri,
        data: &D,
        js_renderer: JsRenderer,
    ) -> Result<String, RenderingError> {
        let render_start = std::time::Instant::now();
        let (path, query) = Self::parse_uri(uri)?;
        let json_data = {
            let mut buf = Vec::new();
            crate::json::to_writer(data, &mut buf)?;
            String::from_utf8(buf).unwrap()
        };

        let data_hash = xxhash_rust::xxh3::xxh3_64(json_data.as_bytes());
        let cache_key = (path.to_string(), query.map(|q| q.to_string()), data_hash);

        match self.cache.get(&cache_key) {
            CacheResult::Fresh(html) => {
                self.health.record_cache_hit();
                log::debug!(
                    "cache hit (fresh) for {} in {:?}",
                    path,
                    render_start.elapsed()
                );
                return Ok(html);
            }
            CacheResult::Stale(html) => {
                self.health.record_stale_hit();
                log::debug!(
                    "cache hit (stale) for {} in {:?}, background revalidate",
                    path,
                    render_start.elapsed()
                );
                let pool = self.pool.clone();
                let cache = self.cache.clone();
                let key = cache_key.clone();
                let json = json_data.clone();
                let path_str = path.to_string();
                let query_str = query.map(|q| q.to_string());
                let timeout = self.render_timeout;
                tokio::spawn(async move {
                    if let Some((worker_idx, sender)) = pool.dispatch() {
                        let result = tokio::time::timeout(
                            timeout,
                            WorkerPool::render(&sender, path_str, query_str, json),
                        )
                        .await;
                        if let Ok(Ok(html)) = result {
                            cache.insert(key, html);
                        } else if let Ok(Err(_)) = result {
                            pool.open_circuit(worker_idx);
                            let _ = pool.replace_worker(worker_idx).await;
                            pool.close_circuit(worker_idx);
                        }
                    }
                });
                return Ok(html);
            }
            CacheResult::Miss => {
                self.health.record_cache_miss();
                log::trace!("cache miss for {}", path);
            }
        }

        // Check if another request is already rendering this key
        let maybe_rx = {
            let mut inflight = self.inflight.lock();
            if let Some(waiters) = inflight.get_mut(&cache_key) {
                let (tx, rx) = oneshot::channel();
                waiters.push(tx);
                Some(rx)
            } else {
                inflight.insert(cache_key.clone(), Vec::new());
                None
            }
        };

        if let Some(rx) = maybe_rx {
            match rx.await {
                Ok(html) => return Ok(html),
                Err(_) => {
                    // Leader failed, fall through to render ourselves
                }
            }
        }

        // Per-request renderers are not currently supported in the new architecture
        // TODO: Implement per-request renderer loading in worker pool
        if matches!(js_renderer, JsRenderer::PerRequest { .. }) {
            self.clear_inflight(&cache_key);
            return Err(RenderingError::RuntimeError(
                "Per-request renderers are not yet supported. Use JsRenderer::Global.".to_string(),
            ));
        }

        let path_owned = path.to_string();
        let query_owned = query.map(|q| q.to_string());
        let dispatch = self.pool.dispatch();

        let (worker_idx, sender) = match dispatch {
            Some(d) => d,
            None => {
                if let Some(stale) = self.cache.get_stale(&cache_key) {
                    self.notify_inflight(&cache_key, &stale);
                    return Ok(stale);
                }
                self.clear_inflight(&cache_key);
                return Err(RenderingError::WorkersUnavailable);
            }
        };

        let result = tokio::time::timeout(
            self.render_timeout,
            WorkerPool::render(&sender, path_owned, query_owned, json_data),
        )
        .await;

        match result {
            Ok(Ok(html)) => {
                self.cache.insert(cache_key.clone(), html.clone());
                self.notify_inflight(&cache_key, &html);
                log::info!(
                    "render complete for {} in {:?}",
                    path,
                    render_start.elapsed()
                );
                Ok(html)
            }
            Ok(Err(e)) => {
                self.pool.open_circuit(worker_idx);
                log::warn!(
                    "render error for {} on worker {}: {}, replacing worker",
                    path,
                    worker_idx,
                    e
                );
                // Spawn replacement as background task to avoid hanging if worker is blocked
                let pool = self.pool.clone();
                tokio::spawn(async move {
                    let _ = pool.replace_worker(worker_idx).await;
                    pool.close_circuit(worker_idx);
                });
                self.clear_inflight(&cache_key);
                if let Some(stale) = self.cache.get_stale(&cache_key) {
                    self.notify_inflight(&cache_key, &stale);
                    log::info!("serving stale cache for {} after render error", path);
                    Ok(stale)
                } else {
                    Err(e)
                }
            }
            Err(_) => {
                self.health.record_timeout();
                self.pool.open_circuit(worker_idx);
                log::error!(
                    "render timeout for {} on worker {}, replacing worker",
                    path,
                    worker_idx
                );
                // Spawn replacement as background task to avoid hanging if worker is blocked
                let pool = self.pool.clone();
                tokio::spawn(async move {
                    let _ = pool.replace_worker(worker_idx).await;
                    pool.close_circuit(worker_idx);
                });
                self.clear_inflight(&cache_key);
                if let Some(stale) = self.cache.get_stale(&cache_key) {
                    self.notify_inflight(&cache_key, &stale);
                    log::info!("serving stale cache for {} after timeout", path);
                    Ok(stale)
                } else {
                    Err(RenderingError::RenderTimeout)
                }
            }
        }
    }

    /// Renders a response as a stream of chunks.
    ///
    /// The JS renderer can call `__sendChunk(chunk)` to emit HTML chunks
    /// progressively. The returned stream yields each chunk as `Bytes`.
    ///
    /// Streaming responses are not cached.
    pub async fn render_streaming<D: Serialize>(
        &self,
        uri: &Uri,
        data: &D,
        js_renderer: JsRenderer,
    ) -> Result<(String, ChunkStream), RenderingError> {
        let (path, query) = Self::parse_uri(uri)?;
        let json_data = {
            let mut buf = Vec::new();
            crate::json::to_writer(data, &mut buf)?;
            String::from_utf8(buf).unwrap()
        };

        // Per-request renderers are not currently supported in the new architecture
        if matches!(js_renderer, JsRenderer::PerRequest { .. }) {
            return Err(RenderingError::RuntimeError(
                "Per-request renderers are not yet supported. Use JsRenderer::Global.".to_string(),
            ));
        }

        let path_owned = path.to_string();
        let query_owned = query.map(|q| q.to_string());
        let (_worker_idx, sender) = self
            .pool
            .dispatch()
            .ok_or(RenderingError::WorkersUnavailable)?;

        let result = tokio::time::timeout(
            self.render_timeout,
            WorkerPool::render_streaming(&sender, path_owned, query_owned, json_data),
        )
        .await;

        match result {
            Ok(Ok(pair)) => Ok(pair),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                self.health.record_timeout();
                Err(RenderingError::RenderTimeout)
            }
        }
    }

    /// Returns the current health status of the SSR system.
    pub async fn health(&self) -> SsrHealth {
        let worker_stats = self.pool.worker_stats().await;
        let (hits, stale_hits, misses) = self.cache.stats();
        SsrHealth {
            workers: worker_stats
                .into_iter()
                .map(|s| WorkerHealth {
                    id: s.id,
                    render_count: s.render_count,
                    error_count: s.error_count,
                    last_render_at: s.last_render_at,
                    is_healthy: s.consecutive_errors < 5,
                })
                .collect(),
            cache_hits: hits,
            cache_stale_hits: stale_hits,
            cache_misses: misses,
            timeouts: self
                .health
                .timeouts
                .load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    fn parse_uri(uri: &Uri) -> Result<(&str, Option<&str>), RenderingError> {
        match uri.path_and_query() {
            Some(pq) => Ok((pq.path(), pq.query())),
            None => Err(RenderingError::InvalidUri),
        }
    }

    fn notify_inflight(&self, key: &CacheKey, html: &str) {
        let mut inflight = self.inflight.lock();
        if let Some(waiters) = inflight.remove(key) {
            for tx in waiters {
                let _ = tx.send(html.to_string());
            }
        }
    }

    fn clear_inflight(&self, key: &CacheKey) {
        let mut inflight = self.inflight.lock();
        inflight.remove(key);
    }

    /// Gracefully shut down the SSR system.
    ///
    /// Signals all workers to stop and waits for in-flight requests to complete.
    /// After shutdown, the [`Ssr`] instance should not be used for further renders.
    pub async fn shutdown(&self) {
        log::info!("shutting down SSR system");
        self.pool.shutdown().await;
        log::info!("SSR shutdown complete");
    }

    /// Returns metrics in Prometheus text exposition format.
    ///
    /// Exposes: render counts, cache stats, timeouts, worker health.
    /// Use this with a `/metrics` HTTP endpoint for Prometheus scraping.
    pub async fn prometheus_metrics(&self) -> String {
        let health = self.health().await;
        let mut out = String::with_capacity(512);

        // Cache metrics
        out.push_str("# HELP ssr_cache_hits_total Total fresh cache hits.\n");
        out.push_str("# TYPE ssr_cache_hits_total counter\n");
        out.push_str(&format!("ssr_cache_hits_total {}\n", health.cache_hits));

        out.push_str("# HELP ssr_cache_stale_hits_total Total stale cache hits (served while revalidating).\n");
        out.push_str("# TYPE ssr_cache_stale_hits_total counter\n");
        out.push_str(&format!(
            "ssr_cache_stale_hits_total {}\n",
            health.cache_stale_hits
        ));

        out.push_str("# HELP ssr_cache_misses_total Total cache misses.\n");
        out.push_str("# TYPE ssr_cache_misses_total counter\n");
        out.push_str(&format!("ssr_cache_misses_total {}\n", health.cache_misses));

        // Render metrics
        let total_renders: u64 = health.workers.iter().map(|w| w.render_count).sum();
        let total_errors: u64 = health.workers.iter().map(|w| w.error_count).sum();

        out.push_str("# HELP ssr_renders_total Total successful renders across all workers.\n");
        out.push_str("# TYPE ssr_renders_total counter\n");
        out.push_str(&format!("ssr_renders_total {}\n", total_renders));

        out.push_str("# HELP ssr_render_errors_total Total render errors across all workers.\n");
        out.push_str("# TYPE ssr_render_errors_total counter\n");
        out.push_str(&format!("ssr_render_errors_total {}\n", total_errors));

        out.push_str("# HELP ssr_timeouts_total Total render timeouts.\n");
        out.push_str("# TYPE ssr_timeouts_total counter\n");
        out.push_str(&format!("ssr_timeouts_total {}\n", health.timeouts));

        // Worker metrics
        out.push_str("# HELP ssr_worker_renders_total Per-worker render count.\n");
        out.push_str("# TYPE ssr_worker_renders_total counter\n");
        for w in &health.workers {
            out.push_str(&format!(
                "ssr_worker_renders_total{{worker=\"{}\"}} {}\n",
                w.id, w.render_count
            ));
        }

        out.push_str("# HELP ssr_worker_errors_total Per-worker error count.\n");
        out.push_str("# TYPE ssr_worker_errors_total counter\n");
        for w in &health.workers {
            out.push_str(&format!(
                "ssr_worker_errors_total{{worker=\"{}\"}} {}\n",
                w.id, w.error_count
            ));
        }

        out.push_str(
            "# HELP ssr_worker_healthy Per-worker health status (1=healthy, 0=unhealthy).\n",
        );
        out.push_str("# TYPE ssr_worker_healthy gauge\n");
        for w in &health.workers {
            out.push_str(&format!(
                "ssr_worker_healthy{{worker=\"{}\"}} {}\n",
                w.id,
                if w.is_healthy { 1 } else { 0 }
            ));
        }

        out
    }
}
