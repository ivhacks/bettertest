// A git repository whose `.bettertest/*.py` files are pipelines. The boss keeps a bare mirror of it
// under /var/tmp/bettertest/repos, fetched when it starts, when a run starts and when a push
// arrives, and reads pipedefs and source trees from there. Workers never need git or the repo's
// credentials: they get a commit's files from the boss as a tarball.

use crate::{
    client, text,
    workdir::{self, RemoveOnDrop},
    worker::cache_key,
};
use bettertest_shared::Commit;
use reqwest::{Client, Url};
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::process::Command;

const PIPEDEFS: &str = ".bettertest/";

/// How long the forge may say nothing before a fetch or a status report gives up on it. A forge
/// that hangs would otherwise hold a fetch, and every one after it, or the run whose status it
/// takes, forever.
const SILENCE: Duration = Duration::from_secs(60);

pub struct Repo {
    // As given, credentials included: git fetches with it, and the forge's API takes them too.
    url: Url,
    // The url without credentials, for logs.
    pub public: String,
    // owner/name, as the forge calls it.
    pub full_name: String,
    dir: PathBuf,
    // One fetch at a time: git fetches running at once into one mirror fail on each other's ref
    // locks, and a push of two branches sends two webhooks at once.
    fetching: tokio::sync::Mutex<()>,
}

/// `url` without credentials.
fn public(url: &Url) -> Url {
    let mut public = url.clone();
    // Only fails for urls that cannot have credentials, which then have none to remove.
    let _ = public.set_username("");
    let _ = public.set_password(None);
    public
}

impl Repo {
    pub fn new(url: &str) -> Result<Repo, String> {
        let url = Url::parse(url).map_err(|e| format!("{url} is not a url: {e}"))?;
        let public = public(&url);
        let full_name = full_name(&url);
        let owner_and_name = (full_name.split_once('/')).is_some_and(|(owner, name)| {
            !owner.is_empty() && !name.is_empty() && !name.contains('/')
        });
        if !owner_and_name {
            return Err(format!(
                "{public} is not a repo url like http://host/owner/name.git"
            ));
        }
        let dir = workdir::dir("repos")
            .map_err(text)?
            .join(cache_key(public.as_str()));
        Ok(Repo {
            url,
            public: public.to_string(),
            full_name,
            dir,
            fetching: tokio::sync::Mutex::new(()),
        })
    }

    /// git in the mirror, which never asks anyone for a password, nor remembers one, and gives up
    /// on a forge silent for SILENCE.
    fn command(&self) -> Command {
        let mut git = Command::new("git");
        git.arg("-C").arg(&self.dir);
        git.args(["-c", "credential.helper=", "-c", "core.askPass=true"]);
        let silence = format!("http.lowSpeedTime={}", SILENCE.as_secs());
        git.args(["-c", "http.lowSpeedLimit=1", "-c", &silence]);
        git.stdin(Stdio::null());
        git
    }

