//! V8 engine integration for high-performance JS execution.
//!
//! Enabled via the `v8` feature flag.

use std::sync::Once;

use crate::error::{InitializationError, RenderingError};

static V8_INIT: Once = Once::new();

pub fn init_v8() {
    V8_INIT.call_once(|| {
        let platform = v8::new_default_platform(0, false).make_shared();
        v8::V8::initialize_platform(platform);
        v8::V8::initialize();
    });
}

pub(crate) struct V8Engine {
    isolate: v8::OwnedIsolate,
    context: v8::Global<v8::Context>,
}

unsafe impl Send for V8Engine {}

impl V8Engine {
    pub fn new(renderer_source: &str) -> Result<Self, InitializationError> {
        init_v8();

        let mut isolate = v8::Isolate::new(v8::CreateParams::default());

        let context = {
            let mut scope = v8::HandleScope::new(&mut isolate);
            let context = v8::Context::new(&mut scope);
            let mut cscope = v8::ContextScope::new(&mut scope, context);

            let shim = r#"
                var module = { exports: {} };
                var exports = module.exports;
                var require = function(path) {
                    throw new Error("require not supported");
                };
            "#;
            eval_js(&mut cscope, shim).map_err(|e| InitializationError::RuntimeInitError(e))?;

            eval_js(&mut cscope, renderer_source).map_err(|e| {
                InitializationError::ModuleLoadError {
                    path: "<renderer>".to_string(),
                    message: e,
                }
            })?;

            v8::Global::new(&mut cscope, context)
        };

        Ok(Self { isolate, context })
    }

    pub fn render(
        &mut self,
        url_path: &str,
        query: Option<&str>,
        json_data: &str,
    ) -> Result<String, RenderingError> {
        let mut scope = v8::HandleScope::new(&mut self.isolate);
        let context = v8::Local::new(&mut scope, &self.context);
        let mut cscope = v8::ContextScope::new(&mut scope, context);

        let query_str = match query {
            Some(q) => format!("\"{}\"", q.replace('\\', "\\\\").replace('"', "\\\"")),
            None => "null".to_string(),
        };
        let json_escaped = json_data.replace('\\', "\\\\").replace('"', "\\\"");
        let call = format!(
            r#"module.exports.render({{url:{{path:"{}",query:{}}},jsonData:"{}",hydrationData:"{}"}})"#,
            url_path.replace('\\', "\\\\").replace('"', "\\\""),
            query_str,
            json_escaped,
            json_escaped,
        );

        eval_js(&mut cscope, &call).map_err(RenderingError::JsException)
    }
}

fn eval_js(scope: &mut v8::ContextScope<v8::HandleScope>, source: &str) -> Result<String, String> {
    let code = v8::String::new(scope, source).ok_or("Failed to create V8 string")?;
    let script = v8::Script::compile(scope, code, None).ok_or("Failed to compile V8 script")?;
    let result = script.run(scope).ok_or("Failed to run V8 script")?;
    let result_str = result
        .to_string(scope)
        .ok_or("Failed to convert result to string")?;
    Ok(result_str.to_rust_string_lossy(scope))
}
