use serde_json::Value;

/// 1-based line and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: usize,
    pub col: usize,
}

/// `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
    /// The line `state.code` starts on, to number its lines.
    pub first_line: usize,
    /// The state sent to the model. Every candidate of a file under
    /// `check: file`, or of a function under `check: function`, has the same
    /// one, so the code is sent once for all the rules that ask about it.
    pub state: Value,
    /// With a `match` inside a larger `code`: the matched text. It goes in
    /// the rule's question rather than the state, so each match does not
    /// send the whole of `code` again.
    pub focus: Option<String>,
}

impl Candidate {
    /// What the model is asked: the rule's `question`, and the matched text
    /// that `match` in it refers to.
    pub fn instructions(&self, question: &str) -> String {
        match &self.focus {
            None => question.to_string(),
            // Before the question: after it, the model judged safe matches
            // as problems far more often (tried live on the sample app).
            Some(matched) => format!("`match` is this part of `code`:\n{matched}\n\n{question}"),
        }
    }
}
