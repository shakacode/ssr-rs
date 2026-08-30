use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};

use bytes::Bytes;
use rquickjs::{Context, Function, Module, Object, Runtime, WriteOptions};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::error::{InitializationError, RenderingError};
use crate::health::WorkerStats;
use crate::streaming::ChunkStream;
use crate::template::{try_parse_native_template, NativeTemplate};

#[cfg(feature = "v8")]
use crate::v8_engine::V8Engine;

const CJS_SHIM_PREFIX: &str = r#"
var module = { exports: {} };
var exports = module.exports;
var require = function(path) {
    throw new Error("require('" + path + "') is not supported. Bundle your renderer into a single file.");
};
"#;

const CJS_SHIM_EXPORT: &str =
    "\nglobalThis.__render = module.exports.render;\nexport var render = module.exports.render;\n";

pub(crate) enum CompiledRenderer {
    Native(NativeTemplate),
    #[cfg(feature = "v8")]
    V8Source(String),
    Bytecode(Vec<u8>),
}

impl Clone for CompiledRenderer {
    fn clone(&self) -> Self {
        match self {
            Self::Native(t) => Self::Native(t.clone()),
            #[cfg(feature = "v8")]
            Self::V8Source(s) => Self::V8Source(s.clone()),
            Self::Bytecode(b) => Self::Bytecode(b.clone()),
        }
    }
}

pub(crate) enum WorkRequest {
    Render {
        url_path: String,
        query: Option<String>,
        json_data: String,
        response: oneshot::Sender<Result<String, RenderingError>>,
    },
    RenderStreaming {
        url_path: String,
        query: Option<String>,
        json_data: String,
        response: oneshot::Sender<Result<(String, ChunkStream), RenderingError>>,
    },
    Replace {
        compiled: Option<CompiledRenderer>,
        memory_limit: Option<usize>,
        response: oneshot::Sender<Result<(), InitializationError>>,
    },
    Stats {
        response: oneshot::Sender<WorkerStats>,
    },
    Shutdown,
}

enum RenderEngine {
    Native(NativeTemplate),
    #[cfg(feature = "v8")]
    V8(V8Engine),
    QuickJs {
        #[allow(dead_code)]
        runtime: Runtime, // kept alive — must outlive Context
        context: Context,
    },
}

unsafe impl Send for RenderEngine {}

struct JsWorker {
    id: usize,
    engine: RenderEngine,
    stats: WorkerStats,
}

unsafe impl Send for JsWorker {}

impl JsWorker {
    fn new(
        id: usize,
        compiled: Option<&CompiledRenderer>,
        memory_limit: Option<usize>,
    ) -> Result<Self, InitializationError> {
        let engine = match compiled {
            Some(CompiledRenderer::Native(template)) => RenderEngine::Native(template.clone()),
            #[cfg(feature = "v8")]
            Some(CompiledRenderer::V8Source(source)) => {
                let v8 = V8Engine::new(source)?;
                RenderEngine::V8(v8)
            }
            Some(CompiledRenderer::Bytecode(bytecode)) => {
                let runtime = Runtime::new()
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                if let Some(limit) = memory_limit {
                    runtime.set_memory_limit(limit);
                }
                let context = Context::full(&runtime)
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                let engine = RenderEngine::QuickJs { runtime, context };
                let mut worker = Self {
                    id,
                    engine,
                    stats: WorkerStats::new(id),
                };
                worker.load_bytecode(bytecode)?;
                return Ok(worker);
            }
            None => {
                let runtime = Runtime::new()
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                if let Some(limit) = memory_limit {
                    runtime.set_memory_limit(limit);
                }
                let context = Context::full(&runtime)
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                RenderEngine::QuickJs { runtime, context }
            }
        };

        Ok(Self {
            id,
            engine,
            stats: WorkerStats::new(id),
        })
    }

    fn load_bytecode(&mut self, bytecode: &[u8]) -> Result<(), InitializationError> {
        if let RenderEngine::QuickJs { context, .. } = &self.engine {
            context.with(|ctx| {
                let module = unsafe { Module::load(ctx.clone(), bytecode) }
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                module
                    .eval()
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                Ok(())
            })
        } else {
            Ok(())
        }
    }

