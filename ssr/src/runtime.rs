use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use parking_lot::Mutex;
use rquickjs::{Context, Function, Module, Object, Runtime, WriteOptions};
use tokio::sync::mpsc;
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

pub(crate) struct JsWorker {
    id: usize,
    runtime: Runtime,
    context: Context,
    loaded_per_request: HashSet<PathBuf>,
    pub(crate) stats: WorkerStats,
}

unsafe impl Send for JsWorker {}
unsafe impl Sync for JsWorker {}

impl JsWorker {
    pub fn new(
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

    pub fn render(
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

    pub fn render_streaming(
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

    pub fn replace_runtime(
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
///
/// The source is wrapped in a CommonJS-to-ES module shim so that existing
/// `module.exports.render = ...` renderers work as ES modules.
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

pub(crate) struct WorkerPool {
    workers: Vec<Arc<Mutex<JsWorker>>>,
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
            workers.push(Arc::new(Mutex::new(worker)));
        }
        Ok(Self {
            workers,
            next: AtomicUsize::new(0),
            bytecode,
            memory_limit,
        })
    }

    pub fn dispatch(&self) -> (usize, Arc<Mutex<JsWorker>>) {
        let idx = self.next.fetch_add(1, Ordering::Relaxed) % self.workers.len();
        (idx, self.workers[idx].clone())
    }

    pub fn replace_worker(&self, idx: usize) -> Result<(), InitializationError> {
        let mut worker = self.workers[idx].lock();
        worker.replace_runtime(self.bytecode.as_deref(), self.memory_limit)
    }

    pub fn worker_stats(&self) -> Vec<WorkerStats> {
        self.workers
            .iter()
            .map(|w| {
                let w = w.lock();
                WorkerStats {
                    id: w.stats.id,
                    render_count: w.stats.render_count,
                    error_count: w.stats.error_count,
                    consecutive_errors: w.stats.consecutive_errors,
                    last_render_at: w.stats.last_render_at,
                }
            })
            .collect()
    }
}
