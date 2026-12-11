//! Judge candidates and turn probabilities into findings.
//!
//! Two steps. First, one yes/no question per rule about each piece of code,
//! batched so each piece is sent once. Then, only where a rule scored at least
//! `escalate`, ask which line shows it: the lines are numbered, and a Choice
//! question picks among them (TypeSafe's line-by-line search).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use serde_json::Value;

use crate::cache::{Cache, Judgment, key};
use crate::candidate::{Candidate, Position, Range};
use crate::provider::{Answer, Answers, Provider, Question, estimate_tokens};
use crate::rule::{Rule, Severity};

const CONCURRENT_REQUESTS: usize = 8;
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
    /// The model's probability for `range`, when it was asked where.
    pub located: Option<f64>,
    pub score: f64,
    pub report: f64,
    pub escalate: f64,
    pub model: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// Candidates with a verdict, cached or new.
    pub judged: usize,
    pub cached: usize,
    /// Left out to stay within `maxCostUsd`.
    pub over_budget: usize,
    /// Too large for one request to the model.
    pub too_large: usize,
    pub too_large_files: Vec<String>,
    /// Not in the cache during `--replay`.
    pub not_cached: usize,
    /// Candidates without a verdict because a model call failed.
    pub failed: usize,
    /// The distinct reasons for failed calls, including ones asking where.
    pub errors: Vec<String>,
    /// Billed input tokens of this run; cached answers cost nothing.
    pub input_tokens: u64,
    pub cost_usd: f64,
    /// The score of each candidate, in the order given; `None` if not judged.
    pub scores: Vec<Option<f64>>,
    /// For each candidate, the lines the model pointed at, if it was asked.
    pub located: Vec<Option<Vec<usize>>>,
}

impl Report {
    pub fn count(&self, outcome: Outcome) -> usize {
        self.findings
            .iter()
            .filter(|f| f.outcome == outcome)
            .count()
    }

