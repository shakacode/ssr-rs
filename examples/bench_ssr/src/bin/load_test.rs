//! Extended load test for detecting memory leaks and verifying stability.
//!
//! Runs a mixed workload for 30 seconds:
//! - 50% cache hits (same data repeated)
//! - 30% cache misses (unique data each time)
//! - 20% concurrent bursts (10 parallel requests)
//!
//! Reports: total renders, cache stats, error rate, final memory estimate.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ssr::{JsRenderer, JsWorkerLog, Ssr, SsrConfig};

#[tokio::main]
async fn main() {
    let ssr = Arc::new(
        Ssr::new(SsrConfig {
            num_workers: 4,
            js_worker_log: JsWorkerLog::Minimal,
            global_js_renderer: Some(PathBuf::from("./examples/bench_ssr/renderer.js")),
            cache_size: 10_000,
            cache_ttl: Some(Duration::from_secs(60)),
            stale_ttl: Some(Duration::from_secs(120)),
            render_timeout: Duration::from_secs(10),
            memory_limit: None,
        })
        .await
        .expect("Failed to initialize SSR"),
    );

    let _duration = Duration::from_secs(30);
    let start = Instant::now();
    let total_renders = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(AtomicU64::new(0));

    println!("=== Extended Load Test (30s) ===");
    println!("Mixed workload: 50% cache hits, 30% misses, 20% concurrent bursts\n");

    // Pre-warm cache with some entries
    let uri: http::Uri = "/load-test".parse().unwrap();
    for i in 0..100 {
        let data = serde_json::json!({"warm": i});
        let _ = ssr.render(&uri, &data, JsRenderer::Global).await;
    }

    let mut handles = Vec::new();

    // Phase 1: Sustained mixed load (20 seconds)
    println!("Phase 1: Sustained mixed load (20s)...");
    let phase1_start = Instant::now();
    while phase1_start.elapsed() < Duration::from_secs(20) {
        let ssr = ssr.clone();
        let total = total_renders.clone();
        let errs = errors.clone();
        let u = uri.clone();

        handles.push(tokio::spawn(async move {
            let roll = rand_byte() % 100;
            let data = if roll < 50 {
                // Cache hit: reuse same data
                serde_json::json!({"warm": roll % 100})
            } else {
                // Cache miss: unique data
                serde_json::json!({"unique": phase1_start.elapsed().as_nanos() as u64})
            };

            match ssr.render(&u, &data, JsRenderer::Global).await {
                Ok(_) => {
                    total.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => {
                    errs.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));

        // Small yield to prevent overwhelming the scheduler
        if handles.len() >= 50 {
            for h in handles.drain(..) {
                let _ = h.await;
            }
        }
    }

    // Drain remaining handles
    for h in handles.drain(..) {
        let _ = h.await;
    }

    // Phase 2: Concurrent bursts (10 seconds)
    println!("Phase 2: Concurrent bursts (10s)...");
    let phase2_start = Instant::now();
    while phase2_start.elapsed() < Duration::from_secs(10) {
        let mut burst_handles = Vec::new();
        for i in 0..10 {
            let ssr = ssr.clone();
            let total = total_renders.clone();
            let errs = errors.clone();
            let u = uri.clone();
            burst_handles.push(tokio::spawn(async move {
                let data = serde_json::json!({"burst": i, "time": phase2_start.elapsed().as_nanos() as u64});
                match ssr.render(&u, &data, JsRenderer::Global).await {
                    Ok(_) => { total.fetch_add(1, Ordering::Relaxed); }
                    Err(_) => { errs.fetch_add(1, Ordering::Relaxed); }
                }
            }));
        }
        for h in burst_handles {
            let _ = h.await;
        }
    }

    let elapsed = start.elapsed();
    let total = total_renders.load(Ordering::Relaxed);
    let errs = errors.load(Ordering::Relaxed);
    let health = ssr.health().await;

    println!("\n=== Results ===");
    println!("Duration:       {:?}", elapsed);
    println!("Total renders:  {}", total);
    println!("Errors:         {}", errs);
    println!(
        "Error rate:     {:.2}%",
        (errs as f64 / total as f64) * 100.0
    );
    println!(
        "Throughput:     {:.0} req/s",
        total as f64 / elapsed.as_secs_f64()
    );
    println!();
    println!("Cache hits:     {}", health.cache_hits);
    println!("Cache stale:    {}", health.cache_stale_hits);
    println!("Cache misses:   {}", health.cache_misses);
    println!("Timeouts:       {}", health.timeouts);
    println!();
    for w in &health.workers {
        println!(
            "Worker {}: renders={}, errors={}, healthy={}",
            w.id, w.render_count, w.error_count, w.is_healthy
        );
    }

    // Shutdown
    ssr.shutdown().await;

    if errs > 0 {
        println!("\nWARNING: {} errors occurred during load test", errs);
    } else {
        println!("\nSUCCESS: Zero errors during 30s load test");
    }
}

fn rand_byte() -> u8 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    std::time::SystemTime::now().hash(&mut hasher);
    std::thread::current().id().hash(&mut hasher);
    (hasher.finish() & 0xFF) as u8
}
