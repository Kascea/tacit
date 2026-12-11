use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use ast_grep_config::{DeserializeEnv, RuleCore, SerializableRule, SerializableRuleCore};
use ast_grep_language::SupportLang;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::function::has_functions;
use crate::problem::{Checker, closest};
use crate::yaml::{Node, Value};

const DEFAULT_REPORT: f64 = 0.85;
const DEFAULT_ESCALATE: f64 = 0.6;

/// Every field a rule can have.
pub(crate) const FIELDS: &[&str] = &[
    "id",
    "question",
    "check",
    "files",
    "languages",
    "match",
    "message",
    "report",
    "escalate",
    "severity",
    "examples",
];

pub(crate) const CHECKS: &[&str] = &["function", "commented-function", "file", "match"];

const NEEDS_ID_AND_QUESTION: &str = "\
every rule needs `id` and `question`, for example:
  - id: swallowed-errors
    question: Does `code` catch an error and then ignore it?";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Severity {
    #[default]
    Warning,
    Error,
}

/// The piece of code the question is asked about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    Report,
    Pass,
}

/// A labeled example.
#[derive(Debug, Clone)]
pub struct Example {
    /// Relative to the project root.
    pub file: PathBuf,
    /// The function or type the label is about. Without it, the whole file.
    pub within: Option<String>,
    pub expect: Expect,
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
}

impl Rule {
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
    pub(crate) fn parse(yaml: &str) -> anyhow::Result<Self> {
        let node = crate::yaml::parse(yaml).map_err(|error| anyhow::anyhow!(error.message))?;
        let mut problems = Vec::new();
        let mut checker = Checker {
            file: "test.yaml".into(),
            source: yaml.into(),
            problems: &mut problems,
            rule: None,
        };
        let rule = parse(
            &mut checker,
            &node,
            1,
            "",
            Path::new("."),
            &mut HashMap::new(),
        );
        match rule {
            Some(rule) if problems.is_empty() => Ok(rule),
            _ => Err(crate::problem::Problems(problems).into()),
        }
    }
}

