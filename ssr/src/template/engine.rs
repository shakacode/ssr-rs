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
        let estimated_size = template
            .segments
            .iter()
            .map(|s| match s {
                Segment::Literal(lit) => lit.len(),
                Segment::Interpolation(_) => 256, // estimate for interpolated values
            })
            .sum();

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

/// Write a string with XSS escaping.
///
/// Escapes characters that are dangerous in HTML contexts:
/// - `<` → `\u003c` (prevents tag injection)
/// - `>` → `\u003e` (prevents tag injection)
/// - `&` → `\u0026` (prevents entity injection)
/// - `"` → `\u0022` (prevents attribute breakout)
/// - `'` → `\u0027` (prevents attribute breakout)
pub(crate) fn write_escaped(output: &mut String, input: &str) {
    for ch in input.chars() {
        match ch {
            '<' => output.push_str("\\u003c"),
            '>' => output.push_str("\\u003e"),
            '&' => output.push_str("\\u0026"),
            '"' => output.push_str("\\u0022"),
            '\'' => output.push_str("\\u0027"),
            _ => output.push(ch),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::parse::{Expr, ParsedTemplate, Segment};

    #[test]
    fn test_xss_script_tag() {
        let mut output = String::new();
        write_escaped(&mut output, "<script>alert('xss')</script>");
        assert!(!output.contains("<script>"));
        assert!(output.contains("\\u003c"));
    }

    #[test]
    fn test_xss_event_handler() {
        let mut output = String::new();
        write_escaped(&mut output, "\"><img src=x onerror=alert(1)>");
        // The " must be escaped to prevent attribute breakout
        assert!(output.contains("\\u0022"));
        // The < and > must be escaped to prevent tag injection
        assert!(output.contains("\\u003c"));
        assert!(output.contains("\\u003e"));
    }

    #[test]
    fn test_xss_single_quote_breakout() {
        let mut output = String::new();
        write_escaped(&mut output, "' onclick='alert(1)");
        assert!(output.contains("\\u0027"));
    }

    #[test]
    fn test_xss_entity_injection() {
        let mut output = String::new();
        write_escaped(&mut output, "&lt;script&gt;");
        assert!(output.contains("\\u0026"));
    }

    #[test]
    fn test_template_xss_in_json_data() {
        let template = NativeTemplate::from_parsed(ParsedTemplate {
            segments: vec![
                Segment::Literal("<div>".into()),
                Segment::Interpolation(Expr::Var("jsonData".into())),
                Segment::Literal("</div>".into()),
            ],
        });

        // jsonData with XSS payload — should be escaped by json.rs XssFormatter
        let json_with_xss = r#"{"name":"<script>alert(1)</script>"}"#;
        let result = template.render("/test", None, json_with_xss);
        // The jsonData is passed through as-is since it's pre-escaped by json.rs
        // But the literal parts should not introduce new vectors
        assert!(result.starts_with("<div>"));
        assert!(result.ends_with("</div>"));
    }

    #[test]
    fn test_template_xss_in_url() {
        let template = NativeTemplate::from_parsed(ParsedTemplate {
            segments: vec![
                Segment::Literal("<a href=\"".into()),
                Segment::Interpolation(Expr::Property("url".into(), "path".into())),
                Segment::Literal("\">link</a>".into()),
            ],
        });

        let result = template.render("/test\"><script>alert(1)</script>", None, "");
        assert!(!result.contains("<script>"));
        assert!(result.contains("\\u003c"));
    }
}
