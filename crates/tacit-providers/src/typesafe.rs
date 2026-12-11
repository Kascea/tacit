//! TypeSafe's System One HTTP API: https://docs.typesafe.ai/go/api.md

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use tacit_core::provider::{Answers, Provider};

pub const DEFAULT_BASE_URL: &str = "https://api.typesafe.ai";

const ATTEMPTS: u32 = 4;
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_WAIT: Duration = Duration::from_secs(30);

pub struct TypeSafe {
    agent: ureq::Agent,
    url: String,
    api_key: String,
    model: String,
}

#[derive(Deserialize)]
struct Response {
    model: String,
    answers: BTreeMap<String, Answer>,
    usage: Usage,
}

#[derive(Deserialize)]
struct Answer {
    /// The probability that the answer is yes.
    noul: f64,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: u64,
}

/// A failed attempt, and how long to wait before another one if it may help.
struct Failure {
    error: anyhow::Error,
    retry_after: Option<Duration>,
}

impl TypeSafe {
    pub fn new(base_url: &str, api_key: &str, model: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            // Statuses are handled below so the error body can be shown.
            .http_status_as_error(false)
            // Never forward the code to another host.
            .max_redirects(0)
            .build()
            .into();
        Self {
            agent,
            url: format!("{}/v1/systemone", base_url.trim_end_matches('/')),
            api_key: api_key.to_string(),
            model: model.to_string(),
        }
    }

    fn request(&self, body: &Value, backoff: Duration) -> Result<Response, Failure> {
        let retry = |error: anyhow::Error, wait| Failure {
            error,
            retry_after: Some(wait),
        };
        let give_up = |error: anyhow::Error| Failure {
            error,
            retry_after: None,
        };
        let mut response = self
            .agent
            .post(&self.url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .send_json(body)
            .map_err(|error| retry(error.into(), backoff))?;

        let status = response.status().as_u16();
        if status == 200 {
            return response
                .body_mut()
                .read_json()
                .context("unexpected response")
                .map_err(give_up);
        }
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map_or(backoff, Duration::from_secs);
        let detail: String = response
            .body_mut()
            .read_to_string()
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        let error = anyhow::anyhow!("HTTP {status}: {}", detail.trim());
        Err(if status == 429 || status >= 500 {
            retry(error, wait.min(MAX_WAIT))
        } else {
            give_up(error)
        })
    }
}

fn request_body(model: &str, state: &Value, questions: &BTreeMap<String, String>) -> Value {
    let questions: BTreeMap<_, _> = questions
        .iter()
        .map(|(id, text)| (id, json!({ "type": "noul", "instructions": text })))
        .collect();
    json!({ "model": model, "state": state, "questions": questions })
}

impl Provider for TypeSafe {
    fn ask(&self, state: &Value, questions: &BTreeMap<String, String>) -> Result<Answers> {
        let body = request_body(&self.model, state, questions);
        let mut attempt = 1;
        let response = loop {
            match self.request(&body, Duration::from_millis(250 << attempt)) {
                Ok(response) => break response,
                Err(Failure { error, retry_after }) => match retry_after {
                    Some(wait) if attempt < ATTEMPTS => {
                        std::thread::sleep(wait);
                        attempt += 1;
                    }
                    _ => return Err(error.context("TypeSafe request failed")),
                },
            }
        };

        let mut probabilities = BTreeMap::new();
        for id in questions.keys() {
            let Some(answer) = response.answers.get(id) else {
                bail!("TypeSafe left a question unanswered");
            };
            ensure!(
                (0.0..=1.0).contains(&answer.noul),
                "TypeSafe returned {}, which is not a probability",
                answer.noul
            );
            probabilities.insert(id.clone(), answer.noul);
        }
        Ok(Answers {
            probabilities,
            model: response.model,
            input_tokens: response.usage.input_tokens,
        })
    }

    fn usd_per_million_input_tokens(&self) -> f64 {
        // https://docs.typesafe.ai/go/models.md, jev-1.13 and jev-1.14.
        // Output tokens are free.
        0.042
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_documented_request() {
        let questions = BTreeMap::from([("q1".to_string(), "Is it stale?".to_string())]);
        assert_eq!(
            request_body("jev-1.13.0", &json!({ "code": "x" }), &questions),
            json!({
                "model": "jev-1.13.0",
                "state": { "code": "x" },
                "questions": { "q1": { "type": "noul", "instructions": "Is it stale?" } }
            })
        );
    }
}
