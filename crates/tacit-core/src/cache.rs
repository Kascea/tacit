//! One small JSON file per judgment, so CI can cache the directory.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The raw model output. Thresholds are applied later, so changing them does
/// not need a new call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judgment {
    pub model: String,
    pub question: String,
    pub probability: f64,
}

pub struct Cache {
    dir: PathBuf,
}

/// Identifies a judgment by everything that can change the answer.
pub fn key(model: &str, question: &str, state: &Value) -> String {
    // A JSON array keeps the parts apart, and serde_json sorts object keys.
    let input = serde_json::json!([model, question, state]).to_string();
    Sha256::digest(input.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Cache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(&key[..2]).join(format!("{key}.json"))
    }

    pub fn get(&self, key: &str) -> Result<Option<Judgment>> {
        let path = self.path(key);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("damaged cache entry {}; delete it", path.display()))
                .map(Some),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn put(&self, key: &str, judgment: &Judgment) -> Result<()> {
        let path = self.path(key);
        let dir = path.parent().unwrap_or(Path::new("."));
        (|| -> Result<()> {
            std::fs::create_dir_all(dir)?;
            // Rename into place so an interrupted run leaves no half-written entry.
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(&serde_json::to_vec_pretty(judgment)?)?;
            file.persist(&path)?;
            Ok(())
        })()
        .with_context(|| format!("cannot write {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_depends_on_model_question_and_state() {
        let base = key("m", "q", &json!({"a": 1, "b": 2}));
        assert_eq!(base, key("m", "q", &json!({"b": 2, "a": 1})));
        assert_ne!(base, key("m2", "q", &json!({"a": 1, "b": 2})));
        assert_ne!(base, key("m", "q2", &json!({"a": 1, "b": 2})));
        assert_ne!(base, key("m", "q", &json!({"a": 1, "b": 3})));
    }

    #[test]
    fn stores_and_returns_judgments() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("judgments"));
        let key = key("m", "q", &json!("s"));
        assert_eq!(cache.get(&key).unwrap(), None);
        let judgment = Judgment {
            model: "m".into(),
            question: "q".into(),
            probability: 0.91,
        };
        cache.put(&key, &judgment).unwrap();
        assert_eq!(cache.get(&key).unwrap(), Some(judgment));
    }
}
