mod detect;
mod engine;
mod parse;

pub use detect::try_parse_native_template;
pub(crate) use engine::NativeTemplate;
