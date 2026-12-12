//! The System One API, as TypeSafe, Cloudflare and Azure AI Foundry serve it.
//! They share the request and answers: `{model, state, questions}` in, and
//! `{model, answers, usage}` out. Only the address, the credentials, and
//! Cloudflare's envelope around the answers differ.
//!
//! - TypeSafe: https://docs.typesafe.ai/go/api.md
//! - Cloudflare: https://developers.cloudflare.com/workers-ai/models/clef/
//! - Foundry: https://learn.microsoft.com/azure/foundry/foundry-models/how-to/use-foundry-models-microsoft-decision

use std::collections::BTreeMap;
use std::time::Duration;

use crate::config::{CLEF_MODELS, Config, Service};
use crate::provider::{Answer, Answers, Limits, Provider, Question, estimate_tokens};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

pub const TYPESAFE_URL: &str = "https://api.typesafe.ai";
pub const CLOUDFLARE_URL: &str = "https://api.cloudflare.com/client/v4";

const ATTEMPTS: u32 = 4;
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_WAIT: Duration = Duration::from_secs(30);

pub struct SystemOne {
    agent: ureq::Agent,
    service: Service,
    url: String,
    /// The header that carries the key, and its value.
    auth: (&'static str, String),
    model: String,
    long_context: bool,
}

#[derive(Deserialize)]
struct Response {
    /// The model that answered. Not every provider says.
    model: Option<String>,
    answers: BTreeMap<String, WireAnswer>,
    usage: Option<Usage>,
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
    /// Anything else, such as a refusal: not an answer.
    #[serde(other)]
    Other,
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

fn label(service: Service) -> &'static str {
    match service {
        Service::Typesafe => "TypeSafe",
        Service::Cloudflare => "Cloudflare",
        Service::Foundry => "Azure AI Foundry",
    }
}

impl SystemOne {
    /// The client for the configured provider and model. Addresses and
    /// credentials come from the environment only, never from tacit.yaml:
    /// a pull request could otherwise send the key and the code elsewhere.
    pub fn from_env(config: &Config) -> Result<Self> {
        Self::from_lookup(config, |name| std::env::var(name).ok())
    }

