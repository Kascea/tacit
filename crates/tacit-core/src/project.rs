//! Finding and loading a project: the top-level tacit.yaml, with settings and
//! rules, and the tacit.yaml files in its subfolders, with rules for them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use ignore::WalkBuilder;

use crate::config::{self, Config, MINIMAL_EXAMPLE, SETTINGS};
use crate::problem::{Checker, Problems};
use crate::rule::{self, Rule};
use crate::yaml::{self, Node, Value};

pub const FILE_NAME: &str = "tacit.yaml";

pub struct Project {
    /// The folder of the top-level tacit.yaml.
    pub root: PathBuf,
    pub config: Config,
    pub rules: Vec<Rule>,
    /// Subfolders with a top-level tacit.yaml of their own. They are separate
    /// projects: their files are not checked from here.
    pub other_projects: Vec<PathBuf>,
}

impl Project {
    /// The project `dir` belongs to: the nearest tacit.yaml with `provider`,
    /// in `dir` or a folder above it.
    pub fn find(dir: &Path) -> Result<Self> {
        let dir = dir.canonicalize()?;
        let mut rules_only = Vec::new();
        for folder in dir.ancestors() {
            let file = folder.join(FILE_NAME);
            if !file.is_file() {
                continue;
            }
            let text = read(&file)?;
            match yaml::parse(&text) {
                Ok(node) if !has_key(&node, "provider") => rules_only.push(file),
                // Settings, or a syntax error to show.
                _ => return Self::load(&file),
            }
        }
        if let Some(nearest) = rules_only.first() {
            bail!(
                "{} has no `provider`, and there is no tacit.yaml with one above it.\n\
                 The top-level tacit.yaml needs `provider` and `model`; ones in subfolders only have `rules`",
                nearest.display()
            );
        }
        if let Some(old) = dir
            .ancestors()
            .find(|folder| folder.join("tacit.json").is_file())
        {
            bail!(
                "{} is no longer read. Move its settings, and the rules from tacit/rules, \
                 into one tacit.yaml:\n\n{MINIMAL_EXAMPLE}",
                old.join("tacit.json").display()
            );
        }
        bail!(
            "there is no tacit.yaml in {} or any folder above it. A minimal one:\n\n{MINIMAL_EXAMPLE}",
            dir.display()
        )
    }

    /// Load `file` as the top-level tacit.yaml, with the tacit.yaml files in
    /// the folders below it. Every mistake in any of them is reported at once.
    pub fn load(file: &Path) -> Result<Self> {
        let file = file
            .canonicalize()
            .with_context(|| format!("cannot read {}", file.display()))?;
        let root = file
            .parent()
            .context("tacit.yaml has no folder")?
            .to_path_buf();
        let mut loader = Loader {
            root: &root,
            problems: Vec::new(),
            rules: Vec::new(),
            ids: HashMap::new(),
        };
        let config = loader.load_file(&file, "", true)?;

        let mut below: Vec<PathBuf> = WalkBuilder::new(&root)
            .build()
            .filter_map(Result::ok)
            .map(|entry| entry.into_path())
            .filter(|path| path.file_name() == Some(FILE_NAME.as_ref()) && *path != file)
            .collect();
        // Outer folders first, so a separate project hides everything inside it.
        below.sort_by_key(|path| (path.components().count(), path.clone()));
        let mut other_projects: Vec<PathBuf> = Vec::new();
        for path in below {
            let folder = path.parent().unwrap().to_path_buf();
            if other_projects.iter().any(|other| folder.starts_with(other)) {
                continue;
            }
            if yaml::parse(&read(&path)?).is_ok_and(|node| has_key(&node, "provider")) {
                other_projects.push(folder);
                continue;
            }
            let relative = folder
                .strip_prefix(&root)?
                .to_string_lossy()
                .replace('\\', "/");
            loader.load_file(&path, &relative, false)?;
        }

        let Loader {
            mut problems,
            rules,
            ..
        } = loader;
        // In file order, and by position within each file.
        let mut files: Vec<String> = Vec::new();
        for problem in &problems {
            if !files.contains(&problem.file) {
                files.push(problem.file.clone());
            }
        }
        problems.sort_by_key(|problem| {
            let file = files.iter().position(|file| *file == problem.file);
            (file, problem.start)
        });
        if !problems.is_empty() {
            return Err(Problems(problems).into());
        }
        if rules.is_empty() {
            bail!(
                "{} has no rules. Add them under `rules:`, for example:\n\n{MINIMAL_EXAMPLE}",
                file.display()
            );
        }
        Ok(Self {
            root,
            config: config.context("tacit.yaml has no settings")?,
            rules,
            other_projects,
        })
    }
}

