//! Judge candidates and turn probabilities into findings.
//!
//! Two steps. First, one yes/no question per rule about each piece of code,
//! batched so each piece is sent once. Then, only where a rule scored at least
//! `escalate`, ask which line shows it: the lines are numbered, and a Choice
//! question picks among them (TypeSafe's line-by-line search).

pub mod cache;

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use serde_json::Value;

use crate::judge::cache::{Cache, Judgment, key};
use crate::provider::{Answer, Answers, Provider, Question, estimate_tokens};
use crate::rules::candidate::{Candidate, Position, Range};
use crate::rules::{Rule, Severity};

/// A Choice question offers at most this many options.
const MAX_OPTIONS: usize = 255;
/// Other lines are shown when the model gives them at least this share.
const ALSO_SHOWN: f64 = 0.2;
const MAX_LINES_SHOWN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Warning,
    Error,
    /// Between `escalate` and `report`: needs a person to look.
    Review,
}

/// The model's answer about one candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    /// The probability that the candidate breaks its rule.
    pub score: f64,
    /// The model that answered.
    pub model: String,
    /// Answered from the cache, at no cost.
    pub cached: bool,
    /// The lines the model pointed at, most likely first, with its
    /// probability for each. Empty when it was not asked where.
    pub located: Vec<(Range, f64)>,
}

/// Why a candidate has no verdict. It did not pass: nobody judged it.
#[derive(Debug, Clone, PartialEq)]
pub enum NotJudged {
    /// The model call failed, for this reason.
    Failed(String),
    /// Left out to stay within `maxCostUsd`.
    OverBudget,
    /// Too large for one request to the model.
    TooLarge,
    /// Not in the cache during `--replay`.
    NotCached,
}

#[derive(Debug, Default)]
pub struct Report {
    /// One for each candidate, in the order given.
    pub verdicts: Vec<Result<Verdict, NotJudged>>,
    /// The distinct reasons for failed calls, including ones asking where.
    pub errors: Vec<String>,
    /// Billed input tokens of this run; cached answers cost nothing.
    pub input_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub rule: String,
    pub outcome: Outcome,
    pub message: String,
    pub file: String,
    /// The line the model pointed at, or the whole piece if it was not asked.
    pub range: Range,
    /// Other lines the model also pointed at.
    pub also: Vec<Range>,
    /// How likely the model thinks the answer is yes.
    pub score: f64,
}

impl Report {
    /// The candidates whose model call failed.
    pub fn failed(&self) -> usize {
        self.verdicts
            .iter()
            .filter(|verdict| matches!(verdict, Err(NotJudged::Failed(_))))
            .count()
    }

    /// What to report about `candidates`, the ones judged, by file and line.
    pub fn findings(&self, rules: &[Rule], candidates: &[Candidate]) -> Vec<Finding> {
        let mut findings = Vec::new();
        for (candidate, verdict) in candidates.iter().zip(&self.verdicts) {
            let Ok(verdict) = verdict else {
                continue;
            };
            let rule = rule_of(rules, candidate);
            let Some(outcome) = decide(rule, verdict.score) else {
                continue;
            };
            let (range, also) = match verdict.located.split_first() {
                Some(((range, _), rest)) => {
                    (*range, rest.iter().map(|(range, _)| *range).collect())
                }
                None => (candidate.range, Vec::new()),
            };
            findings.push(Finding {
                rule: rule.id.clone(),
                outcome,
                message: rule.message.as_ref().unwrap_or(&rule.question).clone(),
                file: candidate.file.clone(),
                range,
                also,
                score: verdict.score,
            });
        }
        findings.sort_by(|a, b| (&a.file, a.range, &a.rule).cmp(&(&b.file, b.range, &b.rule)));
        findings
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

/// Every candidate comes from one of the rules.
fn rule_of<'r>(rules: &'r [Rule], candidate: &Candidate) -> &'r Rule {
    rules
        .iter()
        .find(|rule| rule.id == candidate.rule)
        .expect("every candidate comes from a rule")
}

