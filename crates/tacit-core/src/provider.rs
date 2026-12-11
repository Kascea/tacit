use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::Value;

/// Answers to one request: the probability of "yes" for each question id.
#[derive(Debug, Clone)]
pub struct Answers {
    pub probabilities: BTreeMap<String, f64>,
    /// The model that actually answered.
    pub model: String,
    pub input_tokens: u64,
}

/// A typed decision model. Implementations handle their own retries.
pub trait Provider: Sync {
    /// Ask every question about one `state` in a single call. Must return an
    /// error, never a made-up answer, when the model cannot be reached or
    /// leaves a question unanswered.
    fn ask(&self, state: &Value, questions: &BTreeMap<String, String>) -> Result<Answers>;

    fn usd_per_million_input_tokens(&self) -> f64;
}
