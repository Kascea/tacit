//! The whole pipeline through the real `tacit` binary, with any rule on any
//! kind of text file. Only the model is replaced, by a local HTTP server that
//! speaks the TypeSafe API, so the test needs no network and no API key.
//!
//! The stand-in model says yes to any code containing PROBLEM and points at
//! the line that says it. This proves the pipeline, not a question: whether a
//! real model agrees with labels is for `tacit eval`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

const TACIT_YAML: &str = "\
provider: typesafe
model: jev-1.13.0
rules:
  - id: flagged-text
    question: Does `code` contain the word in capitals that marks a problem?
    examples:
      - { file: src/app.py, in: risky, expect: report }
      - { file: src/app.py, in: safe, expect: pass }
      - { file: docs/guide.md, expect: report }
      - { file: docs/clean.md, expect: pass }
";

const APP: &str = "\
def safe():
    return 1


def risky():
    # PROBLEM: errors are ignored
    try:
        work()
    except Exception:
        pass
";

const GUIDE: &str = "# Guide\n\nInstall it.\n\nPROBLEM: this step is out of date.\n";

/// Answers yes/no questions with `score(state)` and choices with
/// `locate(code, options)`, and records the request bodies and paths.
struct FakeModel {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    paths: Arc<Mutex<Vec<String>>>,
}

/// How the stand-in answers.
#[derive(Clone, Copy, PartialEq)]
enum Serve {
    /// As TypeSafe and Foundry do.
    Plain,
    /// Inside Cloudflare's `{result, success}` envelope.
    Cloudflare,
    /// Refuses the credentials, with HTTP 401.
    Reject,
}

type Locate = fn(&str, &[String]) -> BTreeMap<String, f64>;

/// Points at whichever numbered line says PROBLEM.
fn at_problem(code: &str, options: &[String]) -> BTreeMap<String, f64> {
    options
        .iter()
        .map(|option| {
            let line = code
                .lines()
                .find(|line| line.starts_with(&format!("{option}| ")))
                .unwrap_or("");
            let p = if line.contains("PROBLEM") { 0.9 } else { 0.01 };
            (option.clone(), p)
        })
        .collect()
}

/// Always points at the first line offered.
fn at_first_line(_: &str, options: &[String]) -> BTreeMap<String, f64> {
    let rest = 0.1 / options.len() as f64;
    options
        .iter()
        .enumerate()
        .map(|(index, option)| (option.clone(), if index == 0 { 0.9 } else { rest }))
        .collect()
}

fn says_problem(state: &Value) -> f64 {
    if state["code"].as_str().unwrap().contains("PROBLEM") {
        0.91
    } else {
        0.08
    }
}

impl FakeModel {
    fn start(score: fn(&Value) -> f64, locate: Locate) -> Self {
        Self::serving(score, locate, Serve::Plain)
    }

    fn serving(score: fn(&Value) -> f64, locate: Locate, serve: Serve) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let paths = Arc::new(Mutex::new(Vec::new()));
        let (log, path_log) = (requests.clone(), paths.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                path_log.lock().unwrap().push(path);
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

                let code = request["state"]["code"].as_str().unwrap();
                let mut answers = json!({});
                for (id, question) in request["questions"].as_object().unwrap() {
                    answers[id] = match question["type"].as_str().unwrap() {
                        "noul" => json!({ "type": "noul", "noul": score(&request["state"]) }),
                        _ => {
                            let options: Vec<String> = question["criteria"]
                                .as_object()
                                .unwrap()
                                .keys()
                                .cloned()
                                .collect();
                            let probabilities = locate(code, &options);
                            json!({ "type": "choice", "probabilities": probabilities })
                        }
                    };
                }
                let mut response = json!({
                    "model": request["model"],
                    "answers": answers,
                    "usage": { "input_tokens": 120, "output_tokens": 12 },
                });
                let mut status = "200 OK";
                match serve {
                    Serve::Plain => {}
                    Serve::Cloudflare => {
                        response = json!({ "result": response, "success": true, "errors": [] });
                    }
                    Serve::Reject => {
                        status = "401 Unauthorized";
                        response = json!({ "error": { "message": "invalid key" } });
                    }
                }
                let response = response.to_string();
                log.lock().unwrap().push(request);
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
            }
        });
        Self {
            url,
            requests,
            paths,
        }
    }

    fn requests_of(&self, kind: &str) -> Vec<Value> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|request| {
                let questions = request["questions"].as_object().unwrap();
                questions.values().any(|question| question["type"] == kind)
            })
            .cloned()
            .collect()
    }
}