struct Loader<'a> {
    root: &'a Path,
    problems: Vec<crate::problem::Problem>,
    rules: Vec<Rule>,
    /// Where each rule id was first used.
    ids: HashMap<String, String>,
}

impl Loader<'_> {
    /// Load the rules of one tacit.yaml, and its settings if it is the top-level one.
    fn load_file(&mut self, path: &Path, folder: &str, top: bool) -> Result<Option<Config>> {
        let text = read(path)?;
        let display = match folder {
            "" => FILE_NAME.to_string(),
            folder => format!("{folder}/{FILE_NAME}"),
        };
        let mut c = Checker {
            file: display,
            source: Arc::from(text.as_str()),
            problems: &mut self.problems,
            rule: None,
        };
        let node = match yaml::parse(&text) {
            Ok(node) => node,
            Err(error) => {
                let help = "check the indentation and quoting near here; text containing \
                            `: ` or starting with a backtick must be in quotes";
                c.report_at(
                    error.start,
                    1,
                    format!("this is not valid YAML: {}", error.message),
                    Some(help.into()),
                );
                return Ok(None);
            }
        };
        if matches!(node.value, Value::Null) {
            let help = match top {
                true => format!("a minimal tacit.yaml:\n{MINIMAL_EXAMPLE}"),
                false => "add rules for this folder under `rules:`, or delete the file".into(),
            };
            c.report_at(0, 0, "tacit.yaml is empty", Some(help));
            return Ok(None);
        }

        let known: Vec<&str> = match top {
            true => SETTINGS.iter().copied().chain(["rules"]).collect(),
            false => vec!["rules"],
        };
        let elsewhere = |name: &str| {
            if name == "budget" {
                return Some(
                    "`budget` was replaced by `maxCostUsd`, such as `maxCostUsd: 0.50`".into(),
                );
            }
            (!top && SETTINGS.contains(&name)).then(|| {
                format!("`{name}` can only be set in the top-level tacit.yaml; this one only has rules for its folder")
            })
        };
        let Some(fields) = c.fields(&node, "tacit.yaml", &known, &elsewhere) else {
            return Ok(None);
        };
        let config = if top {
            config::parse(&mut c, &fields, &node)
        } else {
            None
        };

        match fields.get("rules") {
            Some((_, list)) => match &list.value {
                Value::Seq(items) => {
                    for (index, item) in items.iter().enumerate() {
                        let rule =
                            rule::parse(&mut c, item, index + 1, folder, self.root, &mut self.ids);
                        self.rules.extend(rule);
                    }
                }
                _ => {
                    let help = "each rule starts with `- `, for example:\nrules:\n  - id: swallowed-errors\n    question: Does `code` catch an error and then ignore it?";
                    c.report(
                        list,
                        format!("`rules` must be a list, but it is {}", list.describe()),
                        Some(help.into()),
                    );
                }
            },
            None if !top => {
                c.report_at(node.start, 0, "this tacit.yaml has no `rules`", None);
            }
            None => {}
        }
        Ok(config)
    }
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

fn has_key(node: &Node, key: &str) -> bool {
    matches!(&node.value, Value::Map(entries) if entries.iter().any(|(k, _)| k.as_str() == Some(key)))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use crate::config::{PROVIDERS, SETTINGS};
    use crate::rule::{CHECKS, FIELDS};

    /// Editors check tacit.yaml files against the schema, so it must allow
    /// exactly what Tacit does.
    #[test]
    fn the_json_schema_matches_what_tacit_accepts() {
        let schema: Value =
            serde_json::from_str(include_str!("../../../tacit.schema.json")).unwrap();
        let keys = |value: &Value| -> Vec<String> {
            let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        let sorted = |names: &[&str]| -> Vec<String> {
            let mut names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
            names.sort();
            names
        };
        let strings = |value: &Value| -> Vec<String> {
            let mut names: Vec<String> = value
                .as_array()
                .unwrap()
                .iter()
                .map(|item| {
                    item.get("const")
                        .unwrap_or(item)
                        .as_str()
                        .unwrap()
                        .to_string()
                })
                .collect();
            names.sort();
            names
        };

        let settings = [SETTINGS, &["rules"]].concat();
        assert_eq!(keys(&schema["properties"]), sorted(&settings));
        assert_eq!(
            strings(&schema["properties"]["provider"]["enum"]),
            sorted(PROVIDERS)
        );
        let rule = &schema["definitions"]["rule"];
        assert_eq!(keys(&rule["properties"]), sorted(FIELDS));
        assert_eq!(
            strings(&rule["properties"]["check"]["oneOf"]),
            sorted(CHECKS)
        );
        let example = &rule["properties"]["examples"]["items"]["properties"];
        assert_eq!(keys(example), sorted(&["file", "in", "expect"]));
    }
}