    /// Runs git in the mirror. Ok is its stdout; Err its complaint, without the credentials.
    async fn git(&self, args: &[&str]) -> Result<String, String> {
        let output = self
            .command()
            .args(args)
            .output()
            .await
            .map_err(|e| format!("could not run git: {e}"))?;
        if !output.status.success() {
            let complaint = String::from_utf8_lossy(&output.stderr);
            let mut failed = format!("git {} failed: {complaint}", args.join(" "));
            if let Some(secret) = credential(&self.url) {
                failed = failed.replace(secret, "***");
            }
            return Err(failed);
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Runs git against the forge. The url git sees has no credentials, so they never show in the
    /// process list: git finds them through its `store` helper, in a file only this user can read,
    /// written for this one call and removed after it.
    async fn remote(&self, args: &[&str]) -> Result<String, String> {
        if credential(&self.url).is_none() {
            return self.git(args).await;
        }
        let file = secret(&stored(&self.url))
            .map_err(|e| format!("could not hand git the credentials: {e}"))?;
        let helper = format!("credential.helper=store --file={}", file.0.display());
        self.git(&[&["-c", &helper], args].concat()).await
    }

    /// Brings the mirror up to date with every branch, and its HEAD with the default branch. On a
    /// task of its own, so it ends as git does whoever stops waiting for it: dropped half way (a
    /// browser that hung up on New Run), git went on outside the lock, its credentials removed.
    pub async fn fetch(self: &Arc<Self>) -> Result<(), String> {
        let repo = self.clone();
        let fetched = tokio::spawn(async move { repo.fetch_alone().await }).await;
        fetched.map_err(text)?
    }

    async fn fetch_alone(&self) -> Result<(), String> {
        let _alone = self.fetching.lock().await;
        if !self.dir.join("HEAD").exists() {
            workdir::shared_dir(&self.dir).map_err(text)?;
            // 0666 files and 0777 directories, so intern 2 can fetch into intern 1's mirror.
            self.git(&["init", "--quiet", "--bare", "--shared=0666", "."])
                .await?;
        }
        // The url goes on the command line rather than into the mirror's config, and without its
        // credentials: those reach git through `remote`.
        let url = self.public.as_str();
        let refs = self.remote(&["ls-remote", "--symref", url, "HEAD"]).await?;
        let default = refs
            .lines()
            .find_map(|line| line.strip_prefix("ref: ")?.strip_suffix("\tHEAD"))
            .ok_or_else(|| format!("{} has no default branch", self.public))?
            .to_string();
        self.remote(&[
            "fetch",
            "--quiet",
            // git writes FETCH_HEAD with the umask's mode, not the mirror's 0666.
            "--no-write-fetch-head",
            "--prune",
            "--force",
            url,
            "+refs/heads/*:refs/heads/*",
        ])
        .await?;
        self.git(&["symbolic-ref", "HEAD", &default]).await?;
        Ok(())
    }

    /// The default branch's newest commit, as of the last fetch.
    pub async fn head(&self) -> Result<Commit, String> {
        let sha = self.git(&["rev-parse", "HEAD"]).await?.trim().to_string();
        let branch = self.git(&["symbolic-ref", "--short", "HEAD"]).await?;
        let branch = branch.trim().to_string();
        Ok(Commit { sha, branch })
    }

    /// The pipelines in commit `sha` (or `HEAD`): each pipedef's file name, without `.py`.
    pub async fn pipelines(&self, sha: &str) -> Result<Vec<String>, String> {
        checked(sha)?;
        // -z: names as they are, where git would quote one with letters outside ASCII.
        let ls_tree = ["ls-tree", "-z", "--name-only", sha, "--", PIPEDEFS];
        let listing = self.git(&ls_tree).await?;
        let pipeline = |path: &str| Some(path.strip_prefix(PIPEDEFS)?.strip_suffix(".py")?.into());
        Ok(listing.split('\0').filter_map(pipeline).collect())
    }

    /// The pipedef of `pipeline` in commit `sha` (or `HEAD`).
    pub async fn show(&self, sha: &str, pipeline: &str) -> Result<String, String> {
        checked(sha)?;
        self.git(&["show", &format!("{sha}:{PIPEDEFS}{pipeline}.py")])
            .await
    }

    /// `git archive` of commit `sha` as a tar stream on stdout.
    pub fn archive(&self, sha: &str) -> Result<Command, String> {
        checked(sha)?;
        let mut git = self.command();
        git.args(["archive", "--format=tar", sha])
            .stderr(Stdio::null());
        Ok(git)
    }

    /// Tells the forge how pipeline `context` did on commit `sha`: `state` is pending, success,
    /// failure or warning, `description` says it in words, and `link` is where to see it.
    /// Forgejo and Gitea take `/api/v1` on the repo's host. GitHub has no such path (it answers
    /// 410); a github.com repo is reported to api.github.com instead.
    pub async fn report(
        &self,
        http: &Client,
        sha: &str,
        context: &str,
        state: &str,
        description: &str,
        link: Option<&str>,
    ) -> Result<(), String> {
        let mut request = status_call(http, &self.url, sha, context, state, description, link)?;
        *request.timeout_mut() = Some(SILENCE);
        let url = request.url().to_string();
        client::check(&url, http.execute(request).await).await?;
        Ok(())
    }
}

/// owner/name, as the forge calls the repo at `url`.
fn full_name(url: &Url) -> String {
    let path = url.path().trim_matches('/');
    path.strip_suffix(".git").unwrap_or(path).into()
}

/// The password of `url`, or its username when the token is the whole credential
/// (`https://<token>@host/owner/name.git`).
fn credential(url: &Url) -> Option<&str> {
    let token = (url.password())
        .filter(|password| !password.is_empty())
        .unwrap_or(url.username());
    (!token.is_empty()).then_some(token)
}

/// The line git's `store` helper reads the credentials of `url` from, for its host. The password
/// is there even when empty: the helper skips an entry without one, and git then fetched as
/// nobody from a url whose token is its username.
fn stored(url: &Url) -> String {
    let (user, password) = (url.username(), url.password().unwrap_or_default());
    let host = url.host_str().unwrap_or_default();
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    format!("{}://{user}:{password}@{host}{port}\n", url.scheme())
}

/// One commit-status post to Forgejo's and Gitea's status API on the repo's own host, or GitHub's
/// on api.github.com. The credentials of `repo`, the repo's url, go in a header, never
/// in that url, which is what a failure logs. GitHub has no `warning` state and keeps at most 140
/// characters of description. It rejects a status post that has no User-Agent with 403
/// ("administrative rules"), before it even checks the token: the header is set on the request so
/// a client whose default agent is empty still satisfies that rule.
fn status_call(
    http: &Client,
    repo: &Url,
    sha: &str,
    context: &str,
    state: &str,
    description: &str,
    link: Option<&str>,
) -> Result<reqwest::Request, String> {
    checked(sha)?;
    let github = repo.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com")
    });
    let (mut url, api, state, description) = if github {
        let url = Url::parse("https://api.github.com/").map_err(text)?;
        // A cancelled run is `warning` on Forgejo and Gitea. GitHub would reject that state.
        let state = if state == "warning" { "failure" } else { state };
        (url, "", state, format!("{description:.140}"))
    } else {
        // Credentials and all: reqwest moves them out of the url into the Authorization header,
        // percent-decoded as the url holds them.
        (repo.clone(), "/api/v1", state, description.to_string())
    };
    url.set_path(&format!("{api}/repos/{}/statuses/{sha}", full_name(repo)));
    let mut body = serde_json::json!({
        "state": state,
        "context": format!("bettertest/{context}"),
        "description": description,
    });
    if link.is_some() || !github {
        body["target_url"] = link.into();
    }
    let request = http.post(url).json(&body);
    if !github {
        return request.build().map_err(text);
    }
    let mut request = request
        .header("user-agent", "bettertest")
        .header("accept", "application/vnd.github+json");
    if let Some(token) = credential(repo) {
        request = request.bearer_auth(token);
    }
    request.build().map_err(text)
}

/// `text` in a file only this user can read, removed when dropped. Not 0666 like everything else in
/// the work directory: what is in it is a secret, and it lives only as long as one git command.
fn secret(text: &str) -> std::io::Result<RemoveOnDrop> {
    let path =
        workdir::dir("repos")?.join(format!(".credentials-{}", uuid::Uuid::new_v4().simple()));
    let secret = RemoveOnDrop(path);
    workdir::write_with_mode(&secret.0, text, 0o600)?;
    Ok(secret)
}

/// Refuses anything but a commit id, or HEAD: anything else could be read by git as an option.
fn checked(sha: &str) -> Result<(), String> {
    let hex = !sha.is_empty() && sha.len() <= 64 && sha.chars().all(|c| c.is_ascii_hexdigit());
    if hex || sha == "HEAD" {
        Ok(())
    } else {
        Err(format!("{sha:?} is not a commit id"))
    }
}

#[cfg(test)]
#[path = "../test/repo.rs"]
mod tests;
