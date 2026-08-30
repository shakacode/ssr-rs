use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};

use bytes::Bytes;
use rquickjs::{Context, Function, Module, Object, Runtime, WriteOptions};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;

use crate::error::{InitializationError, RenderingError};
use crate::health::WorkerStats;
use crate::streaming::ChunkStream;

const CJS_SHIM_PREFIX: &str = r#"
var module = { exports: {} };
var exports = module.exports;
var require = function(path) {
    throw new Error("require('" + path + "') is not supported. Bundle your renderer into a single file.");
};
"#;

const CJS_SHIM_EXPORT: &str = "\nglobalThis.__render = module.exports.render;\nexport var render = module.exports.render;\n";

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
        bytecode: Option<Vec<u8>>,
        memory_limit: Option<usize>,
        response: oneshot::Sender<Result<(), InitializationError>>,
    },
    Stats {
        response: oneshot::Sender<WorkerStats>,
    },
    Shutdown,
}

struct JsWorker {
    id: usize,
    runtime: Runtime,
    context: Context,
    loaded_per_request: HashSet<PathBuf>,
    stats: WorkerStats,
}

// Safety: JsWorker is moved into a dedicated OS thread and never shared.
// QuickJS Runtime/Context are !Send by default, but we guarantee single-thread access.
unsafe impl Send for JsWorker {}

impl JsWorker {
    fn new(
        id: usize,
        bytecode: Option<&[u8]>,
        memory_limit: Option<usize>,
    ) -> Result<Self, InitializationError> {
        let runtime = Runtime::new()
            .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;

        if let Some(limit) = memory_limit {
            runtime.set_memory_limit(limit);
        }

        let context = Context::full(&runtime)
            .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;

        let worker = Self {
            id,
            runtime,
            context,
            loaded_per_request: HashSet::new(),
            stats: WorkerStats::new(id),
        };

        if let Some(bytecode) = bytecode {
            worker.load_bytecode(bytecode)?;
        }

        Ok(worker)
    }

    fn load_bytecode(&self, bytecode: &[u8]) -> Result<(), InitializationError> {
        self.context.with(|ctx| {
            let module = unsafe { Module::load(ctx.clone(), bytecode) }
                .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
            module
                .eval()
                .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
            Ok(())
        })
    }

