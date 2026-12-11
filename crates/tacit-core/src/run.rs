//! Judge candidates and turn probabilities into findings.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;

use crate::cache::{Cache, Judgment, key};
use crate::candidate::{Candidate, Range};
use crate::config::Budget;
use crate::provider::Provider;
use crate::rule::{Rule, Severity};

const CONCURRENT_REQUESTS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Warning,
    Error,
    /// Between `escalate` and `report`: needs a person to look.
    Review,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub rule: String,
    pub outcome: Outcome,
    pub message: String,
    pub file: String,
    pub range: Range,
    pub score: f64,
    pub report: f64,
    pub escalate: f64,
    pub model: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// Candidates with a verdict, cached or new.
    pub judged: usize,
    pub cached: usize,
    /// Left out to stay within the budget.
    pub over_budget: usize,
    /// Not in the cache during `--replay`.
    pub not_cached: usize,
    /// Candidates without a verdict because a model call failed.
    pub failed: usize,
    /// The distinct reasons for those failures.
    pub errors: Vec<String>,
    pub cost_usd: f64,
    /// The score of each candidate, in the order given; `None` if not judged.
    #[serde(skip)]
    pub scores: Vec<Option<f64>>,
}

impl Report {
    pub fn count(&self, outcome: Outcome) -> usize {
        self.findings
            .iter()
            .filter(|f| f.outcome == outcome)
            .count()
    }
}

/// Apply a rule's thresholds to a probability.
pub fn decide(rule: &Rule, score: f64) -> Option<Outcome> {
    if score >= rule.report {
        Some(match rule.severity {
            Severity::Warning => Outcome::Warning,
            Severity::Error => Outcome::Error,
        })
    } else if score >= rule.escalate {
        Some(Outcome::Review)
    } else {
        None
    }
}

/// Every open question about one state. They share a single model call.
struct Request<'a> {
    state: &'a Value,
    /// Cache key -> question text.
    questions: BTreeMap<String, String>,
}

/// Judge `candidates`. Without a `provider` only the cache is used (`--replay`).
/// Every candidate must come from one of `rules`.
pub fn judge(
    rules: &[Rule],
    candidates: &[Candidate],
    model: &str,
    cache: &Cache,
    provider: Option<&dyn Provider>,
    budget: &Budget,
) -> Result<Report> {
    let rules: HashMap<&str, &Rule> = rules.iter().map(|rule| (rule.id.as_str(), rule)).collect();
    let candidates: Vec<(&Candidate, &Rule, String)> = candidates
        .iter()
        .map(|candidate| {
            let rule = rules[candidate.rule.as_str()];
            (
                candidate,
                rule,
                key(model, &rule.question, &candidate.state),
            )
        })
        .collect();

    let mut judgments: HashMap<String, Judgment> = HashMap::new();
    let mut report = Report::default();
    let mut requests: BTreeMap<String, Request> = BTreeMap::new();
    for (candidate, rule, key) in &candidates {
        if judgments.contains_key(key) {
            report.cached += 1;
        } else if let Some(judgment) = cache.get(key)? {
            report.cached += 1;
            judgments.insert(key.clone(), judgment);
        } else {
            requests
                .entry(candidate.state.to_string())
                .or_insert_with(|| Request {
                    state: &candidate.state,
                    questions: BTreeMap::new(),
                })
                .questions
                .insert(key.clone(), rule.question.clone());
        }
    }

    let mut failed = HashMap::new();
    if let Some(provider) = provider {
        let usd_per_token = provider.usd_per_million_input_tokens() / 1e6;
        let requests = within_budget(requests, budget, usd_per_token);
        for (request, answer) in requests.iter().zip(ask_all(provider, &requests)) {
            match answer {
                Ok(answers) => {
                    report.cost_usd += answers.input_tokens as f64 * usd_per_token;
                    for (key, question) in &request.questions {
                        let Some(&probability) = answers.probabilities.get(key) else {
                            failed
                                .insert(key.clone(), "the model left a question unanswered".into());
                            continue;
                        };
                        let judgment = Judgment {
                            model: answers.model.clone(),
                            question: question.clone(),
                            probability,
                        };
                        cache.put(key, &judgment)?;
                        judgments.insert(key.clone(), judgment);
                    }
                }
                Err(error) => {
                    for key in request.questions.keys() {
                        failed.insert(key.clone(), format!("{error:#}"));
                    }
                }
            }
        }
    }

    for (candidate, rule, key) in &candidates {
        let judgment = judgments.get(key);
        report
            .scores
            .push(judgment.map(|judgment| judgment.probability));
        let Some(judgment) = judgment else {
            match failed.get(key) {
                Some(error) => {
                    report.failed += 1;
                    if !report.errors.contains(error) {
                        report.errors.push(error.clone());
                    }
                }
                None if provider.is_some() => report.over_budget += 1,
                None => report.not_cached += 1,
            }
            continue;
        };
        report.judged += 1;
        if let Some(outcome) = decide(rule, judgment.probability) {
            report.findings.push(Finding {
                rule: rule.id.clone(),
                outcome,
                message: rule.message.as_ref().unwrap_or(&rule.question).clone(),
                file: candidate.file.clone(),
                range: candidate.range,
                score: judgment.probability,
                report: rule.report,
                escalate: rule.escalate,
                model: judgment.model.clone(),
            });
        }
    }
    report
        .findings
        .sort_by(|a, b| (&a.file, a.range, &a.rule).cmp(&(&b.file, b.range, &b.rule)));
    Ok(report)
}

