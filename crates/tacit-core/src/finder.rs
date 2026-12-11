//! Finds the code each rule asks about.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ast_grep_core::Language;
use ast_grep_language::{LanguageExt, SupportLang};
use globset::GlobSet;
use ignore::WalkBuilder;
use serde_json::json;

use crate::candidate::{Candidate, Position, Range};
use crate::function::{SyntaxNode, comment_of, is_function};
use crate::rule::{Check, Rule};

#[derive(Default)]
pub struct Found {
    pub candidates: Vec<Candidate>,
    /// Files at least one rule applies to.
    pub files_scanned: usize,
}

/// Walk `paths` (honoring .gitignore) and collect what every rule asks about.
/// Excluded files are never opened. `root` must be canonical.
pub fn find_candidates(
    root: &Path,
    paths: &[PathBuf],
    rules: &[Rule],
    excluded: &GlobSet,
    other_projects: &[PathBuf],
) -> Result<Found> {
    let mut files = BTreeMap::new();
    for path in paths {
        // Resolving symlinks here keeps the privacy globs meaningful.
        let path = root
            .join(path)
            .canonicalize()
            .with_context(|| format!("cannot read {}", path.display()))?;
        let skip = other_projects.to_vec();
        let walk = WalkBuilder::new(path)
            .filter_entry(move |entry| !skip.iter().any(|other| entry.path() == other))
            .build();
        for entry in walk {
            let entry = entry?;
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let file = relative_to_root(root, entry.path())?;
            if !excluded.is_match(&file) {
                files.insert(file, SupportLang::from_path(entry.path()));
            }
        }
    }

    let mut found = Found::default();
    for (file, language) in files {
        let rules: Vec<&Rule> = rules
            .iter()
            .filter(|rule| rule.applies_to(&file, language))
            .collect();
        if rules.is_empty() {
            continue;
        }
        let bytes =
            std::fs::read(root.join(&file)).with_context(|| format!("cannot read {file}"))?;
        // Not text we can send (for example UTF-16 or a binary file).
        let Ok(source) = String::from_utf8(bytes) else {
            continue;
        };
        found.files_scanned += 1;
        find_in_file(&file, language, &source, &rules, &mut found.candidates);
    }
    Ok(found)
}

fn find_in_file(
    file: &str,
    language: Option<SupportLang>,
    source: &str,
    rules: &[&Rule],
    candidates: &mut Vec<Candidate>,
) {
    let tree = language.map(|language| (language, language.ast_grep(source)));
    for rule in rules {
        let matcher = tree
            .as_ref()
            .and_then(|(language, tree)| Some((tree, rule.matcher(*language)?)));
        if let Some((tree, matcher)) = matcher {
            for matched in tree.root().find_all(matcher) {
                candidates.extend(around_match(rule, file, source, matched.get_node()));
            }
        } else if rule.check == Check::File {
            candidates.extend(whole_file(rule, file, source));
        } else if let Some((_, tree)) = &tree {
            let root = tree.root();
            let functions = root.dfs().filter(is_function);
            candidates.extend(functions.filter_map(|node| one_function(rule, file, source, &node)));
        }
    }
}

fn whole_file(rule: &Rule, file: &str, source: &str) -> Option<Candidate> {
    if source.trim().is_empty() {
        return None;
    }
    let start = Position { line: 1, col: 1 };
    Some(Candidate {
        rule: rule.id.clone(),
        file: file.to_string(),
        name: None,
        range: first_line(start, source),
        lines: (1, source.lines().count()),
        state: json!({ "code": source }),
    })
}

fn one_function(rule: &Rule, file: &str, source: &str, node: &SyntaxNode) -> Option<Candidate> {
    let comment = comment_of(node, source);
    if rule.check == Check::CommentedFunction && comment.is_none() {
        return None;
    }
    let mut candidate = Candidate {
        rule: rule.id.clone(),
        file: file.to_string(),
        name: name_of(node),
        range: highlight(node),
        lines: (node.start_pos().line() + 1, node.end_pos().line() + 1),
        state: json!({ "code": node.text() }),
    };
    if let Some(comment) = comment {
        candidate.state["comment"] = comment.text.into();
        candidate.lines.0 = comment.first_line;
    }
    Some(candidate)
}

