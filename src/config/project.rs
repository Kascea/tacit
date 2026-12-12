//! Finding and loading a project's tacit.yaml files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use ignore::WalkBuilder;
use serde::Deserialize;

use crate::config::{Config, DEFAULT_MAX_COST_USD, DEFAULT_MAX_PARALLELISM, Privacy, Service};
use crate::rules::{Rule, RuleSpec};

pub const FILE_NAME: &str = "tacit.yaml";

const MINIMAL_EXAMPLE: &str = "\
provider: typesafe  # or cloudflare, or foundry
model: jev-1.13.0
rules:
  - id: swallowed-errors
    question: Does `code` catch an error and then ignore it?";

pub struct Project {
    pub root: PathBuf,
    pub config: Config,
    pub rules: Vec<Rule>,
    /// Folders below the root with their own top-level tacit.yaml.
    pub other_projects: Vec<PathBuf>,
}

/// What a tacit.yaml can hold. Settings, marked by `model`, are only in the
/// top-level one; those in subfolders only have rules for their folder.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct File {
    provider: Option<Service>,
    model: Option<String>,
    max_cost_usd: Option<f64>,
    max_parallelism: Option<usize>,
    long_context: Option<bool>,
    privacy: Option<Privacy>,
    cache: Option<PathBuf>,
    #[serde(default)]
    rules: Vec<RuleSpec>,
}

impl Project {
    /// Load the nearest tacit.yaml with settings, in `dir` or a folder above it.
    pub fn find(dir: &Path) -> Result<Self> {
        let dir = dir.canonicalize()?;
        let mut rules_only = None;
        for folder in dir.ancestors() {
            let path = folder.join(FILE_NAME);
            if !path.is_file() {
                continue;
            }
            match read(&path, &path.display().to_string()) {
                Ok(file) if file.model.is_none() => {
                    rules_only.get_or_insert(path);
                }
                // Load it to report what is wrong with it.
                _ => return Self::load(&path),
            }
        }
        match rules_only {
            Some(nearest) => bail!(
                "{} has no `model`, and there is no tacit.yaml with one above it. The top-level \
                 tacit.yaml needs `model`; ones in subfolders only have `rules`",
                nearest.display()
            ),
            None => bail!(
                "there is no tacit.yaml in {} or any folder above it. Run `tacit init` to create one, or write a minimal one:\n\n{MINIMAL_EXAMPLE}",
                dir.display()
            ),
        }
    }

    /// Load the top-level tacit.yaml at `path`, and every one in the folders below it.
    pub fn load(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .with_context(|| format!("cannot read {}", path.display()))?;
        let root = path
            .parent()
            .context("tacit.yaml has no folder")?
            .to_path_buf();
        let top = read(&path, FILE_NAME)?;
        let model = top.model.with_context(|| {
            format!("{FILE_NAME} needs `model`. A minimal one:\n\n{MINIMAL_EXAMPLE}")
        })?;
        let provider = top.provider.with_context(|| {
            format!(
                "{FILE_NAME} needs `provider`, which serves the model: {}. A minimal one:\n\n{MINIMAL_EXAMPLE}",
                Service::choices()
            )
        })?;
        let config = Config {
            provider,
            model,
            max_cost_usd: top.max_cost_usd.unwrap_or(DEFAULT_MAX_COST_USD),
            max_parallelism: top.max_parallelism.unwrap_or(DEFAULT_MAX_PARALLELISM),
            long_context: top.long_context.unwrap_or(false),
            privacy: top.privacy.unwrap_or_default(),
            cache: top.cache.unwrap_or_else(|| ".tacit/judgments".into()),
        };
        config.validate().context(FILE_NAME)?;

        let mut rules = Rules::default();
        rules.add(top.rules, "", FILE_NAME, &root)?;

        let mut below: Vec<PathBuf> = WalkBuilder::new(&root)
            .build()
            .filter_map(Result::ok)
            .map(|entry| entry.into_path())
            .filter(|found| found.file_name() == Some(FILE_NAME.as_ref()) && *found != path)
            .collect();
        below.sort_by_key(|found| (found.components().count(), found.clone()));
        let mut other_projects: Vec<PathBuf> = Vec::new();
        for found in below {
            let folder = found.parent().unwrap().to_path_buf();
            if other_projects.iter().any(|other| folder.starts_with(other)) {
                continue;
            }
            let relative = folder
                .strip_prefix(&root)?
                .to_string_lossy()
                .replace('\\', "/");
            let display = format!("{relative}/{FILE_NAME}");
            let file = read(&found, &display)?;
            if file.model.is_some() {
                other_projects.push(folder);
                continue;
            }
            for (name, set) in [
                ("provider", file.provider.is_some()),
                ("maxCostUsd", file.max_cost_usd.is_some()),
                ("maxParallelism", file.max_parallelism.is_some()),
                ("longContext", file.long_context.is_some()),
                ("privacy", file.privacy.is_some()),
                ("cache", file.cache.is_some()),
            ] {
                if set {
                    bail!(
                        "{display}: `{name}` can only be set in the top-level tacit.yaml; \
                         this one only has rules for its folder"
                    );
                }
            }
            rules.add(file.rules, &relative, &display, &root)?;
        }

        if rules.rules.is_empty() {
            bail!(
                "{} has no rules. Add them under `rules:`, for example:\n\n{MINIMAL_EXAMPLE}",
                path.display()
            );
        }
        Ok(Self {
            root,
            config,
            rules: rules.rules,
            other_projects,
        })
    }
}

/// The rules loaded so far, and the file each id is first used in.
#[derive(Default)]
struct Rules {
    rules: Vec<Rule>,
    ids: HashMap<String, String>,
}

impl Rules {
    fn add(
        &mut self,
        specs: Vec<RuleSpec>,
        folder: &str,
        display: &str,
        root: &Path,
    ) -> Result<()> {
        for spec in specs {
            let id = spec.id.clone();
            if let Some(first) = self.ids.insert(id.clone(), display.to_string()) {
                bail!("{display}: the rule id `{id}` is already used in {first}");
            }
            let rule =
                Rule::new(spec, folder, root).with_context(|| format!("{display}: rule `{id}`"))?;
            self.rules.push(rule);
        }
        Ok(())
    }
}

/// Read one tacit.yaml. `display` names it in errors.
fn read(path: &Path, display: &str) -> Result<File> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let file: Option<File> = serde_saphyr::from_str(&text).map_err(|error| {
        // serde-saphyr shows the line, with the file called `<input>`.
        let error = error.to_string().replace("<input>", display);
        anyhow!(
            "{display}: {}",
            error.strip_prefix("error: ").unwrap_or(&error)
        )
    })?;
    Ok(file.unwrap_or_default())
}
