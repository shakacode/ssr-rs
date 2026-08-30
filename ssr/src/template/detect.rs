use crate::template::parse::{Expr, ParsedTemplate, Segment};

/// Try to parse a renderer source as a simple native template.
///
/// Returns `Some(ParsedTemplate)` if the source is a simple template literal
/// that can be rendered natively without a JS engine. Returns `None` if the
/// source is too complex and needs QuickJS.
///
/// Supported patterns:
/// - `module.exports.render = ({...}) => \`...\``
/// - Template body contains only static text and `${identifier}` or `${obj.prop}` interpolations
pub fn try_parse_native_template(source: &str) -> Option<ParsedTemplate> {
    let template_body = extract_template_body(source)?;
    parse_template_body(template_body)
}

/// Extract the template literal body from a renderer source.
///
/// Looks for: `module.exports.render = (...) => `...``
/// Returns the content between the backticks.
fn extract_template_body(source: &str) -> Option<&str> {
    let trimmed = source.trim();

    // Find module.exports.render specifically
    let render_pos = trimmed.find("module.exports.render")?;
    let after_render = &trimmed[render_pos + "module.exports.render".len()..];

    // Skip whitespace and equals sign
    let after_render = after_render.trim_start();
    if !after_render.starts_with('=') {
        return None;
    }
    let after_equals = after_render[1..].trim_start();

    // Find the arrow function pattern
    let arrow_pos = after_equals.find("=>")?;
    let after_arrow = after_equals[arrow_pos + 2..].trim_start();

    // Must start with a backtick
    if !after_arrow.starts_with('`') {
        return None;
    }

    let template_start = after_arrow[1..].as_ptr() as usize - source.as_ptr() as usize;

    // Find the closing backtick (handle escaped backticks)
    let template_content = &source[template_start..];
    let mut end = None;
    let mut chars = template_content.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            } // skip escaped char
            '`' => {
                end = Some(i);
                break;
            }
            _ => {}
        }
    }

    let end_pos = end?;
    Some(&source[template_start..template_start + end_pos])
}

/// Parse a template body into segments.
///
/// Returns None if the template contains unsupported constructs:
/// - Nested template literals
/// - Function calls
/// - Ternary operators
/// - Complex expressions
fn parse_template_body(body: &str) -> Option<ParsedTemplate> {
    let mut segments = Vec::new();
    let mut pos = 0;
    let bytes = body.as_bytes();

    while pos < bytes.len() {
        // Look for ${
        if pos + 1 < bytes.len() && bytes[pos] == b'$' && bytes[pos + 1] == b'{' {
            pos += 2; // skip ${

            // Find matching }
            let expr_start = pos;
            let mut depth = 1;
            while pos < bytes.len() && depth > 0 {
                match bytes[pos] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    b'`' => return None,        // nested template
                    b'(' | b')' => return None, // function call
                    b'?' => return None,        // ternary
                    _ => {}
                }
                if depth > 0 {
                    pos += 1;
                }
            }

            if depth != 0 {
                return None; // unmatched brace
            }

            let expr_str = body[expr_start..pos].trim();
            pos += 1; // skip }

            let expr = parse_expression(expr_str)?;
            segments.push(Segment::Interpolation(expr));
        } else {
            // Literal text — collect until next ${ or end
            let lit_start = pos;
            while pos < bytes.len() {
                if pos + 1 < bytes.len() && bytes[pos] == b'$' && bytes[pos + 1] == b'{' {
                    break;
                }
                pos += 1;
            }
            let literal = body[lit_start..pos].to_string();
            if !literal.is_empty() {
                segments.push(Segment::Literal(literal));
            }
        }
    }

    Some(ParsedTemplate { segments })
}

/// Parse a simple expression inside ${...}.
///
/// Supports only expressions that the native engine can render:
/// - `jsonData` | `hydrationData` → Expr::Var
/// - `url.path` | `url.query` → Expr::Property
///
/// Returns None for unsupported expressions, causing fallback to QuickJS.
fn parse_expression(expr: &str) -> Option<Expr> {
    let expr = expr.trim();

    if expr.is_empty() {
        return None;
    }

    // Check for property access: obj.prop
    if let Some(dot_pos) = expr.find('.') {
        let obj = expr[..dot_pos].trim();
        let prop = expr[dot_pos + 1..].trim();

        // Only allow simple identifiers on both sides
        if !is_identifier(obj) || !is_identifier(prop) || prop.contains('.') {
            return None; // complex property access
        }

        // Validate against whitelist of supported properties
        match (obj, prop) {
            ("url", "path") | ("url", "query") => {
                return Some(Expr::Property(obj.to_string(), prop.to_string()));
            }
            _ => return None, // unsupported property
        }
    }

    // Simple variable reference
    if !is_identifier(expr) {
        return None;
    }

    // Validate against whitelist of supported variables
    match expr {
        "jsonData" | "hydrationData" => Some(Expr::Var(expr.to_string())),
        _ => None, // unsupported variable
    }
}

fn is_identifier(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut chars = s.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_alphabetic() && first != '_' && first != '$' {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_template() {
        let source = r#"module.exports.render = ({url, jsonData, hydrationData}) => `
<!DOCTYPE html>
<html>
<body>
<div>${jsonData}</div>
</body>
</html>`;"#;
        let result = try_parse_native_template(source);
        assert!(result.is_some());
        let template = result.unwrap();
        assert!(template.segments.len() > 1);
    }

    #[test]
    fn test_property_access() {
        let source = r#"module.exports.render = ({url}) => `<div>${url.path}</div>`;"#;
        let result = try_parse_native_template(source);
        assert!(result.is_some());
    }

    #[test]
    fn test_complex_rejected() {
        let source = r#"module.exports.render = ({data}) => `<div>${data.map(x => x)}</div>`;"#;
        let result = try_parse_native_template(source);
        assert!(result.is_none());
    }

    #[test]
    fn test_no_template_literal() {
        let source =
            r#"module.exports.render = function({data}) { return "<div>" + data + "</div>"; };"#;
        let result = try_parse_native_template(source);
        assert!(result.is_none());
    }

    #[test]
    fn test_helper_arrow_function_before_render() {
        let source = r#"
            const helper = (x) => x.toUpperCase();
            module.exports.render = ({url, jsonData}) => `<div>${jsonData}</div>`;
        "#;
        let result = try_parse_native_template(source);
        assert!(result.is_some());
        let template = result.unwrap();
        // Should find the render template, not the helper
        assert!(template
            .segments
            .iter()
            .any(|s| matches!(s, Segment::Literal(l) if l.contains("<div>"))));
    }

    #[test]
    fn test_unsupported_variable_falls_back() {
        let source = r#"module.exports.render = ({title}) => `<h1>${title}</h1>`;"#;
        let result = try_parse_native_template(source);
        // Should return None because 'title' is not in the whitelist
        assert!(result.is_none());
    }

    #[test]
    fn test_unsupported_property_falls_back() {
        let source = r#"module.exports.render = ({user}) => `<div>${user.name}</div>`;"#;
        let result = try_parse_native_template(source);
        // Should return None because 'user.name' is not in the whitelist
        assert!(result.is_none());
    }
}
