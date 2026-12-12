//! `tacit rules`, through the real `tacit` binary.

use std::process::{Command, Output};

const CONFIG: &str = r#"provider: typesafe
model: jev-1.13.0
rules:
  - id: retries-are-safe
    question: Does the loop in `match` retry a charge without an idempotency key?
    severity: error
    languages: [csharp]
    files: ['src/**']
    match:
      any: [{ kind: for_statement }, { kind: while_statement }]
      has: { kind: catch_clause, stopBy: end }
  - id: vague-todos
    question: Is the TODO in `code` too vague for someone else to act on?
    check: function
    report: 0.7
"#;

fn tacit_rules(args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("tacit.yaml"), CONFIG).unwrap();
    Command::new(env!("CARGO_BIN_EXE_tacit"))
        .current_dir(dir.path())
        .arg("rules")
        .args(args)
        .env("NO_COLOR", "1")
        .env_remove("CI")
        .env_remove("TYPESAFE_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn lists_each_rule_with_its_scope_as_written() {
    let output = tacit_rules(&[]);
    assert!(output.status.success(), "needs no API key");
    let stdout = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "ERROR  retries-are-safe\nDoes the loop in `match` retry a charge without an idempotency key?\n",
        "  files       src/**\n",
        "  match       any: [{ kind: for_statement }, { kind: while_statement }]\n",
        "              has: { kind: catch_clause, stopBy: end }\n",
        "  asks about  each match, with its file\n",
        "WARNING  vague-todos\n",
        "  asks about  each function\n",
        "  reports     at 70% or more; 60% to 70% goes to review\n",
        "\n2 rules\n",
    ] {
        assert!(
            stdout.contains(expected),
            "{expected:?} is missing from:\n{stdout}"
        );
    }
}

#[test]
fn lists_only_the_rules_named() {
    let stdout = String::from_utf8(tacit_rules(&["vague-todos"]).stdout).unwrap();
    assert!(stdout.contains("vague-todos") && !stdout.contains("retries-are-safe"));
    assert!(stdout.ends_with("\n1 rule\n"));

    let output = tacit_rules(&["nope"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("there is no rule \"nope\"")
    );
}
