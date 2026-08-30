use crate::template::parse::{Expr, ParsedTemplate, Segment};

/// A compiled native template for fast rendering without a JS engine.
#[derive(Clone)]
pub(crate) struct NativeTemplate {
    segments: Vec<Segment>,
    estimated_size: usize,
}

impl NativeTemplate {
    /// Create a native template from a parsed template.
    pub fn from_parsed(template: ParsedTemplate) -> Self {
        let estimated_size = template.segments.iter().map(|s| match s {
            Segment::Literal(lit) => lit.len(),
            Segment::Interpolation(_) => 256, // estimate for interpolated values
        }).sum();

        Self {
            segments: template.segments,
            estimated_size,
        }
    }

    /// Render the template with the given data.
    ///
    /// Pre-allocates the output buffer and performs zero intermediate allocations.
    /// Applies XSS escaping to interpolated values.
    pub fn render(&self, url_path: &str, query: Option<&str>, json_data: &str) -> String {
        let mut output = String::with_capacity(self.estimated_size);

        for segment in &self.segments {
            match segment {
                Segment::Literal(s) => output.push_str(s),
                Segment::Interpolation(expr) => {
                    match expr {
                        Expr::Var(name) => {
                            match name.as_str() {
                                "jsonData" | "hydrationData" => {
                                    // jsonData is already JSON-serialized and XSS-safe
                                    // from the json.rs formatter, so push directly
                                    output.push_str(json_data);
                                }
                                _ => {}
                            }
                        }
                        Expr::Property(obj, prop) => {
                            if obj == "url" {
                                match prop.as_str() {
                                    "path" => write_escaped(&mut output, url_path),
                                    "query" => {
                                        if let Some(q) = query {
                                            write_escaped(&mut output, q);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }

        output
    }
}

/// Write a string with XSS escaping (< > & → \u003c \u003e \u0026).
fn write_escaped(output: &mut String, input: &str) {
    for ch in input.chars() {
        match ch {
            '<' => output.push_str("\\u003c"),
            '>' => output.push_str("\\u003e"),
            '&' => output.push_str("\\u0026"),
            _ => output.push(ch),
        }
    }
}
