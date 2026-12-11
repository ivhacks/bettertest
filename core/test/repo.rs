// Tests of repo.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::{Repo, credential, status_call};
use reqwest::Url;

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

/// A commit-status post, as status_call makes it: where, the JSON body, whether it is GitHub's
/// (which names itself), and the request built.
struct Call {
    url: Url,
    body: serde_json::Value,
    github: bool,
    sent: reqwest::Request,
}

fn post(
    repo: &Url,
    sha: &str,
    context: &str,
    state: &str,
    description: &str,
    link: Option<&str>,
) -> Result<Call, String> {
    let http = reqwest::Client::new();
    let (url, request) = status_call(&http, repo, sha, context, state, description, link)?;
    let sent = request.build().unwrap();
    assert_eq!(sent.url(), &url);
    let body = sent.body().unwrap().as_bytes().unwrap();
    Ok(Call {
        body: serde_json::from_slice(body).unwrap(),
        github: sent.headers().get("user-agent").is_some(),
        url,
        sent,
    })
}

#[test]
fn github_status_uses_api_github_com() {
    let repo = url("https://ci:secret@github.com/ivhacks/bettertest.git");
    let call = post(
        &repo,
        "e0346054145650540e333eba6e18d3a853a53823",
        "bettertest",
        "pending",
        "running",
        Some("https://boss.example/pipeline/bettertest"),
    )
    .unwrap();
    assert!(call.github);
    assert_eq!(
        call.url.as_str(),
        "https://api.github.com/repos/ivhacks/bettertest/statuses/e0346054145650540e333eba6e18d3a853a53823"
    );
    assert!(!call.url.as_str().contains("secret"));
    assert_eq!(call.body["state"], "pending");
    assert_eq!(call.body["context"], "bettertest/bettertest");
    assert_eq!(call.body["description"], "running");
    assert_eq!(
        call.body["target_url"],
        "https://boss.example/pipeline/bettertest"
    );

    let www = post(
        &url("https://www.github.com/ivhacks/bettertest.git"),
        "abc",
        "bettertest",
        "success",
        "passed",
        None,
    )
    .unwrap();
    assert!(www.github);
    assert_eq!(
        www.url.as_str(),
        "https://api.github.com/repos/ivhacks/bettertest/statuses/abc"
    );
    assert!(www.body.get("target_url").is_none());
}

#[test]
fn github_warning_becomes_failure_and_description_is_capped() {
    let long = "x".repeat(180);
    let call = post(
        &url("https://github.com/ivhacks/bettertest.git"),
        "abc",
        "bettertest",
        "warning",
        &long,
        None,
    )
    .unwrap();
    assert_eq!(call.body["state"], "failure");
    assert_eq!(
        call.body["description"].as_str().unwrap().chars().count(),
        140
    );
    assert!(
        call.body["description"]
            .as_str()
            .unwrap()
            .chars()
            .all(|c| c == 'x')
    );
}

#[test]
fn gitea_status_stays_on_the_repo_host() {
    let call = post(
        &url("http://ci:secret@forge.example/team/app.git"),
        "abc",
        "app",
        "warning",
        "cancelled: main replaced it",
        None,
    )
    .unwrap();
    assert!(!call.github);
    assert_eq!(
        call.url.as_str(),
        "http://forge.example/api/v1/repos/team/app/statuses/abc"
    );
    assert!(!call.url.as_str().contains("secret"));
    assert_eq!(call.body["state"], "warning");
    assert_eq!(call.body["description"], "cancelled: main replaced it");
    assert_eq!(call.body["context"], "bettertest/app");
    assert_eq!(call.body["target_url"], serde_json::Value::Null);
}

#[test]
fn credential_is_the_password_or_else_the_username() {
    assert_eq!(
        credential(&url("https://ci:secret@github.com/a/b.git")),
        Some("secret")
    );
    assert_eq!(
        credential(&url("https://ghp_token@github.com/a/b.git")),
        Some("ghp_token")
    );
    assert_eq!(credential(&url("https://github.com/a/b.git")), None);
}

#[test]
fn github_status_names_itself_and_keeps_the_token_out_of_the_url() {
    let repo = url("https://ci:secret@github.com/ivhacks/bettertest.git");
    let sent = post(&repo, "abc", "bettertest", "pending", "running", None)
        .unwrap()
        .sent;
    assert_eq!(sent.headers().get("user-agent").unwrap(), "bettertest");
    assert_eq!(
        sent.headers().get("accept").unwrap(),
        "application/vnd.github+json"
    );
    let authorization = sent
        .headers()
        .get("authorization")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(authorization.starts_with("Bearer "), "{authorization}");
    assert!(authorization.contains("secret"), "{authorization}");
    assert!(!sent.url().as_str().contains("secret"));
    assert!(!sent.url().as_str().contains("ci:"));

    let public = url("https://github.com/ivhacks/bettertest.git");
    let anonymous = post(&public, "abc", "bettertest", "pending", "running", None)
        .unwrap()
        .sent;
    assert_eq!(anonymous.headers().get("user-agent").unwrap(), "bettertest");
    assert!(anonymous.headers().get("authorization").is_none());
}

#[test]
fn gitea_status_sends_the_repo_credentials_as_basic_auth() {
    let repo = url("http://ci:secret@forge.example/team/app.git");
    let sent = post(&repo, "abc", "app", "pending", "running", None)
        .unwrap()
        .sent;
    let authorization = sent.headers().get("authorization").unwrap();
    // base64 of ci:secret
    assert_eq!(authorization, "Basic Y2k6c2VjcmV0");
    assert!(sent.headers().get("user-agent").is_none());
    assert!(!sent.url().as_str().contains("secret"));
}

#[test]
fn status_refuses_a_sha_git_could_read_as_an_option() {
    let err = post(
        &url("https://github.com/ivhacks/bettertest.git"),
        "--upload-pack",
        "bettertest",
        "pending",
        "running",
        None,
    )
    .err()
    .unwrap();
    assert!(err.contains("not a commit id"), "{err}");
}

#[test]
fn a_status_without_a_link_sends_null_to_gitea_and_nothing_to_github() {
    let gitea = url("http://ci:secret@forge.example/team/app.git");
    let github = url("https://token@github.com/team/app.git");
    let call = post(&gitea, "abc", "app", "success", "passed", None).unwrap();
    assert_eq!(call.body.get("target_url"), Some(&serde_json::Value::Null));
    let call = post(&github, "abc", "app", "success", "passed", None).unwrap();
    assert_eq!(call.body.get("target_url"), None);
    for repo in [gitea, github] {
        let call = post(&repo, "abc", "app", "success", "passed", Some("http://b/p")).unwrap();
        assert_eq!(call.body["target_url"], "http://b/p");
    }
}

#[tokio::test]
async fn a_failed_git_command_hides_the_password() {
    let repo = Repo::new("http://ci:hunter2@127.0.0.1:1/team/app.git").unwrap();
    let failed = repo.git(&["log", "hunter2"]).await.unwrap_err();
    assert!(failed.starts_with("git log *** failed: "), "{failed}");
    assert!(!failed.contains("hunter2"), "{failed}");
}