/// Judge `candidates`. Without a `provider` only the cache is used (`--replay`).
/// Every candidate must come from one of `rules`.
pub fn judge(
    rules: &[Rule],
    candidates: &[Candidate],
    model: &str,
    cache: &Cache,
    provider: Option<&dyn Provider>,
    max_cost_usd: f64,
    max_parallelism: usize,
) -> Result<Report> {
    let question =
        |candidate: &Candidate| candidate.instructions(&rule_of(rules, candidate).question);
    let mut asker = Asker {
        cache,
        provider,
        max_cost_usd,
        max_parallelism,
        estimated_usd: 0.0,
        report: Report::default(),
    };

    // Step 1: does each piece break its rule?
    let asks = candidates
        .iter()
        .map(|candidate| {
            let instructions = question(candidate);
            Ask::new(
                model,
                candidate.state.clone(),
                Question::Noul { instructions },
            )
        })
        .collect();
    let mut verdicts: Vec<Result<Verdict, NotJudged>> = asker
        .answer(asks)?
        .into_iter()
        .map(|got| match got? {
            Got {
                answer: Answer::Noul(score),
                model,
                cached,
            } => Ok(Verdict {
                score,
                model,
                cached,
                located: Vec::new(),
            }),
            _ => Err(NotJudged::Failed(
                "the model gave the wrong type of answer".into(),
            )),
        })
        .collect();

    // Step 2: where? Only for pieces that may break their rule.
    let flagged: Vec<(usize, Numbered)> = candidates
        .iter()
        .enumerate()
        .filter(|(index, candidate)| {
            let escalate = rule_of(rules, candidate).escalate;
            matches!(&verdicts[*index], Ok(verdict) if verdict.score >= escalate)
        })
        .filter_map(|(index, candidate)| Some((index, Numbered::new(candidate)?)))
        .collect();
    let ask_where = |(index, numbered): &(usize, Numbered), within: Option<usize>| {
        let question = numbered.where_question(&question(&candidates[*index]), within);
        Ask::new(model, numbered.state.clone(), question)
    };
    let mut locate = |index: usize, numbered: &Numbered, probabilities: &BTreeMap<String, f64>| {
        if let Ok(verdict) = &mut verdicts[index] {
            verdict.located = numbered
                .pick_lines(probabilities)
                .into_iter()
                .map(|(line, p)| (numbered.range_of(line), p))
                .collect();
        }
    };
    let asks = flagged.iter().map(|piece| ask_where(piece, None)).collect();
    let mut blocks = Vec::new();
    for (piece, got) in flagged.iter().zip(asker.answer(asks)?) {
        let Ok(Got {
            answer: Answer::Choice(probabilities),
            ..
        }) = got
        else {
            continue;
        };
        let (index, numbered) = piece;
        if numbered.lines.len() <= MAX_OPTIONS {
            locate(*index, numbered, &probabilities);
        } else if let Some(block) = numbered.pick_block(&probabilities) {
            blocks.push((piece, block));
        }
    }
    // Long pieces: a block of lines first, then the line inside it.
    let asks = blocks
        .iter()
        .map(|(piece, block)| ask_where(piece, Some(*block)))
        .collect();
    for ((piece, _), got) in blocks.iter().zip(asker.answer(asks)?) {
        if let Ok(Got {
            answer: Answer::Choice(probabilities),
            ..
        }) = got
        {
            locate(piece.0, &piece.1, &probabilities);
        }
    }

    let mut report = asker.report;
    report.verdicts = verdicts;
    Ok(report)
}

/// A piece's code with numbered lines, for asking where in it something is.
struct Numbered {
    /// The piece's state, with each line of `code` prefixed by its id.
    state: Value,
    /// Line number and text of each line that is not blank and is in the
    /// piece the finding is about: with a `match`, only the match's lines.
    lines: Vec<(usize, String)>,
}

impl Numbered {
    /// `None` for a piece of one line: there is nothing to narrow down.
    fn new(candidate: &Candidate) -> Option<Self> {
        let code = candidate.state["code"].as_str()?;
        let mut numbered = String::new();
        let mut lines = Vec::new();
        for (offset, text) in code.split('\n').enumerate() {
            let line = candidate.first_line + offset;
            numbered.push_str(&format!("L{line}| {text}\n"));
            let (first, last) = candidate.lines;
            if !text.trim().is_empty() && (first..=last).contains(&line) {
                lines.push((line, text.to_string()));
            }
        }
        if lines.len() < 2 {
            return None;
        }
        let mut state = candidate.state.clone();
        state["code"] = numbered.trim_end_matches('\n').into();
        Some(Self { state, lines })
    }

