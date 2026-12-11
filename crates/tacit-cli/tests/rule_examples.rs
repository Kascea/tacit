//! Checks the rules shipped in this repo, without a model: every rule has
//! labeled examples of both kinds, and finds the code those labels are about.

use std::path::Path;

use tacit_core::finder::find_candidates;
use tacit_core::project::Project;
use tacit_core::rule::Expect;

fn check_project(project: &str) {
    let repo = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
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
            let labeled = found
                .candidates
                .iter()
                .any(|candidate| example.within.is_none() || candidate.name == example.within);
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
fn orders_api_sample() {
    check_project("samples/orders-api");
}