/// The rule in `node`, the `number`th in its file, or `None` after reporting
/// what is wrong with it. `ids` holds where each id was first used.
pub(crate) fn parse(
    c: &mut Checker,
    node: &Node,
    number: usize,
    folder: &str,
    root: &Path,
    ids: &mut HashMap<String, String>,
) -> Option<Rule> {
    c.rule = Some(format!("rule {number}"));
    let id = id_of(node);
    if let Some(id) = id {
        c.rule = Some(format!("rule `{id}`"));
    }
    let before = c.count();
    let fields = c.fields(node, "a rule", FIELDS, &|_| None)?;

    let id = match fields.value("id") {
        Some(node) => c.string("id", node).inspect(|id| {
            let here = c.position(node);
            match ids.get(id) {
                Some(first) => {
                    let help = format!("it is first used at {first}; every rule needs its own id");
                    c.report(node, format!("the id `{id}` is already used"), Some(help));
                }
                None => {
                    ids.insert(id.clone(), here);
                }
            }
        }),
        None => {
            let message = "this rule has no `id`";
            c.report(node, message, Some(NEEDS_ID_AND_QUESTION.into()));
            None
        }
    };
    let question = match fields.value("question") {
        Some(node) => c.string("question", node),
        None => {
            let message = "this rule has no `question`";
            c.report(node, message, Some(NEEDS_ID_AND_QUESTION.into()));
            None
        }
    };

    let check = match fields.value("check") {
        Some(node) => match c.choice("check", node, CHECKS) {
            Some("commented-function") => Check::CommentedFunction,
            Some("file") => Check::File,
            Some("match") => Check::Match,
            _ => Check::Function,
        },
        None => Check::Function,
    };
    let severity = match fields.value("severity") {
        Some(node) => match c.choice("severity", node, &["warning", "error"]) {
            Some("error") => Severity::Error,
            _ => Severity::Warning,
        },
        None => Severity::Warning,
    };
    let message = fields
        .value("message")
        .and_then(|node| c.string("message", node));

    let report = match fields.value("report") {
        Some(node) => c.number("report", node, 0.0, 1.0),
        None => Some(DEFAULT_REPORT),
    };
    let escalate = match fields.value("escalate") {
        Some(node) => c.number("escalate", node, 0.0, 1.0),
        None => report.map(|report| DEFAULT_ESCALATE.min(report)),
    };
    if let (Some(report), Some(escalate), Some(node)) = (report, escalate, fields.value("escalate"))
        && escalate > report
    {
        let help = "scores from `report` up are reported, and scores from `escalate` up to \
                    `report` need a person to look, so `escalate` cannot be higher";
        c.report(
            node,
            format!("`escalate` ({escalate}) is higher than `report` ({report})"),
            Some(help.into()),
        );
    }

    let files = fields.value("files").and_then(|node| globs(c, node));
    let languages = fields
        .value("languages")
        .and_then(|node| languages(c, node));
    let check_node = fields.value("check");

    match check {
        Check::Match if fields.value("match").is_none() => {
            let help = "`match` is an ast-grep rule that finds the code to ask about, \
                        such as `match: { kind: await_expression }`";
            if let Some(node) = check_node {
                c.report(node, "`check: match` needs `match`", Some(help.into()));
            }
        }
        Check::File if fields.value("files").is_none() && fields.value("languages").is_none() => {
            let help = "otherwise every file in the project would be sent to the model; \
                        for example: files: ['db/**/*.sql']";
            if let Some(node) = check_node {
                c.report(
                    node,
                    "`check: file` needs `files` or `languages`",
                    Some(help.into()),
                );
            }
        }
        Check::Function | Check::CommentedFunction => {
            if let (Some(languages), Some(node)) = (&languages, fields.value("languages")) {
                let Value::Seq(items) = &node.value else {
                    unreachable!()
                };
                for (language, item) in languages.iter().zip(items) {
                    if !has_functions(*language) {
                        let help = "add `check: file` to ask about whole files instead";
                        c.report(
                            item,
                            format!("Tacit cannot find functions in {}", name_of(*language)),
                            Some(help.into()),
                        );
                    }
                }
            }
        }
        _ => {}
    }

    let matchers = match fields.get("match") {
        None => None,
        Some((key, node)) => match (&languages, fields.value("languages")) {
            (Some(languages), _) => matchers(c, node, languages),
            (None, None) => {
                let help = "ast-grep rules depend on each language's syntax; add the \
                            languages it is written for, such as `languages: [csharp]`";
                c.report(key, "`match` needs `languages`", Some(help.into()));
                None
            }
            // `languages` is wrong, and already reported.
            (None, Some(_)) => None,
        },
    };

    let examples = match fields.value("examples") {
        Some(node) => examples(c, node, folder, root),
        None => Vec::new(),
    };

    c.rule = None;
    if c.count() > before {
        return None;
    }
    Some(Rule {
        id: id?,
        question: question?,
        check,
        folder: folder.to_string(),
        files,
        languages,
        matchers,
        message,
        report: report?,
        escalate: escalate?,
        severity,
        examples,
    })
}

/// The id of a rule, if it has a usable one, to name it in messages.
fn id_of(node: &Node) -> Option<&str> {
    let Value::Map(entries) = &node.value else {
        return None;
    };
    let (_, id) = entries.iter().find(|(key, _)| key.as_str() == Some("id"))?;
    id.as_str().filter(|id| !id.trim().is_empty())
}

fn globs(c: &mut Checker, node: &Node) -> Option<GlobSet> {
    let before = c.count();
    let mut set = GlobSetBuilder::new();
    for (glob, item) in c.strings("files", node, "['src/**/*.cs']")? {
        // `*` stays within a directory and `**` crosses them, as in .gitignore.
        match GlobBuilder::new(&glob).literal_separator(true).build() {
            Ok(glob) => {
                set.add(glob);
            }
            Err(error) => {
                c.report(
                    item,
                    format!("`{glob}` is not a valid glob: {}", error.kind()),
                    None,
                );
            }
        }
    }
    if c.count() > before {
        return None;
    }
    set.build().ok()
}

fn languages(c: &mut Checker, node: &Node) -> Option<Vec<SupportLang>> {
    let before = c.count();
    let mut languages = Vec::new();
    for (name, item) in c.strings("languages", node, "[csharp, typescript]")? {
        match SupportLang::from_str(&name) {
            Ok(language) => languages.push(language),
            Err(_) => {
                let names: Vec<&str> = SupportLang::all_langs()
                    .iter()
                    .map(|language| name_of(*language))
                    .collect();
                let aliases: Vec<&str> = SupportLang::all_langs()
                    .iter()
                    .flat_map(|language| language.aliases().iter().copied())
                    .collect();
                let hint = closest(&name, &aliases)
                    .and_then(|alias| SupportLang::from_str(alias).ok())
                    .map_or(String::new(), |language| {
                        format!("did you mean `{}`? ", name_of(language))
                    });
                c.report(
                    item,
                    format!("Tacit does not know the language `{name}`"),
                    Some(format!("{hint}Tacit knows: {}", names.join(", "))),
                );
            }
        }
    }
    (c.count() == before).then_some(languages)
}