    /// Lines per block when there are too many lines for one choice.
    fn block(&self) -> usize {
        self.lines.len().div_ceil(MAX_OPTIONS).max(20)
    }

    /// Which line shows the answer to `question`; or, with too many lines,
    /// which block of lines. `within` limits the lines to the block at that index.
    fn where_question(&self, question: &str, within: Option<usize>) -> Question {
        let (instructions, options) = match within {
            None if self.lines.len() > MAX_OPTIONS => (
                format!(
                    "Which range of lines in `code` holds the main evidence for the answer to: \"{question}\""
                ),
                self.lines
                    .chunks(self.block())
                    .map(|block| format!("L{}-L{}", block[0].0, block[block.len() - 1].0))
                    .collect(),
            ),
            within => {
                let lines = match within {
                    Some(index) => self.lines.chunks(self.block()).nth(index).unwrap_or(&[]),
                    None => &self.lines[..],
                };
                (
                    format!(
                        "Which line of `code` is the main evidence for the answer to: \"{question}\""
                    ),
                    lines.iter().map(|(line, _)| format!("L{line}")).collect(),
                )
            }
        };
        Question::Choice {
            instructions,
            options,
        }
    }

    /// The index of the most likely block of lines.
    fn pick_block(&self, probabilities: &BTreeMap<String, f64>) -> Option<usize> {
        let (best, _) = probabilities.iter().max_by(|a, b| a.1.total_cmp(b.1))?;
        let Question::Choice { options, .. } = self.where_question("", None) else {
            return None;
        };
        options.iter().position(|option| option == best)
    }

    /// The most likely line, and others the model gave a fair share.
    fn pick_lines(&self, probabilities: &BTreeMap<String, f64>) -> Vec<(usize, f64)> {
        let mut ranked: Vec<(usize, f64)> = probabilities
            .iter()
            .filter_map(|(option, p)| Some((option.strip_prefix('L')?.parse().ok()?, *p)))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked
            .into_iter()
            .enumerate()
            .filter(|(rank, (_, p))| *rank == 0 || *p >= ALSO_SHOWN)
            .map(|(_, line)| line)
            .take(MAX_LINES_SHOWN)
            .collect()
    }

    /// A line from its first character that is not a space to its end.
    fn range_of(&self, line: usize) -> Range {
        let text = self
            .lines
            .iter()
            .find(|(number, _)| *number == line)
            .map_or("", |(_, text)| text.as_str());
        let indent = text.chars().take_while(|c| c.is_whitespace()).count();
        let width = text.trim_end().chars().count();
        Range {
            start: Position {
                line,
                col: indent + 1,
            },
            end: Position {
                line,
                col: width.max(indent + 1) + 1,
            },
        }
    }
}

/// One question about one state.
struct Ask {
    key: String,
    state: Value,
    question: Question,
}

impl Ask {
    fn new(model: &str, state: Value, question: Question) -> Self {
        Self {
            key: key(model, &question.cache_text(), &state),
            state,
            question,
        }
    }
}

/// An answer, from the cache or the model.
#[derive(Clone)]
struct Got {
    answer: Answer,
    model: String,
    cached: bool,
}

/// Answers questions from the cache or the model, within the cost limit,
/// and counts what the calls cost in `report`.
struct Asker<'a> {
    cache: &'a Cache,
    provider: Option<&'a dyn Provider>,
    max_cost_usd: f64,
    /// The most requests to the model at once.
    max_parallelism: usize,
    /// What the calls so far were estimated to cost, before sending.
    estimated_usd: f64,
    report: Report,
}

/// Every open question about one state. They share a single model call.
type Request = (Value, BTreeMap<String, Question>);

