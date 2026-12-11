//! Example test: the starter rule, run through the real `tacit` binary on its
//! own labeled examples, in three languages. Only the model is replaced, by a local HTTP server
//! that speaks the TypeSafe API, so the test needs no network and no API key.
//!
//! This proves the pipeline, not the question: the stand-in server decides the
//! scores. Whether a real model agrees with the labels is for `tacit eval`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tacit_core::rule::{Rule, load_rules};

const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tacit/rules");

/// Answers each request with `score(state)` and records the request bodies.
struct FakeModel {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl FakeModel {
    fn start(score: fn(&Value) -> f64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();

                let noul = score(&request["state"]);
                let mut answers = json!({});
                for id in request["questions"].as_object().unwrap().keys() {
                    answers[id] = json!({ "type": "noul", "noul": noul });
                }
                let response = json!({
                    "model": request["model"],
                    "answers": answers,
                    "usage": { "input_tokens": 120, "output_tokens": 12 },
                })
                .to_string();
                log.lock().unwrap().push(request);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
            }
        });
        Self { url, requests }
    }
}

fn starter_rule() -> Rule {
    let rules = load_rules(Path::new(RULES), &Default::default()).unwrap();
    let mut rules = rules.into_iter();
    rules
        .find(|rule| rule.id == "comment-matches-code")
        .unwrap()
}

/// A project holding the starter rule and its examples as source files.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let rules = dir.path().join("tacit/rules");
    let src = dir.path().join("src");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::create_dir_all(&src).unwrap();
    let from = Path::new(RULES);
    let rule = "comment-matches-code.yaml";
    std::fs::copy(from.join(rule), rules.join(rule)).unwrap();
    for example in starter_rule().examples {
        let name = example.file.file_name().unwrap();
        std::fs::copy(from.join(&example.file), src.join(name)).unwrap();
    }
    std::fs::write(
        dir.path().join("tacit.json"),
        r#"{ "provider": "typesafe", "model": "jev-1.13.0" }"#,
    )
    .unwrap();
    dir
}

fn tacit(project: &Path, args: &[&str], model: Option<&FakeModel>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tacit"));
    command
        .current_dir(project)
        .args(args)
        .env_remove("TYPESAFE_API_KEY")
        .env("NO_COLOR", "1");
    if let Some(model) = model {
        command
            .env("TYPESAFE_API_KEY", "test-key")
            .env("TYPESAFE_BASE_URL", &model.url);
    }
    command.output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn reports_stale_comments_and_passes_accurate_ones_in_every_language() {
    // Stands in for the model: the stale examples tax first, then discount.
    let model = FakeModel::start(|state| {
        let code = state["code"].as_str().unwrap();
        if code.contains("taxed - 10") {
            0.91
        } else {
            0.08
        }
    });
    let project = project();

    let output = tacit(project.path(), &["--format", "json"], Some(&model));
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_str(&stdout(&output)).unwrap();
    let findings = report["findings"].as_array().unwrap();
    let reported: Vec<&str> = findings
        .iter()
        .map(|finding| finding["file"].as_str().unwrap())
        .collect();
    assert_eq!(
        reported,
        [
            "src/stale-comment.cs",
            "src/stale-comment.py",
            "src/stale-comment.ts"
        ]
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding["outcome"] == "warning")
    );
    assert_eq!(report["judged"], starter_rule().examples.len());

    // The model saw each comment and its function, and nothing else.
    for request in model.requests.lock().unwrap().iter() {
        let state = request["state"].as_object().unwrap();
        assert_eq!(state.keys().collect::<Vec<_>>(), ["code", "comment"]);
        let comment = state["comment"].as_str().unwrap();
        assert!(comment.contains("Applies the $10 loyalty discount before tax."));
    }
}

#[test]
fn replays_from_the_cache_without_an_api_key() {
    let model = FakeModel::start(|_| 0.91);
    let project = project();

    let missed = tacit(project.path(), &["--replay"], None);
    assert!(stdout(&missed).contains("Not judged: 6 candidates (not in the cache)."));

    tacit(project.path(), &[], Some(&model));
    let replay = tacit(project.path(), &["--replay", "--deny-warnings"], None);
    assert_eq!(replay.status.code(), Some(1));
    assert!(stdout(&replay).contains("Found 6 warnings, 0 errors and 0 to review."));
    assert_eq!(model.requests.lock().unwrap().len(), 6);
}

#[test]
fn middle_scores_need_a_person_and_never_fail_the_run() {
    let model = FakeModel::start(|_| 0.72);
    let output = tacit(project().path(), &["--deny-warnings"], Some(&model));
    assert!(output.status.success());
    let text = stdout(&output);
    assert!(text.contains("? tacit(comment-matches-code)"), "{text}");
    assert!(text.contains("0 errors and 6 to review."), "{text}");
}

#[test]
fn eval_fails_when_the_model_disagrees_with_a_label() {
    let project = project();
    let examples = project.path().join("tacit/rules/examples");
    std::fs::create_dir(&examples).unwrap();
    for example in starter_rule().examples {
        let target = project.path().join("tacit/rules").join(&example.file);
        std::fs::copy(Path::new(RULES).join(&example.file), target).unwrap();
    }
    let eval = |args: &[&str], model| {
        let output = tacit(project.path(), &[&["eval"], args].concat(), model);
        (output.status.code(), stdout(&output))
    };

    let (code, text) = eval(&["--replay"], None);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("0 of 6 labels hold, 0 wrong, 6 not checked"),
        "{text}"
    );

    // A model that reports everything gets the three accurate comments wrong.
    let eager = FakeModel::start(|_| 0.91);
    let (code, text) = eval(&["--model", "eager-1"], Some(&eager));
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("3 of 6 labels hold, 3 wrong, 0 not checked"),
        "{text}"
    );

    let right = FakeModel::start(|state| {
        let code = state["code"].as_str().unwrap();
        if code.contains("taxed - 10") {
            0.91
        } else {
            0.08
        }
    });
    let (code, text) = eval(&[], Some(&right));
    assert_eq!(code, Some(0), "{text}");
}
