//! Checks the rules shipped in this repo, without a model: every rule has
//! labeled examples of both kinds, and finds the code those labels are about.

use std::path::Path;

use ast_grep_core::Language;
use ast_grep_language::SupportLang;
use tacit::config::project::Project;
use tacit::rules::Expect;
use tacit::rules::finder::{find_candidates, lines_of};

fn check_project(project: &str) {
    let repo = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), ""));
    let project = Project::load(&repo.join(project).join("tacit.yaml")).unwrap();
    let (root, rules) = (&project.root, &project.rules);
    assert!(!rules.is_empty());

    let mut problems = Vec::new();
    for rule in rules {
        for expect in [Expect::Report, Expect::Pass] {
            if !rule.examples.iter().any(|example| example.expect == expect) {
                problems.push(format!("{}: no example to {expect:?}", rule.id));
            }
        }
        for example in &rule.examples {
            let found = find_candidates(
                root,
                &[root.join(&example.file)],
                std::slice::from_ref(rule),
                &Default::default(),
                &project.other_projects,
            )
            .unwrap();
            // A label names a function or type: it must exist, and some piece
            // sent to the model must cover its lines.
            let span = example.within.as_ref().map(|name| {
                let path = root.join(&example.file);
                let source = std::fs::read_to_string(&path).unwrap();
                let language = SupportLang::from_path(&path).unwrap();
                lines_of(&source, language, name)
            });
            let labeled = match span {
                None => !found.candidates.is_empty(),
                Some(None) => false,
                Some(Some((start, end))) => found
                    .candidates
                    .iter()
                    .any(|candidate| candidate.lines.0 <= end && start <= candidate.lines.1),
            };
            if !labeled {
                problems.push(format!("{}: nothing found for {example:?}", rule.id));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn starter_rules() {
    check_project(".");
}

#[test]
fn orders_api_sample_loads() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let project = Project::load(&repo.join("samples/orders-api/tacit.yaml")).unwrap();
    assert!(!project.rules.is_empty());
}