impl Asker<'_> {
    /// One result for each ask, in order. The same question is asked once.
    fn answer(&mut self, asks: Vec<Ask>) -> Result<Vec<Result<Got, NotJudged>>> {
        let mut got: HashMap<String, Result<Got, NotJudged>> = HashMap::new();
        let mut open: BTreeMap<String, Request> = BTreeMap::new();
        for ask in &asks {
            if got.contains_key(&ask.key) {
                continue;
            }
            if let Some(judgment) = self.cache.get(&ask.key)?
                && let Some(answer) = judgment.answer()
            {
                let model = judgment.model;
                let answer = Got {
                    answer,
                    model,
                    cached: true,
                };
                got.insert(ask.key.clone(), Ok(answer));
                continue;
            }
            got.insert(ask.key.clone(), Err(NotJudged::NotCached));
            open.entry(ask.state.to_string())
                .or_insert_with(|| (ask.state.clone(), BTreeMap::new()))
                .1
                .insert(ask.key.clone(), ask.question.clone());
        }
        if let Some(provider) = self.provider {
            for (key, result) in self.ask(provider, open)? {
                got.insert(key, result);
            }
        }
        Ok(asks.iter().map(|ask| got[&ask.key].clone()).collect())
    }

    /// Ask the model the open questions, and cache its answers.
    fn ask(
        &mut self,
        provider: &dyn Provider,
        open: BTreeMap<String, Request>,
    ) -> Result<Vec<(String, Result<Got, NotJudged>)>> {
        let mut results = Vec::new();

        // Fit each state's questions into requests the model accepts.
        let limits = provider.limits();
        let mut requests: Vec<Request> = Vec::new();
        for (text, (state, questions)) in open {
            let state_tokens = estimate_tokens(&text);
            let mut batch = BTreeMap::new();
            let mut batch_tokens = state_tokens;
            for (key, question) in questions {
                let tokens = estimate_tokens(&question.cache_text());
                if state_tokens + tokens > limits.per_question.min(limits.per_request) {
                    results.push((key, Err(NotJudged::TooLarge)));
                    continue;
                }
                if batch_tokens + tokens > limits.per_request && !batch.is_empty() {
                    requests.push((state.clone(), std::mem::take(&mut batch)));
                    batch_tokens = state_tokens;
                }
                batch_tokens += tokens;
                batch.insert(key, question);
            }
            if !batch.is_empty() {
                requests.push((state, batch));
            }
        }

        // Keep whole requests while the estimated cost stays within the limit.
        let usd_per_token = provider.usd_per_million_input_tokens() / 1e6;
        let mut kept = Vec::new();
        for (state, questions) in requests {
            // Code is roughly 3 to 4 bytes per token; 2 errs on the expensive side.
            let bytes = state.to_string().len()
                + questions
                    .values()
                    .map(|q| q.cache_text().len())
                    .sum::<usize>();
            let cost = bytes as f64 / 2.0 * usd_per_token;
            if self.estimated_usd + cost <= self.max_cost_usd {
                self.estimated_usd += cost;
                kept.push((state, questions));
            } else {
                results.extend(
                    questions
                        .into_keys()
                        .map(|key| (key, Err(NotJudged::OverBudget))),
                );
            }
        }

        for ((_, questions), answers) in
            kept.iter()
                .zip(ask_all(provider, &kept, self.max_parallelism))
        {
            let answers = match answers {
                Ok(answers) => answers,
                Err(error) => {
                    let why = format!("{error:#}");
                    self.error(&why);
                    results.extend(
                        questions
                            .keys()
                            .map(|key| (key.clone(), Err(NotJudged::Failed(why.clone())))),
                    );
                    continue;
                }
            };
            self.report.input_tokens += answers.input_tokens;
            self.report.cost_usd += answers.input_tokens as f64 * usd_per_token;
            for (key, question) in questions {
                let Some(answer) = answers.answers.get(key) else {
                    let why = "the model left a question unanswered";
                    self.error(why);
                    results.push((key.clone(), Err(NotJudged::Failed(why.into()))));
                    continue;
                };
                let judgment = Judgment::new(&answers.model, &question.cache_text(), answer);
                self.cache.put(key, &judgment)?;
                let answer = Got {
                    answer: answer.clone(),
                    model: answers.model.clone(),
                    cached: false,
                };
                results.push((key.clone(), Ok(answer)));
            }
        }
        Ok(results)
    }

    fn error(&mut self, error: &str) {
        if !self.report.errors.iter().any(|known| known == error) {
            self.report.errors.push(error.to_string());
        }
    }
}

