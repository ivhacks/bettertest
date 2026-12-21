// Tests of repo.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::{Repo, credential, full_name, status_call, stored};
use axum::{
    Router,
    extract::Path as AxumPath,
    http::{HeaderMap, StatusCode, header},
    routing::get,
};
use reqwest::Url;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

/// A commit-status post, as status_call makes it: where, the JSON body, whether it is GitHub's
/// (which names itself), and the request.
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
    let sent = status_call(&http, repo, sha, context, state, description, link)?;
    let url = sent.url().clone();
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

/// Percent-encoded in the url, as a password with an `@` has to be: Forgejo is sent the password
/// itself, not its encoding.
#[test]
fn gitea_status_sends_an_encoded_password_decoded() {
    let repo = url("http://ci:p%40ss%3Aword@forge.example/team/app.git");
    let sent = post(&repo, "abc", "app", "pending", "running", None)
        .unwrap()
        .sent;
    // base64 of ci:p@ss:word
    let authorization = sent.headers().get("authorization").unwrap();
    assert_eq!(authorization, "Basic Y2k6cEBzczp3b3Jk");
    assert_eq!(
        sent.url().as_str(),
        "http://forge.example/api/v1/repos/team/app/statuses/abc"
    );
}

#[test]
fn a_repo_url_names_an_owner_and_a_repo() {
    for refused in [
        "http://forge.example/app.git",
        "http://forge.example/team/.git",
        "http://forge.example//app.git",
        "http://forge.example/sub/team/app.git",
        "http://forge.example/team//app.git",
    ] {
        let err = Repo::new(refused).err().unwrap();
        assert!(
            err.ends_with("is not a repo url like http://host/owner/name.git"),
            "{err}"
        );
    }
    let err = Repo::new("/team/app.git").err().unwrap();
    assert!(err.starts_with("/team/app.git is not a url"), "{err}");
    let repo = Repo::new("http://ci:secret@forge.example/team/app.git/").unwrap();
    assert_eq!(repo.full_name, "team/app");
    assert_eq!(repo.public, "http://forge.example/team/app.git/");
    // Only the one suffix goes: a repo may be called app.git itself.
    assert_eq!(full_name(&url("http://f/team/app.git.git")), "team/app.git");
    assert_eq!(full_name(&url("http://f/team/app")), "team/app");
}

/// What git's store helper reads: an entry with no password it skips, so a token that is the
/// whole credential comes with an empty one.
#[test]
fn the_stored_credentials_always_have_a_password() {
    let line = |text: &str| stored(&url(text));
    assert_eq!(
        line("https://tok@github.com/a/b.git"),
        "https://tok:@github.com\n"
    );
    assert_eq!(
        line("http://ci:p%40ss@[::1]:3000/a/b.git?x=1"),
        "http://ci:p%40ss@[::1]:3000\n"
    );
}

#[tokio::test]
async fn a_failed_git_command_hides_a_token_that_is_the_username() {
    let repo = Repo::new("http://ghp_t0ken@127.0.0.1:1/team/app.git").unwrap();
    let failed = repo.git(&["log", "ghp_t0ken"]).await.unwrap_err();
    assert!(failed.starts_with("git log *** failed: "), "{failed}");
    assert!(!failed.contains("ghp_t0ken"), "{failed}");
}

/// git in `dir`, as a test commits: with a name of its own.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@bettertest.dev",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// Repo team/app served over git's dumb HTTP, its commits on `branches` branches besides main,
/// asking for `authorization` (an Authorization header's value) when there is one. Its url, and
/// where it keeps its files.
async fn forge(
    files: &[(&str, &str)],
    branches: usize,
    authorization: Option<&str>,
) -> (String, PathBuf) {
    slow_forge(files, branches, authorization, Duration::ZERO).await
}