/// Keep whole requests until the next one would break a limit.
fn within_budget<'a>(
    requests: BTreeMap<String, Request<'a>>,
    budget: &Budget,
    usd_per_token: f64,
) -> Vec<Request<'a>> {
    let mut questions = 0;
    let mut cost = 0.0;
    let mut kept = Vec::new();
    for (state, request) in requests {
        // Code is roughly 3 to 4 bytes per token; 2 errs on the expensive side.
        let bytes = state.len() + request.questions.values().map(String::len).sum::<usize>();
        let next_questions = questions + request.questions.len();
        let next_cost = cost + bytes as f64 / 2.0 * usd_per_token;
        if next_questions <= budget.max_candidates && next_cost <= budget.max_cost_usd {
            questions = next_questions;
            cost = next_cost;
            kept.push(request);
        }
    }
    kept
}

/// Send the requests a few at a time. Results are in request order.
fn ask_all(provider: &dyn Provider, requests: &[Request]) -> Vec<Result<crate::provider::Answers>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..CONCURRENT_REQUESTS.min(requests.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(request) = requests.get(index) else {
                        break;
                    };
                    let answer = provider.ask(request.state, &request.questions);
                    results.lock().unwrap().push((index, answer));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, answer)| answer).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::candidate::Position;
    use crate::provider::Answers;
    use serde_json::json;

    /// Answers every question with the same probability and counts its calls.
    struct Fake {
        probability: f64,
        calls: AtomicUsize,
    }

    impl Fake {
        fn new(probability: f64) -> Self {
            Self {
                probability,
                calls: AtomicUsize::new(0),
            }
        }
    }

    impl Provider for Fake {
        fn ask(&self, state: &Value, questions: &BTreeMap<String, String>) -> Result<Answers> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            anyhow::ensure!(state["code"] != "broken", "model unavailable");
            Ok(Answers {
                probabilities: questions
                    .keys()
                    .map(|id| (id.clone(), self.probability))
                    .collect(),
                model: "fake-1".into(),
                input_tokens: 1000,
            })
        }

        fn usd_per_million_input_tokens(&self) -> f64 {
            1.0
        }
    }

    fn rule(id: &str) -> Rule {
        Rule::parse(&format!("id: {id}\nquestion: Is {id} violated?\n")).unwrap()
    }

    fn candidate(rule: &str, code: &str) -> Candidate {
        let at = Position { line: 1, col: 1 };
        Candidate {
            rule: rule.into(),
            file: format!("{code}.ts"),
            name: None,
            range: Range { start: at, end: at },
            lines: (1, 1),
            state: json!({ "code": code }),
        }
    }

    fn run(candidates: &[Candidate], cache: &Cache, fake: Option<&Fake>, budget: Budget) -> Report {
        let rules = [rule("a"), rule("b")];
        let provider = fake.map(|fake| fake as &dyn Provider);
        judge(&rules, candidates, "fake-1", cache, provider, &budget).unwrap()
    }

    #[test]
    fn thresholds_include_their_boundaries() {
        let rule = rule("a");
        assert_eq!(decide(&rule, 0.85), Some(Outcome::Warning));
        assert_eq!(decide(&rule, 0.84), Some(Outcome::Review));
        assert_eq!(decide(&rule, 0.60), Some(Outcome::Review));
        assert_eq!(decide(&rule, 0.59), None);
    }

    #[test]
    fn batches_by_state_then_replays_from_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.91);
        let candidates = [
            candidate("a", "x"),
            candidate("b", "x"),
            candidate("a", "y"),
        ];

        let first = run(&candidates, &cache, Some(&fake), Budget::default());
        assert_eq!(fake.calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            (first.judged, first.cached, first.findings.len()),
            (3, 0, 3)
        );
        assert!((first.cost_usd - 0.002).abs() < 1e-9);

        let replay = run(&candidates, &cache, None, Budget::default());
        assert_eq!(
            (replay.judged, replay.cached, replay.findings.len()),
            (3, 3, 3)
        );
        assert_eq!(replay.cost_usd, 0.0);
    }

    #[test]
    fn unjudged_candidates_are_counted_not_passed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let candidates = [
            candidate("a", "broken"),
            candidate("a", "x"),
            candidate("a", "y"),
        ];

        let replay = run(&candidates, &cache, None, Budget::default());
        assert_eq!((replay.judged, replay.not_cached), (0, 3));

        let budget = Budget {
            max_candidates: 2,
            ..Budget::default()
        };
        let report = run(&candidates, &cache, Some(&Fake::new(0.1)), budget);
        assert_eq!(
            (report.judged, report.failed, report.over_budget),
            (1, 1, 1)
        );
        assert_eq!(report.errors, ["model unavailable"]);
        assert_eq!(report.scores, [None, Some(0.1), None]);

        let free = Budget {
            max_cost_usd: 0.0,
            ..Budget::default()
        };
        let report = run(&candidates[2..], &cache, Some(&Fake::new(0.1)), free);
        assert_eq!(report.over_budget, 1);
    }
}
