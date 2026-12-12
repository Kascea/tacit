//! `--changed <ref>`: which lines differ from a git ref.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::rules::candidate::Candidate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hunk {
    start: usize,
    /// Zero when lines were only removed, after line `start`.
    count: usize,
}

#[derive(Debug, Default)]
pub struct ChangedLines {
    hunks: HashMap<String, Vec<Hunk>>,
}

impl ChangedLines {
    /// Compare the working tree with the point where it branched off
    /// `reference`. Untracked files count as changed.
    pub fn since(root: &Path, reference: &str) -> Result<Self> {
        let diff = git(
            root,
            &[
                "-c",
                "core.quotePath=false",
                "diff",
                "--merge-base",
                "--unified=0",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--end-of-options",
                reference,
                "--",
            ],
        )?;
        let mut changed = Self::parse(&diff)?;
        let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
        for file in untracked.split('\0').filter(|file| !file.is_empty()) {
            let everything = Hunk {
                start: 1,
                count: usize::MAX - 1,
            };
            changed.hunks.insert(file.to_string(), vec![everything]);
        }
        Ok(changed)
    }

    fn parse(diff: &str) -> Result<Self> {
        let mut hunks: HashMap<String, Vec<Hunk>> = HashMap::new();
        let mut file = None;
        let mut lines = diff.lines();
        while let Some(line) = lines.next() {
            if let Some(path) = line.strip_prefix("+++ ") {
                // Git adds a tab after names that contain spaces.
                let path = path.trim_end_matches('\t');
                file = match path.strip_prefix("b/") {
                    Some(path) => Some(path.to_string()),
                    None if path == "/dev/null" => None,
                    None => bail!("cannot read the file name {path} in the git diff"),
                };
            } else if let Some(header) = line.strip_prefix("@@ -") {
                let (removed, added) = parse_header(header)
                    .with_context(|| format!("unexpected git diff line {line:?}"))?;
                if let Some(file) = &file {
                    hunks.entry(file.clone()).or_default().push(added);
                }
                // Skip the content, which may itself look like a header.
                let mut left = removed.count + added.count;
                while left > 0 {
                    match lines.next() {
                        Some(line) if line.starts_with('\\') => {}
                        Some(_) => left -= 1,
                        None => bail!("the git diff ended early"),
                    }
                }
            }
        }
        Ok(Self { hunks })
    }

    pub fn touches(&self, candidate: &Candidate) -> bool {
        let (first, last) = candidate.lines;
        self.hunks.get(&candidate.file).is_some_and(|hunks| {
            hunks.iter().any(|hunk| match hunk.count {
                0 => first <= hunk.start && hunk.start < last,
                count => first < hunk.start + count && hunk.start <= last,
            })
        })
    }
}

/// Parse `12,3 +14,2 @@ ...` into the removed and added ranges.
fn parse_header(header: &str) -> Option<(Hunk, Hunk)> {
    let mut parts = header.split(' ');
    let hunk = |text: &str| {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        Some(Hunk {
            start: start.parse().ok()?,
            count: count.parse().ok()?,
        })
    };
    Some((
        hunk(parts.next()?)?,
        hunk(parts.next()?.strip_prefix('+')?)?,
    ))
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .context("cannot run git")?;
    if !output.status.success() {
        bail!(
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    // Only names and line numbers are used, so content in other encodings is fine.
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::candidate::{Position, Range};

    fn touches(changed: &ChangedLines, file: &str, lines: (usize, usize)) -> bool {
        let at = Position {
            line: lines.0,
            col: 1,
        };
        changed.touches(&Candidate {
            first_line: lines.0,
            rule: "r".into(),
            file: file.into(),
            name: None,
            range: Range { start: at, end: at },
            lines,
            state: serde_json::Value::Null,
            focus: None,
        })
    }

    #[test]
    fn maps_hunks_to_lines() {
        let diff = "\
diff --git a/my file.ts b/my file.ts
--- a/my file.ts\t
+++ b/my file.ts\t
@@ -1,0 +2,2 @@ context
+++ b/decoy.ts
+x
@@ -20,3 +22,0 @@
-a
-b
-c
";
        let changed = ChangedLines::parse(diff).unwrap();
        assert!(!changed.hunks.contains_key("decoy.ts"));
        for (lines, expected) in [
            ((1, 1), false),
            ((3, 9), true),
            ((4, 9), false),
            ((20, 22), false), // the removal came right after this code
            ((20, 23), true),  // the removal was inside this code
            ((23, 30), false),
        ] {
            assert_eq!(
                touches(&changed, "my file.ts", lines),
                expected,
                "{lines:?}"
            );
        }
    }

    #[test]
    fn compares_the_working_tree_with_a_ref() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.ts"), "one\ntwo\nthree\n").unwrap();
        git(root, &["init", "-q"]).unwrap();
        git(root, &["add", "."]).unwrap();
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let commit = ["-c", "commit.gpgsign=false", "commit", "-qm", "base"];
        git(root, &[&identity[..], &commit[..]].concat()).unwrap();
        std::fs::write(root.join("a.ts"), "one\nTWO\nthree\n").unwrap();
        std::fs::write(root.join("new.ts"), "x\n").unwrap();

        let changed = ChangedLines::since(root, "HEAD").unwrap();
        assert!(touches(&changed, "a.ts", (2, 2)));
        assert!(!touches(&changed, "a.ts", (3, 3)));
        assert!(touches(&changed, "new.ts", (1, 1)));
        assert!(ChangedLines::since(root, "no-such-ref").is_err());
    }
}
