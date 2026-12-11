//! Mistakes in tacit.yaml files, through the real `tacit` binary: each is
//! shown at its line with what was expected, all of them in one run, and
//! nothing is checked until they are fixed.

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
        .arg("--replay")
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
fn a_missing_question_says_what_every_rule_needs() {
    let run = tacit(&[("tacit.yaml", &with_rule(""))]);
    fails_with(
        &run,
        &[
            "rule `a`: this rule has no `question`",
            "[tacit.yaml:4:5]",
            "every rule needs `id` and `question`, for example:",
        ],
    );
}

#[test]
fn a_misspelled_field_gets_the_closest_name() {
    let run = tacit(&[(
        "tacit.yaml",
        &with_rule("    question: Q?\n    severty: error\n"),
    )]);
    fails_with(
        &run,
        &[
            "rule `a`: unknown field `severty`",
            "[tacit.yaml:6:5]",
            "did you mean `severity`?",
            "a rule can have: id, question,",
        ],
    );
}

#[test]
fn a_wrong_type_says_what_was_expected() {
    let run = tacit(&[(
        "tacit.yaml",
        &with_rule("    question: Q?\n    report: high\n"),
    )]);
    fails_with(
        &run,
        &[
            r#"`report` must be a number from 0 to 1, but it is the text "high""#,
            "[tacit.yaml:6:13]",
        ],
    );
    let run = tacit(&[(
        "tacit.yaml",
        &with_rule("    question: Q?\n    report: 1.5\n"),
    )]);
    fails_with(&run, &["`report` must be a number from 0 to 1, not 1.5"]);
}

#[test]
fn a_wrong_choice_lists_the_right_ones() {
    let run = tacit(&[(
        "tacit.yaml",
        &with_rule("    question: Q?\n    check: functions\n"),
    )]);
    fails_with(
        &run,
        &[
            "`check` must be one of file, function, match, not `functions`",
            "[tacit.yaml:6:12]",
            "did you mean `function`?",
        ],
    );
    let rule = "    question: Q?\n    examples:\n      - { file: tacit.yaml, expect: maybe }\n";
    let run = tacit(&[("tacit.yaml", &with_rule(rule))]);
    fails_with(
        &run,
        &[
            "`expect` must be one of report, pass, not `maybe`",
            "[tacit.yaml:7:37]",
        ],
    );
}

#[test]
fn an_unknown_language_lists_the_known_ones() {
    let rule = "    question: Q?\n    languages: [python, csharpp]\n";
    let run = tacit(&[("tacit.yaml", &with_rule(rule))]);
    fails_with(
        &run,
        &[
            "Tacit does not know the language `csharpp`",
            "[tacit.yaml:6:25]",
            "did you mean `csharp`?",
            "Tacit knows: bash, c, cpp, csharp,",
        ],
    );
}

#[test]
fn invalid_yaml_is_shown_where_it_breaks() {
    let run = tacit(&[(
        "tacit.yaml",
        &with_rule("    question: Does `x` do: this?\n"),
    )]);
    fails_with(
        &run,
        &[
            "this is not valid YAML: mapping values are not allowed in this context",
            "[tacit.yaml:5:26]",
            "must be in quotes",
        ],
    );
}

#[test]
fn a_mistake_inside_match_is_shown_at_its_key() {
    let rule =
        "    question: Q?\n    languages: [csharp]\n    match:\n      knd: await_expression\n";
    let run = tacit(&[("tacit.yaml", &with_rule(rule))]);
    fails_with(
        &run,
        &[
            "rule `a`: invalid `match`: unknown field `knd`",
            "[tacit.yaml:8:7]",
            "expected one of `pattern`, `kind`,",
        ],
    );
}

