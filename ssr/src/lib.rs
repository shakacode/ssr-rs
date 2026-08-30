#![deny(missing_docs)]

//! ## Installation
//! Add to your `Cargo.toml`:
//!
//! ```toml
//! ssr = "0.1"
//! ```
//!
//! ## How it works
//! On application start, you create an [`Ssr`] instance. Under the hood, it spins up a pool of
//! embedded QuickJS workers ready to accept rendering requests. The [`Ssr`] instance should be
//! stored in a web server's state, so handlers can access it during request handling.
//!
//! [`Ssr`] exposes [`render`](Ssr::render) for full HTML responses and
//! [`render_streaming`](Ssr::render_streaming) for chunked streaming responses.
//!
//! ## Initialization
//!
//! ```rust,no_run
//! use std::path::PathBuf;
//! use ssr::{Ssr, SsrConfig, JsWorkerLog};
//!
//! # async fn init() {
//! let ssr = Ssr::new(SsrConfig {
//!     num_workers: 4,
//!     js_worker_log: JsWorkerLog::Verbose,
//!     global_js_renderer: Some(PathBuf::from("./js/ssr.js")),
//!     cache_size: 1000,
//!     cache_ttl: None,
//!     stale_ttl: None,
//!     render_timeout: std::time::Duration::from_secs(30),
//!     memory_limit: None,
//! }).await.unwrap();
//! # }
//! ```
//!
//! ## Rendering
//!
//! ```rust,ignore
//! let uri = req.uri();
//! let data = db::get_data();
//! match ssr.render(uri, &data, JsRenderer::Global).await {
//!     Ok(html) => HttpResponse::Ok().body(html),
//!     Err(error) => {
//!         error!("Error: {}", error);
//!         HttpResponse::InternalServerError().finish()
//!     }
//! }
//! ```

extern crate log;

mod cache;
mod error;
mod health;
mod json;
mod runtime;
mod ssr;
mod streaming;
mod template;

#[cfg(feature = "v8")]
mod v8_engine;

pub use error::{InitializationError, RenderingError};
pub use health::{SsrHealth, WorkerHealth};
pub use ssr::{JsRenderer, JsWorkerLog, Ssr, SsrConfig};
