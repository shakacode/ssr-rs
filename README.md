# ssr

[![crates.io](https://meritbadge.herokuapp.com/ssr)](https://crates.io/crates/ssr)
[![API docs](https://docs.rs/ssr/badge.svg)](https://docs.rs/ssr)
[![LGPL-3.0 licensed](https://img.shields.io/badge/license-LGPL-blue.svg)](./LICENSE)

Server-Side Rendering of JS web apps for Rust web servers. No Node.js required.

## Architecture

```
Renderer source → Template Detector → Simple? → NativeTemplate (Rust string formatting, ~10 us)
                                        ↓ No
                                   QuickJS bytecode (interpreter, ~80 us)
                                   or V8 JIT (with --features v8, ~95 us)
```

Three-tier rendering engine:
1. **Native template** — for simple `module.exports.render = () => \`...\`` patterns, renders via direct Rust string formatting. Zero JS engine overhead.
2. **QuickJS** — embedded interpreter for complex renderers. Bytecode precompiled at startup.
3. **V8 JIT** — optional feature for heavy React/Vue SSR. Near-native JS execution.

## Features

- **No Node.js** — embedded JS engines, no child processes, no TCP IPC, no npm
- **Native fast path** — simple templates render at ~10 us (32x faster than Node.js)
- **Worker pool** — dedicated OS threads per worker, round-robin dispatch
- **LRU cache** — with stale-while-revalidate for zero-latency repeat renders
- **Circuit breaker** — auto-replaces failed workers, serves stale cache on error
- **Request dedup** — concurrent requests for the same key share one render
- **Streaming SSR** — via `__sendChunk` callback and `impl Stream`
- **Graceful shutdown** — drains in-flight requests before exit
- **Structured logging** — render timing, cache stats, circuit breaker events

## Performance

```
                    Node.js TCP    ssr-rs       Improvement
Simple template:    274.8 us       10.0 us      27.5x faster
Complex JS:         377.3 us       80.7 us      4.7x faster (QuickJS)
Complex JS (V8):    377.3 us       95.2 us      4.0x faster (V8 JIT)
Cached render:      N/A            1.6 us       near-zero
Concurrent:         4,208 req/s    524,450 req/s 125x throughput
```

## Installation

```toml
[dependencies]
ssr = "0.1"

# Optional: V8 JIT for heavy React/Vue SSR
ssr = { version = "0.1", features = ["v8"] }
```

## Usage

```rust
use std::path::PathBuf;
use std::time::Duration;
use ssr::{Ssr, SsrConfig, JsRenderer, JsWorkerLog};

let ssr = Ssr::new(SsrConfig {
    num_workers: 4,
    js_worker_log: JsWorkerLog::Minimal,
    global_js_renderer: Some(PathBuf::from("./js/renderer.js")),
    cache_size: 1000,
    cache_ttl: Some(Duration::from_secs(60)),
    stale_ttl: Some(Duration::from_secs(120)),
    render_timeout: Duration::from_secs(30),
    memory_limit: None,
}).await.unwrap();

// Render
let html = ssr.render(&uri, &data, JsRenderer::Global).await?;

// Streaming render
let (shell, stream) = ssr.render_streaming(&uri, &data, JsRenderer::Global).await?;

// Health check
let health = ssr.health().await;

// Graceful shutdown
ssr.shutdown().await;
```

## Renderer Contract

Your JS renderer exports a `render` function:

```javascript
module.exports.render = function({url, jsonData, hydrationData}) {
    return `<!DOCTYPE html>
    <html>
    <body>
        <div id="app">${jsonData}</div>
        <script>window.__DATA__=${hydrationData}</script>
    </body>
    </html>`;
};
```

Simple template literals are detected and compiled to native Rust for maximum performance. Complex renderers with loops, conditionals, or function calls use QuickJS or V8.

## Configuration

| Field | Default | Description |
|-------|---------|-------------|
| `num_workers` | CPU count | Number of JS worker threads |
| `global_js_renderer` | None | Path to renderer JS file |
| `cache_size` | 1000 | Max cached renders |
| `cache_ttl` | None | Time before cache entry goes stale |
| `stale_ttl` | None | Time after stale to serve while revalidating |
| `render_timeout` | 30s | Max time per render before timeout |
| `memory_limit` | None | Per-worker JS memory limit (bytes) |

## License

`ssr` is licensed under the terms of the LGPLv3 license.

A commercial-friendly license is available. Contact [contact@shakacode.com](mailto:contact@shakacode.com).