/// The same, answering each request `delay` late.
async fn slow_forge(
    files: &[(&str, &str)],
    branches: usize,
    authorization: Option<&str>,
    delay: Duration,
) -> (String, PathBuf) {
    let root = crate::workdir::dir(&format!("forge-{}", uuid::Uuid::new_v4().simple())).unwrap();
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "--quiet", "--initial-branch=main"]);
    for (path, text) in files {
        let path = work.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "pipelines"]);
    for branch in 0..branches {
        git(&work, &["branch", &format!("b{branch}")]);
    }
    let bare = root.join("team/app.git");
    let (work_path, bare_path) = (work.to_str().unwrap(), bare.to_str().unwrap());
    git(&root, &["clone", "--quiet", "--bare", work_path, bare_path]);
    git(&bare, &["update-server-info"]);
    let (served, wanted) = (root.clone(), authorization.map(str::to_string));
    let serve = move |AxumPath(path): AxumPath<String>, headers: HeaderMap| async move {
        tokio::time::sleep(delay).await;
        let given = headers.get(header::AUTHORIZATION);
        if wanted
            .as_ref()
            .is_some_and(|wanted| given.is_none_or(|g| g != wanted))
        {
            let challenge = [(header::WWW_AUTHENTICATE, "Basic realm=\"forge\"")];
            return (StatusCode::UNAUTHORIZED, challenge, vec![]);
        }
        let challenge = [(header::WWW_AUTHENTICATE, "")];
        match fs::read(served.join(&path)) {
            Ok(bytes) => (StatusCode::OK, challenge, bytes),
            Err(_) => (StatusCode::NOT_FOUND, challenge, vec![]),
        }
    };
    let app = Router::new().route("/{*path}", get(serve));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}/team/app.git"), root)
}

const PIPEDEF: &str = "from bettertest import Stage\n";

/// A forge's token is often the whole credential, as its username (`https://<token>@host/...`).
/// git's store helper skipped an entry with no password, so git asked nobody for one and fetched
/// as nobody, which a forge that needs the token refuses.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_that_is_the_whole_credential_reaches_the_forge() {
    // base64 of tok: and of ci:secret
    for (credentials, authorization) in [
        ("tok", "Basic dG9rOg=="),
        ("ci:secret", "Basic Y2k6c2VjcmV0"),
    ] {
        let files = [(".bettertest/app.py", PIPEDEF)];
        let (url, root) = forge(&files, 0, Some(authorization)).await;
        let with = url.replace("http://", &format!("http://{credentials}@"));
        let repo = Arc::new(Repo::new(&with).unwrap());
        let fetched = repo.fetch().await;
        let pipelines = repo.pipelines("HEAD").await;
        let _ = fs::remove_dir_all(&repo.dir);
        fs::remove_dir_all(&root).unwrap();
        fetched.unwrap();
        assert_eq!(pipelines.unwrap(), ["app"]);

        // And without them, the forge refuses, saying nothing of them.
        let (url, root) = forge(&files, 0, Some(authorization)).await;
        let anonymous = Arc::new(Repo::new(&url).unwrap());
        let refused = anonymous.fetch().await;
        let _ = fs::remove_dir_all(&anonymous.dir);
        fs::remove_dir_all(&root).unwrap();
        let err = refused.unwrap_err();
        assert!(err.starts_with("git ls-remote --symref"), "{err}");
    }
}

/// A boss killed during a fetch left its credentials file behind, and nothing removed it. The file
/// is the mirror's own, so the next fetch replaces it, uses it, and removes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_credentials_file_a_killed_boss_left_goes_with_the_next_fetch() {
    let files = [(".bettertest/app.py", PIPEDEF)];
    let (url, root) = forge(&files, 0, Some("Basic Y2k6c2VjcmV0")).await;
    let repo = Arc::new(Repo::new(&url.replace("http://", "http://ci:secret@")).unwrap());
    let left = crate::workdir::sibling(&repo.dir, "credentials");
    fs::write(&left, "http://ci:stale@127.0.0.1\n").unwrap();
    let fetched = repo.fetch().await;
    let still_there = left.exists();
    let _ = fs::remove_dir_all(&repo.dir);
    fs::remove_dir_all(&root).unwrap();
    fetched.unwrap();
    assert!(!still_there, "{} is still there", left.display());
}

/// A push of several branches sends a webhook each, at once, and each fetches. git fetches
/// running at the same time in one mirror fail on each other's ref locks, and a push whose fetch
/// failed found no commit to run.
#[tokio::test(flavor = "multi_thread")]
async fn fetches_at_the_same_time_all_succeed() {
    let (url, root) = forge(&[(".bettertest/app.py", PIPEDEF)], 40, None).await;
    let repo = Arc::new(Repo::new(&url).unwrap());
    let mut fetches = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let repo = repo.clone();
        fetches.spawn(async move { repo.fetch().await });
    }
    let fetched = fetches.join_all().await;
    let head = repo.head().await;
    let _ = fs::remove_dir_all(&repo.dir);
    fs::remove_dir_all(&root).unwrap();
    for result in fetched {
        result.unwrap();
    }
    assert_eq!(head.unwrap().branch, "main");
}

