//! Mistakes in tacit.yaml files, through the real `tacit` binary: each is
//! shown with the file, and the line or rule, and nothing is checked until
//! it is fixed.

use std::process::Command;

const SETTINGS: &str = "provider: typesafe\nmodel: jev-1.13.0\n";

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Run `tacit --replay` in `cwd` (relative to a new project holding `files`).
fn tacit_in(files: &[(&str, &str)], cwd: &str) -> Run {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_tacit"))
        .current_dir(dir.path().join(cwd))
        .args(["check", "--replay"])
        .env("NO_COLOR", "1")
        .env_remove("CI")
        .output()
        .unwrap();
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn tacit(files: &[(&str, &str)]) -> Run {
    tacit_in(files, ".")
}

/// One rule, after the settings.
fn with_rule(rule: &str) -> String {
    format!("{SETTINGS}rules:\n  - id: a\n{rule}")
}

/// The run failed before checking anything, and its output has each part of `expected`.
#[track_caller]
fn fails_with(run: &Run, expected: &[&str]) {
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    assert!(run.stdout.is_empty(), "nothing is checked: {}", run.stdout);
    for part in expected {
        assert!(
            run.stderr.contains(part),
            "missing {part:?} in:\n{}",
            run.stderr
        );
    }
}

#[test]
fn mistakes_in_the_yaml_are_shown_at_their_line() {
    for (rule, expected) in [
        ("", &["line 4 column 5: missing field `question`"][..]),
        (
            "    question: Q?\n    severty: error\n",
            &["line 6 column 5: unknown field `severty`", "severity"],
        ),
        (
            "    question: Q?\n    check: everything\n",
            &["unknown variant `everything`", "file, function, match"],
        ),
        (
            "    question: Q?\n    report: high\n",
            &["line 6 column 13"],
        ),
        (
            "    question: Does `x` do: this?\n",
            &["line 5 column 26", "--> tacit.yaml:5:26"],
        ),
        (
            "    question: Q?\n    languages: [python]\n    match: { knd: if_statement }\n",
            &["unknown field `knd`", "kind"],
        ),
    ] {
        fails_with(&tacit(&[("tacit.yaml", &with_rule(rule))]), expected);
    }
}

#[test]
fn mistakes_across_fields_name_the_rule() {
    for (rule, expected) in [
        (
            "    question: Q?\n    report: 0.8\n    escalate: 0.9\n",
            "rule `a`: `escalate` (0.9) is higher than `report` (0.8)",
        ),
        (
            "    question: Q?\n    match: { kind: if_statement }\n",
            "rule `a`: `match` needs `languages`",
        ),
        (
            "    question: Q?\n    check: match\n",
            "rule `a`: `check: match` needs `match`",
        ),
        (
            "    question: Q?\n    languages: [pyton]\n",
            "rule `a`: Tacit does not know the language `pyton`",
        ),
        (
            "    question: Q?\n    languages: [python]\n    match: { kind: function_item }\n",
            "`match` does not work for python",
        ),
        (
            "    question: Q?\n    examples: [{ file: nope.cs, expect: pass }]\n",
            "there is no example file `nope.cs`",
        ),
    ] {
        fails_with(&tacit(&[("tacit.yaml", &with_rule(rule))]), &[expected]);
    }
}

#[test]
fn settings_are_checked_too() {
    let rules = "rules:\n  - id: a\n    question: Q?\n";
    for (settings, expected) in [
        (
            "provider: typesafe\nmodel: jev-latest\n",
            "is a moving alias",
        ),
        (
            "provider: typesafe\nmodel: jev-1.13.0\nmaxCostUsd: -1\n",
            "`maxCostUsd` must be zero or more",
        ),
        (
            "provider: typesafe\nmodel: jev-1.13.0\nmaxParallelism: 0\n",
            "`maxParallelism` must be 1 or more",
        ),
        (
            "provider: typesafe\nmodel: jev-1.13.0\nbudget: 1\n",
            "unknown field `budget`",
        ),
        // There is no default provider.
        (
            "model: jev-1.13.0\n",
            "tacit.yaml needs `provider`, which serves the model: typesafe, cloudflare or foundry",
        ),
        ("provider: openai\nmodel: gpt\n", "unknown variant `openai`"),
        (
            "provider: cloudflare\nmodel: jev-1.13.0\n",
            "cloudflare has no decision model \"jev-1.13.0\"; use one of clef, clef-2, clef-flash, clef-omni",
        ),
        (
            "provider: foundry\nmodel: my-decision\nlongContext: true\n",
            "`longContext` is only for provider typesafe",
        ),
    ] {
        let yaml = format!("{settings}{rules}");
        fails_with(&tacit(&[("tacit.yaml", &yaml)]), &[expected]);
    }
}

#[test]
fn ids_must_be_unique_across_files() {
    let run = tacit(&[
        ("tacit.yaml", &with_rule("    question: Q?\n")),
        ("sub/tacit.yaml", "rules:\n  - id: a\n    question: Q?\n"),
    ]);
    fails_with(
        &run,
        &["sub/tacit.yaml: the rule id `a` is already used in tacit.yaml"],
    );
}

#[test]
fn a_subfolder_tacit_yaml_has_only_rules() {
    let run = tacit(&[
        ("tacit.yaml", &with_rule("    question: Q?\n")),
        (
            "sub/tacit.yaml",
            "maxCostUsd: 1\nrules:\n  - id: b\n    question: Q?\n",
        ),
    ]);
    fails_with(
        &run,
        &["sub/tacit.yaml: `maxCostUsd` can only be set in the top-level tacit.yaml"],
    );
}

#[test]
fn subfolder_rules_only_apply_in_their_folder() {
    let files = [
        (
            "tacit.yaml",
            with_rule("    question: Q?\n    files: ['*.py']\n"),
        ),
        (
            "sub/tacit.yaml",
            "rules:\n  - id: b\n    question: Q?\n    files: ['*.py']\n".into(),
        ),
        ("a.py", "def f():\n    pass\n".into()),
        ("sub/b.py", "def g():\n    pass\n".into()),
    ];
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (*a, b.as_str())).collect();
    let run = tacit(&files);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    // Rule `a` finds f, rule `b` finds g; `*.py` does not cross folders.
    assert!(
        run.stdout
            .contains("Not judged: 2 candidates (not in the cache)."),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("with 2 rules"), "{}", run.stdout);

    // From the subfolder, Tacit finds the top-level tacit.yaml above it.
    let run = tacit_in(&files, "sub");
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stdout
            .contains("Not judged: 1 candidate (not in the cache)."),
        "{}",
        run.stdout
    );
}

#[test]
fn a_subfolder_with_a_model_is_a_separate_project() {
    let other = format!("{SETTINGS}rules:\n  - id: b\n    question: Q?\n");
    let run = tacit(&[
        ("tacit.yaml", &with_rule("    question: Q?\n")),
        ("other/tacit.yaml", &other),
        ("other/b.py", "def g():\n    pass\n"),
    ]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stdout.contains("on 0 files with 1 rule"),
        "{}",
        run.stdout
    );
}

#[test]
fn says_what_to_create_when_there_is_no_tacit_yaml() {
    let run = tacit(&[("readme.txt", "")]);
    fails_with(&run, &["there is no tacit.yaml in", "model: jev-1.13.0"]);

    let run = tacit_in(&[("sub/tacit.yaml", "rules: []\n")], "sub");
    fails_with(
        &run,
        &["has no `model`", "The top-level tacit.yaml needs `model`"],
    );
}
