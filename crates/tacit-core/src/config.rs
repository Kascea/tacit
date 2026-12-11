//! Project settings: the top of the top-level tacit.yaml.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::problem::{Checker, Fields};
use crate::yaml::Node;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Typesafe,
    Foundry,
    Laya,
}

pub(crate) const PROVIDERS: &[&str] = &["typesafe", "foundry", "laya"];

/// Settings only the top-level tacit.yaml may have. `rules` is allowed in every one.
pub(crate) const SETTINGS: &[&str] = &["provider", "model", "budget", "privacy", "cache"];

pub(crate) const MINIMAL_EXAMPLE: &str = "\
provider: typesafe
model: jev-1.13.0
rules:
  - id: swallowed-errors
    question: Does `code` catch an error and then ignore it?";

#[derive(Debug, Clone)]
pub struct Config {
    pub provider: ProviderKind,
    pub model: String,
    pub budget: Budget,
    pub privacy: Privacy,
    /// Relative to the project root.
    pub cache: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Budget {
    pub max_candidates: usize,
    pub max_cost_usd: f64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_candidates: 200,
            max_cost_usd: 0.50,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Privacy {
    /// Globs, relative to the project root, of files never sent to a model.
    pub exclude: Vec<String>,
}

impl Config {
    /// Check settings changed on the command line.
    pub fn validate(&self) -> Result<()> {
        if let Err(why) = check_model(&self.model) {
            bail!("--model: {why}");
        }
        if self.budget.max_cost_usd < 0.0 {
            bail!("--budget-usd must be zero or more");
        }
        Ok(())
    }

    /// Files that must never be sent to a model.
    pub fn excluded(&self) -> Result<GlobSet> {
        let mut set = GlobSetBuilder::new();
        for pattern in &self.privacy.exclude {
            set.add(
                Glob::new(pattern)
                    .with_context(|| format!("invalid `privacy.exclude` glob {pattern:?}"))?,
            );
        }
        Ok(set.build()?)
    }
}

fn check_model(model: &str) -> Result<(), String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("the model is empty".into());
    }
    if ["latest", "preview"].iter().any(|tag| model.ends_with(tag)) {
        return Err(format!(
            "{model:?} is a moving alias, and the model must be a pinned version such as jev-1.13.0"
        ));
    }
    Ok(())
}

/// The settings in `fields`, the entries of the top-level tacit.yaml.
pub(crate) fn parse(c: &mut Checker, fields: &Fields, file: &Node) -> Option<Config> {
    let before = c.count();
    let required = |c: &mut Checker, name: &str, example: &str| {
        let value = fields.value(name);
        if value.is_none() {
            let help = format!(
                "for example: {name}: {example}\n\nA minimal tacit.yaml:\n{MINIMAL_EXAMPLE}"
            );
            c.report_at(
                file.start,
                0,
                format!("tacit.yaml needs `{name}`"),
                Some(help),
            );
        }
        value
    };
    let provider = required(c, "provider", "typesafe").and_then(|node| {
        Some(match c.choice("provider", node, PROVIDERS)? {
            "typesafe" => ProviderKind::Typesafe,
            "foundry" => ProviderKind::Foundry,
            _ => ProviderKind::Laya,
        })
    });
    let model = required(c, "model", "jev-1.13.0").and_then(|node| {
        let model = c.string("model", node)?;
        match check_model(&model) {
            Ok(()) => Some(model),
            Err(why) => {
                c.report(node, why, None);
                None
            }
        }
    });

    let mut budget = Budget::default();
    if let Some(node) = fields.value("budget") {
        let known = ["maxCandidates", "maxCostUsd"];
        if let Some(entries) = c.fields(node, "`budget`", &known, &|_| None) {
            if let Some(node) = entries.value("maxCandidates") {
                budget.max_candidates = c.whole_number("maxCandidates", node).unwrap_or(0);
            }
            if let Some(node) = entries.value("maxCostUsd") {
                let cost = c.number("maxCostUsd", node, 0.0, f64::INFINITY);
                budget.max_cost_usd = cost.unwrap_or(0.0);
            }
        }
    }

    let mut privacy = Privacy::default();
    if let Some(node) = fields.value("privacy") {
        let known = ["exclude", "redactStringLiterals"];
        if let Some(entries) = c.fields(node, "`privacy`", &known, &|_| None) {
            if let Some(node) = entries.value("exclude") {
                for (glob, node) in c
                    .strings("exclude", node, "['**/secrets/**']")
                    .unwrap_or_default()
                {
                    match Glob::new(&glob) {
                        Ok(_) => privacy.exclude.push(glob),
                        Err(error) => {
                            c.report(
                                node,
                                format!("`{glob}` is not a valid glob: {}", error.kind()),
                                None,
                            );
                        }
                    }
                }
            }
            // Refuse rather than send code the user asked us to redact.
            if let Some(node) = entries.value("redactStringLiterals")
                && c.boolean("redactStringLiterals", node) == Some(true)
            {
                let help = "use `privacy.exclude` to keep files from being sent";
                c.report(
                    node,
                    "`redactStringLiterals` is not implemented yet",
                    Some(help.into()),
                );
            }
        }
    }

    let cache = match fields.value("cache") {
        Some(node) => c.string("cache", node).map(PathBuf::from),
        None => Some(".tacit/judgments".into()),
    };

    if c.count() > before {
        return None;
    }
    Some(Config {
        provider: provider?,
        model: model?,
        budget,
        privacy,
        cache: cache?,
    })
}