    fn from_lookup(config: &Config, lookup: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var = |name: &str| {
            lookup(name)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let service = config.provider;
        let missing: Vec<&str> = service
            .env_vars()
            .iter()
            .copied()
            .filter(|name| var(name).is_none())
            .collect();
        if !missing.is_empty() {
            bail!(missing_message(service, &missing, |name| var(name).is_some()));
        }
        let get = |name: &str| var(name).unwrap();
        let (url, auth) = match service {
            Service::Typesafe => {
                // An override for tests, from the environment only.
                let base = var("TYPESAFE_BASE_URL").unwrap_or_else(|| TYPESAFE_URL.into());
                (
                    format!("{}/v1/systemone", base.trim_end_matches('/')),
                    bearer(&get("TYPESAFE_API_KEY")),
                )
            }
            Service::Cloudflare => {
                let account = get("CLOUDFLARE_ACCOUNT_ID");
                ensure!(
                    account.chars().all(|c| c.is_ascii_alphanumeric()),
                    "CLOUDFLARE_ACCOUNT_ID {account:?} is not an account ID: copy it from the Cloudflare dashboard"
                );
                let base = var("CLOUDFLARE_BASE_URL").unwrap_or_else(|| CLOUDFLARE_URL.into());
                (
                    format!(
                        "{}/accounts/{account}/ai/run/@cf/cloudflare/{}",
                        base.trim_end_matches('/'),
                        config.model
                    ),
                    bearer(&get("CLOUDFLARE_API_TOKEN")),
                )
            }
            Service::Foundry => {
                let endpoint = get("AZURE_FOUNDRY_ENDPOINT");
                ensure!(
                    endpoint.starts_with("https://") || endpoint.starts_with("http://"),
                    "AZURE_FOUNDRY_ENDPOINT {endpoint:?} is not a URL: copy the endpoint from your deployment's page in Foundry, such as https://my-resource.services.ai.azure.com"
                );
                (
                    format!(
                        "{}/providers/microsoft/v1/systemone",
                        endpoint.trim_end_matches('/')
                    ),
                    ("api-key", get("AZURE_FOUNDRY_API_KEY")),
                )
            }
        };
        Ok(Self::new(
            service,
            url,
            auth,
            &config.model,
            config.long_context,
        ))
    }

    fn new(
        service: Service,
        url: String,
        auth: (&'static str, String),
        model: &str,
        long_context: bool,
    ) -> Self {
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
            service,
            url,
            auth,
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
        let mut request = self.agent.post(&self.url).header(self.auth.0, &self.auth.1);
        if self.long_context {
            // https://docs.typesafe.ai/go/models.md#long-context
            request = request.header("TypeSafe-Danger-Zone-Long-Context", "true");
        }
        let mut response = request
            .send_json(body)
            .map_err(|error| retry(error.into(), backoff))?;

        let status = response.status().as_u16();
        if status == 200 {
            let value: Value = response
                .body_mut()
                .read_json()
                .context("unexpected response")
                .map_err(give_up)?;
            return parse(value).map_err(give_up);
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
        Err(match status {
            401 | 403 => give_up(error.context(self.rejected())),
            404 if self.service == Service::Foundry => give_up(error.context(format!(
                "Azure AI Foundry has nothing at {}: check AZURE_FOUNDRY_ENDPOINT, and that `model` is the name of your deployment",
                self.url
            ))),
            429 | 500.. => retry(error, wait.min(MAX_WAIT)),
            _ => give_up(error),
        })
    }

    /// Why the provider refused the credentials, and what to check.
    fn rejected(&self) -> String {
        let key = self.service.env_vars()[match self.service {
            Service::Foundry => 1,
            _ => 0,
        }];
        let check = match self.service {
            Service::Typesafe => "check that it is a current TypeSafe API key".to_string(),
            Service::Cloudflare => format!(
                "check that it is a Cloudflare API token with Workers AI permission for account CLOUDFLARE_ACCOUNT_ID, and that it can use {}",
                self.model
            ),
            Service::Foundry => {
                "check that it is a key of the Foundry resource at AZURE_FOUNDRY_ENDPOINT"
                    .to_string()
            }
        };
        format!("{} rejected {key}: {check}", label(self.service))
    }
}

fn bearer(key: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {key}"))
}

/// What to say when credentials are missing. `is_set` says which variables
/// are set, so a key for another provider can be pointed out.
fn missing_message(service: Service, missing: &[&str], is_set: impl Fn(&str) -> bool) -> String {
    let needs = service.env_vars().join(" and ");
    let (names, verb, them) = match missing {
        [one] => (one.to_string(), "is", "it"),
        many => (many.join(" and "), "are", "them"),
    };
    let mut message = format!(
        "provider {service} needs {needs}, but {names} {verb} not set: put {them} in a .env file \
         or the environment (in CI, from a secret), or use --replay to judge from the cache only"
    );
    for other in Service::ALL {
        if other != service && other.env_vars().iter().any(|name| is_set(name)) {
            let set: Vec<&str> = other
                .env_vars()
                .iter()
                .copied()
                .filter(|name| is_set(name))
                .collect();
            message.push_str(&format!(
                ". {} {} set, but that is for provider {other}, and tacit.yaml says provider: {service}",
                set.join(" and "),
                if set.len() == 1 { "is" } else { "are" }
            ));
        }
    }
    message
}

/// The answers in a successful response. Cloudflare's REST API wraps them in
/// `{"result": ..., "success": true}`.
fn parse(mut value: Value) -> Result<Response> {
    if value.get("answers").is_none()
        && let Some(result) = value.get_mut("result")
    {
        value = result.take();
    }
    serde_json::from_value(value).context("unexpected response")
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

impl Provider for SystemOne {
    fn ask(&self, state: &Value, questions: &BTreeMap<String, Question>) -> Result<Answers> {
        let name = label(self.service);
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
                    _ => return Err(error.context(format!("{name} request failed"))),
                },
            }
        };

        let probability = |value: f64| {
            ensure!(
                (0.0..=1.0).contains(&value),
                "{name} returned {value}, which is not a probability"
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
                            "{name} chose an unknown option {option:?}"
                        );
                        probability(*value)?;
                    }
                    Answer::Choice(probabilities)
                }
                (_, Some(WireAnswer::Other)) => {
                    bail!(
                        "{name} declined to answer a question, as a refusal or another kind of answer"
                    )
                }
                (_, Some(_)) => bail!("{name} answered a question with the wrong type"),
                (_, None) => bail!("{name} left a question unanswered"),
            };
            answers.insert(id.clone(), answer);
        }
        // Without usage, count cautiously from what was sent, so the cost
        // limit still holds.
        let input_tokens = match response.usage {
            Some(usage) => usage.input_tokens,
            None => estimate_tokens(&body.to_string()) as u64,
        };
        Ok(Answers {
            answers,
            model: response.model.unwrap_or_else(|| self.model.clone()),
            input_tokens,
        })
    }

    fn limits(&self) -> Limits {
        let both = |tokens| Limits {
            per_request: tokens,
            per_question: tokens,
        };
        match self.service {
            // https://docs.typesafe.ai/go/models.md#context-length
            Service::Typesafe if self.long_context => both(262_000),
            Service::Typesafe => Limits {
                per_request: 64_000,
                per_question: 32_000,
            },
            Service::Cloudflare => both(clef(&self.model).map_or(24_576, |c| c.context_tokens)),
            // The context window of Microsoft-Decision-1.1, from its Foundry catalog page.
            Service::Foundry => both(32_767),
        }
    }

    fn usd_per_million_input_tokens(&self) -> f64 {
        // Output tokens are free with all three.
        match self.service {
            // https://docs.typesafe.ai/go/models.md, jev-1.13 and jev-1.14.
            Service::Typesafe => 0.042,
            // The highest Clef price if the model were somehow unknown.
            Service::Cloudflare => {
                clef(&self.model).map_or(0.24, |c| c.usd_per_million_input_tokens)
            }
            // Microsoft's published price for Microsoft-Decision.
            Service::Foundry => 0.042,
        }
    }
}

