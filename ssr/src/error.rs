use std::io;

/// Errors that can occur during SSR initialization.
#[derive(Debug, thiserror::Error)]
pub enum InitializationError {
    /// Invalid path to a JS renderer file.
    #[error("Invalid JS renderer path: {0}")]
    InvalidJsRendererPath(io::Error),
    /// Failed to initialize the QuickJS runtime.
    #[error("Failed to initialize QuickJS runtime: {0}")]
    RuntimeInitError(String),
    /// Failed to load a JS module.
    #[error("Failed to load JS module at '{path}': {message}")]
    ModuleLoadError {
        /// Path to the module that failed to load.
        path: String,
        /// Error message from the JS engine.
        message: String,
    },
    /// Worker pool initialization failed.
    #[error("Worker pool initialization failed: {0}")]
    WorkerPoolError(String),
}

/// Errors that can occur during rendering.
#[derive(Debug, thiserror::Error)]
pub enum RenderingError {
    /// The request URI is invalid.
    #[error("Invalid URI")]
    InvalidUri,
    /// No global renderer was configured.
    #[error("Global renderer not provided")]
    GlobalRendererNotProvided,
    /// Failed to serialize request data.
    #[error("Data serialization error: {0}")]
    DataSerializationError(#[from] serde_json::Error),
    /// A JS exception was thrown during rendering.
    #[error("JS exception during rendering: {0}")]
    JsException(String),
    /// The render operation exceeded the configured timeout.
    #[error("Render timeout exceeded")]
    RenderTimeout,
    /// All workers are unavailable.
    #[error("All workers unavailable")]
    WorkersUnavailable,
    /// A QuickJS runtime error occurred.
    #[error("JS runtime error: {0}")]
    RuntimeError(String),
    /// The streaming channel was closed unexpectedly.
    #[error("Streaming channel error")]
    ChannelError,
}
