use std::path::PathBuf;
use std::time::{Duration, Instant};

use ssr::{JsRenderer, JsWorkerLog, Ssr, SsrConfig};

#[tokio::main]
async fn main() {
    let ssr = Ssr::new(SsrConfig {
        num_workers: 4,
        js_worker_log: JsWorkerLog::Minimal,
        global_js_renderer: Some(PathBuf::from("./examples/bench_ssr/complex_renderer.js")),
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
        "title": "Complex Benchmark Page",
        "items": (0..100).map(|i| format!("item_{}", i)).collect::<Vec<_>>(),
        "nested": {
            "a": "value_a",
            "b": 42,
            "c": true
        }
    });

    // Warmup
    for _ in 0..10 {
        let _ = ssr.render(&uri, &data, JsRenderer::Global).await.unwrap();
    }

    // Cold renders
    let cold_iterations = 1000;
    let start = Instant::now();
    for i in 0..cold_iterations {
        let unique_data = serde_json::json!({
            "title": format!("Page {}", i),
            "items": (0..50).map(|j| format!("item_{}_{}", i, j)).collect::<Vec<_>>(),
            "nested": {"a": "x", "b": i, "c": i % 2 == 0}
        });
        let _ = ssr
            .render(&uri, &unique_data, JsRenderer::Global)
            .await
            .unwrap();
    }
    let cold_elapsed = start.elapsed();
    let cold_avg_ns = cold_elapsed.as_nanos() / cold_iterations as u128;

    // Cached renders
    let _ = ssr.render(&uri, &data, JsRenderer::Global).await.unwrap();
    let cached_iterations = 100_000;
    let start = Instant::now();
    for _ in 0..cached_iterations {
        let _ = ssr.render(&uri, &data, JsRenderer::Global).await.unwrap();
    }
    let cached_elapsed = start.elapsed();
    let cached_avg_ns = cached_elapsed.as_nanos() / cached_iterations as u128;

    let engine = if cfg!(feature = "v8") {
        "V8 JIT"
    } else {
        "QuickJS"
    };

    println!("=== Complex Renderer Benchmark ({}) ===", engine);
    println!();
    println!("--- Cold Renders ({} iterations) ---", cold_iterations);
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
    println!("  Avg:      {} ns", cached_avg_ns);
    println!("  Req/s:    {:.0}", 1_000_000_000.0 / cached_avg_ns as f64);
}