/// The name to show for a language: its own name if accepted, else its first alias.
fn name_of(language: SupportLang) -> &'static str {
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
    c: &mut Checker,
    node: &Node,
    languages: &[SupportLang],
) -> Option<Vec<(SupportLang, RuleCore)>> {
    let rule: SerializableRule = match serde_json::from_value(node.to_json()) {
        Ok(rule) => rule,
        Err(error) => {
            // serde names the offending key or value in backticks; point at it.
            let message = error.to_string();
            let named = message.split('`').nth(1);
            let at = named
                .and_then(|named| {
                    node.walk()
                        .into_iter()
                        .find(|inner| inner.as_str() == Some(named))
                })
                .unwrap_or(node);
            let (message, help) = match message.split_once(", expected ") {
                Some((message, expected)) => {
                    (message.to_string(), Some(format!("expected {expected}")))
                }
                None => (message, None),
            };
            c.report(at, format!("invalid `match`: {message}"), help);
            return None;
        }
    };
    let core = SerializableRuleCore {
        rule,
        constraints: None,
        utils: None,
        transform: None,
    };
    let before = c.count();
    let mut compiled = Vec::new();
    for &language in languages {
        match core.get_matcher(DeserializeEnv::new(language)) {
            Ok(matcher) => compiled.push((language, matcher)),
            Err(error) => {
                let mut why = error.to_string();
                let mut source = std::error::Error::source(&error);
                while let Some(cause) = source {
                    why.push_str(": ");
                    why.push_str(&cause.to_string());
                    source = cause.source();
                }
                c.report(
                    node,
                    format!("`match` does not work for {}: {why}", name_of(language)),
                    None,
                );
            }
        }
    }
    (c.count() == before).then_some(compiled)
}

fn examples(c: &mut Checker, node: &Node, folder: &str, root: &Path) -> Vec<Example> {
    let Value::Seq(items) = &node.value else {
        let help =
            "for example:\n  examples:\n    - { file: src/Order.cs, in: Total, expect: report }";
        c.report(
            node,
            format!("`examples` must be a list, but it is {}", node.describe()),
            Some(help.into()),
        );
        return Vec::new();
    };
    let mut examples = Vec::new();
    for item in items {
        let known = ["file", "in", "expect"];
        let Some(fields) = c.fields(item, "an example", &known, &|_| None) else {
            continue;
        };
        let needs = |field: &str| {
            format!(
                "an example needs `file` and `expect`, for example: \
                 {{ file: src/Order.cs, in: Total, expect: report }}; `{field}` is missing"
            )
        };
        let file = match fields.value("file") {
            Some(node) => c.string("file", node).and_then(|file| {
                let path = Path::new(folder).join(&file);
                if root.join(&path).is_file() {
                    Some(path)
                } else {
                    let help = match folder {
                        "" => "example paths are relative to the folder of tacit.yaml".to_string(),
                        folder => format!(
                            "example paths are relative to {folder}, the folder of this tacit.yaml"
                        ),
                    };
                    c.report(node, format!("there is no file `{file}`"), Some(help));
                    None
                }
            }),
            None => {
                c.report(item, "this example has no `file`", Some(needs("file")));
                None
            }
        };
        let within = fields.value("in").and_then(|node| c.string("in", node));
        let expect = match fields.value("expect") {
            Some(node) => {
                c.choice("expect", node, &["report", "pass"])
                    .map(|expect| match expect {
                        "report" => Expect::Report,
                        _ => Expect::Pass,
                    })
            }
            None => {
                c.report(item, "this example has no `expect`", Some(needs("expect")));
                None
            }
        };
        if let (Some(file), Some(expect)) = (file, expect) {
            examples.push(Example {
                file,
                within,
                expect,
            });
        }
    }
    examples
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
            ("every file in the project", "check: file"),
            ("no functions in JSON", "languages: [json]"),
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
        assert_eq!(name_of(SupportLang::CSharp), "csharp");
        assert_eq!(name_of(SupportLang::TypeScript), "typescript");
        assert_eq!(name_of(SupportLang::Python), "python");
    }
}
