use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Typesafe,
    Foundry,
    Laya,
}

// Unknown fields are errors everywhere: a misspelled `privacy` or `enabled`
// key must not be silently ignored.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub provider: ProviderKind,
    pub model: String,
    #[serde(default = "default_rules")]
    pub rules: PathBuf,
    #[serde(default)]
    pub budget: Budget,
    #[serde(default)]
    pub overrides: BTreeMap<String, Override>,
    #[serde(default)]
    pub privacy: Privacy,
    #[serde(default = "default_cache")]
    pub cache: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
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

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    pub enabled: Option<bool>,
    pub report: Option<f64>,
    pub escalate: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Privacy {
    pub exclude: Vec<String>,
    pub redact_string_literals: bool,
}

fn default_rules() -> PathBuf {
    "tacit/rules".into()
}

fn default_cache() -> PathBuf {
    ".tacit/judgments".into()
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config {}", path.display()))?;
        let is_yaml = path
            .extension()
            .is_some_and(|ext| ext == "yaml" || ext == "yml");
        let config: Self = if is_yaml {
            ast_grep_config::from_str(&text).map_err(anyhow::Error::from)
        } else {
            // JSON5 so that comments are allowed in tacit.json.
            json5::from_str(&text).map_err(anyhow::Error::from)
        }
        .with_context(|| format!("invalid config {}", path.display()))?;
        config
            .validate()
            .with_context(|| format!("invalid config {}", path.display()))?;
        Ok(config)
    }

    /// Also call this after applying command-line overrides.
    pub fn validate(&self) -> Result<()> {
        let model = self.model.trim();
        ensure!(!model.is_empty(), "`model` is empty");
        ensure!(
            !["latest", "preview"].iter().any(|tag| model.ends_with(tag)),
            "`model` must be a pinned version, but {model:?} is a moving alias"
        );
        ensure!(
            self.budget.max_cost_usd >= 0.0,
            "the cost budget must be zero or more"
        );
        // Refuse rather than send code the user asked us to redact.
        ensure!(
            !self.privacy.redact_string_literals,
            "`privacy.redactStringLiterals` is not implemented yet; \
             set it to false, or use `privacy.exclude` to keep files from being sent"
        );
        self.excluded().map(|_| ())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config> {
        let config: Config = json5::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    #[test]
    fn accepts_comments_and_fills_defaults() {
        let config = parse(
            r#"{ "provider": "typesafe", // hosted
                 "model": "jev-1.13.0" }"#,
        )
        .unwrap();
        assert_eq!(config.budget.max_candidates, 200);
        assert_eq!(config.rules, Path::new("tacit/rules"));
    }

    #[test]
    fn rejects_moving_model_aliases() {
        assert!(parse(r#"{"provider": "typesafe", "model": "jev-latest"}"#).is_err());
    }

    #[test]
    fn rejects_unknown_and_unimplemented_privacy_settings() {
        for privacy in [r#"{"exlude": []}"#, r#"{"redactStringLiterals": true}"#] {
            let text = format!(
                r#"{{"provider": "typesafe", "model": "jev-1.13.0", "privacy": {privacy}}}"#
            );
            assert!(parse(&text).is_err(), "{privacy}");
        }
    }
}
