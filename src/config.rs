//! Settings from the top-level tacit.yaml.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::Deserialize;

pub const DEFAULT_MAX_COST_USD: f64 = 0.50;

#[derive(Debug, Clone)]
pub struct Config {
    /// Always a pinned version, such as jev-1.13.0.
    pub model: String,
    /// Stop before a run would cost more.
    pub max_cost_usd: f64,
    /// Allow requests of up to 262,000 tokens.
    pub long_context: bool,
    pub privacy: Privacy,
    /// Where judgments are cached, relative to the project root.
    pub cache: PathBuf,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Privacy {
    /// Globs of files that are never sent to a model.
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        let model = self.model.trim();
        if model.is_empty() {
            bail!("`model` is empty");
        }
        if ["latest", "preview"].iter().any(|tag| model.ends_with(tag)) {
            bail!("the model {model:?} is a moving alias; use a pinned version such as jev-1.13.0");
        }
        if self.max_cost_usd.is_nan() || self.max_cost_usd < 0.0 {
            bail!("`maxCostUsd` must be zero or more");
        }
        self.excluded()?;
        Ok(())
    }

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