    fn error(&mut self, error: &str) {
        if !self.errors.iter().any(|known| known == error) {
            self.errors.push(error.to_string());
        }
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

/// Judge `candidates`. Without a `provider` only the cache is used (`--replay`).
/// Every candidate must come from one of `rules`.
pub fn judge(
    rules: &[Rule],
    candidates: &[Candidate],
    model: &str,
    cache: &Cache,
    provider: Option<&dyn Provider>,
    max_cost_usd: f64,
) -> Result<Report> {
    let rules: HashMap<&str, &Rule> = rules.iter().map(|rule| (rule.id.as_str(), rule)).collect();
    let rule_of = |candidate: &Candidate| rules[candidate.rule.as_str()];
    let mut asker = Asker {
        cache,
        provider,
        max_cost_usd,
        estimated_usd: 0.0,
    };
    let mut report = Report::default();

    // Step 1: does each piece break its rule?
    let asks: Vec<Ask> = candidates
        .iter()
        .map(|candidate| {
            let question = Question::Noul {
                instructions: rule_of(candidate).question.clone(),
            };
            Ask::new(model, candidate.state.clone(), question)
        })
        .collect();
    let keys: Vec<String> = asks.iter().map(|ask| ask.key.clone()).collect();
    let answered = asker.answer(asks, &mut report)?;
    let mut models = Vec::new();
    for (candidate, key) in candidates.iter().zip(&keys) {
        models.push(
            answered
                .models
                .get(key)
                .cloned()
                .unwrap_or_else(|| model.to_string()),
        );
        let score = match answered.answers.get(key) {
            Some(Answer::Noul(probability)) => Some(*probability),
            _ => None,
        };
        report.scores.push(score);
        if score.is_some() {
            report.judged += 1;
            report.cached += usize::from(answered.cached.contains(key));
        } else if let Some(error) = answered.failed.get(key) {
            report.failed += 1;
            report.error(error);
        } else if answered.too_large.contains(key) {
            report.too_large += 1;
            if !report.too_large_files.contains(&candidate.file) {
                report.too_large_files.push(candidate.file.clone());
            }
        } else if answered.over_budget.contains(key) {
            report.over_budget += 1;
        } else {
            report.not_cached += 1;
        }
    }

    // Step 2: where? Only for pieces that may break their rule.
    let flagged: BTreeMap<usize, Numbered> = candidates
        .iter()
        .enumerate()
        .filter(|(index, candidate)| {
            report.scores[*index].is_some_and(|score| score >= rule_of(candidate).escalate)
        })
        .filter_map(|(index, candidate)| Some((index, Numbered::new(candidate)?)))
        .collect();
    let mut lines_found: HashMap<usize, Vec<(usize, f64)>> = HashMap::new();
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let ask_where = |index: usize, within: Option<usize>| {
        let numbered = &flagged[&index];
        let question = rule_of(&candidates[index]).question.as_str();
        Ask::new(
            model,
            numbered.state.clone(),
            numbered.where_question(question, within),
        )
    };
    let asks: Vec<Ask> = flagged
        .keys()
        .map(|index| ask_where(*index, None))
        .collect();
    let keys: Vec<String> = asks.iter().map(|ask| ask.key.clone()).collect();
    let answered = asker.answer(asks, &mut report)?;
    for ((index, numbered), key) in flagged.iter().zip(&keys) {
        let Some(Answer::Choice(probabilities)) = answered.answers.get(key) else {
            continue;
        };
        if numbered.lines.len() <= MAX_OPTIONS {
            lines_found.insert(*index, numbered.pick_lines(probabilities));
        } else if let Some(block) = numbered.pick_block(probabilities) {
            blocks.push((*index, block));
        }
    }
    // Long pieces: a block of lines first, then the line inside it.
    if !blocks.is_empty() {
        let asks: Vec<Ask> = blocks
            .iter()
            .map(|(index, block)| ask_where(*index, Some(*block)))
            .collect();
        let keys: Vec<String> = asks.iter().map(|ask| ask.key.clone()).collect();
        let answered = asker.answer(asks, &mut report)?;
        for ((index, _), key) in blocks.iter().zip(&keys) {
            if let Some(Answer::Choice(probabilities)) = answered.answers.get(key) {
                lines_found.insert(*index, flagged[index].pick_lines(probabilities));
            }
        }
    }

    report.located = vec![None; candidates.len()];
    for (index, candidate) in candidates.iter().enumerate() {
        let rule = rule_of(candidate);
        let Some(score) = report.scores[index] else {
            continue;
        };
        let Some(outcome) = decide(rule, score) else {
            continue;
        };
        let numbered = flagged.get(&index);
        let lines = lines_found.get(&index).filter(|lines| !lines.is_empty());
        let (range, also, located) = match (lines, numbered) {
            (Some(lines), Some(numbered)) => {
                report.located[index] = Some(lines.iter().map(|(line, _)| *line).collect());
                let ranges: Vec<Range> = lines
                    .iter()
                    .map(|(line, _)| numbered.range_of(*line))
                    .collect();
                (ranges[0], ranges[1..].to_vec(), Some(lines[0].1))
            }
            _ => (candidate.range, Vec::new(), None),
        };
        report.findings.push(Finding {
            rule: rule.id.clone(),
            outcome,
            message: rule.message.as_ref().unwrap_or(&rule.question).clone(),
            file: candidate.file.clone(),
            range,
            also,
            located,
            score,
            report: rule.report,
            escalate: rule.escalate,
            model: models[index].clone(),
        });
    }
    report
        .findings
        .sort_by(|a, b| (&a.file, a.range, &a.rule).cmp(&(&b.file, b.range, &b.rule)));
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

#[derive(Default)]
struct Answered {
    answers: HashMap<String, Answer>,
    /// The model that gave each answer.
    models: HashMap<String, String>,
    cached: HashSet<String>,
    failed: HashMap<String, String>,
    over_budget: HashSet<String>,
    too_large: HashSet<String>,
}

/// Answers questions from the cache or the model, within the cost limit.
struct Asker<'a> {
    cache: &'a Cache,
    provider: Option<&'a dyn Provider>,
    max_cost_usd: f64,
    /// What the calls so far were estimated to cost, before sending.
    estimated_usd: f64,
}

/// Every open question about one state. They share a single model call.
type Request = (Value, BTreeMap<String, Question>);

impl Asker<'_> {
    fn answer(&mut self, asks: Vec<Ask>, report: &mut Report) -> Result<Answered> {
        let mut answered = Answered::default();
        let mut open: BTreeMap<String, Request> = BTreeMap::new();
        for ask in asks {
            if answered.answers.contains_key(&ask.key) {
                continue;
            }
            if let Some(judgment) = self.cache.get(&ask.key)?
                && let Some(answer) = judgment.answer()
            {
                answered.cached.insert(ask.key.clone());
                answered.models.insert(ask.key.clone(), judgment.model);
                answered.answers.insert(ask.key, answer);
                continue;
            }
            open.entry(ask.state.to_string())
                .or_insert_with(|| (ask.state, BTreeMap::new()))
                .1
                .insert(ask.key, ask.question);
        }
        let Some(provider) = self.provider else {
            return Ok(answered);
        };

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
                    answered.too_large.insert(key);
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
                answered.over_budget.extend(questions.into_keys());
            }
        }