/// Every `.py` of `.bettertest/` is a pipeline, by its name as it is: git quotes a name with
/// letters outside ASCII, which then matched no pipedef and vanished rather than be refused.
#[tokio::test(flavor = "multi_thread")]
async fn the_pipelines_are_the_pipedefs_of_the_commit_by_name() {
    let files = [
        (".bettertest/app.py", PIPEDEF),
        (".bettertest/t\u{e9}st.py", PIPEDEF),
        (".bettertest/notes.txt", "not a pipedef"),
        (".bettertest/sub/deep.py", PIPEDEF),
        ("top.py", PIPEDEF),
    ];
    let (url, root) = forge(&files, 0, None).await;
    let repo = Arc::new(Repo::new(&url).unwrap());
    let fetched = repo.fetch().await;
    let head = repo.head().await;
    let pipelines = repo.pipelines("HEAD").await;
    let at_sha = match &head {
        Ok(head) => repo.pipelines(&head.sha).await,
        Err(e) => Err(e.clone()),
    };
    let shown = repo.show("HEAD", "app").await;
    let missing = repo.show("HEAD", "nope").await;
    let refused = repo.pipelines("--output=/tmp/x").await;
    let _ = fs::remove_dir_all(&repo.dir);
    fs::remove_dir_all(&root).unwrap();
    fetched.unwrap();
    assert_eq!(pipelines.unwrap(), ["app", "t\u{e9}st"]);
    assert_eq!(at_sha.unwrap(), ["app", "t\u{e9}st"]);
    assert_eq!(shown.unwrap(), PIPEDEF);
    assert!(
        missing
            .unwrap_err()
            .starts_with("git show HEAD:.bettertest/nope.py failed: ")
    );
    assert_eq!(
        refused.unwrap_err(),
        "\"--output=/tmp/x\" is not a commit id"
    );
}

/// A forge that takes the connection and then says nothing (hung, or a proxy in front of one that
/// is) fails a fetch and a status report once it has been silent for SILENCE. Either waited for
/// it forever: a fetch held up every fetch after it, and a run its first status, so the run never
/// started.
#[tokio::test(flavor = "multi_thread")]
async fn a_forge_that_says_nothing_fails_a_fetch_and_a_report() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = vec![];
        while let Ok((connection, _)) = listener.accept().await {
            held.push(connection);
        }
    });
    let repo = Arc::new(Repo::new(&format!("http://ci:token@{address}/team/app.git")).unwrap());
    let http = crate::client::http().unwrap();
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let both = async {
        tokio::join!(
            repo.fetch(),
            repo.report(&http, sha, "app", "pending", "running", None)
        )
    };
    let waited = super::SILENCE + std::time::Duration::from_secs(15);
    let (fetched, reported) = tokio::time::timeout(waited, both)
        .await
        .expect("still waiting for the forge");
    let fetched = fetched.unwrap_err();
    assert!(fetched.contains("Operation too slow"), "{fetched}");
    let reported = reported.unwrap_err();
    assert!(reported.contains("timed out"), "{reported}");
}

/// A fetch whose caller stops waiting (a browser that hung up on New Run, which axum answers by
/// dropping the request) still ends as git does. Dropped half way, its git went on outside the
/// fetch lock, with its credentials removed, and what was left of the fetch never ran: the mirror
/// was never brought up to date.
#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_nobody_waits_for_still_ends() {
    let files = [(".bettertest/app.py", PIPEDEF)];
    let delay = Duration::from_millis(300);
    let (url, root) = slow_forge(&files, 0, Some("Basic Y2k6c2VjcmV0"), delay).await;
    let repo = Arc::new(Repo::new(&url.replace("http://", "http://ci:secret@")).unwrap());
    let dropped = tokio::time::timeout(delay / 2, repo.fetch()).await;
    assert!(dropped.is_err(), "the forge answered too soon: {dropped:?}");
    let ended = async {
        while repo.pipelines("HEAD").await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
    let _ = fs::remove_dir_all(&repo.dir);
    fs::remove_dir_all(&root).unwrap();
    ended.expect("the fetch never ended");
}
