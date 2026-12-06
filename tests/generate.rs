use std::path::Path;
use std::process::Command;
use std::time::Duration;

use reqwest::Url;
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use release_notes_tool::claude::{ClaudeClient, MODEL};
use release_notes_tool::git_log::{self, Commit};
use release_notes_tool::release_notes::{self, NotesSource};

const API_KEY: &str = "test-key";
const COMMIT_LIST: &str = "• (#2) fix: second change\n• (#1) feat: first change";

fn git(repository: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
        ])
        .args(args)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?} failed");
}

/// A repository with v1.0.0 and v1.1.0 tags and two commits between them.
fn release_repository() -> TempDir {
    let directory = TempDir::new().expect("temp dir");
    let repository = directory.path();
    git(repository, &["init", "-q"]);
    git(
        repository,
        &["commit", "-q", "--allow-empty", "-m", "chore: start"],
    );
    git(repository, &["tag", "v1.0.0"]);
    git(
        repository,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "(#1) feat: first change",
            "-m",
            "Adds the first thing.",
        ],
    );
    git(
        repository,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "(#2) fix: second change",
        ],
    );
    git(repository, &["tag", "v1.1.0"]);
    directory
}

fn release_commits() -> Vec<Commit> {
    let repository = release_repository();
    git_log::read_commits(repository.path(), "v1.0.0", "v1.1.0").expect("commits")
}

fn client(server: &MockServer, timeout: Duration) -> ClaudeClient {
    let base_url = Url::parse(&server.uri()).expect("mock URL");
    ClaudeClient::new(&base_url, API_KEY.to_owned(), timeout).expect("client")
}

fn message(stop_reason: &str, content: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "msg_test",
        "type": "message",
        "role": "assistant",
        "model": MODEL,
        "content": content,
        "stop_reason": stop_reason,
        "usage": {"input_tokens": 10, "output_tokens": 10}
    }))
}

fn error(status: u16, error_type: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({
        "type": "error",
        "error": {"type": error_type, "message": "test message"}
    }))
}

async fn received_requests(server: &MockServer) -> Vec<Request> {
    server.received_requests().await.expect("recording is on")
}

#[test]
fn reads_the_commits_between_two_tags_newest_first() {
    let commits = release_commits();

    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].subject, "(#2) fix: second change");
    assert_eq!(commits[1].subject, "(#1) feat: first change");
    assert_eq!(commits[1].body, "Adds the first thing.");
}

#[tokio::test]
async fn uses_claudes_notes_and_sends_haiku_a_low_effort_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", API_KEY))
        .and(header("anthropic-version", "2026-10-21"))
        .respond_with(message(
            "end_turn",
            json!([{"type": "thinking", "thinking": "", "signature": "sig"}, {"type": "text", "text": "\nFeatures\n• Added the first thing (#1)\n"}]),
        ))
        .expect(1)
        .mount(&server)
        .await;

    let notes = release_notes::generate(
        &release_commits(),
        Some(&client(&server, Duration::from_secs(5))),
    )
    .await;

    assert_eq!(notes.source, NotesSource::Claude);
    assert_eq!(notes.text, "Features\n• Added the first thing (#1)");
    let body: Value = received_requests(&server).await[0]
        .body_json()
        .expect("JSON body");
    assert_eq!(body["model"], "claude-haiku-5-5");
    assert_eq!(body["output_config"]["effort"], "low");
    assert!(body.get("temperature").is_none());
    assert!(body.get("thinking").is_none());
    assert_eq!(body["messages"][0]["role"], "user");
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("<subject>(#1) feat: first change</subject>")
    );
}

#[tokio::test]
async fn falls_back_to_the_commit_list_when_billing_fails() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(error(402, "billing_error"))
        .expect(1)
        .mount(&server)
        .await;

    let notes = release_notes::generate(
        &release_commits(),
        Some(&client(&server, Duration::from_secs(5))),
    )
    .await;

    assert_eq!(notes.source, NotesSource::CommitList);
    assert_eq!(notes.text, COMMIT_LIST);
}

#[tokio::test]
async fn falls_back_on_any_other_client_error_without_retrying() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(error(401, "authentication_error"))
        .expect(1)
        .mount(&server)
        .await;

    let notes = release_notes::generate(
        &release_commits(),
        Some(&client(&server, Duration::from_secs(5))),
    )
    .await;

    assert_eq!(notes.source, NotesSource::CommitList);
}

#[tokio::test]
async fn retries_a_rate_limit_and_then_uses_claudes_notes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(error(429, "rate_limit_error").insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(message(
            "end_turn",
            json!([{"type": "text", "text": "Fixes\n• Fixed it (#2)"}]),
        ))
        .mount(&server)
        .await;

    let notes = release_notes::generate(
        &release_commits(),
        Some(&client(&server, Duration::from_secs(5))),
    )
    .await;

    assert_eq!(notes.source, NotesSource::Claude);
    assert_eq!(received_requests(&server).await.len(), 2);
}