    fn render(
        &mut self,
        url_path: &str,
        query: Option<&str>,
        json_data: &str,
    ) -> Result<String, RenderingError> {
        let result = self.context.with(|ctx| {
            let globals = ctx.globals();
            let render_fn: Function = globals
                .get("__render")
                .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;

            let args_obj = build_render_args(&ctx, url_path, query, json_data)?;
            let output: String = render_fn
                .call((args_obj,))
                .map_err(|e| RenderingError::JsException(e.to_string()))?;
            Ok(output)
        });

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
        let (tx, rx) = mpsc::channel::<Result<Bytes, RenderingError>>(32);

        let result = self.context.with(|ctx| {
            let tx_clone = tx.clone();
            let send_chunk = Function::new(ctx.clone(), move |chunk: String| {
                let _ = tx_clone.try_send(Ok(Bytes::from(chunk)));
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
            let output: String = render_fn
                .call((args_obj,))
                .map_err(|e| RenderingError::JsException(e.to_string()))?;

            globals
                .remove("__sendChunk")
                .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;

            Ok(output)
        });

        drop(tx);

        match result {
            Ok(html) => {
                self.stats.record_success();
                Ok((html, ReceiverStream::new(rx)))
            }
            Err(e) => {
                self.stats.record_error();
                Err(e)
            }
        }
    }

    fn replace_runtime(
        &mut self,
        bytecode: Option<&[u8]>,
        memory_limit: Option<usize>,
    ) -> Result<(), InitializationError> {
        let new_runtime = Runtime::new()
            .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
        if let Some(limit) = memory_limit {
            new_runtime.set_memory_limit(limit);
        }
        let new_context = Context::full(&new_runtime)
            .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;

        self.runtime = new_runtime;
        self.context = new_context;
        self.loaded_per_request.clear();

        if let Some(bytecode) = bytecode {
            self.load_bytecode(bytecode)?;
        }

        self.stats = WorkerStats::new(self.id);
        Ok(())
    }

    fn run_loop(
        mut self,
        receiver: mpsc::Receiver<WorkRequest>,
        _bytecode: Option<Vec<u8>>,
        _memory_limit: Option<usize>,
    ) {
        let mut receiver = receiver;
        while let Some(request) = receiver.blocking_recv() {
            match request {
                WorkRequest::Render { url_path, query, json_data, response } => {
                    let result = self.render(&url_path, query.as_deref(), &json_data);
                    let _ = response.send(result);
                }
                WorkRequest::RenderStreaming { url_path, query, json_data, response } => {
                    let result = self.render_streaming(&url_path, query.as_deref(), &json_data);
                    let _ = response.send(result);
                }
                WorkRequest::Replace { bytecode: bc, memory_limit: ml, response } => {
                    let result = self.replace_runtime(bc.as_deref(), ml);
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
    let obj = Object::new(ctx.clone())
        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;

    let url_obj = Object::new(ctx.clone())
        .map_err(|e| RenderingError::RuntimeError(e.to_string()))?;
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

/// Compile a JS renderer source file to QuickJS bytecode.
pub fn compile_renderer_to_bytecode(
    path: &Path,
) -> Result<Vec<u8>, InitializationError> {
    let source = std::fs::read_to_string(path).map_err(|e| {
        InitializationError::ModuleLoadError {
            path: path.display().to_string(),
            message: e.to_string(),
        }
    })?;

    let wrapped = format!("{}{}{}", CJS_SHIM_PREFIX, source, CJS_SHIM_EXPORT);

    let runtime = Runtime::new()
        .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;
    let context = Context::full(&runtime)
        .map_err(|e| InitializationError::RuntimeInitError(e.to_string()))?;

    let bytecode = context.with(|ctx| {
        let module = Module::declare(ctx.clone(), "__renderer__", wrapped)
            .map_err(|e| InitializationError::ModuleLoadError {
                path: path.display().to_string(),
                message: e.to_string(),
            })?;
        let options = WriteOptions {
            strip_source: true,
            strip_debug: true,
            ..Default::default()
        };
        module.write(options).map_err(|e| InitializationError::ModuleLoadError {
            path: path.display().to_string(),
            message: e.to_string(),
        })
    })?;

    Ok(bytecode)
}

struct WorkerHandle {
    sender: mpsc::Sender<WorkRequest>,
    circuit_open: AtomicBool,
    _thread: JoinHandle<()>,
}

pub(crate) struct WorkerPool {
    workers: Vec<WorkerHandle>,
    next: AtomicUsize,
    bytecode: Option<Vec<u8>>,
    memory_limit: Option<usize>,
}

impl WorkerPool {
    pub fn new(
        num_workers: usize,
        global_renderer: Option<&Path>,
        memory_limit: Option<usize>,
    ) -> Result<Self, InitializationError> {
        let bytecode = match global_renderer {
            Some(path) => Some(compile_renderer_to_bytecode(path)?),
            None => None,
        };

        let mut workers = Vec::with_capacity(num_workers);
        for id in 0..num_workers {
            let worker = JsWorker::new(id, bytecode.as_deref(), memory_limit)?;
            let (tx, rx) = mpsc::channel(64);
            let bc = bytecode.clone();
            let ml = memory_limit;
            let handle = thread::Builder::new()
                .name(format!("ssr-worker-{}", id))
                .spawn(move || {
                    worker.run_loop(rx, bc, ml);
                })
                .map_err(|e| InitializationError::WorkerPoolError(e.to_string()))?;
            workers.push(WorkerHandle {
                sender: tx,
                circuit_open: AtomicBool::new(false),
                _thread: handle,
            });
        }

        Ok(Self {
            workers,
            next: AtomicUsize::new(0),
            bytecode,
            memory_limit,
        })
    }

    pub fn dispatch(&self) -> Option<(usize, mpsc::Sender<WorkRequest>)> {
        let len = self.workers.len();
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
        self.workers[idx].circuit_open.store(true, Ordering::Relaxed);
    }

    pub fn close_circuit(&self, idx: usize) {
        self.workers[idx].circuit_open.store(false, Ordering::Relaxed);
    }

    pub fn all_circuits_open(&self) -> bool {
        self.workers.iter().all(|w| w.circuit_open.load(Ordering::Relaxed))
    }

    pub async fn render(
        sender: &mpsc::Sender<WorkRequest>,
        url_path: String,
        query: Option<String>,
        json_data: String,
    ) -> Result<String, RenderingError> {
        let (tx, rx) = oneshot::channel();
        sender.send(WorkRequest::Render {
            url_path,
            query,
            json_data,
            response: tx,
        }).await.map_err(|_| RenderingError::WorkersUnavailable)?;
        rx.await.map_err(|_| RenderingError::RuntimeError("Worker thread died".into()))?
    }

    pub async fn render_streaming(
        sender: &mpsc::Sender<WorkRequest>,
        url_path: String,
        query: Option<String>,
        json_data: String,
    ) -> Result<(String, ChunkStream), RenderingError> {
        let (tx, rx) = oneshot::channel();
        sender.send(WorkRequest::RenderStreaming {
            url_path,
            query,
            json_data,
            response: tx,
        }).await.map_err(|_| RenderingError::WorkersUnavailable)?;
        rx.await.map_err(|_| RenderingError::RuntimeError("Worker thread died".into()))?
    }

    pub async fn replace_worker(&self, idx: usize) -> Result<(), InitializationError> {
        let (tx, rx) = oneshot::channel();
        let _ = self.workers[idx].sender.send(WorkRequest::Replace {
            bytecode: self.bytecode.clone(),
            memory_limit: self.memory_limit,
            response: tx,
        }).await;
        rx.await.map_err(|_| InitializationError::WorkerPoolError("Worker died".into()))?
    }

    pub async fn worker_stats(&self) -> Vec<WorkerStats> {
        let mut stats = Vec::with_capacity(self.workers.len());
        for worker in &self.workers {
            let (tx, rx) = oneshot::channel();
            let _ = worker.sender.send(WorkRequest::Stats { response: tx }).await;
            if let Ok(s) = rx.await {
                stats.push(s);
            }
        }
        stats
    }
}
