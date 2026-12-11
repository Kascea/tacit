//! YAML that remembers where each value is, so that every mistake in a
//! tacit.yaml can be shown at its line.

use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_saphyr::{MergeKeyPolicy, Options, SnippetMode, Spanned};

#[derive(Debug, Clone)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<Node>),
    Map(Vec<(Node, Node)>),
}

/// A value and the bytes of the file it came from.
#[derive(Debug, Clone)]
pub struct Node {
    pub value: Value,
    pub start: usize,
    pub len: usize,
}

/// A file that is not valid YAML: where, and why.
#[derive(Debug)]
pub struct SyntaxError {
    pub start: usize,
    pub message: String,
}

pub fn parse(text: &str) -> Result<Node, SyntaxError> {
    let mut options = Options::default();
    // YAML 1.2: `on`, `yes` and `n` are text, not booleans.
    options.strict_booleans = true;
    options.merge_keys = MergeKeyPolicy::AsOrdinary;
    options.reject_unsupported_tags = true;
    match serde_saphyr::from_str_with_options::<Option<Node>>(text, options) {
        Ok(Some(node)) => Ok(node),
        Ok(None) => Ok(Node {
            value: Value::Null,
            start: 0,
            len: 0,
        }),
        Err(error) => {
            let start = error.location().map_or(0, |location| {
                offset_of(text, location.line() as usize, location.column() as usize)
            });
            let message = error.render_with_options(serde_saphyr::render_options! {
                snippets: SnippetMode::Off,
            });
            Err(SyntaxError {
                start: start.min(text.len()),
                message: without_location(&message),
            })
        }
    }
}

/// The byte offset of a 1-based line and column, which counts characters.
fn offset_of(text: &str, line: usize, column: usize) -> usize {
    let line_start: usize = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum();
    let rest = &text[line_start.min(text.len())..];
    let line = rest.split('\n').next().unwrap_or("");
    line_start
        + line
            .char_indices()
            .nth(column.saturating_sub(1))
            .map_or(line.len(), |(index, _)| index)
}

/// serde-saphyr adds the position to its messages; Tacit shows it in the snippet.
fn without_location(message: &str) -> String {
    let message = message.lines().next().unwrap_or(message).trim();
    let message = message.strip_prefix("error: ").unwrap_or(message);
    let message = match message.split_once(": ") {
        Some((at, rest)) if at.starts_with("line ") => rest,
        _ => message,
    };
    match message.rfind(" at line ") {
        Some(index) => &message[..index],
        None => message,
    }
    .to_string()
}

impl Node {
    /// What the value is, in the words of an error message.
    pub fn describe(&self) -> String {
        match &self.value {
            Value::Null => "empty".into(),
            Value::Bool(value) => format!("`{value}`"),
            Value::Int(value) => format!("the number {value}"),
            Value::Float(value) => format!("the number {value}"),
            Value::Str(value) if value.is_empty() => "empty text".into(),
            Value::Str(value) => format!("the text {value:?}"),
            Value::Seq(_) => "a list".into(),
            Value::Map(_) => "a mapping (`key: value` lines)".into(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match &self.value {
            Value::Str(value) => Some(value),
            _ => None,
        }
    }

    /// For ast-grep, which takes its rules through serde.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as Json;
        match &self.value {
            Value::Null => Json::Null,
            Value::Bool(value) => Json::Bool(*value),
            Value::Int(value) => Json::from(*value),
            Value::Float(value) => Json::from(*value),
            Value::Str(value) => Json::from(value.as_str()),
            Value::Seq(items) => Json::Array(items.iter().map(Node::to_json).collect()),
            Value::Map(entries) => Json::Object(
                entries
                    .iter()
                    .map(|(key, value)| (key.key_text(), value.to_json()))
                    .collect(),
            ),
        }
    }

    /// A mapping key as text, whatever its type.
    pub fn key_text(&self) -> String {
        match &self.value {
            Value::Str(value) => value.clone(),
            Value::Int(value) => value.to_string(),
            Value::Float(value) => value.to_string(),
            Value::Bool(value) => value.to_string(),
            _ => String::new(),
        }
    }

    /// This node and every node inside it.
    pub fn walk(&self) -> Vec<&Node> {
        let mut nodes = vec![self];
        match &self.value {
            Value::Seq(items) => nodes.extend(items.iter().flat_map(Node::walk)),
            Value::Map(entries) => {
                for (key, value) in entries {
                    nodes.extend(key.walk());
                    nodes.extend(value.walk());
                }
            }
            _ => {}
        }
        nodes
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let spanned = Spanned::<Value>::deserialize(deserializer)?;
        let span = spanned.referenced.span();
        Ok(Node {
            value: spanned.value,
            start: span.byte_offset().unwrap_or(0) as usize,
            len: span.byte_len().unwrap_or(0) as usize,
        })
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ValueVisitor)
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any YAML value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Int(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(i64::try_from(value).map_or(Value::Float(value as f64), Value::Int))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Value::Float(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::Str(value.to_string()))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::Str(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        Value::deserialize(deserializer)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<Node>()? {
            items.push(item);
        }
        Ok(Value::Seq(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry::<Node, Node>()? {
            entries.push(entry);
        }
        Ok(Value::Map(entries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at<'a>(text: &'a str, node: &Node) -> &'a str {
        &text[node.start..node.start + node.len]
    }

    #[test]
    fn remembers_where_each_value_is() {
        let text = "model: jev-1.13.0\nrules:\n  - id: a\n    report: 0.7\n    files: ['src/**', \"é/**\"]\n";
        let root = parse(text).unwrap();
        let Value::Map(entries) = &root.value else {
            panic!()
        };
        assert_eq!(at(text, &entries[0].0), "model");
        assert_eq!(at(text, &entries[0].1), "jev-1.13.0");
        let Value::Seq(rules) = &entries[1].1.value else {
            panic!()
        };
        let Value::Map(rule) = &rules[0].value else {
            panic!()
        };
        assert!(matches!(rule[1].1.value, Value::Float(f) if f == 0.7));
        assert_eq!(at(text, &rule[1].1), "0.7");
        let Value::Seq(files) = &rule[2].1.value else {
            panic!()
        };
        assert_eq!(at(text, &files[1]), "\"é/**\"");
        assert_eq!(text[rules[0].start..].lines().next(), Some("id: a"));
    }

    #[test]
    fn syntax_errors_say_where() {
        let text = "id: é\nquestion: Does `x` do: this?\n";
        let error = parse(text).unwrap_err();
        assert_eq!(&text[error.start..error.start + 2], ": ", "{error:?}");
        assert!(!error.message.contains("line"), "{error:?}");
        assert!(parse("").is_ok());
        assert!(parse("on: yes").unwrap().walk()[2].as_str() == Some("yes"));
    }
}
