//! `tacit rules`: list the rules, each with its question and where it applies.

use std::fmt::Write;
use std::process::ExitCode;

use anyhow::{Result, ensure};
use serde_json::Value;
use tacit::rules::{Check, Rule, Severity};

use super::output::{Style, WIDTH, rule_line};

pub fn run(rules: &[Rule], only: &[String]) -> Result<ExitCode> {
    for id in only {
        ensure!(
            rules.iter().any(|rule| rule.id == *id),
            "there is no rule {id:?}"
        );
    }
    let style = Style::detect();
    let shown: Vec<&Rule> = rules
        .iter()
        .filter(|rule| only.is_empty() || only.contains(&rule.id))
        .collect();
    let mut out = String::new();
    for rule in &shown {
        write_rule(&mut out, rule, &style)?;
    }
    out.push_str(&rule_line(&style));
    let count = match shown.len() {
        1 => "1 rule".to_string(),
        n => format!("{n} rules"),
    };
    out.push_str(&format!("\n\n{count}\n"));
    print!("{out}");
    Ok(ExitCode::SUCCESS)
}

fn write_rule(out: &mut String, rule: &Rule, style: &Style) -> Result<()> {
    let label = match rule.severity {
        Severity::Error => style.paint("1;31", "ERROR"),
        Severity::Warning => style.paint("1;33", "WARNING"),
    };
    writeln!(out, "{}", rule_line(style))?;
    writeln!(out, "{label}  {}", style.paint("1", &rule.id))?;
    for line in wrap(rule.question.trim(), WIDTH) {
        writeln!(out, "{line}")?;
    }
    writeln!(out)?;

    let mut fields: Vec<(&str, Vec<String>)> = Vec::new();
    if !rule.folder.is_empty() {
        fields.push(("folder", vec![format!("{}/", rule.folder)]));
    }
    if let Some(files) = &rule.written.files {
        fields.push(("files", vec![files.join(", ")]));
    }
    if let Some(languages) = &rule.written.languages {
        fields.push(("languages", vec![languages.join(", ")]));
    }
    if let Some(matches) = &rule.written.matches {
        fields.push(("match", block(matches)));
    }
    // With `match`, one question per match, with the code around it.
    let check = match (rule.check, rule.written.matches.is_some()) {
        (Check::File, false) => "each file",
        (Check::Function, false) => "each function",
        (Check::File, true) => "each match, with its file",
        (Check::Function, true) => "each match, with its function",
        (Check::Match, _) => "each match",
    };
    fields.push(("asks about", vec![check.to_string()]));
    fields.push((
        "reports",
        vec![format!(
            "at {} or more; {} to {} goes to review",
            percent(rule.report),
            percent(rule.escalate),
            percent(rule.report)
        )],
    ));

    let width = fields.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    for (name, lines) in fields {
        for (i, line) in lines.iter().enumerate() {
            let name = if i == 0 { name } else { "" };
            writeln!(out, "  {}  {line}", style.dim(&format!("{name:<width$}")))?;
        }
    }
    writeln!(out)?;
    Ok(())
}

fn percent(score: f64) -> String {
    format!("{:.0}%", score * 100.0)
}

/// Words on lines of at most `width` characters, unless a word is longer.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// An ast-grep rule as YAML: one line per top-level key, nested values inline.
fn block(value: &Value) -> Vec<String> {
    match value {
        Value::Object(map) => ordered(map)
            .into_iter()
            .map(|(key, value)| format!("{key}: {}", inline(value)))
            .collect(),
        other => vec![inline(other)],
    }
}

fn inline(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let fields: Vec<String> = ordered(map)
                .into_iter()
                .map(|(key, value)| format!("{key}: {}", inline(value)))
                .collect();
            format!("{{ {} }}", fields.join(", "))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(inline).collect();
            format!("[{}]", items.join(", "))
        }
        Value::String(text) => scalar(text),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

/// Keys in a fixed order, since the YAML's own order is not kept: what to
/// match first, then what it must contain or sit in. Keys it does not list come last, in alphabetical order.
fn ordered(map: &serde_json::Map<String, Value>) -> Vec<(&String, &Value)> {
    const ORDER: [&str; 16] = [
        "pattern", "kind", "regex", "nthChild", "range", "all", "any", "not", "matches", "inside",
        "has", "precedes", "follows", "field", "stopBy", "context",
    ];
    let rank = |key: &str| {
        ORDER
            .iter()
            .position(|known| *known == key)
            .unwrap_or(ORDER.len())
    };
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by(|(a, _), (b, _)| rank(a).cmp(&rank(b)).then(a.cmp(b)));
    entries
}

/// A string as YAML writes it: bare when that reads back the same, quoted otherwise.
fn scalar(text: &str) -> String {
    let bare = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
        && !matches!(text, "true" | "false" | "null" | "yes" | "no")
        && text.parse::<f64>().is_err();
    if bare {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wraps_at_word_boundaries() {
        assert_eq!(wrap("aa bb cc", 5), ["aa bb", "cc"]);
        assert_eq!(wrap("toolongword x", 4), ["toolongword", "x"]);
    }

    #[test]
    fn writes_match_rules_as_compact_yaml() {
        let rule = json!({
            "has": { "regex": "^\\[Http", "kind": "attribute_list" },
            "kind": "method_declaration",
        });
        assert_eq!(
            block(&rule),
            [
                "kind: method_declaration",
                "has: { kind: attribute_list, regex: '^\\[Http' }",
            ]
        );
        assert_eq!(inline(&json!(["a b", "it's"])), "['a b', 'it''s']");
    }
}
