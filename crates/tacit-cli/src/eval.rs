//! `tacit eval`: does the model agree with each rule's labeled examples?

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, ensure};
use tacit_core::cache::Cache;
use tacit_core::config::Config;
use tacit_core::finder::find_candidates;
use tacit_core::rule::{Example, Expect, Rule};
use tacit_core::run::judge;

/// Exit codes: 0 = every label holds, 1 = the model disagrees with a label,
/// 2 = some label could not be checked.
pub fn run(
    root: &Path,
    config: &Config,
    mut rules: Vec<Rule>,
    only: &[String],
    replay: bool,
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
            candidates.extend(
                found
                    .candidates
                    .into_iter()
                    .filter(|found| example.within.is_none() || found.name == example.within),
            );
            labels.push((rule, example, start..candidates.len()));
        }
    }
    ensure!(!labels.is_empty(), "no rule has examples");

    let provider = if replay {
        None
    } else {
        Some(tacit_providers::from_env(config.provider, &config.model)?)
    };
    let report = judge(
        &rules,
        &candidates,
        &config.model,
        &Cache::new(root.join(&config.cache)),
        provider.as_deref(),
        &config.budget,
    )?;
    for error in &report.errors {
        eprintln!("tacit: {error}");
    }

    let (mut wrong, mut unchecked) = (0, 0);
    for (rule, example, range) in &labels {
        let verdict = check(rule, example, &report.scores[range.clone()]);
        let mark = match verdict {
            Verdict::Holds(_) => "ok   ",
            Verdict::Wrong(_) => {
                wrong += 1;
                "WRONG"
            }
            Verdict::Unchecked(_) => {
                unchecked += 1;
                "?    "
            }
        };
        let (Verdict::Holds(detail) | Verdict::Wrong(detail) | Verdict::Unchecked(detail)) =
            verdict;
        println!("{mark} {}: {}: {detail}", rule.id, describe(example));
    }
    println!(
        "\n{} of {} labels hold, {wrong} wrong, {unchecked} not checked · {} · ~${:.4}",
        labels.len() - wrong - unchecked,
        labels.len(),
        config.model,
        report.cost_usd,
    );
    Ok(match (wrong, unchecked) {
        (0, 0) => ExitCode::SUCCESS,
        (_, 0) => ExitCode::from(1),
        _ => ExitCode::from(2),
    })
}

enum Verdict {
    Holds(String),
    Wrong(String),
    Unchecked(String),
}

/// An example may hold several places the rule asks about: `report` needs at
/// least one of them reported, `pass` needs none.
fn check(rule: &Rule, example: &Example, scores: &[Option<f64>]) -> Verdict {
    if scores.is_empty() {
        return Verdict::Unchecked("the rule found nothing to ask about here".into());
    }
    let Some(scores) = scores.iter().copied().collect::<Option<Vec<f64>>>() else {
        return Verdict::Unchecked("no answer from the model".into());
    };
    let highest = scores.into_iter().fold(0.0, f64::max);
    let reported = highest >= rule.report;
    let label = match example.expect {
        Expect::Report => "should be reported",
        Expect::Pass => "should pass",
    };
    let detail = format!(
        "{label}, scored {highest:.2} (reports at {:.2})",
        rule.report
    );
    if reported == (example.expect == Expect::Report) {
        Verdict::Holds(detail)
    } else {
        Verdict::Wrong(detail)
    }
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
