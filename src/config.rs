//! Settings from the top-level tacit.yaml.

pub mod project;

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::Deserialize;

pub const DEFAULT_MAX_COST_USD: f64 = 0.50;
pub const DEFAULT_MAX_PARALLELISM: usize = 10;

/// Who serves the model. Each speaks the System One API, at its own address
/// and with its own credentials, which come from the environment only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    /// TypeSafe's Jev: https://docs.typesafe.ai/go/models.md
    Typesafe,
    /// Cloudflare's Clef models on Workers AI:
    /// https://developers.cloudflare.com/workers-ai/concepts/decision-models/
    Cloudflare,
    /// Microsoft-Decision on Azure AI Foundry: https://learn.microsoft.com/azure/foundry/foundry-models/how-to/use-foundry-models-microsoft-decision
    Foundry,
}

impl Service {
    pub const ALL: [Service; 3] = [Service::Typesafe, Service::Cloudflare, Service::Foundry];

    pub fn name(self) -> &'static str {
        match self {
            Service::Typesafe => "typesafe",
            Service::Cloudflare => "cloudflare",
            Service::Foundry => "foundry",
        }
    }

    /// A model to start with, as `tacit init` writes it.
    pub fn starter_model(self) -> &'static str {
        match self {
            Service::Typesafe => "jev-1.13.0",
            Service::Cloudflare => "clef-2",
            Service::Foundry => "Microsoft-Decision-1.1",
        }
    }

    /// What `model` means for this provider, for the starter tacit.yaml.
    pub fn model_hint(self) -> &'static str {
        match self {
            Service::Typesafe => "always pinned, never \"latest\"",
            Service::Cloudflare => "clef, clef-2, clef-flash or clef-omni",
            Service::Foundry => "the name of your Microsoft-Decision deployment",
        }
    }

    /// The environment variables the provider needs, in the order to set them.
    pub fn env_vars(self) -> &'static [&'static str] {
        match self {
            Service::Typesafe => &["TYPESAFE_API_KEY"],
            Service::Cloudflare => &["CLOUDFLARE_API_TOKEN", "CLOUDFLARE_ACCOUNT_ID"],
            Service::Foundry => &["AZURE_FOUNDRY_ENDPOINT", "AZURE_FOUNDRY_API_KEY"],
        }
    }

    /// Check `model` for this provider.
    fn check_model(self, model: &str) -> Result<()> {
        match self {
            Service::Typesafe => {
                if ["latest", "preview"].iter().any(|tag| model.ends_with(tag)) {
                    bail!(
                        "the model {model:?} is a moving alias; use a pinned version such as jev-1.13.0"
                    );
                }
            }
            Service::Cloudflare => {
                if !CLEF_MODELS.iter().any(|clef| clef.name == model) {
                    let names: Vec<&str> = CLEF_MODELS.iter().map(|clef| clef.name).collect();
                    bail!(
                        "cloudflare has no decision model {model:?}; use one of {}",
                        names.join(", ")
                    );
                }
            }
            // Any deployment name: Foundry checks it.
            Service::Foundry => {}
        }
        Ok(())
    }
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Service {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> Result<Self> {
        Service::ALL
            .into_iter()
            .find(|service| service.name() == name)
            .with_context(|| format!("unknown provider {name:?}; use {}", Service::choices()))
    }
}

impl Service {
    /// "typesafe, cloudflare or foundry", for messages.
    pub fn choices() -> String {
        let names: Vec<&str> = Service::ALL.iter().map(|service| service.name()).collect();
        let (last, rest) = names.split_last().unwrap();
        format!("{} or {last}", rest.join(", "))
    }
}

/// One of Cloudflare's decision models, with its price and context window.
pub struct Clef {
    pub name: &'static str,
    pub usd_per_million_input_tokens: f64,
    pub context_tokens: usize,
}

/// https://developers.cloudflare.com/ai/models/ (each model's page).
/// Output tokens are free.
pub const CLEF_MODELS: [Clef; 4] = [
    Clef {
        name: "clef",
        usd_per_million_input_tokens: 0.24,
        context_tokens: 65_536,
    },
    Clef {
        name: "clef-2",
        usd_per_million_input_tokens: 0.24,
        context_tokens: 65_536,
    },
    Clef {
        name: "clef-flash",
        usd_per_million_input_tokens: 0.038,
        context_tokens: 24_576,
    },
    Clef {
        name: "clef-omni",
        usd_per_million_input_tokens: 0.15,
        context_tokens: 64_000,
    },
];

#[derive(Debug, Clone)]
pub struct Config {
    pub provider: Service,
    /// For TypeSafe always a pinned version, such as jev-1.13.0.
    pub model: String,
    /// Stop before a run would cost more.
    pub max_cost_usd: f64,
    /// The most requests to the model at once.
    pub max_parallelism: usize,
    /// Allow requests of up to 262,000 tokens. TypeSafe only.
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
        self.provider.check_model(model)?;
        if self.long_context && self.provider != Service::Typesafe {
            bail!(
                "`longContext` is only for provider typesafe; {} has a fixed context window",
                self.provider
            );
        }
        if self.max_cost_usd.is_nan() || self.max_cost_usd < 0.0 {
            bail!("`maxCostUsd` must be zero or more");
        }
        if self.max_parallelism == 0 {
            bail!("`maxParallelism` must be 1 or more");
        }
        self.excluded()?;
        Ok(())
    }

    /// The model, as cached judgments and the report name it. TypeSafe's
    /// models keep their bare name, so judgments cached before there were
    /// other providers stay valid.
    pub fn model_id(&self) -> String {
        match self.provider {
            Service::Typesafe => self.model.clone(),
            other => format!("{other}/{}", self.model),
        }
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