/// A `match` picks the spot; `check` says how much around it to send. `None`
/// when the match is not inside what `check` asks for.
fn around_match(rule: &Rule, file: &str, source: &str, matched: &SyntaxNode) -> Option<Candidate> {
    let lines = (matched.start_pos().line() + 1, matched.end_pos().line() + 1);
    let mut candidate = match rule.check {
        Check::Match => Candidate {
            rule: rule.id.clone(),
            file: file.to_string(),
            name: None,
            range: highlight(matched),
            lines,
            state: json!({ "code": matched.text() }),
        },
        Check::File => whole_file(rule, file, source)?,
        Check::Function | Check::CommentedFunction => {
            let function = std::iter::once(matched.clone())
                .chain(matched.ancestors())
                .find(is_function)?;
            let candidate = one_function(rule, file, source, &function)?;
            if function.range() == matched.range() {
                return Some(candidate);
            }
            candidate
        }
    };
    if rule.check != Check::Match {
        candidate.state["match"] = matched.text().into();
        candidate.range = highlight(matched);
        candidate.lines = lines;
    }
    // Not only declarations have a name: in C#, `task.Result` is named `Result`.
    let function = std::iter::once(matched.clone())
        .chain(matched.ancestors())
        .find(is_function);
    candidate.name = name_of(function.as_ref().unwrap_or(matched));
    Some(candidate)
}

/// The form the globs are matched against: relative to the root, with `/`
/// separators. A file outside the root is an error, because no privacy glob
/// could cover it.
fn relative_to_root(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("{} is outside {}", path.display(), root.display()))?;
    let parts: Option<Vec<&str>> = relative.iter().map(|part| part.to_str()).collect();
    let parts = parts.with_context(|| format!("{} is not valid UTF-8", path.display()))?;
    Ok(parts.join("/"))
}

fn name_of(node: &SyntaxNode) -> Option<String> {
    Some(node.field("name")?.text().into_owned())
}

/// Point at the name of a declaration, or else at the first line of the node.
fn highlight(node: &SyntaxNode) -> Range {
    let target = node.field("name").unwrap_or_else(|| node.clone());
    let start = target.start_pos();
    let start = Position {
        line: start.line() + 1,
        col: start.column(&target) + 1,
    };
    first_line(start, &target.text())
}