/// A project with code, prose, a file that is not text, and this tacit.yaml.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("tacit.yaml", TACIT_YAML.as_bytes()),
        ("src/app.py", APP.as_bytes()),
        ("docs/guide.md", GUIDE.as_bytes()),
        ("docs/clean.md", b"# Clean\n\nNothing to see.\n"),
        ("docs/logo.png", &[0x89, b'P', b'N', b'G', 0, 0xff]),
    ] {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn tacit(project: &Path, args: &[&str], model: Option<&FakeModel>) -> Output {
    match model {
        Some(model) => tacit_with(
            project,
            args,
            &[
                ("TYPESAFE_API_KEY", "test-key"),
                ("TYPESAFE_BASE_URL", &model.url),
            ],
        ),
        None => tacit_with(project, args, &[]),
    }
}

/// Run tacit with only `env` of the providers' variables set.
fn tacit_with(project: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tacit"));
    command.current_dir(project).args(args).env("NO_COLOR", "1");
    for name in [
        "CI",
        "TYPESAFE_API_KEY",
        "TYPESAFE_BASE_URL",
        "CLOUDFLARE_API_TOKEN",
        "CLOUDFLARE_ACCOUNT_ID",
        "CLOUDFLARE_BASE_URL",
        "AZURE_FOUNDRY_ENDPOINT",
        "AZURE_FOUNDRY_API_KEY",
    ] {
        command.env_remove(name);
    }
    command.envs(env.iter().copied());
    command.output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// Where each finding is drawn, as `file:line:column`.
/// The `file:line` heading of each place a finding was shown.
fn places(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("  "))
        .filter(|line| line.ends_with("%]"))
        .filter_map(|line| line.split_whitespace().next())
        .collect()
}

#[test]
fn findings_point_at_the_line_in_any_kind_of_text_file() {
    let model = FakeModel::start(says_problem, at_problem);
    let project = project();

    let output = tacit(project.path(), &["check"], Some(&model));
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert_eq!(places(&text), ["docs/guide.md:5", "src/app.py:6"], "{text}");
    assert!(
        text.contains("Found 2 warnings, 0 errors and 0 to review."),
        "{text}"
    );
    assert!(text.contains("WARNING  flagged-text"), "{text}");
    assert!(text.contains("src/app.py:6  [problem 91% · this line 90%]"), "{text}");
    // The image is listed, not silently skipped; tacit.yaml is not checked.
    assert!(
        text.contains("Not asked about: 1 file that is not text."),
        "{text}"
    );
    assert!(text.contains("3 candidates judged"), "{text}");

    // One call per file, each with the file, and its language when known.
    let judged = model.requests_of("noul");
    assert_eq!(judged.len(), 3);
    for request in &judged {
        let state = request["state"].as_object().unwrap();
        let file = state["file"].as_str().unwrap();
        let language = if file.ends_with(".py") {
            "python"
        } else {
            "markdown"
        };
        assert_eq!(state["language"], language, "{file}");
        assert_eq!(
            state.keys().collect::<Vec<_>>(),
            ["code", "file", "language"]
        );
    }
    // Then one call per file with a finding, to ask where, with numbered lines.
    let located = model.requests_of("choice");
    assert_eq!(located.len(), 2);
    for request in &located {
        let code = request["state"]["code"].as_str().unwrap();
        assert!(code.starts_with("L1| "), "{code}");
        let question = request["questions"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap();
        // Every line is offered except blank ones.
        let offered = question["criteria"].as_object().unwrap();
        for line in code.lines() {
            let (id, text) = line
                .split_once("| ")
                .unwrap_or((line.trim_end_matches('|'), ""));
            assert_eq!(
                offered.contains_key(id),
                !text.trim().is_empty(),
                "{line:?}"
            );
        }
    }
}

#[test]
fn replays_findings_and_their_lines_from_the_cache() {
    let model = FakeModel::start(says_problem, at_problem);
    let project = project();

    let missed = tacit(project.path(), &["check", "--replay"], None);
    assert!(stdout(&missed).contains("Not judged: 3 candidates (not in the cache)."));

    tacit(project.path(), &["check"], Some(&model));
    let replay = tacit(
        project.path(),
        &["check", "--replay", "--deny-warnings"],
        None,
    );
    assert_eq!(replay.status.code(), Some(1));
    let text = stdout(&replay);
    assert_eq!(places(&text), ["docs/guide.md:5", "src/app.py:6"], "{text}");
    assert!(text.contains("0 tokens · $0.0000"), "{text}");
    assert_eq!(model.requests.lock().unwrap().len(), 5);
}

#[test]
fn no_cache_asks_again_and_replaces_the_cached_answers() {
    let model = FakeModel::start(says_problem, at_problem);
    let project = project();

    tacit(project.path(), &["check"], Some(&model));
    assert_eq!(model.requests.lock().unwrap().len(), 5);
    // A second run is answered from the cache.
    let cached = tacit(project.path(), &["check"], Some(&model));
    assert!(
        stdout(&cached).contains("(3 cached)"),
        "{}",
        stdout(&cached)
    );
    assert_eq!(model.requests.lock().unwrap().len(), 5);

    let fresh = tacit(project.path(), &["check", "--no-cache"], Some(&model));
    assert!(fresh.status.success(), "{fresh:?}");
    let text = stdout(&fresh);
    assert!(text.contains("(0 cached)"), "{text}");
    assert_eq!(places(&text), ["docs/guide.md:5", "src/app.py:6"], "{text}");
    assert_eq!(model.requests.lock().unwrap().len(), 10);

    // The new answers are saved, and --replay cannot be combined with it.
    let replay = tacit(project.path(), &["check", "--replay"], None);
    assert_eq!(
        places(&stdout(&replay)),
        ["docs/guide.md:5", "src/app.py:6"]
    );
    let both = tacit(project.path(), &["check", "--replay", "--no-cache"], None);
    assert_eq!(both.status.code(), Some(2), "{both:?}");
}

#[test]
fn middle_scores_need_a_person_and_never_fail_the_run() {
    let model = FakeModel::start(|_| 0.72, at_problem);
    let output = tacit(
        project().path(),
        &["check", "--deny-warnings"],
        Some(&model),
    );
    assert!(output.status.success());
    let text = stdout(&output);
    assert!(text.contains("REVIEW  flagged-text"), "{text}");
    assert!(text.contains("0 errors and 3 to review."), "{text}");
}

#[test]
fn coverage_lists_what_was_not_asked_about() {
    let model = FakeModel::start(says_problem, at_problem);
    let output = tacit(project().path(), &["check", "--coverage"], Some(&model));
    assert!(stdout(&output).contains("  docs/logo.png: not text"));
}

#[test]
fn eval_checks_the_line_as_well_as_the_verdict() {
    let project = project();
    let eval = |args: &[&str], model| {
        let output = tacit(project.path(), &[&["eval"], args].concat(), model);
        (output.status.code(), stdout(&output))
    };

    let (code, text) = eval(&["--replay"], None);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("0 of 4 labels hold, 0 wrong, 4 not checked"),
        "{text}"
    );

    // Right about the file, wrong about the line: `risky` is not reported,
    // and `safe` is, since line 1 is inside it.
    let careless = FakeModel::start(says_problem, at_first_line);
    let (code, text) = eval(&["--model", "careless-1"], Some(&careless));
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("2 of 4 labels hold, 2 wrong, 0 not checked"),
        "{text}"
    );
    assert!(text.contains("found at line 1, outside risky"), "{text}");

    let right = FakeModel::start(says_problem, at_problem);
    let (code, text) = eval(&[], Some(&right));
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("4 of 4 labels hold"), "{text}");
}