/// Send the requests, at most `parallelism` at a time. Results are in request order.
fn ask_all(
    provider: &dyn Provider,
    requests: &[Request],
    parallelism: usize,
) -> Vec<Result<Answers>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..parallelism.max(1).min(requests.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((state, questions)) = requests.get(index) else {
                        break;
                    };
                    let answer = provider.ask(state, questions);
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
    use crate::provider::{Answers, Limits};
    use crate::rules::candidate::Position;
    use serde_json::json;

    /// Answers every yes/no question with the same probability, points at
    /// the line that says PROBLEM, and counts its calls.
    struct Fake {
        probability: f64,
        calls: AtomicUsize,
        limits: Limits,
    }

    impl Fake {
        fn new(probability: f64) -> Self {
            Self {
                probability,
                calls: AtomicUsize::new(0),
                limits: Limits {
                    per_request: 64_000,
                    per_question: 32_000,
                },
            }
        }
    }

    /// Whether the numbered lines `option` names ("L3" or "L3-L9") say PROBLEM.
    fn names_problem(code: &str, option: &str) -> bool {
        let number = |id: &str| id.trim_start_matches('L').parse::<usize>().unwrap();
        let (first, last) = match option.split_once('-') {
            Some((first, last)) => (number(first), number(last)),
            None => (number(option), number(option)),
        };
        code.lines().any(|line| {
            let (id, text) = line.split_once("| ").unwrap();
            (first..=last).contains(&number(id)) && text.contains("PROBLEM")
        })
    }

    impl Provider for Fake {
        fn ask(&self, state: &Value, questions: &BTreeMap<String, Question>) -> Result<Answers> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            anyhow::ensure!(state["code"] != "broken", "model unavailable");
            let code = state["code"].as_str().unwrap();
            let answers = questions
                .iter()
                .map(|(id, question)| {
                    let answer = match question {
                        Question::Noul { .. } => Answer::Noul(self.probability),
                        Question::Choice { options, .. } => Answer::Choice(
                            options
                                .iter()
                                .map(|option| {
                                    let p = if names_problem(code, option) {
                                        0.9
                                    } else {
                                        0.01
                                    };
                                    (option.clone(), p)
                                })
                                .collect(),
                        ),
                    };
                    (id.clone(), answer)
                })
                .collect();
            Ok(Answers {
                answers,
                model: "fake-1".into(),
                input_tokens: 1000,
            })
        }

        fn usd_per_million_input_tokens(&self) -> f64 {
            1.0
        }

        fn limits(&self) -> Limits {
            self.limits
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
            first_line: 1,
            state: json!({ "code": code }),
            focus: None,
        }
    }

    fn run(
        candidates: &[Candidate],
        cache: &Cache,
        fake: Option<&Fake>,
        max_cost_usd: f64,
    ) -> (Report, Vec<Finding>) {
        let rules = [rule("a"), rule("b")];
        let provider = fake.map(|fake| fake as &dyn Provider);
        let report = judge(
            &rules,
            candidates,
            "fake-1",
            cache,
            provider,
            max_cost_usd,
            10,
        )
        .unwrap();
        let findings = report.findings(&rules, candidates);
        (report, findings)
    }

    /// How many verdicts there are, and how many of them came from the cache.
    fn judged(report: &Report) -> (usize, usize) {
        let judged = report.verdicts.iter().flatten();
        let cached = judged.clone().filter(|verdict| verdict.cached).count();
        (judged.count(), cached)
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

        let (first, findings) = run(&candidates, &cache, Some(&fake), 1.0);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 2);
        assert_eq!((judged(&first), findings.len()), ((3, 0), 3));
        assert!((first.cost_usd - 0.002).abs() < 1e-9);
        assert_eq!(first.input_tokens, 2000);

        let (replay, findings) = run(&candidates, &cache, None, 1.0);
        assert_eq!((judged(&replay), findings.len()), ((3, 3), 3));
        assert_eq!(replay.cost_usd, 0.0);
    }

    #[test]
    fn unjudged_candidates_say_why_and_do_not_pass() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let candidates = [
            candidate("a", "broken"),
            candidate("a", "x"),
            candidate("a", "y"),
        ];

        let (replay, _) = run(&candidates, &cache, None, 1.0);
        assert!(
            replay
                .verdicts
                .iter()
                .all(|verdict| *verdict == Err(NotJudged::NotCached))
        );

        // Room for the first two requests: about 31 and 26 bytes, at half a
        // token each and $1 per million tokens.
        let (report, _) = run(&candidates, &cache, Some(&Fake::new(0.1)), 30e-6);
        let scores: Vec<Result<f64, NotJudged>> = report
            .verdicts
            .iter()
            .map(|verdict| verdict.clone().map(|verdict| verdict.score))
            .collect();
        assert_eq!(
            scores,
            [
                Err(NotJudged::Failed("model unavailable".into())),
                Ok(0.1),
                Err(NotJudged::OverBudget)
            ]
        );
        assert_eq!(report.errors, ["model unavailable"]);
        assert_eq!(report.failed(), 1);

        let (report, _) = run(&candidates[2..], &cache, Some(&Fake::new(0.1)), 0.0);
        assert_eq!(report.verdicts, [Err(NotJudged::OverBudget)]);
    }

    /// A piece of `lines` lines starting at line 10, saying PROBLEM on `problem`.
    fn long_candidate(lines: usize, problem: usize) -> Candidate {
        let code: Vec<String> = (10..10 + lines)
            .map(|line| match line == problem {
                true => "    call(); // PROBLEM".to_string(),
                false => format!("    step{line}();"),
            })
            .collect();
        let mut candidate = candidate("a", "");
        candidate.state = json!({ "code": code.join("\n") });
        candidate.lines = (10, 10 + lines - 1);
        candidate.first_line = 10;
        candidate
    }

    #[test]
    fn a_finding_points_at_the_line_the_model_chose() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.91);
        let (_, findings) = run(&[long_candidate(30, 21)], &cache, Some(&fake), 1.0);
        // One call to judge, one to locate.
        assert_eq!(fake.calls.load(Ordering::Relaxed), 2);
        assert_eq!(findings[0].range.start, Position { line: 21, col: 5 });

        // Both answers are cached.
        let (_, replay) = run(&[long_candidate(30, 21)], &cache, None, 1.0);
        assert_eq!(replay[0].range.start.line, 21);
    }

    #[test]
    fn a_match_keeps_the_finding_inside_the_match() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.91);
        // PROBLEM is on line 21, but the rule asked about lines 15 to 18.
        let mut piece = long_candidate(30, 21);
        piece.lines = (15, 18);
        piece.focus = Some("step15();".into());
        let (_, findings) = run(&[piece], &cache, Some(&fake), 1.0);
        let line = findings[0].range.start.line;
        assert!((15..=18).contains(&line), "line {line}");
    }

    #[test]
    fn matches_in_one_file_send_the_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.05);
        let pieces: Vec<Candidate> = ["first();", "second();"]
            .into_iter()
            .map(|matched| Candidate {
                focus: Some(matched.into()),
                ..candidate("a", "first();\nsecond();")
            })
            .collect();
        run(&pieces, &cache, Some(&fake), 1.0);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            pieces[1].instructions("Is `match` slow?"),
            "`match` is this part of `code`:\nsecond();\n\nIs `match` slow?"
        );
    }

    #[test]
    fn long_pieces_are_narrowed_to_a_block_then_a_line() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.91);
        let (_, findings) = run(&[long_candidate(600, 412)], &cache, Some(&fake), 1.0);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 3);
        assert_eq!(findings[0].range.start.line, 412);
    }

    #[test]
    fn low_scores_are_not_located() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.1);
        let (_, findings) = run(&[long_candidate(30, 21)], &cache, Some(&fake), 1.0);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 1);
        assert!(findings.is_empty());
    }

    #[test]
    fn pieces_too_large_for_the_model_are_not_sent() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let mut fake = Fake::new(0.91);
        fake.limits = Limits {
            per_request: 100,
            per_question: 100,
        };
        let candidates = [candidate("a", "small"), long_candidate(30, 21)];
        let (report, _) = run(&candidates, &cache, Some(&fake), 1.0);
        assert!(report.verdicts[0].is_ok());
        assert_eq!(report.verdicts[1], Err(NotJudged::TooLarge));
        assert_eq!(fake.calls.load(Ordering::Relaxed), 1);
    }
}