        for ((_, questions), result) in kept.iter().zip(ask_all(provider, &kept)) {
            match result {
                Ok(answers) => {
                    report.input_tokens += answers.input_tokens;
                    report.cost_usd += answers.input_tokens as f64 * usd_per_token;
                    for (key, question) in questions {
                        let Some(answer) = answers.answers.get(key) else {
                            let why = "the model left a question unanswered".to_string();
                            answered.failed.insert(key.clone(), why);
                            continue;
                        };
                        let judgment =
                            Judgment::new(&answers.model, &question.cache_text(), answer);
                        self.cache.put(key, &judgment)?;
                        answered.models.insert(key.clone(), answers.model.clone());
                        answered.answers.insert(key.clone(), answer.clone());
                    }
                }
                Err(error) => {
                    let why = format!("{error:#}");
                    report.error(&why);
                    for key in questions.keys() {
                        answered.failed.insert(key.clone(), why.clone());
                    }
                }
            }
        }
        Ok(answered)
    }
}

/// Send the requests a few at a time. Results are in request order.
fn ask_all(provider: &dyn Provider, requests: &[Request]) -> Vec<Result<Answers>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..CONCURRENT_REQUESTS.min(requests.len()) {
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
    use crate::candidate::Position;
    use crate::provider::{Answers, Limits};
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
        }
    }

    fn run(
        candidates: &[Candidate],
        cache: &Cache,
        fake: Option<&Fake>,
        max_cost_usd: f64,
    ) -> Report {
        let rules = [rule("a"), rule("b")];
        let provider = fake.map(|fake| fake as &dyn Provider);
        judge(&rules, candidates, "fake-1", cache, provider, max_cost_usd).unwrap()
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

        let first = run(&candidates, &cache, Some(&fake), 1.0);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            (first.judged, first.cached, first.findings.len()),
            (3, 0, 3)
        );
        assert!((first.cost_usd - 0.002).abs() < 1e-9);
        assert_eq!(first.input_tokens, 2000);

        let replay = run(&candidates, &cache, None, 1.0);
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

        let replay = run(&candidates, &cache, None, 1.0);
        assert_eq!((replay.judged, replay.not_cached), (0, 3));

        // Room for the first two requests: about 31 and 26 bytes, at half a
        // token each and $1 per million tokens.
        let report = run(&candidates, &cache, Some(&Fake::new(0.1)), 30e-6);
        assert_eq!(
            (report.judged, report.failed, report.over_budget),
            (1, 1, 1)
        );
        assert_eq!(report.errors, ["model unavailable"]);
        assert_eq!(report.scores, [None, Some(0.1), None]);

        let report = run(&candidates[2..], &cache, Some(&Fake::new(0.1)), 0.0);
        assert_eq!(report.over_budget, 1);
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
        let report = run(&[long_candidate(30, 21)], &cache, Some(&fake), 1.0);
        // One call to judge, one to locate.
        assert_eq!(fake.calls.load(Ordering::Relaxed), 2);
        let finding = &report.findings[0];
        assert_eq!(finding.range.start, Position { line: 21, col: 5 });
        assert_eq!(finding.located, Some(0.9));
        assert_eq!(report.located, [Some(vec![21])]);

        // Both answers are cached.
        let replay = run(&[long_candidate(30, 21)], &cache, None, 1.0);
        assert_eq!(replay.findings[0].range.start.line, 21);
    }

    #[test]
    fn a_match_keeps_the_finding_inside_the_match() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.91);
        // PROBLEM is on line 21, but the rule asked about lines 15 to 18.
        let mut piece = long_candidate(30, 21);
        piece.lines = (15, 18);
        piece.state["match"] = "step15();".into();
        let report = run(&[piece], &cache, Some(&fake), 1.0);
        let line = report.findings[0].range.start.line;
        assert!((15..=18).contains(&line), "line {line}");
    }

    #[test]
    fn long_pieces_are_narrowed_to_a_block_then_a_line() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.91);
        let report = run(&[long_candidate(600, 412)], &cache, Some(&fake), 1.0);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 3);
        assert_eq!(report.findings[0].range.start.line, 412);
    }

    #[test]
    fn low_scores_are_not_located() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        let fake = Fake::new(0.1);
        let report = run(&[long_candidate(30, 21)], &cache, Some(&fake), 1.0);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 1);
        assert!(report.findings.is_empty());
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
        let report = run(&candidates, &cache, Some(&fake), 1.0);
        assert_eq!((report.judged, report.too_large, report.failed), (1, 1, 0));
        assert_eq!(report.too_large_files, [".ts"]);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 1);
    }
}
