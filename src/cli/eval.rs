//! `tacit eval`: does the model agree with each rule's labeled examples?

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, ensure};
use ast_grep_core::Language;
use ast_grep_language::SupportLang;
use tacit::config::Config;
use tacit::judge::cache::Cache;
use tacit::judge::{NotJudged, Verdict, judge};
use tacit::provider::Provider;
use tacit::provider::systemone::SystemOne;
use tacit::rules::candidate::Candidate;
use tacit::rules::finder::{find_candidates, lines_of};
use tacit::rules::{Example, Expect, Rule};

/// Exit codes: 0 = every label holds, 1 = the model disagrees with a label,
/// 2 = some label could not be checked.
pub fn run(
    root: &Path,
    config: &Config,
    mut rules: Vec<Rule>,
    only: &[String],
    replay: bool,
    cache: &Cache,
    other_projects: &[PathBuf],
) -> Result<ExitCode> {
    for id in only {
        ensure!(
            rules.iter().any(|rule| rule.id == *id),
            "there is no rule {id:?}"
        );
    }
    rules.retain(|rule| only.is_empty() || only.contains(&rule.id));

    let excluded = config.excluded()?;
    let mut candidates = Vec::new();
    let mut labels = Vec::new();
    for rule in &rules {
        for example in &rule.examples {
            let paths = [root.join(&example.file)];
            let one = std::slice::from_ref(rule);
            let found = find_candidates(root, &paths, one, &excluded, other_projects)?;
            let start = candidates.len();
            candidates.extend(found.candidates);
            let span = example
                .within
                .as_ref()
                .map(|name| lines_of_name(&paths[0], name));
            labels.push((rule, example, start..candidates.len(), span));
        }
    }
    ensure!(!labels.is_empty(), "no rule has examples");

    let provider = if replay {
        None
    } else {
        Some(SystemOne::from_env(config)?)
    };
    let report = judge(
        &rules,
        &candidates,
        &config.model_id(),
        cache,
        provider.as_ref().map(|provider| provider as &dyn Provider),
        config.max_cost_usd,
        config.max_parallelism,
    )?;
    for error in &report.errors {
        eprintln!("tacit: {error}");
    }

    let (mut wrong, mut unchecked) = (0, 0);
    for (rule, example, range, span) in &labels {
        let verdict = match span {
            Some(Err(why)) => Label::Unchecked(why.clone()),
            _ => check(
                rule,
                example,
                &candidates[range.clone()],
                &report.verdicts[range.clone()],
                span.as_ref().and_then(|span| span.as_ref().ok()).copied(),
            ),
        };
        let mark = match verdict {
            Label::Holds(_) => "ok   ",
            Label::Wrong(_) => {
                wrong += 1;
                "WRONG"
            }
            Label::Unchecked(_) => {
                unchecked += 1;
                "?    "
            }
        };
        let (Label::Holds(detail) | Label::Wrong(detail) | Label::Unchecked(detail)) = verdict;
        println!("{mark} {}: {}: {detail}", rule.id, describe(example));
    }
    println!(
        "\n{} of {} labels hold, {wrong} wrong, {unchecked} not checked · {} · {}",
        labels.len() - wrong - unchecked,
        labels.len(),
        config.model_id(),
        super::output::cost(&report),
    );
    Ok(match (wrong, unchecked) {
        (0, 0) => ExitCode::SUCCESS,
        (_, 0) => ExitCode::from(1),
        _ => ExitCode::from(2),
    })
}

enum Label {
    Holds(String),
    Wrong(String),
    Unchecked(String),
}

/// An example may hold several places the rule asks about: `report` needs at
/// least one of them reported, `pass` needs none. With `in`, only findings
/// whose line falls inside that declaration count.
fn check(
    rule: &Rule,
    example: &Example,
    candidates: &[Candidate],
    verdicts: &[Result<Verdict, NotJudged>],
    span: Option<(usize, usize)>,
) -> Label {
    if candidates.is_empty() {
        return Label::Unchecked("the rule found nothing to ask about here".into());
    }
    let Ok(verdicts) = verdicts
        .iter()
        .cloned()
        .collect::<Result<Vec<Verdict>, _>>()
    else {
        return Label::Unchecked("no answer from the model".into());
    };
    let scores: Vec<f64> = verdicts.iter().map(|verdict| verdict.score).collect();
    // The lines the model pointed at, when it was asked.
    let located = |index: usize| -> Vec<usize> {
        let located = &verdicts[index].located;
        located.iter().map(|(range, _)| range.start.line).collect()
    };
    // Where each candidate points: the line the model chose, or all of it.
    let lines = |index: usize| -> Vec<usize> {
        match located(index) {
            lines if !lines.is_empty() => lines,
            _ => (candidates[index].lines.0..=candidates[index].lines.1).collect(),
        }
    };
    let inside = |index: usize| match span {
        Some((first, last)) => lines(index)
            .iter()
            .any(|line| (first..=last).contains(line)),
        None => true,
    };
    let highest = (0..scores.len())
        .filter(|index| inside(*index))
        .map(|index| scores[index])
        .fold(0.0, f64::max);
    let reported = highest >= rule.report;
    let label = match example.expect {
        Expect::Report => "should be reported",
        Expect::Pass => "should pass",
    };
    let mut detail = format!(
        "{label}, scored {highest:.2} (reports at {:.2})",
        rule.report
    );
    // Say where the model pointed, which matters most when it was elsewhere.
    let pointed: Vec<usize> = (0..scores.len())
        .filter(|index| scores[*index] >= rule.report)
        .filter_map(|index| located(index).first().copied())
        .collect();
    if let Some(line) = pointed.first() {
        let place = match (&example.within, reported) {
            (Some(name), false) => format!(", found at line {line}, outside {name}"),
            _ => format!(", at line {line}"),
        };
        detail.push_str(&place);
    }
    if reported == (example.expect == Expect::Report) {
        Label::Holds(detail)
    } else {
        Label::Wrong(detail)
    }
}

/// The lines of the declaration `name` in `path`, or why they cannot be found.
fn lines_of_name(path: &Path, name: &str) -> Result<(usize, usize), String> {
    let source = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let language = SupportLang::from_path(path)
        .ok_or_else(|| format!("Tacit cannot parse {} to find {name}", path.display()))?;
    lines_of(&source, language, name).ok_or_else(|| format!("there is no {name} in this file"))
}

fn describe(example: &Example) -> String {
    let file = example
        .file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    match &example.within {
        Some(name) => format!("{file} {name}"),
        None => file.into_owned(),
    }
}
