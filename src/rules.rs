//! Rules from tacit.yaml, and finding the code each one asks about.

pub mod candidate;
pub mod changed;
pub mod finder;
mod function;

use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, ensure};
use ast_grep_config::{DeserializeEnv, RuleCore, SerializableRule, SerializableRuleCore};
use ast_grep_language::SupportLang;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;

use crate::rules::function::has_functions;

const DEFAULT_REPORT: f64 = 0.85;
const DEFAULT_ESCALATE: f64 = 0.6;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    #[default]
    Warning,
    Error,
}

/// The piece of code the question is asked about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    /// Each text file as a whole, whatever it contains.
    #[default]
    File,
    /// Each function or method, with the comment above it, in the languages
    /// where Tacit can find functions.
    Function,
    /// Only the code that `match` finds.
    Match,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Expect {
    Report,
    Pass,
}

/// A labeled example.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Example {
    /// Relative to the project root, once the rule is loaded.
    pub file: PathBuf,
    /// The function or type the label is about. Without it, the whole file.
    #[serde(rename = "in")]
    pub within: Option<String>,
    pub expect: Expect,
}

/// A rule as written in tacit.yaml.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    pub id: String,
    question: String,
    #[serde(default)]
    check: Check,
    files: Option<Vec<String>>,
    languages: Option<Vec<String>>,
    /// Read as written, so `tacit rules` can show it; checked in `Rule::new`.
    #[serde(rename = "match")]
    matches: Option<serde_json::Value>,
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
    /// The folder of the tacit.yaml the rule is in, relative to the project
    /// root, or "" for the top-level one. The rule only applies inside it.
    pub folder: String,
    /// Only check files matching these globs, relative to `folder`.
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
    /// Where the rule applies, as written, for `tacit rules` to show.
    pub written: Written,
}

/// A rule's scope as written in tacit.yaml, before it is compiled.
pub struct Written {
    pub files: Option<Vec<String>>,
    pub languages: Option<Vec<String>>,
    /// The ast-grep rule, as written.
    pub matches: Option<serde_json::Value>,
}

impl Rule {
    /// Check a rule from the tacit.yaml in `folder` (relative to `root`).
    pub fn new(spec: RuleSpec, folder: &str, root: &Path) -> Result<Self> {
        let RuleSpec {
            id,
            question,
            check,
            files,
            languages,
            matches,
            message,
            report,
            escalate,
            severity,
            examples,
        } = spec;
        ensure!(!id.trim().is_empty(), "`id` is empty");
        ensure!(!question.trim().is_empty(), "`question` is empty");

        let report = report.unwrap_or(DEFAULT_REPORT);
        let escalate = escalate.unwrap_or(DEFAULT_ESCALATE.min(report));
        for (name, value) in [("report", report), ("escalate", escalate)] {
            ensure!(
                (0.0..=1.0).contains(&value),
                "`{name}` must be between 0 and 1, but it is {value}"
            );
        }
        ensure!(
            escalate <= report,
            "`escalate` ({escalate}) is higher than `report` ({report}); scores from \
             `escalate` up to `report` need a person to look"
        );

        let written = Written {
            files: files.clone(),
            languages: languages.clone(),
            matches: matches.clone(),
        };
        let matches: Option<SerializableRule> = matches
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| anyhow!("`match`: {error}"))?;
        let files = files.map(|globs| glob_set(&globs)).transpose()?;
        let languages: Option<Vec<SupportLang>> = languages
            .map(|names| names.iter().map(|name| language(name)).collect())
            .transpose()?;
        match check {
            Check::Match => ensure!(
                matches.is_some(),
                "`check: match` needs `match`, an ast-grep rule such as \
                 `match: {{ kind: await_expression }}`"
            ),
            Check::Function => {
                for language in languages.iter().flatten() {
                    ensure!(
                        has_functions(*language),
                        "Tacit cannot find functions in {}; remove `check: function` to ask \
                         about whole files",
                        language_name(*language)
                    );
                }
            }
            Check::File => {}
        }
        let matchers = match matches {
            None => None,
            Some(rule) => {
                let languages = languages.as_deref().context(
                    "`match` needs `languages`, since ast-grep rules depend on each \
                     language's syntax, such as `languages: [csharp]`",
                )?;
                Some(matchers(rule, languages)?)
            }
        };

        let examples = examples
            .into_iter()
            .map(|mut example| {
                example.file = Path::new(folder).join(&example.file);
                ensure!(
                    root.join(&example.file).is_file(),
                    "there is no example file `{}`; example paths are relative to the \
                     folder of the tacit.yaml",
                    example.file.display()
                );
                Ok(example)
            })
            .collect::<Result<_>>()?;