    fn render(
        &mut self,
        url_path: &str,
        query: Option<&str>,
        json_data: &str,
    ) -> Result<String, RenderingError> {
        let result = match &mut self.engine {
            RenderEngine::Native(template) => Ok(template.render(url_path, query, json_data)),
            #[cfg(feature = "v8")]
            RenderEngine::V8(v8) => v8.render(url_path, query, json_data),
            RenderEngine::QuickJs { context, .. } => context.with(|ctx| {
                let globals = ctx.globals();
                let render_fn: Function = globals
                    .get("__render")
                    .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
                let args_obj = build_render_args(&ctx, url_path, query, json_data)?;
                let output: String = render_fn
                    .call((args_obj,))
                    .map_err(|e| RenderingError::JsException(e.to_string()))?;
                Ok(output)
            }),
        };

        match result {
            Ok(html) => {
                self.stats.record_success();
                Ok(html)
            }
            Err(e) => {
                self.stats.record_error();
                Err(e)
            }
        }
    }

    fn render_streaming(
        &mut self,
        url_path: &str,
        query: Option<&str>,
        json_data: &str,
    ) -> Result<(String, ChunkStream), RenderingError> {
        // Use unbounded channel to prevent chunk loss when renderer emits many chunks
        let (tx, rx) = mpsc::unbounded_channel::<Result<Bytes, RenderingError>>();

        let result = match &mut self.engine {
            RenderEngine::Native(template) => {
                let html = template.render(url_path, query, json_data);
                let _ = tx.send(Ok(Bytes::from(html.clone())));
                Ok(html)
            }
            #[cfg(feature = "v8")]
            RenderEngine::V8(v8) => {
                let html = v8.render(url_path, query, json_data)?;
                let _ = tx.send(Ok(Bytes::from(html.clone())));
                Ok(html)
            }
            RenderEngine::QuickJs { context, .. } => {
                context.with(|ctx| {
                    let tx_clone = tx.clone();
                    let send_chunk = Function::new(ctx.clone(), move |chunk: String| {
                        let _ = tx_clone.send(Ok(Bytes::from(chunk)));
                    })
                    .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;

                    let globals = ctx.globals();
                    globals
                        .set("__sendChunk", send_chunk)
                        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;

                    let render_fn: Function = globals
                        .get("__render")
                        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
                    let args_obj = build_render_args(&ctx, url_path, query, json_data)?;
                    
                    // Call render function but ignore return value - only use __sendChunk
                    let _: Result<(), _> = render_fn
                        .call((args_obj,))
                        .map_err(|e| RenderingError::JsException(e.to_string()));

                    globals
                        .remove("__sendChunk")
                        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;

                    // Force GC to release the __sendChunk closure, which holds
                    // a Sender clone. Without this, the channel never closes.
                    ctx.run_gc();

                    // Return empty string since we only use the stream
                    Ok(String::new())
                })
            }
        };

        drop(tx);

        match result {
            Ok(html) => {
                self.stats.record_success();
                Ok((html, UnboundedReceiverStream::new(rx)))
            }
            Err(e) => {
                self.stats.record_error();
                Err(e)
            }
        }
    }

    fn replace_engine(
        &mut self,
        compiled: Option<&CompiledRenderer>,
        memory_limit: Option<usize>,
    ) -> Result<(), InitializationError> {
        self.engine = match compiled {
            Some(CompiledRenderer::Native(template)) => RenderEngine::Native(template.clone()),
            #[cfg(feature = "v8")]
            Some(CompiledRenderer::V8Source(source)) => {
                let v8 = V8Engine::new(source)?;
                RenderEngine::V8(v8)
            }
            Some(CompiledRenderer::Bytecode(bytecode)) => {
                let runtime = Runtime::new()
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                if let Some(limit) = memory_limit {
                    runtime.set_memory_limit(limit);
                }
                let context = Context::full(&runtime)
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                let engine = RenderEngine::QuickJs { runtime, context };
                self.engine = engine;
                self.load_bytecode(bytecode)?;
                self.stats = WorkerStats::new(self.id);
                return Ok(());
            }
            None => {
                let runtime = Runtime::new()
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                if let Some(limit) = memory_limit {
                    runtime.set_memory_limit(limit);
                }
                let context = Context::full(&runtime)
                    .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
                RenderEngine::QuickJs { runtime, context }
            }
        };
        self.stats = WorkerStats::new(self.id);
        Ok(())
    }

