//! Mistakes in tacit.yaml files: collected, not stopped at, so that one run
//! shows all of them, each at its line.

use std::fmt;
use std::sync::Arc;

use crate::yaml::{Node, Value};

/// One mistake in a tacit.yaml.
#[derive(Debug, Clone)]
pub struct Problem {
    /// The file, relative to the project root, such as `services/pay/tacit.yaml`.
    pub file: String,
    pub source: Arc<str>,
    /// Bytes of `source` the problem is about.
    pub start: usize,
    pub len: usize,
    /// The rule the problem is in: "rule `id`", or "rule 3" while it has no id.
    pub rule: Option<String>,
    pub message: String,
    pub help: Option<String>,
}

impl Problem {
    /// 1-based line and column.
    pub fn line_col(&self) -> (usize, usize) {
        let before = &self.source[..self.start.min(self.source.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        (line, column)
    }

    /// The message with the rule it is in.
    pub fn title(&self) -> String {
        match &self.rule {
            Some(rule) => format!("{rule}: {}", self.message),
            None => self.message.clone(),
        }
    }
}

/// Every mistake found while loading. The CLI draws them with their source.
#[derive(Debug)]
pub struct Problems(pub Vec<Problem>);

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.0.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            let (line, column) = problem.line_col();
            write!(f, "{}:{line}:{column}: {}", problem.file, problem.title())?;
            if let Some(help) = &problem.help {
                write!(f, "\n  help: {}", help.replace('\n', "\n        "))?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for Problems {}

/// Checks the values of one file and records what is wrong with them.
pub(crate) struct Checker<'a> {
    pub file: String,
    pub source: Arc<str>,
    pub problems: &'a mut Vec<Problem>,
    /// Set while checking a rule, so that its problems name it.
    pub rule: Option<String>,
}

impl Checker<'_> {
    pub fn report(&mut self, node: &Node, message: impl Into<String>, help: Option<String>) {
        self.report_at(node.start, node.len, message, help);
    }

    pub fn report_at(
        &mut self,
        start: usize,
        len: usize,
        message: impl Into<String>,
        help: Option<String>,
    ) {
        self.problems.push(Problem {
            file: self.file.clone(),
            source: self.source.clone(),
            start,
            len,
            rule: self.rule.clone(),
            message: message.into(),
            help,
        });
    }

    /// `file:line` of a node, to refer to it from another problem.
    pub fn position(&self, node: &Node) -> String {
        let line = self.source[..node.start.min(self.source.len())]
            .matches('\n')
            .count()
            + 1;
        format!("{}:{line}", self.file)
    }

    pub fn count(&self) -> usize {
        self.problems.len()
    }

    /// The entries of a mapping. Unknown keys are reported with the closest
    /// known one; keys in `elsewhere` get its message instead.
    pub fn fields<'n>(
        &mut self,
        node: &'n Node,
        what: &str,
        known: &[&str],
        elsewhere: &dyn Fn(&str) -> Option<String>,
    ) -> Option<Fields<'n>> {
        let Value::Map(entries) = &node.value else {
            let help = format!("{what} is written as `key: value` lines");
            self.report(
                node,
                format!("{what} must be a mapping, but it is {}", node.describe()),
                Some(help),
            );
            return None;
        };
        let mut fields = Vec::new();
        for (key, value) in entries {
            let Some(name) = key.as_str() else {
                self.report(key, format!("{} is not a valid key", key.describe()), None);
                continue;
            };
            if known.contains(&name) {
                fields.push((name, key, value));
            } else if let Some(message) = elsewhere(name) {
                self.report(key, message, None);
            } else {
                let mut help = match closest(name, known) {
                    Some(close) => format!("did you mean `{close}`? "),
                    None => String::new(),
                };
                help.push_str(&format!("{what} can have: {}", known.join(", ")));
                self.report(key, format!("unknown field `{name}`"), Some(help));
            }
        }
        Some(Fields(fields))
    }

    pub fn string(&mut self, field: &str, node: &Node) -> Option<String> {
        match &node.value {
            Value::Str(value) if value.trim().is_empty() => {
                self.report(node, format!("`{field}` is empty"), None);
                None
            }
            Value::Str(value) => Some(value.clone()),
            Value::Int(_) | Value::Float(_) | Value::Bool(_) => {
                let quoted = &self.source[node.start..node.start + node.len];
                self.report(
                    node,
                    format!("`{field}` must be text, but it is {}", node.describe()),
                    Some(format!("put it in quotes: '{quoted}'")),
                );
                None
            }
            _ => {
                self.report(
                    node,
                    format!("`{field}` must be text, but it is {}", node.describe()),
                    None,
                );
                None
            }
        }
    }

    pub fn number(&mut self, field: &str, node: &Node, min: f64, max: f64) -> Option<f64> {
        let range = if max == f64::INFINITY {
            format!("a number of at least {min}")
        } else {
            format!("a number from {min} to {max}")
        };
        let value = match node.value {
            Value::Int(value) => value as f64,
            Value::Float(value) => value,
            _ => {
                self.report(
                    node,
                    format!("`{field}` must be {range}, but it is {}", node.describe()),
                    None,
                );
                return None;
            }
        };
        if !(min..=max).contains(&value) {
            self.report(
                node,
                format!("`{field}` must be {range}, not {value}"),
                None,
            );
            return None;
        }
        Some(value)
    }

    pub fn whole_number(&mut self, field: &str, node: &Node) -> Option<usize> {
        match node.value {
            Value::Int(value) if value >= 0 => Some(value as usize),
            _ => {
                self.report(
                    node,
                    format!(
                        "`{field}` must be a whole number of 0 or more, but it is {}",
                        node.describe()
                    ),
                    None,
                );
                None
            }
        }
    }

    pub fn boolean(&mut self, field: &str, node: &Node) -> Option<bool> {
        match node.value {
            Value::Bool(value) => Some(value),
            _ => {
                self.report(
                    node,
                    format!(
                        "`{field}` must be `true` or `false`, but it is {}",
                        node.describe()
                    ),
                    None,
                );
                None
            }
        }
    }

    /// One of `choices`, by name.
    pub fn choice<'c>(&mut self, field: &str, node: &Node, choices: &[&'c str]) -> Option<&'c str> {
        let text = node.as_str();
        if let Some(choice) = choices.iter().find(|choice| Some(**choice) == text) {
            return Some(choice);
        }
        let got = match text {
            Some(text) => format!("`{text}`"),
            None => node.describe(),
        };
        let close = text.and_then(|text| closest(text, choices));
        let list = choices.join(", ");
        // Long lists go in the help, to keep the message short.
        let (message, help) = if choices.len() > 6 {
            let hint = close.map_or(String::new(), |close| format!("did you mean `{close}`? "));
            (
                format!("`{field}` cannot be {got}"),
                Some(format!("{hint}`{field}` can be: {list}")),
            )
        } else {
            (
                format!("`{field}` must be one of {list}, not {got}"),
                close.map(|close| format!("did you mean `{close}`?")),
            )
        };
        self.report(node, message, help);
        None
    }

    /// A non-empty list of text, such as globs or language names.
    pub fn strings<'n>(
        &mut self,
        field: &str,
        node: &'n Node,
        example: &str,
    ) -> Option<Vec<(String, &'n Node)>> {
        let Value::Seq(items) = &node.value else {
            self.report(
                node,
                format!("`{field}` must be a list, but it is {}", node.describe()),
                Some(format!("for example: {field}: {example}")),
            );
            return None;
        };
        if items.is_empty() {
            self.report(
                node,
                format!("`{field}` is empty, so the rule would never apply"),
                Some(format!(
                    "remove `{field}`, or list at least one, like {example}"
                )),
            );
            return None;
        }
        let before = self.count();
        let strings: Vec<_> = items
            .iter()
            .filter_map(|item| Some((self.string(field, item)?, item)))
            .collect();
        (self.count() == before).then_some(strings)
    }
}