        Ok(Self {
            id,
            question,
            check,
            folder: folder.to_string(),
            files,
            languages,
            matchers,
            message,
            report,
            escalate,
            severity,
            examples,
            written,
        })
    }

    /// `file` is relative to the project root. `language` is `None` for files
    /// Tacit cannot parse.
    pub fn applies_to(&self, file: &str, language: Option<SupportLang>) -> bool {
        let local = match self.folder.as_str() {
            "" => Some(file),
            folder => file
                .strip_prefix(folder)
                .and_then(|rest| rest.strip_prefix('/')),
        };
        let Some(local) = local else {
            return false;
        };
        self.files
            .as_ref()
            .is_none_or(|globs| globs.is_match(local))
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

    /// One rule on its own, for tests.
    #[cfg(test)]
    pub(crate) fn parse(yaml: &str) -> Result<Self> {
        Self::new(serde_saphyr::from_str(yaml)?, "", Path::new("."))
    }
}

fn glob_set(globs: &[String]) -> Result<GlobSet> {
    let mut set = GlobSetBuilder::new();
    for glob in globs {
        // `*` stays within a directory and `**` crosses them, as in .gitignore.
        let compiled = GlobBuilder::new(glob)
            .literal_separator(true)
            .build()
            .with_context(|| format!("`{glob}` is not a valid glob"))?;
        set.add(compiled);
    }
    Ok(set.build()?)
}

fn language(name: &str) -> Result<SupportLang> {
    SupportLang::from_str(name).map_err(|_| {
        let known: Vec<&str> = SupportLang::all_langs()
            .iter()
            .map(|language| language_name(*language))
            .collect();
        anyhow!(
            "Tacit does not know the language `{name}`; it knows: {}",
            known.join(", ")
        )
    })
}

/// The name to show for a language: its own name if accepted, else its first alias.
pub(crate) fn language_name(language: SupportLang) -> &'static str {
    let aliases = language.aliases();
    let own = format!("{language:?}").to_lowercase();
    aliases
        .iter()
        .find(|alias| **alias == own)
        .or(aliases.first())
        .copied()
        .unwrap_or("?")
}

fn matchers(
    rule: SerializableRule,
    languages: &[SupportLang],
) -> Result<Vec<(SupportLang, RuleCore)>> {
    let core = SerializableRuleCore {
        rule,
        constraints: None,
        utils: None,
        transform: None,
    };
    languages
        .iter()
        .map(|&language| {
            let matcher = core
                .get_matcher(DeserializeEnv::new(language))
                .map_err(|error| {
                    let mut why = error.to_string();
                    let mut source = std::error::Error::source(&error);
                    while let Some(cause) = source {
                        why.push_str(": ");
                        why.push_str(&cause.to_string());
                        source = cause.source();
                    }
                    anyhow!(
                        "`match` does not work for {}: {why}",
                        language_name(language)
                    )
                })?;
            Ok((language, matcher))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "id: stale-name\nquestion: Q?\n";

    #[test]
    fn a_question_is_enough_for_a_rule_about_every_file() {
        let rule = Rule::parse(RULE).unwrap();
        assert_eq!(rule.check, Check::File);
        assert_eq!(rule.severity, Severity::Warning);
        assert_eq!((rule.report, rule.escalate), (0.85, 0.6));
        for (file, language) in [
            ("a.py", Some(SupportLang::Python)),
            ("a.cs", Some(SupportLang::CSharp)),
            ("a.json", Some(SupportLang::Json)),
            ("README.md", Some(SupportLang::Markdown)),
            ("a.sql", None),
            ("Dockerfile", None),
        ] {
            assert!(rule.applies_to(file, language), "{file}");
        }
    }

    #[test]
    fn function_rules_need_a_language_with_functions() {
        let rule = Rule::parse(&format!("{RULE}check: function\n")).unwrap();
        assert!(rule.applies_to("a.go", Some(SupportLang::Go)));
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
    fn a_rule_in_a_folder_only_applies_inside_it() {
        let mut rule = Rule::parse(&format!("{RULE}files: ['*.py']\n")).unwrap();
        rule.folder = "services/pay".into();
        let python = Some(SupportLang::Python);
        assert!(rule.applies_to("services/pay/a.py", python));
        assert!(!rule.applies_to("services/pay/sub/a.py", python));
        assert!(!rule.applies_to("services/payments/a.py", python));
        assert!(!rule.applies_to("a.py", python));
    }

    #[test]
    fn rejects_bad_rules() {
        for (why, extra) in [
            ("match without languages", "match: { kind: if_statement }"),
            ("check: match without match", "check: match"),
            ("no functions in JSON", "check: function\nlanguages: [json]"),
            (
                "kind from another grammar",
                "languages: [python]\nmatch: { kind: function_item }",
            ),
            ("inverted thresholds", "report: 0.8\nescalate: 0.9"),
            ("unknown key", "treshold: 0.9"),
            (
                "missing example file",
                "examples: [{ file: nope.cs, expect: pass }]",
            ),
        ] {
            assert!(Rule::parse(&format!("{RULE}{extra}\n")).is_err(), "{why}");
        }
    }

    #[test]
    fn names_languages_as_written() {
        assert_eq!(language_name(SupportLang::CSharp), "csharp");
        assert_eq!(language_name(SupportLang::TypeScript), "typescript");
        assert_eq!(language_name(SupportLang::Python), "python");
    }
}