    fn run_loop(mut self, receiver: mpsc::Receiver<WorkRequest>) {
        let mut receiver = receiver;
        while let Some(request) = receiver.blocking_recv() {
            match request {
                WorkRequest::Render {
                    url_path,
                    query,
                    json_data,
                    response,
                } => {
                    let result = self.render(&url_path, query.as_deref(), &json_data);
                    let _ = response.send(result);
                }
                WorkRequest::RenderStreaming {
                    url_path,
                    query,
                    json_data,
                    response,
                } => {
                    let result = self.render_streaming(&url_path, query.as_deref(), &json_data);
                    let _ = response.send(result);
                }
                WorkRequest::Replace {
                    compiled,
                    memory_limit: ml,
                    response,
                } => {
                    let result = self.replace_engine(compiled.as_ref(), ml);
                    let _ = response.send(result);
                }
                WorkRequest::Stats { response } => {
                    let _ = response.send(WorkerStats {
                        id: self.stats.id,
                        render_count: self.stats.render_count,
                        error_count: self.stats.error_count,
                        consecutive_errors: self.stats.consecutive_errors,
                        last_render_at: self.stats.last_render_at,
                    });
                }
                WorkRequest::Shutdown => break,
            }
        }
    }
}

fn build_render_args<'js>(
    ctx: &rquickjs::Ctx<'js>,
    url_path: &str,
    query: Option<&str>,
    json_data: &str,
) -> Result<Object<'js>, RenderingError> {
    let obj = Object::new(ctx.clone()).map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
    let url_obj =
        Object::new(ctx.clone()).map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
    url_obj
        .set("path", url_path)
        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
    if let Some(q) = query {
        url_obj
            .set("query", q)
            .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
    }
    obj.set("url", url_obj)
        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
    obj.set("jsonData", json_data)
        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
    obj.set("hydrationData", json_data)
        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
    Ok(obj)
}

/// Compile a JS renderer source file.
///
/// First tries to parse as a simple native template (fast path).
/// Falls back to QuickJS bytecode compilation for complex renderers.
pub fn compile_renderer(path: &Path) -> Result<CompiledRenderer, InitializationError> {
    let source =
        std::fs::read_to_string(path).map_err(|e| InitializationError::ModuleLoadError {
            path: path.display().to_string(),
            message: e.to_string(),
        })?;

    // Try native template fast path
    if let Some(parsed) = try_parse_native_template(&source) {
        return Ok(CompiledRenderer::Native(NativeTemplate::from_parsed(
            parsed,
        )));
    }

    // V8 JIT for complex renderers (when feature enabled)
    #[cfg(feature = "v8")]
    {
        let wrapped = format!("{}{}", CJS_SHIM_PREFIX, source);
        return Ok(CompiledRenderer::V8Source(wrapped));
    }

    // Fall back to QuickJS bytecode
    #[cfg(not(feature = "v8"))]
    {
        let wrapped = format!("{}{}{}", CJS_SHIM_PREFIX, source, CJS_SHIM_EXPORT);
        let runtime =
            Runtime::new().map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
        let context = Context::full(&runtime)
            .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;

        let bytecode = context.with(|ctx| {
            let module = Module::declare(ctx.clone(), "__renderer__", wrapped).map_err(|e| {
                InitializationError::ModuleLoadError {
                    path: path.display().to_string(),
                    message: e.to_string(),
                }
            })?;
            let options = WriteOptions {
                strip_source: true,
                strip_debug: true,
                ..Default::default()
            };
            module
                .write(options)
                .map_err(|e| InitializationError::ModuleLoadError {
                    path: path.display().to_string(),
                    message: e.to_string(),
                })
        })?;

        Ok(CompiledRenderer::Bytecode(bytecode))
    }
}

struct WorkerHandle {
    sender: mpsc::Sender<WorkRequest>,
    circuit_open: AtomicBool,
    thread: parking_lot::Mutex<Option<JoinHandle<()>>>,
}

pub(crate) struct WorkerPool {
    workers: Vec<WorkerHandle>,
    next: AtomicUsize,
    compiled: Option<CompiledRenderer>,
    memory_limit: Option<usize>,
}