/// The known entries of a mapping, in file order.
pub(crate) struct Fields<'n>(Vec<(&'n str, &'n Node, &'n Node)>);

impl<'n> Fields<'n> {
    /// The key and value of `name`, if present.
    pub fn get(&self, name: &str) -> Option<(&'n Node, &'n Node)> {
        self.0
            .iter()
            .find(|(field, ..)| *field == name)
            .map(|(_, key, value)| (*key, *value))
    }

    pub fn value(&self, name: &str) -> Option<&'n Node> {
        self.get(name).map(|(_, value)| value)
    }
}

/// The known name a misspelling was most likely meant to be.
pub(crate) fn closest<'c>(name: &str, known: &[&'c str]) -> Option<&'c str> {
    let name = name.to_lowercase();
    known
        .iter()
        .map(|candidate| (distance(&name, &candidate.to_lowercase()), *candidate))
        .filter(|(distance, candidate)| *distance <= (candidate.chars().count() / 3).max(1))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

/// Edits between two names, where swapping two neighboring letters is one edit
/// (optimal string alignment distance).
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_close_names_only() {
        let known = ["severity", "escalate", "report", "languages"];
        assert_eq!(closest("severty", &known), Some("severity"));
        assert_eq!(closest("Langauges", &known), Some("languages"));
        assert_eq!(closest("treshold", &known), None);
        assert_eq!(closest("modle", &["model", "rules"]), Some("model"));
    }
}
