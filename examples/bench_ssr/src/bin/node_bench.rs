use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

const PORT: u16 = 9100;

struct NodeWorker {
    child: Child,
}

impl NodeWorker {
    async fn start() -> Self {
        let mut cmd = Command::new("node");
        cmd.kill_on_drop(true);
        cmd.arg("./examples/bench_ssr/node_worker.js");
        cmd.env("PORT", PORT.to_string());
        cmd.env("LOG", "minimal");
        cmd.stdout(Stdio::inherit());
        cmd.stderr(Stdio::inherit());

        let child = cmd.spawn().expect("Failed to spawn Node.js worker");

        // Wait for worker to be ready
        for attempt in 1..=20 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if TcpStream::connect(format!("127.0.0.1:{}", PORT))
                .await
                .is_ok()
            {
                return Self { child };
            }
            if attempt == 20 {
                panic!("Node.js worker failed to start");
            }
        }
        unreachable!()
    }

    async fn render(&self, url_path: &str, json_data: &str) -> Result<String, String> {
        let mut stream = TcpStream::connect(format!("127.0.0.1:{}", PORT))
            .await
            .map_err(|e| e.to_string())?;

        let meta = json!({
            "requestId": "bench",
            "requestRenderer": null,
            "url": {"path": url_path, "query": null},
        });
        let meta_bytes = serde_json::to_vec(&meta).unwrap();
        let data_string = serde_json::to_string(json_data).unwrap();
        let data_bytes = data_string.as_bytes();

        let meta_len = meta_bytes.len() as u32;
        let data_len = data_bytes.len() as u32;

        let mut input = Vec::new();
        input.extend_from_slice(&meta_len.to_be_bytes());
        input.extend_from_slice(&data_len.to_be_bytes());
        input.extend_from_slice(&meta_bytes);
        input.extend_from_slice(data_bytes);

        stream.write_all(&input).await.map_err(|e| e.to_string())?;

        let mut res = String::new();
        stream
            .read_to_string(&mut res)
            .await
            .map_err(|e| e.to_string())?;

        if res.starts_with("ERROR:") {
            Err(res)
        } else {
            Ok(res)
        }
    }
}

impl Drop for NodeWorker {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

#[tokio::main]
async fn main() {
    let worker = NodeWorker::start().await;

    let uri = "/benchmark";
    let data = json!({
        "title": "Benchmark Page",
        "items": (0..100).map(|i| format!("item_{}", i)).collect::<Vec<_>>(),
        "nested": {
            "a": "value_a",
            "b": 42,
            "c": true,
            "d": [1, 2, 3, 4, 5]
        }
    });
    let data_str = serde_json::to_string(&data).unwrap();

    // Warmup
    for _ in 0..10 {
        let _ = worker.render(uri, &data_str).await.unwrap();
    }

    // --- Benchmark 1: Cold renders (varying data, no caching possible) ---
    let cold_iterations = 1000;
    let start = Instant::now();
    for i in 0..cold_iterations {
        let unique_data = json!({"iteration": i, "payload": "x".repeat(100)});
        let unique_str = serde_json::to_string(&unique_data).unwrap();
        let _ = worker.render(uri, &unique_str).await.unwrap();
    }
    let cold_elapsed = start.elapsed();
    let cold_avg_ns = cold_elapsed.as_nanos() / cold_iterations as u128;

    // --- Benchmark 2: Repeated renders (same data, but no cache in Node.js arch) ---
    let repeated_iterations = 10_000;
    let start = Instant::now();
    for _ in 0..repeated_iterations {
        let _ = worker.render(uri, &data_str).await.unwrap();
    }
    let repeated_elapsed = start.elapsed();
    let repeated_avg_ns = repeated_elapsed.as_nanos() / repeated_iterations as u128;

    // --- Benchmark 3: Concurrent renders (each opens its own TCP connection, like old arch) ---
    let concurrent_iterations = 5_000;
    let concurrency = 8;
    let start = Instant::now();
    let mut handles = Vec::with_capacity(concurrency);

    for _ in 0..concurrency {
        handles.push(tokio::spawn(async move {
            for i in 0..(concurrent_iterations / concurrency) {
                let unique = json!({"t": i});
                let unique_str = serde_json::to_string(&unique).unwrap();
                // Each render opens a new TCP connection (same as old architecture)
                let mut stream = TcpStream::connect(format!("127.0.0.1:{}", PORT))
                    .await
                    .unwrap();

                let meta = json!({
                    "requestId": "bench",
                    "requestRenderer": null,
                    "url": {"path": "/benchmark", "query": null},
                });
                let meta_bytes = serde_json::to_vec(&meta).unwrap();
                let data_bytes = unique_str.as_bytes();
                let meta_len = meta_bytes.len() as u32;
                let data_len = data_bytes.len() as u32;

                let mut input = Vec::new();
                input.extend_from_slice(&meta_len.to_be_bytes());
                input.extend_from_slice(&data_len.to_be_bytes());
                input.extend_from_slice(&meta_bytes);
                input.extend_from_slice(data_bytes);

                stream.write_all(&input).await.unwrap();
                let mut res = String::new();
                stream.read_to_string(&mut res).await.unwrap();
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    let concurrent_elapsed = start.elapsed();
    let concurrent_avg_ns = concurrent_elapsed.as_nanos() / concurrent_iterations as u128;
    let concurrent_rps = concurrent_iterations as f64 / concurrent_elapsed.as_secs_f64();

    println!("=== Node.js Worker Benchmark (TCP IPC) ===");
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
    println!(
        "--- Repeated Renders ({} iterations, no cache) ---",
        repeated_iterations
    );
    println!("  Total:    {:?}", repeated_elapsed);
    println!(
        "  Avg:      {:.1} us ({} ns)",
        repeated_avg_ns as f64 / 1000.0,
        repeated_avg_ns
    );
    println!(
        "  Req/s:    {:.0}",
        1_000_000_000.0 / repeated_avg_ns as f64
    );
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
}
