//! `tacit init`: write a starter tacit.yaml in the current folder.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use tacit::project::FILE_NAME;

const STARTER: &str = "\
# yaml-language-server: $schema=https://raw.githubusercontent.com/Kascea/tacit/main/tacit.schema.json
# Settings, then the rules. Paths are relative to this folder.
model: jev-1.13.0 # always pinned, never \"latest\"
maxCostUsd: 0.50 # stop before a run would cost more

# A rule without `files` or `languages` applies to every text file in the repo.
rules:
  - id: comment-matches-code
    question: Is any comment in `code` wrong about what the code next to it does?
    message: This comment may not match what the code does
    report: 0.7

  # Another rule to copy. Phrase the question so that yes means the problem is there.
  # - id: my-rule
  #   question: Does `code` <the problem>?
  #   message: <what to show in the report>
  #   severity: error                     # fails the run; leave out for a warning
  #   files: ['src/**']                   # leave out to check every file
";

/// Lines the folder's .gitignore needs: the answers cache, and the API key.
const IGNORED: [&str; 2] = [".tacit/", ".env"];

pub fn run(dir: &Path) -> Result<()> {
    let path = dir.join(FILE_NAME);
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    fs::write(&path, STARTER).with_context(|| format!("cannot write {}", path.display()))?;
    println!("Created {FILE_NAME}");

    let gitignore = dir.join(".gitignore");
    let existing = fs::read_to_string(&gitignore).unwrap_or_default();
    let missing: Vec<&str> = IGNORED
        .into_iter()
        .filter(|line| !existing.lines().any(|have| have.trim() == *line))
        .collect();
    if !missing.is_empty() {
        let mut text = existing;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        for line in &missing {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(&gitignore, text)
            .with_context(|| format!("cannot write {}", gitignore.display()))?;
        println!("Added {} to .gitignore", missing.join(" and "));
    }

    if let Some(parent) = dir
        .ancestors()
        .skip(1)
        .find(|folder| folder.join(FILE_NAME).is_file())
    {
        println!(
            "Note: {} also has a {FILE_NAME}. This folder is now a separate project with its own settings.",
            parent.display()
        );
    }

    println!(
        "\nNext:\n  \
         1. Put your key in .env:  TYPESAFE_API_KEY=...\n  \
         2. Run:                   tacit"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tacit::project::Project;

    #[test]
    fn starter_loads_and_gitignore_is_updated() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "/target").unwrap();
        run(dir.path()).unwrap();

        let project = Project::load(&dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(project.rules.len(), 1);
        let gitignore = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert_eq!(gitignore, "/target\n.tacit/\n.env\n");

        // Never overwrites, and the .gitignore lines are not added twice.
        assert!(run(dir.path()).is_err());
        fs::remove_file(dir.path().join(FILE_NAME)).unwrap();
        run(dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
            gitignore
        );
    }
}
