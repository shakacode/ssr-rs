use std::path::PathBuf;
use std::time::{Duration, Instant};

use ssr::{JsRenderer, JsWorkerLog, Ssr, SsrConfig};

#[tokio::main]
async fn main() {
    let ssr = Ssr::new(SsrConfig {
        num_workers: 4,
        js_worker_log: JsWorkerLog::Minimal,
        global_js_renderer: Some(PathBuf::from("./examples/bench_ssr/renderer.js")),
        cache_size: 10_000,
        cache_ttl: None,
        stale_ttl: None,
        render_timeout: Duration::from_secs(30),
        memory_limit: None,
    })
    .await
    .expect("Failed to initialize SSR");

    let uri: http::Uri = "/benchmark".parse().unwrap();
    let data = serde_json::json!({
        "title": "Benchmark Page",
        "items": (0..100).map(|i| format!("item_{}", i)).collect::<Vec<_>>(),
        "nested": {
            "a": "value_a",
            "b": 42,
            "c": true,
            "d": [1, 2, 3, 4, 5]
        }
    });

    // Warmup
    for _ in 0..10 {
        let _ = ssr.render(&uri, &data, JsRenderer::Global).await.unwrap();
    }

    // --- Benchmark 1: Cold renders (bypass cache by varying data) ---
    let cold_iterations = 1000;
    let start = Instant::now();
    for i in 0..cold_iterations {
        let unique_data = serde_json::json!({"iteration": i, "payload": "x".repeat(100)});
        let _ = ssr
            .render(&uri, &unique_data, JsRenderer::Global)
            .await
            .unwrap();
    }
    let cold_elapsed = start.elapsed();
    let cold_avg_ns = cold_elapsed.as_nanos() / cold_iterations as u128;

    // --- Benchmark 2: Cached renders (same data every time) ---
    // First call populates cache
    let _ = ssr.render(&uri, &data, JsRenderer::Global).await.unwrap();

    let cached_iterations = 100_000;
    let start = Instant::now();
    for _ in 0..cached_iterations {
        let _ = ssr.render(&uri, &data, JsRenderer::Global).await.unwrap();
    }
    let cached_elapsed = start.elapsed();
    let cached_avg_ns = cached_elapsed.as_nanos() / cached_iterations as u128;

    // --- Benchmark 3: Throughput (concurrent renders) ---
    let concurrent_iterations = 10_000;
    let concurrency = 8;
    let start = Instant::now();
    let mut handles = Vec::with_capacity(concurrency);
    let ssr_clone = ssr.clone();
    let uri_clone = uri.clone();

    for _ in 0..concurrency {
        let s = ssr_clone.clone();
        let u = uri_clone.clone();
        handles.push(tokio::spawn(async move {
            for i in 0..(concurrent_iterations / concurrency) {
                let unique = serde_json::json!({"t": i});
                let _ = s.render(&u, &unique, JsRenderer::Global).await.unwrap();
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    let concurrent_elapsed = start.elapsed();
    let concurrent_avg_ns = concurrent_elapsed.as_nanos() / concurrent_iterations as u128;
    let concurrent_rps = concurrent_iterations as f64 / concurrent_elapsed.as_secs_f64();

    // --- Health stats ---
    let health = ssr.health().await;

    println!("=== ssr-rs Benchmark Results (embedded QuickJS) ===");
    println!();
    println!(
        "--- Cold Renders (no cache, {} iterations) ---",
        cold_iterations
    );
    println!("  Total:    {:?}", cold_elapsed);
    println!(
        "  Avg:      {:.1} us ({} ns)",
        cold_avg_ns as f64 / 1000.0,
        cold_avg_ns
    );
    println!("  Req/s:    {:.0}", 1_000_000_000.0 / cold_avg_ns as f64);
    println!();
    println!("--- Cached Renders ({} iterations) ---", cached_iterations);
    println!("  Total:    {:?}", cached_elapsed);
    println!("  Avg:      {:.1} ns", cached_avg_ns);
    println!("  Req/s:    {:.0}", 1_000_000_000.0 / cached_avg_ns as f64);
    println!();
    println!(
        "--- Concurrent Renders ({} total, {} concurrent) ---",
        concurrent_iterations, concurrency
    );
    println!("  Total:    {:?}", concurrent_elapsed);
    println!(
        "  Avg:      {:.1} us ({} ns)",
        concurrent_avg_ns as f64 / 1000.0,
        concurrent_avg_ns
    );
    println!("  Req/s:    {:.0}", concurrent_rps);
    println!();
    println!("--- Health ---");
    println!("  Cache hits:   {}", health.cache_hits);
    println!("  Cache misses: {}", health.cache_misses);
    println!("  Timeouts:     {}", health.timeouts);
    for w in &health.workers {
        println!(
            "  Worker {}: renders={}, errors={}, healthy={}",
            w.id, w.render_count, w.error_count, w.is_healthy
        );
    }
}