#[tokio::test]
async fn falls_back_after_three_server_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(error(529, "overloaded_error").insert_header("retry-after", "0"))
        .expect(3)
        .mount(&server)
        .await;

    let notes = release_notes::generate(
        &release_commits(),
        Some(&client(&server, Duration::from_secs(5))),
    )
    .await;

    assert_eq!(notes.source, NotesSource::CommitList);
    assert_eq!(notes.text, COMMIT_LIST);
}

#[tokio::test]
async fn falls_back_when_every_request_times_out() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            message("end_turn", json!([{"type": "text", "text": "late"}]))
                .set_delay(Duration::from_secs(3)),
        )
        .mount(&server)
        .await;

    let notes = release_notes::generate(
        &release_commits(),
        Some(&client(&server, Duration::from_millis(200))),
    )
    .await;

    assert_eq!(notes.source, NotesSource::CommitList);
    assert_eq!(received_requests(&server).await.len(), 3);
}

#[tokio::test]
async fn falls_back_when_claude_refuses_runs_out_of_tokens_or_writes_nothing() {
    let cases = [
        ("refusal", json!([{"type": "text", "text": "partial"}])),
        (
            "max_tokens",
            json!([{"type": "text", "text": "Features\n• cut off"}]),
        ),
        (
            "end_turn",
            json!([{"type": "thinking", "thinking": "", "signature": "sig"}]),
        ),
        ("end_turn", json!([{"type": "text", "text": "   "}])),
    ];
    for (stop_reason, content) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(message(stop_reason, content.clone()))
            .mount(&server)
            .await;

        let notes = release_notes::generate(
            &release_commits(),
            Some(&client(&server, Duration::from_secs(5))),
        )
        .await;

        assert_eq!(
            notes.source,
            NotesSource::CommitList,
            "{stop_reason} {content}"
        );
        assert_eq!(notes.text, COMMIT_LIST);
    }
}

#[tokio::test]
async fn writes_the_commit_list_without_a_client() {
    let notes = release_notes::generate(&release_commits(), None).await;

    assert_eq!(notes.source, NotesSource::CommitList);
    assert_eq!(notes.text, COMMIT_LIST);
}

#[tokio::test]
async fn sends_no_request_for_an_empty_release() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(error(500, "api_error"))
        .expect(0)
        .mount(&server)
        .await;

    let notes = release_notes::generate(&[], Some(&client(&server, Duration::from_secs(5)))).await;

    assert_eq!(notes.source, NotesSource::CommitList);
    assert_eq!(notes.text, "");
}

fn run_binary(
    repository: &Path,
    output: &Path,
    environment: &[(&str, &str)],
) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_release_notes_tool"));
    command
        .args(["generate", "--from", "v1.0.0", "--to", "v1.1.0", "--output"])
        .arg(output)
        .arg("-C")
        .arg(repository)
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("ANTHROPIC_BASE_URL")
        .env("GITHUB_ACTIONS", "true");
    for (key, value) in environment {
        command.env(key, value);
    }
    command.output().expect("binary runs")
}

#[test]
fn the_command_succeeds_with_the_commit_list_and_a_warning_when_no_key_is_set() {
    let repository = release_repository();
    let output = repository.path().join("notes.txt");

    let result = run_binary(repository.path(), &output, &[]);

    assert!(result.status.success());
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        format!("{COMMIT_LIST}\n")
    );
    assert!(String::from_utf8_lossy(&result.stdout).starts_with("::warning title=Release notes::"));
    assert!(String::from_utf8_lossy(&result.stderr).contains("ANTHROPIC_API_KEY is not set"));
}

#[tokio::test]
async fn the_command_succeeds_with_the_commit_list_when_the_api_rejects_the_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(error(402, "billing_error"))
        .mount(&server)
        .await;
    let repository = release_repository();
    let output = repository.path().join("notes.txt");
    let base_url = server.uri();

    let result = tokio::task::spawn_blocking({
        let repository = repository.path().to_owned();
        let output = output.clone();
        move || {
            run_binary(
                &repository,
                &output,
                &[
                    ("ANTHROPIC_API_KEY", API_KEY),
                    ("ANTHROPIC_BASE_URL", &base_url),
                ],
            )
        }
    })
    .await
    .unwrap();

    assert!(result.status.success());
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        format!("{COMMIT_LIST}\n")
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("HTTP 402 Payment Required, billing_error: test message"),
        "{stderr}"
    );
}

#[test]
fn the_command_fails_for_a_range_git_cannot_read() {
    let repository = release_repository();
    let output = repository.path().join("notes.txt");
    let mut command = Command::new(env!("CARGO_BIN_EXE_release_notes_tool"));
    command
        .args(["generate", "--from", "v0.0.0", "--to", "v1.1.0", "--output"])
        .arg(&output)
        .arg("-C")
        .arg(repository.path())
        .env_remove("ANTHROPIC_API_KEY");

    let result = command.output().expect("binary runs");

    assert!(!result.status.success());
    assert!(!output.exists());
}
