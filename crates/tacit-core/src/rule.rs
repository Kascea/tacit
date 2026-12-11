use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use ast_grep_config::{DeserializeEnv, RuleCore, SerializableRule, SerializableRuleCore};
use ast_grep_language::SupportLang;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};

use crate::config::Override;
use crate::function::has_functions;

const DEFAULT_REPORT: f64 = 0.85;
const DEFAULT_ESCALATE: f64 = 0.6;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    #[default]
    Warning,
    Error,
}

/// The piece of code the question is asked about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Check {
    /// Each function or method, in every language Tacit can parse.
    #[default]
    Function,
    /// Each function or method that has a comment or docstring.
    CommentedFunction,
    /// Each file as a whole, whatever it contains.
    File,
    /// Only the code that `match` finds.
    Match,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Expect {
    Report,
    Pass,
}

/// A labeled example. `file` is relative to the rule file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Example {
    pub file: PathBuf,
    /// The function or type the label is about. Without it, the whole file.
    #[serde(rename = "in")]
    pub within: Option<String>,
    pub expect: Expect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleFile {
    id: String,
    question: String,
    #[serde(default)]
    check: Check,
    files: Option<Vec<String>>,
    languages: Option<Vec<SupportLang>>,
    #[serde(rename = "match")]
    matcher: Option<SerializableRule>,
    message: Option<String>,
    report: Option<f64>,
    escalate: Option<f64>,
    #[serde(default)]
    severity: Severity,
    #[serde(default)]
    examples: Vec<Example>,
}

pub struct Rule {
    pub id: String,
    pub question: String,
    pub check: Check,
    /// Only check files matching these globs.
    files: Option<GlobSet>,
    /// Only check these languages.
    languages: Option<Vec<SupportLang>>,
    /// An optional ast-grep rule, compiled for each language in `languages`.
    matchers: Option<Vec<(SupportLang, RuleCore)>>,
    /// Shown in reports instead of the question.
    pub message: Option<String>,
    pub report: f64,
    /// Scores from here up to `report` need a person to look.
    pub escalate: f64,
    pub severity: Severity,
    pub examples: Vec<Example>,
}

impl Rule {
    pub fn parse(yaml: &str) -> Result<Self> {
        let file: RuleFile = ast_grep_config::from_str(yaml)?;
        ensure!(!file.id.trim().is_empty(), "`id` is empty");
        ensure!(!file.question.trim().is_empty(), "`question` is empty");
        let languages = file.languages.as_deref();
        ensure!(languages != Some(&[]), "`languages` is empty");
        ensure!(file.files.as_deref() != Some(&[]), "`files` is empty");
        match file.check {
            Check::Match => ensure!(file.matcher.is_some(), "`check: match` needs `match`"),
            Check::File => ensure!(
                file.files.is_some() || languages.is_some(),
                "`check: file` needs `files` or `languages`, or it would send every file"
            ),
            Check::Function | Check::CommentedFunction => {
                for &language in languages.unwrap_or_default() {
                    ensure!(
                        has_functions(language),
                        "Tacit cannot find functions in {language}; use `check: file`"
                    );
                }
            }
        }
        let matchers = match file.matcher {
            Some(matcher) => Some(compile(
                matcher,
                languages
                    .context("`match` needs `languages`, because syntax differs between them")?,
            )?),
            None => None,
        };
        let report = file.report.unwrap_or(DEFAULT_REPORT);
        let rule = Self {
            id: file.id,
            question: file.question,
            check: file.check,
            files: file.files.map(|globs| compile_globs(&globs)).transpose()?,
            languages: file.languages,
            matchers,
            message: file.message,
            report,
            escalate: file.escalate.unwrap_or(DEFAULT_ESCALATE.min(report)),
            severity: file.severity,
            examples: file.examples,
        };
        rule.check_thresholds()?;
        Ok(rule)
    }

    /// `language` is `None` for files Tacit cannot parse.
    pub fn applies_to(&self, file: &str, language: Option<SupportLang>) -> bool {
        self.files.as_ref().is_none_or(|globs| globs.is_match(file))
            && match (&self.languages, language) {
                (Some(wanted), Some(language)) => wanted.contains(&language),
                (Some(_), None) => false,
                (None, Some(language)) => self.check == Check::File || has_functions(language),
                (None, None) => self.check == Check::File,
            }
    }

    /// The compiled `match` for `language`, if the rule has one.
    pub fn matcher(&self, language: SupportLang) -> Option<&RuleCore> {
        let matchers = self.matchers.as_ref()?;
        matchers
            .iter()
            .find(|(of, _)| *of == language)
            .map(|(_, matcher)| matcher)
    }

    fn check_thresholds(&self) -> Result<()> {
        let Self {
            report, escalate, ..
        } = self;
        ensure!(
            0.0 <= *escalate && escalate <= report && *report <= 1.0,
            "thresholds must satisfy 0 <= escalate <= report <= 1, got escalate {escalate} and report {report}"
        );
        Ok(())
    }
}

