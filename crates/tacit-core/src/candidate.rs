use serde::Serialize;
use serde_json::Value;

/// 1-based line and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Position {
    pub line: usize,
    pub col: usize,
}

/// `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// A piece of code that one rule wants judged.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub rule: String,
    /// Relative to the project root, with `/` separators.
    pub file: String,
    /// The function or type this is or sits in. Not sent to the model.
    pub name: Option<String>,
    /// What the report points at.
    pub range: Range,
    /// First and last line that count as "this code changed" for `--changed`.
    pub lines: (usize, usize),
    /// Exactly what is sent to the model.
    pub state: Value,
}