#[test]
fn clef_on_cloudflare_answers_through_its_envelope() {
    let model = FakeModel::serving(says_problem, at_problem, Serve::Cloudflare);
    let project = project();

    let env = [
        ("CLOUDFLARE_API_TOKEN", "test-token"),
        ("CLOUDFLARE_ACCOUNT_ID", "abc123"),
        ("CLOUDFLARE_BASE_URL", model.url.as_str()),
    ];
    let args = ["check", "--provider", "cloudflare", "--model", "clef-2"];
    let output = tacit_with(project.path(), &args, &env);
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert_eq!(places(&text), ["docs/guide.md:5", "src/app.py:6"], "{text}");
    assert!(text.contains("cloudflare/clef-2"), "{text}");

    let paths = model.paths.lock().unwrap();
    assert!(
        paths
            .iter()
            .all(|path| path == "/accounts/abc123/ai/run/@cf/cloudflare/clef-2"),
        "{paths:?}"
    );
    assert!(
        model
            .requests_of("noul")
            .iter()
            .all(|r| r["model"] == "clef-2")
    );
}

#[test]
fn microsoft_decision_on_foundry_is_asked_at_the_deployment() {
    let model = FakeModel::start(says_problem, at_problem);
    let project = project();

    let env = [
        ("AZURE_FOUNDRY_ENDPOINT", model.url.as_str()),
        ("AZURE_FOUNDRY_API_KEY", "test-key"),
    ];
    let args = ["check", "--provider", "foundry", "--model", "my-decision"];
    let output = tacit_with(project.path(), &args, &env);
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert_eq!(places(&text), ["docs/guide.md:5", "src/app.py:6"], "{text}");
    assert!(text.contains("foundry/my-decision"), "{text}");
    let paths = model.paths.lock().unwrap();
    assert!(
        paths
            .iter()
            .all(|path| path == "/providers/microsoft/v1/systemone"),
        "{paths:?}"
    );
}

#[test]
fn a_missing_or_rejected_key_stops_the_run_and_says_which() {
    let project = project();

    // TypeSafe's key does not work for Cloudflare.
    let args = ["check", "--provider", "cloudflare", "--model", "clef-2"];
    let output = tacit_with(project.path(), &args, &[("TYPESAFE_API_KEY", "k")]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "provider cloudflare needs CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID, but CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID are not set"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("TYPESAFE_API_KEY is set, but that is for provider typesafe"),
        "{stderr}"
    );

    // A key the provider refuses.
    let model = FakeModel::serving(says_problem, at_problem, Serve::Reject);
    let env = [
        ("AZURE_FOUNDRY_ENDPOINT", model.url.as_str()),
        ("AZURE_FOUNDRY_API_KEY", "wrong"),
    ];
    let args = ["check", "--provider", "foundry", "--model", "my-decision"];
    let output = tacit_with(project.path(), &args, &env);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Azure AI Foundry rejected AZURE_FOUNDRY_API_KEY: check that it is a key of the Foundry resource"),
        "{stderr}"
    );
}