fn clef(model: &str) -> Option<&'static crate::config::Clef> {
    CLEF_MODELS.iter().find(|clef| clef.name == model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config(provider: Service, model: &str) -> Config {
        Config {
            provider,
            model: model.into(),
            max_cost_usd: 1.0,
            max_parallelism: 10,
            long_context: false,
            privacy: Default::default(),
            cache: ".tacit/judgments".into(),
        }
    }

    fn client(provider: Service, model: &str, env: &[(&str, &str)]) -> Result<SystemOne> {
        let env: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        SystemOne::from_lookup(&config(provider, model), |name| env.get(name).cloned())
    }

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

    #[test]
    fn each_provider_has_its_address_and_credentials() {
        let typesafe = client(
            Service::Typesafe,
            "jev-1.13.0",
            &[("TYPESAFE_API_KEY", "k")],
        )
        .unwrap();
        assert_eq!(typesafe.url, "https://api.typesafe.ai/v1/systemone");
        assert_eq!(typesafe.auth, ("Authorization", "Bearer k".into()));

        let cloudflare = client(
            Service::Cloudflare,
            "clef-2",
            &[
                ("CLOUDFLARE_API_TOKEN", "t"),
                ("CLOUDFLARE_ACCOUNT_ID", "abc123"),
            ],
        )
        .unwrap();
        assert_eq!(
            cloudflare.url,
            "https://api.cloudflare.com/client/v4/accounts/abc123/ai/run/@cf/cloudflare/clef-2"
        );
        assert_eq!(cloudflare.auth, ("Authorization", "Bearer t".into()));
        assert_eq!(cloudflare.usd_per_million_input_tokens(), 0.24);
        assert_eq!(cloudflare.limits().per_request, 65_536);

        let foundry = client(
            Service::Foundry,
            "my-decision",
            &[
                (
                    "AZURE_FOUNDRY_ENDPOINT",
                    "https://res.services.ai.azure.com/",
                ),
                ("AZURE_FOUNDRY_API_KEY", "f"),
            ],
        )
        .unwrap();
        assert_eq!(
            foundry.url,
            "https://res.services.ai.azure.com/providers/microsoft/v1/systemone"
        );
        assert_eq!(foundry.auth, ("api-key", "f".into()));
    }

    #[test]
    fn missing_credentials_name_what_to_set() {
        let error = client(
            Service::Cloudflare,
            "clef-2",
            &[("CLOUDFLARE_ACCOUNT_ID", "abc")],
        )
        .err()
        .unwrap()
        .to_string();
        assert!(
            error.starts_with(
                "provider cloudflare needs CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID, but CLOUDFLARE_API_TOKEN is not set"
            ),
            "{error}"
        );

        // A blank value is not a key; another provider's key is pointed out.
        let error = client(
            Service::Foundry,
            "d",
            &[("AZURE_FOUNDRY_API_KEY", " "), ("TYPESAFE_API_KEY", "k")],
        )
        .err()
        .unwrap()
        .to_string();
        assert!(
            error.contains("AZURE_FOUNDRY_ENDPOINT and AZURE_FOUNDRY_API_KEY are not set"),
            "{error}"
        );
        assert!(
            error.contains(
                "TYPESAFE_API_KEY is set, but that is for provider typesafe, and tacit.yaml says provider: foundry"
            ),
            "{error}"
        );
    }

    #[test]
    fn reads_answers_inside_cloudflares_envelope() {
        let wrapped = json!({
            "result": {
                "model": "clef-2",
                "answers": { "q": { "type": "noul", "noul": 0.9 } },
                "usage": { "input_tokens": 12, "output_tokens": 1 }
            },
            "success": true,
            "errors": [],
            "messages": []
        });
        let response = parse(wrapped).unwrap();
        assert_eq!(response.model.as_deref(), Some("clef-2"));
        assert!(matches!(response.answers["q"], WireAnswer::Noul { noul } if noul == 0.9));

        let refusal = parse(json!({ "answers": { "q": { "type": "refusal" } } })).unwrap();
        assert!(matches!(refusal.answers["q"], WireAnswer::Other));
        assert!(refusal.usage.is_none());
    }
}
