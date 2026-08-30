/// A parsed template ready for native rendering.
pub struct ParsedTemplate {
    pub segments: Vec<Segment>,
}

/// A segment of a template.
#[derive(Clone)]
pub enum Segment {
    /// Static text.
    Literal(String),
    /// An interpolation expression.
    Interpolation(Expr),
}

/// A simple expression inside `${...}`.
#[derive(Clone)]
pub enum Expr {
    /// A variable reference: `jsonData`, `hydrationData`.
    Var(String),
    /// A property access: `url.path`, `url.query`.
    Property(String, String),
}
