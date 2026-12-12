//! TypeSafe's System One HTTP API: https://docs.typesafe.ai/go/api.md

use std::collections::BTreeMap;
use std::time::Duration;

use crate::provider::{Answer, Answers, Limits, Provider, Question};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

pub const DEFAULT_BASE_URL: &str = "https://api.typesafe.ai";

const ATTEMPTS: u32 = 4;
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_WAIT: Duration = Duration::from_secs(30);

pub struct TypeSafe {
    agent: ureq::Agent,
    url: String,
    api_key: String,
    model: String,
    long_context: bool,
}

#[derive(Deserialize)]
struct Response {
    model: String,
    answers: BTreeMap<String, WireAnswer>,
    usage: Usage,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum WireAnswer {
    /// The probability that the answer is yes.
    Noul { noul: f64 },
    /// A probability for each option.
    Choice {
        probabilities: BTreeMap<String, f64>,
    },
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
    /// The client for `model`. Credentials come from the environment only.
    pub fn from_env(model: &str, long_context: bool) -> Result<Self> {
        let key = std::env::var("TYPESAFE_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
            .context("TYPESAFE_API_KEY is not set: put it in a .env file or the environment (in CI, from a secret), or use --replay to judge from the cache only")?;
        // Deliberately not a config setting: a pull request could use it
        // to send the API key and the code to another server.
        let base_url =
            std::env::var("TYPESAFE_BASE_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        Ok(Self::new(&base_url, key.trim(), model, long_context))
    }

    /// `long_context` raises the limits to 262k tokens a request, at the same
    /// price per token: https://docs.typesafe.ai/go/models.md#long-context
    pub fn new(base_url: &str, api_key: &str, model: &str, long_context: bool) -> Self {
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
            long_context,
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
        let mut request = self
            .agent
            .post(&self.url)
            .header("Authorization", format!("Bearer {}", self.api_key));
        if self.long_context {
            request = request.header("TypeSafe-Danger-Zone-Long-Context", "true");
        }
        let mut response = request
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

fn request_body(model: &str, state: &Value, questions: &BTreeMap<String, Question>) -> Value {
    let questions: BTreeMap<_, _> = questions
        .iter()
        .map(|(id, question)| {
            let question = match question {
                Question::Noul { instructions } => {
                    json!({ "type": "noul", "instructions": instructions })
                }
                // Each option's text is in the state, so it needs no description.
                Question::Choice {
                    instructions,
                    options,
                } => {
                    let criteria: serde_json::Map<String, Value> = options
                        .iter()
                        .map(|option| (option.clone(), Value::Null))
                        .collect();
                    json!({ "type": "choice", "instructions": instructions, "criteria": criteria })
                }
            };
            (id, question)
        })
        .collect();
    json!({ "model": model, "state": state, "questions": questions })
}

impl Provider for TypeSafe {
    fn ask(&self, state: &Value, questions: &BTreeMap<String, Question>) -> Result<Answers> {
        let body = request_body(&self.model, state, questions);
        let mut attempt = 1;
        let mut response = loop {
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

        let probability = |value: f64| {
            ensure!(
                (0.0..=1.0).contains(&value),
                "TypeSafe returned {value}, which is not a probability"
            );
            Ok(value)
        };
        let mut answers = BTreeMap::new();
        for (id, question) in questions {
            let answer = match (question, response.answers.remove(id)) {
                (Question::Noul { .. }, Some(WireAnswer::Noul { noul })) => {
                    Answer::Noul(probability(noul)?)
                }
                (Question::Choice { options, .. }, Some(WireAnswer::Choice { probabilities })) => {
                    for (option, value) in &probabilities {
                        ensure!(
                            options.contains(option),
                            "TypeSafe chose an unknown option {option:?}"
                        );
                        probability(*value)?;
                    }
                    Answer::Choice(probabilities)
                }
                (_, Some(_)) => bail!("TypeSafe answered a question with the wrong type"),
                (_, None) => bail!("TypeSafe left a question unanswered"),
            };
            answers.insert(id.clone(), answer);
        }
        Ok(Answers {
            answers,
            model: response.model,
            input_tokens: response.usage.input_tokens,
        })
    }

    fn limits(&self) -> Limits {
        // https://docs.typesafe.ai/go/models.md#context-length
        if self.long_context {
            Limits {
                per_request: 262_000,
                per_question: 262_000,
            }
        } else {
            Limits {
                per_request: 64_000,
                per_question: 32_000,
            }
        }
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
        let questions = BTreeMap::from([
            (
                "q1".to_string(),
                Question::Noul {
                    instructions: "Is it stale?".into(),
                },
            ),
            (
                "q2".to_string(),
                Question::Choice {
                    instructions: "Which line?".into(),
                    options: vec!["L1".into(), "L3".into()],
                },
            ),
        ]);
        assert_eq!(
            request_body("jev-1.13.0", &json!({ "code": "x" }), &questions),
            json!({
                "model": "jev-1.13.0",
                "state": { "code": "x" },
                "questions": {
                    "q1": { "type": "noul", "instructions": "Is it stale?" },
                    "q2": {
                        "type": "choice",
                        "instructions": "Which line?",
                        "criteria": { "L1": null, "L3": null }
                    }
                }
            })
        );
    }
}