fn compile_globs(globs: &[String]) -> Result<GlobSet> {
    let mut set = GlobSetBuilder::new();
    for glob in globs {
        // `*` stays within a directory and `**` crosses them, as in .gitignore.
        let glob = GlobBuilder::new(glob).literal_separator(true).build();
        set.add(glob.context("invalid glob in `files`")?);
    }
    Ok(set.build()?)
}

fn compile(
    matcher: SerializableRule,
    languages: &[SupportLang],
) -> Result<Vec<(SupportLang, RuleCore)>> {
    let core = SerializableRuleCore {
        rule: matcher,
        constraints: None,
        utils: None,
        transform: None,
    };
    languages
        .iter()
        .map(|&language| {
            let compiled = core
                .get_matcher(DeserializeEnv::new(language))
                .with_context(|| format!("`match` is not valid for {language}"))?;
            Ok((language, compiled))
        })
        .collect()
}

/// Load every `*.yaml` / `*.yml` file directly inside `dir` and apply the
/// config overrides. Disabled rules are dropped.
pub fn load_rules(dir: &Path, overrides: &BTreeMap<String, Override>) -> Result<Vec<Rule>> {
    let mut paths = Vec::new();
    let entries = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read rules directory {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|ext| ext == "yaml" || ext == "yml")
        {
            paths.push(path);
        }
    }
    paths.sort();

    let mut ids = BTreeSet::new();
    let mut rules = Vec::new();
    for path in paths {
        let in_file = || format!("invalid rule {}", path.display());
        let yaml = std::fs::read_to_string(&path).with_context(in_file)?;
        let mut rule = Rule::parse(&yaml).with_context(in_file)?;
        ensure!(
            ids.insert(rule.id.clone()),
            "{}: the id {:?} is already used by another rule",
            path.display(),
            rule.id
        );
        if let Some(change) = overrides.get(&rule.id) {
            if change.enabled == Some(false) {
                continue;
            }
            rule.report = change.report.unwrap_or(rule.report);
            rule.escalate = change.escalate.unwrap_or(rule.escalate);
            rule.check_thresholds()
                .with_context(|| format!("invalid override for {:?}", rule.id))?;
        }
        rules.push(rule);
    }
    for id in overrides.keys() {
        ensure!(
            ids.contains(id),
            "the config overrides an unknown rule {id:?}"
        );
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "id: stale-name\nquestion: Q?\n";

    #[test]
    fn a_question_is_enough_for_a_rule_in_every_language() {
        let rule = Rule::parse(RULE).unwrap();
        assert_eq!(rule.severity, Severity::Warning);
        assert_eq!((rule.report, rule.escalate), (0.85, 0.6));
        for (file, language) in [
            ("a.py", SupportLang::Python),
            ("a.cs", SupportLang::CSharp),
            ("a.go", SupportLang::Go),
        ] {
            assert!(rule.applies_to(file, Some(language)), "{file}");
        }
        assert!(!rule.applies_to("a.json", Some(SupportLang::Json)));
        assert!(!rule.applies_to("a.sql", None));
    }

    #[test]
    fn files_and_languages_narrow_a_rule() {
        let rule = Rule::parse(&format!(
            "{RULE}check: file\nfiles: ['db/*.sql', '**/*.py']\n"
        ));
        let rule = rule.unwrap();
        assert!(rule.applies_to("db/1.sql", None));
        assert!(!rule.applies_to("db/old/1.sql", None));
        assert!(rule.applies_to("a/b/c.py", Some(SupportLang::Python)));
        let rule = Rule::parse(&format!("{RULE}languages: [go]\n")).unwrap();
        assert!(!rule.applies_to("a.py", Some(SupportLang::Python)));
    }

    #[test]
    fn rejects_bad_rules() {
        for (why, extra) in [
            ("match without languages", "match: { kind: if_statement }"),
            ("check: match without match", "check: match"),
            ("every file in the project", "check: file"),
            ("no functions in JSON", "languages: [json]"),
            (
                "kind from another grammar",
                "languages: [python]\nmatch: { kind: function_item }",
            ),
            ("inverted thresholds", "report: 0.8\nescalate: 0.9"),
            ("unknown key", "treshold: 0.9"),
        ] {
            assert!(Rule::parse(&format!("{RULE}{extra}\n")).is_err(), "{why}");
        }
    }

    #[test]
    fn applies_overrides_and_rejects_unknown_ones() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.yaml"), RULE).unwrap();
        let load = |id: &str, change: Override| {
            load_rules(dir.path(), &BTreeMap::from([(id.to_string(), change)]))
        };
        let stricter = Override {
            report: Some(0.9),
            ..Default::default()
        };
        assert_eq!(load("stale-name", stricter).unwrap()[0].report, 0.9);
        let disabled = Override {
            enabled: Some(false),
            ..Default::default()
        };
        assert!(load("stale-name", disabled.clone()).unwrap().is_empty());
        assert!(load("no-such-rule", disabled).is_err());
    }
}