#[test]
fn checks_across_fields_point_at_a_line() {
    let rule = "    question: Q?\n    match: { kind: x }\n";
    let run = tacit(&[("tacit.yaml", &with_rule(rule))]);
    fails_with(
        &run,
        &[
            "`match` needs `languages`",
            "[tacit.yaml:6:5]",
            "add the languages it is written for",
        ],
    );

    let rule = "    question: Q?\n    report: 0.5\n    escalate: 0.7\n";
    let run = tacit(&[("tacit.yaml", &with_rule(rule))]);
    fails_with(
        &run,
        &[
            "`escalate` (0.7) is higher than `report` (0.5)",
            "[tacit.yaml:7:15]",
        ],
    );

    let rule = "    question: Q?\n    check: function\n    languages: [json]\n";
    let run = tacit(&[("tacit.yaml", &with_rule(rule))]);
    fails_with(
        &run,
        &["Tacit cannot find functions in json", "[tacit.yaml:7:17]"],
    );
}

#[test]
fn example_files_must_exist() {
    let rule = "    question: Q?\n    examples:\n      - { file: src/nope.cs, expect: pass }\n";
    let run = tacit(&[("tacit.yaml", &with_rule(rule))]);
    fails_with(
        &run,
        &[
            "there is no file `src/nope.cs`",
            "relative to the folder of tacit.yaml",
        ],
    );
}

#[test]
fn settings_mistakes_are_shown_too() {
    let text =
        "provider: openai\nmodle: jev-1.13.0\nmaxCostUSD: 1\nrules:\n  - id: a\n    question: Q?\n";
    let run = tacit(&[("tacit.yaml", text)]);
    fails_with(
        &run,
        &[
            "`provider` must be one of typesafe, foundry, laya, not `openai`",
            "[tacit.yaml:1:11]",
            "unknown field `modle`",
            "did you mean `model`?",
            "did you mean `maxCostUsd`?",
            "tacit.yaml needs `model`",
        ],
    );
    let text = "provider: typesafe\nmodel: jev-1.13.0\nbudget: { maxCostUsd: 1 }\n";
    fails_with(
        &tacit(&[("tacit.yaml", text)]),
        &["`budget` was replaced by `maxCostUsd`"],
    );
    let run = tacit(&[("tacit.yaml", "provider: typesafe\nmodel: jev-latest\n")]);
    fails_with(&run, &["moving alias", "[tacit.yaml:2:8]"]);
}

#[test]
fn every_mistake_is_reported_in_one_run_in_file_order() {
    let text = format!(
        "{SETTINGS}rules:\n  - id: a\n    question: Q?\n    report: high\n  - id: b\n  - question: Q?\n"
    );
    let run = tacit(&[("tacit.yaml", &text)]);
    fails_with(
        &run,
        &[
            "rule `a`: `report` must be",
            "rule `b`: this rule has no `question`",
            "rule 3: this rule has no `id`",
            "tacit: 3 problems in tacit.yaml; nothing was checked",
        ],
    );
    let first = run.stderr.find("rule `a`").unwrap();
    let last = run.stderr.find("rule 3").unwrap();
    assert!(first < last);
}

#[test]
fn ids_must_be_unique_across_files() {
    let rule = "rules:\n  - id: a\n    question: Again?\n";
    let run = tacit(&[
        ("tacit.yaml", &with_rule("    question: Q?\n")),
        ("sub/tacit.yaml", rule),
    ]);
    fails_with(
        &run,
        &[
            "the id `a` is already used",
            "[sub/tacit.yaml:2:9]",
            "it is first used at tacit.yaml:4",
        ],
    );
}

#[test]
fn a_subfolder_tacit_yaml_has_only_rules() {
    let run = tacit(&[
        ("tacit.yaml", &with_rule("    question: Q?\n")),
        (
            "sub/tacit.yaml",
            "model: other-1\nrules:\n  - id: b\n    question: Q?\n",
        ),
    ]);
    fails_with(
        &run,
        &[
            "`model` can only be set in the top-level tacit.yaml",
            "[sub/tacit.yaml:1:1]",
        ],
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
fn a_subfolder_with_settings_is_a_separate_project() {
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
    fails_with(&run, &["there is no tacit.yaml in", "provider: typesafe"]);

    let run = tacit(&[("tacit.json", "{}")]);
    fails_with(
        &run,
        &["tacit.json is no longer read", "into one tacit.yaml"],
    );

    let run = tacit_in(&[("sub/tacit.yaml", "rules: []\n")], "sub");
    fails_with(
        &run,
        &[
            "has no `provider`",
            "The top-level tacit.yaml needs `provider` and `model`",
        ],
    );
}