fn first_line(start: Position, text: &str) -> Range {
    let width = text.lines().next().unwrap_or("").chars().count().max(1);
    Range {
        start,
        end: Position {
            line: start.line,
            col: start.col + width,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run one rule over one file.
    fn find(rule: &str, file: &str, source: &str) -> Vec<Candidate> {
        let rule = Rule::parse(&format!("id: r\nquestion: Q?\n{rule}\n")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join(file), source).unwrap();
        find_candidates(&root, &[".".into()], &[rule], &GlobSet::empty(), &[])
            .unwrap()
            .candidates
    }

    #[test]
    fn one_rule_finds_commented_functions_in_every_language() {
        for (file, source, comment, code) in [
            ("a.sh", "# Doc.\nf() { echo 1; }\n", "# Doc.", "f() {"),
            (
                "a.c",
                "// Doc.\nint f(int a) { return a; }\n",
                "// Doc.",
                "int f(",
            ),
            (
                "a.cpp",
                "struct A {\n  // Doc.\n  int m() { return 1; }\n};\n",
                "// Doc.",
                "int m(",
            ),
            (
                "a.cs",
                "class A {\n  /// Doc.\n  [Pure]\n  int F() { return 1; }\n}\n",
                "/// Doc.",
                "[Pure]",
            ),
            (
                "a.dart",
                "/// Doc.\nint f(int a) { return a; }\n",
                "/// Doc.",
                "int f(",
            ),
            (
                "a.ex",
                "defmodule A do\n  # Doc.\n  def f(a) do\n    a\n  end\nend\n",
                "# Doc.",
                "def f(",
            ),
            (
                "a.go",
                "package a\n\n// Doc.\nfunc (a A) m() {}\n",
                "// Doc.",
                "func (a A)",
            ),
            (
                "a.hs",
                "-- Doc.\nf :: Int -> Int\nf x = x + 1\n",
                "-- Doc.",
                "f x =",
            ),
            (
                "a.java",
                "class A {\n  /** Doc. */\n  @Override\n  int m() { return 1; }\n}\n",
                "/** Doc. */",
                "@Override",
            ),
            (
                "a.js",
                "// Doc.\nexport const f = () => 1;\n",
                "// Doc.",
                "f = () => 1",
            ),
            (
                "a.kt",
                "// Doc.\nfun f(): Int { return 1 }\n",
                "// Doc.",
                "fun f(",
            ),
            (
                "a.lua",
                "-- Doc.\nlocal function f() end\n",
                "-- Doc.",
                "local function f(",
            ),
            (
                "a.php",
                "<?php\n// Doc.\nfunction f() { return 1; }\n",
                "// Doc.",
                "function f(",
            ),
            (
                "a.py",
                "# Doc.\n@dec\ndef f():\n    return 1\n",
                "# Doc.",
                "def f(",
            ),
            (
                "b.py",
                "class A:\n    def m(self):\n        \"\"\"Doc.\"\"\"\n        return 1\n",
                "\"\"\"Doc.\"\"\"",
                "def m(",
            ),
            (
                "a.rb",
                "class A\n  # Doc.\n  def m\n    1\n  end\nend\n",
                "# Doc.",
                "def m",
            ),
            (
                "a.rs",
                "/// Doc.\n#[inline]\nfn f() {}\n",
                "/// Doc.",
                "fn f(",
            ),
            (
                "a.scala",
                "object A {\n  // Doc.\n  def f(a: Int): Int = a + 1\n}\n",
                "// Doc.",
                "def f(",
            ),
            (
                "a.sol",
                "contract A {\n  // Doc.\n  function f() public { }\n}\n",
                "// Doc.",
                "function f(",
            ),
            (
                "a.swift",
                "// Doc.\nfunc f() -> Int { return 1 }\n",
                "// Doc.",
                "func f(",
            ),
            (
                "a.ts",
                "class A {\n  // Doc.\n  private m(): void {}\n}\n",
                "// Doc.",
                "private m(",
            ),
            (
                "a.tsx",
                "// Doc.\nexport function F() { return <p />; }\n",
                "// Doc.",
                "function F(",
            ),
            (
                "a.zig",
                "// Doc.\nfn f() u32 { return 1; }\n",
                "// Doc.",
                "fn f(",
            ),
        ] {
            let found = find("check: commented-function", file, source);
            assert_eq!(found.len(), 1, "{file}");
            assert_eq!(found[0].state["comment"], comment, "{file}");
            let sent = found[0].state["code"].as_str().unwrap();
            assert!(sent.starts_with(code), "{file}: {sent}");
        }
    }

    #[test]
    fn functions_without_a_comment_are_only_skipped_when_asked() {
        let source = "x = 1  # not about f\ndef f(): pass\n\n# License\n\ndef g(): pass\n";
        assert_eq!(find("check: function", "a.py", source).len(), 2);
        assert!(find("check: commented-function", "a.py", source).is_empty());
    }

    #[test]
    fn inline_callbacks_are_part_of_the_function_around_them() {
        let source = "const f = () => [1].map((x) => x);\nconst n = 1;\n";
        let found = find("", "a.ts", source);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].range.start, Position { line: 1, col: 7 });
    }

    #[test]
    fn whole_files_need_no_known_language() {
        let found = find(
            "check: file\nfiles: ['*.sql']",
            "a.sql",
            "DROP TABLE a;\n\n-- x\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].lines, (1, 3));
        assert_eq!(found[0].state, json!({ "code": "DROP TABLE a;\n\n-- x\n" }));
    }

    #[test]
    fn a_match_points_at_the_spot_and_sends_what_check_asks_for() {
        let source = "# Doc.\ndef f(a):\n    if a:\n        return 1\n\nif f(1):\n    pass\n";
        let rule = "languages: [python]\nmatch: { kind: if_statement }\ncheck: ";
        let found = find(&format!("{rule}function"), "a.py", source);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].lines, (3, 4));
        assert_eq!(found[0].name.as_deref(), Some("f"));
        let state = &found[0].state;
        assert_eq!(state["comment"], "# Doc.");
        assert_eq!(state["match"], "if a:\n        return 1");
        assert!(state["code"].as_str().unwrap().starts_with("def f("));

        let found = find(&format!("{rule}match"), "a.py", source);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].state, json!({ "code": "if f(1):\n    pass" }));
    }

    #[test]
    fn changing_a_comment_counts_as_changing_its_function() {
        let found = find("", "a.rs", "/// Doc.\n/// More.\nfn f() {\n}\n");
        assert_eq!(found[0].lines, (1, 4));
        assert_eq!(found[0].range.start, Position { line: 3, col: 4 });
    }

    #[test]
    fn excluded_files_and_files_outside_the_root_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        std::fs::create_dir_all(root.join("secret")).unwrap();
        std::fs::write(root.join("secret/a.ts"), "function f() {}").unwrap();
        std::fs::write(root.join("../b.ts"), "function f() {}").unwrap();
        let rules = [Rule::parse("id: r\nquestion: Q?\n").unwrap()];
        let mut globs = globset::GlobSetBuilder::new();
        globs.add(globset::Glob::new("secret/**").unwrap());
        let globs = globs.build().unwrap();
        let found = find_candidates(&root, &["secret/a.ts".into()], &rules, &globs, &[]).unwrap();
        assert_eq!(found.files_scanned, 0);
        assert!(find_candidates(&root, &["../b.ts".into()], &rules, &globs, &[]).is_err());
    }
}
