//! The model behind the judgments: the questions it answers, and who serves it.

pub mod systemone;

use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::Value;

/// A question about a state.
#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    /// Yes or no: the answer is the probability of yes.
    Noul { instructions: String },
    /// One of `options`: the answer is a probability for each.
    Choice {
        instructions: String,
        options: Vec<String>,
    },
}

impl Question {
    /// What identifies the question in the cache.
    pub fn cache_text(&self) -> String {
        match self {
            // Plain text, as before Choice questions existed, so cached
            // answers to yes/no questions stay valid.
            Question::Noul { instructions } => instructions.clone(),
            Question::Choice {
                instructions,
                options,
            } => serde_json::json!({ "choice": instructions, "options": options }).to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Noul(f64),
    Choice(BTreeMap<String, f64>),
}

/// Answers to one request, by question id.
#[derive(Debug, Clone)]
pub struct Answers {
    pub answers: BTreeMap<String, Answer>,
    /// The model that actually answered.
    pub model: String,
    pub input_tokens: u64,
}

/// How much one request may hold, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The state and every question together.
    pub per_request: usize,
    /// The state and any one question.
    pub per_question: usize,
}

/// A typed decision model. Implementations handle their own retries.
pub trait Provider: Sync {
    /// Ask every question about one `state` in a single call. Must return an
    /// error, never a made-up answer, when the model cannot be reached or
    /// leaves a question unanswered.
    fn ask(&self, state: &Value, questions: &BTreeMap<String, Question>) -> Result<Answers>;

    fn usd_per_million_input_tokens(&self) -> f64;

    fn limits(&self) -> Limits;
}

/// A cautious token count for text: code and prose run 3 to 4 bytes a token.
pub fn estimate_tokens(text: &str) -> usize {
    text.len() / 3 + 1
}