impl WorkerPool {
    pub fn new(
        num_workers: usize,
        global_renderer: Option<&Path>,
        memory_limit: Option<usize>,
    ) -> Result<Self, InitializationError> {
        if num_workers == 0 {
            return Err(InitializationError::WorkerPoolError(
                "num_workers must be greater than 0".to_string(),
            ));
        }

        let compiled = match global_renderer {
            Some(path) => Some(compile_renderer(path)?),
            None => None,
        };

        let mut workers = Vec::with_capacity(num_workers);
        for id in 0..num_workers {
            let worker = JsWorker::new(id, compiled.as_ref(), memory_limit)?;
            let (tx, rx) = mpsc::channel(64);
            let handle = thread::Builder::new()
                .name(format!("ssr-worker-{}", id))
                .spawn(move || {
                    worker.run_loop(rx);
                })
                .map_err(|e| InitializationError::WorkerPoolError(e.to_string()))?;
            workers.push(WorkerHandle {
                sender: tx,
                circuit_open: AtomicBool::new(false),
                thread: parking_lot::Mutex::new(Some(handle)),
            });
        }

        Ok(Self {
            workers,
            next: AtomicUsize::new(0),
            compiled,
            memory_limit,
        })
    }

    pub fn dispatch(&self) -> Option<(usize, mpsc::Sender<WorkRequest>)> {
        let len = self.workers.len();
        if len == 0 {
            return None;
        }
        let start = self.next.fetch_add(1, Ordering::Relaxed) % len;
        for i in 0..len {
            let idx = (start + i) % len;
            if !self.workers[idx].circuit_open.load(Ordering::Relaxed) {
                return Some((idx, self.workers[idx].sender.clone()));
            }
        }
        None
    }

    pub fn open_circuit(&self, idx: usize) {
        self.workers[idx]
            .circuit_open
            .store(true, Ordering::Relaxed);
    }

    pub fn close_circuit(&self, idx: usize) {
        self.workers[idx]
            .circuit_open
            .store(false, Ordering::Relaxed);
    }

    pub async fn render(
        sender: &mpsc::Sender<WorkRequest>,
        url_path: String,
        query: Option<String>,
        json_data: String,
    ) -> Result<String, RenderingError> {
        let (tx, rx) = oneshot::channel();
        sender
            .send(WorkRequest::Render {
                url_path,
                query,
                json_data,
                response: tx,
            })
            .await
            .map_err(|_| RenderingError::WorkersUnavailable)?;
        rx.await
            .map_err(|_| RenderingError::RuntimeError("Worker thread died".into()))?
    }

    pub async fn render_streaming(
        sender: &mpsc::Sender<WorkRequest>,
        url_path: String,
        query: Option<String>,
        json_data: String,
    ) -> Result<(String, ChunkStream), RenderingError> {
        let (tx, rx) = oneshot::channel();
        sender
            .send(WorkRequest::RenderStreaming {
                url_path,
                query,
                json_data,
                response: tx,
            })
            .await
            .map_err(|_| RenderingError::WorkersUnavailable)?;
        rx.await
            .map_err(|_| RenderingError::RuntimeError("Worker thread died".into()))?
    }

    pub async fn replace_worker(&self, idx: usize) -> Result<(), InitializationError> {
        let (tx, rx) = oneshot::channel();
        let _ = self.workers[idx]
            .sender
            .send(WorkRequest::Replace {
                compiled: self.compiled.clone(),
                memory_limit: self.memory_limit,
                response: tx,
            })
            .await;
        rx.await
            .map_err(|_| InitializationError::WorkerPoolError("Worker died".into()))?
    }

    pub async fn worker_stats(&self) -> Vec<WorkerStats> {
        let mut stats = Vec::with_capacity(self.workers.len());
        for worker in &self.workers {
            let (tx, rx) = oneshot::channel();
            let _ = worker
                .sender
                .send(WorkRequest::Stats { response: tx })
                .await;
            if let Ok(s) = rx.await {
                stats.push(s);
            }
        }
        stats
    }

    /// Gracefully shut down all workers.
    ///
    /// Sends a Shutdown signal to each worker and waits for threads to finish.
    /// In-flight requests will complete before the worker exits.
    /// Threads are joined in reverse order to satisfy V8's isolate drop order requirement.
    pub async fn shutdown(&self) {
        for worker in &self.workers {
            let _ = worker.sender.send(WorkRequest::Shutdown).await;
        }
        // Join in reverse order — V8 isolates must be dropped in reverse creation order
        for worker in self.workers.iter().rev() {
            if let Some(handle) = worker.thread.lock().take() {
                let _ = handle.join();
            }
        }
    }
}
