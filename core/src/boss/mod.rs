// The boss: serves the web ui and the API, owns the history in the db, and decides what runs where.
// This module holds the boss itself, its router, and what every part of it uses; runs, workers,
// users and artifacts each have a module of their own.

use crate::{
    auth,
    client::{self, WorkerClient},
    db::{self, Db},
    lock, passkey, pipedef,
    repo::Repo,
    text, tls, workdir,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post, put},
};
use bettertest_shared::*;
use flate2::{Compression, write::GzEncoder};
use rust_embed::Embed;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    convert::Infallible,
    error::Error,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpListener,
    spawn,
    sync::{Notify, broadcast, mpsc, oneshot, watch},
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

mod artifacts;
mod graph;
mod runs;
mod schedule;
mod secrets;
mod users;
mod workers;

use artifacts::*;
use graph::*;
use runs::*;
use schedule::*;
use secrets::*;
use users::*;
use workers::*;

// frontend/dist, with the brotli and gzip copies build.rs made of it.
#[derive(Embed)]
#[folder = "$OUT_DIR/web/"]
struct EmbeddedWebAssets;

/// This build of the web ui (see `Boot::build`): its index.html names every file of the shell and
/// every asset.
fn build() -> String {
    let index = EmbeddedWebAssets::get("index.html").map(|file| file.data);
    auth::hex(&openssl::sha::sha256(&index.unwrap_or_default())[..8])
}

pub const LISTEN_PORT: u16 = 7357;
pub const ARTIFACT_PORT: u16 = 7359;

struct Boss {
    // Pipeline name (the pipedef's file name without .py) to where its pipedef is. Repos add the
    // pipedefs their default branch has whenever they are fetched.
    pipedefs: Mutex<BTreeMap<String, Pipedef>>,
    // By pipeline name, the pipeline as its page shows it.
    shown: Mutex<HashMap<String, Shown>>,
    repos: Vec<Arc<Repo>>,
    // Runs not finished yet, so a newer commit on the same branch can cancel them.
    going: Mutex<HashMap<Uuid, Going>>,
    db: Mutex<Db>,
    // By url. Changed only while holding `db` too (see change_workers), so that snapshots of them
    // are gapless like everything else.
    workers: Mutex<BTreeMap<String, Watched>>,
    // The hashes of the tokens of tasks running now, which may read from the boss (their artifacts) whatever logged out may do.
    task_tokens: Mutex<HashSet<String>>,
    // What the db could not keep of each task (a full disk), and why: those tasks do not pass.
    lost: Mutex<HashMap<Uuid, BTreeSet<String>>>,
    // Passkey ceremonies under way, by the id the boss handed out for each.
    ceremonies: Mutex<HashMap<String, Pending>>,
    events: broadcast::Sender<Event>,
    // Woken whenever a worker changes, or a task stops waiting for one, which is when a task waiting
    // for a busy worker may get one.
    freed: Notify,
    // The tasks waiting for a busy worker, by run order (see Db::run_order) and task, with the
    // worker or labels each needs. A freed slot goes to the oldest run that can use it.
    waiting: Mutex<BTreeMap<(i64, Uuid), Waiter>>,
    http: reqwest::Client,
    // The certificate the boss presents, when it speaks HTTPS.
    tls: Option<tls::Tls>,
    // Where the web UI and API listen. Workers call back here: they take the IP from the
    // start-task connection and this port from that same form.
    port: u16,
    // Where the files tasks published are served, in an origin of their own.
    artifact_port: u16,
    // Where the binaries install.sh downloads and a worker updates to are (DL_DIR, which tests
    // replace).
    dl: PathBuf,
}

/// A pipeline as its page shows it, the default branch's or the file as it is now: parsed, and kept
/// in memory, so that a page load starts no python and reads no pipedef. A repo's are parsed again
/// whenever it is fetched. A file's are parsed again once the file changed: `stamp` is when it was
/// modified, and its size, as of the parse, which a page load compares with the file's (a stat).
/// A run of the same `source` starts no python either.
struct Shown {
    stamp: Option<(SystemTime, u64)>,
    source: String,
    pipeline: Result<Pipeline, String>,
}

/// Where a pipeline's pipedef is.
#[derive(Clone)]
enum Pipedef {
    File(PathBuf),
    // The pipeline's file in `.bettertest/` of this repo, read from whichever commit a run tests.
    Repo(Arc<Repo>),
}

impl Pipedef {
    fn is_in(&self, repo: &Arc<Repo>) -> bool {
        matches!(self, Pipedef::Repo(other) if Arc::ptr_eq(other, repo))
    }
}

type Shared = Arc<Boss>;

/// Held, as an exclusive lock on `boss.lock` in the workdir, while a boss runs, so a second boss on
/// this machine stops here, whatever ports it uses. The lock goes when its process does.
fn only_boss() -> Result<fs::File, Box<dyn Error>> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = workdir::dir("")?.join("boss.lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o666)
        .open(&path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            let why = format!(
                "another boss is already running on this machine and using {}",
                path.with_file_name("bettertest.db").display()
            );
            Err(why.into())
        }
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Each source is a pipedef file, a directory whose `*.py` files are pipedefs (read once, at
/// startup), or the url of a git repo whose `.bettertest/*.py` files are pipedefs. A repo url may
/// carry credentials, `http://user:token@host/owner/name.git`, for fetching and for reporting
/// commit statuses.
/// With `tls`, the boss speaks HTTPS only. `port` is where it listens (`--boss-port`, 7357 unless
/// told otherwise), and `artifact_port` where it serves the files tasks published (see
/// artifact_router). `local_worker`, when `unified` started a worker in this process, is that
/// worker's url and key; it is enrolled with the others.
pub async fn entry(
    sources: Vec<String>,
    tls: Option<tls::Tls>,
    port: u16,
    artifact_port: u16,
    local_worker: Option<(&str, &str)>,
) -> Result<(), Box<dyn Error>> {
    let mut pipedefs = vec![];
    let mut repos = vec![];
    for source in sources {
        if source.starts_with("http://") || source.starts_with("https://") {
            repos.push(Arc::new(Repo::new(&source)?));
            continue;
        }
        let path = PathBuf::from(source);
        if !path.is_dir() {
            pipedefs.push(path);
            continue;
        }
        for entry in fs::read_dir(&path)? {
            let file = entry?.path();
            if file.extension().is_some_and(|extension| extension == "py") {
                pipedefs.push(file);
            }
        }
    }

    let mut names = BTreeMap::new();
    for path in pipedefs {
        let Some(name) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            return Err(format!("{} is not a file", path.display()).into());
        };
        if !valid_pipeline_name(&name) {
            return Err(format!("rename {}: {NAMES}", path.display()).into());
        }
        if let Some(Pipedef::File(other)) = names.insert(name.clone(), Pipedef::File(path.clone()))
        {
            let (a, b) = (other.display(), path.display());
            return Err(format!("{a} and {b} would both be pipeline {name}").into());
        }
    }

    // Before resuming: a second boss here must not go on with the first one's runs.
    let listener = TcpListener::bind(("::", port)).await?;
    let artifacts = TcpListener::bind(("::", artifact_port)).await?;
    // Binding stops a second boss on the same port only. One on other ports, like a scratch
    // `unified --boss-port 17357`, shares this db: it would go on with this boss's runs, and its own
    // worker would stay enrolled here once it stopped.
    let _alone = only_boss()?;
    let db = db::open()?;
    // Runs the previous boss process left going, cut short when it stopped. They go on.
    let interrupted = db.running_runs()?;
    let enrolled = db.workers()?;

    // Big enough that only a badly stuck browser falls behind. One that does gets a fresh snapshot.
    let (events, _) = broadcast::channel(4096);
    let boss = Arc::new(Boss {
        pipedefs: Mutex::new(names),
        shown: Mutex::default(),
        repos,
        going: Mutex::default(),
        db: Mutex::new(db),
        workers: Mutex::default(),
        task_tokens: Mutex::default(),
        lost: Mutex::default(),
        ceremonies: Mutex::default(),
        events,
        freed: Notify::new(),
        waiting: Mutex::default(),
        http: client::http()?,
        tls,
        port,
        artifact_port,
        dl: PathBuf::from(DL_DIR),
    });
    // The workers the db has, with the keys it has for them, then unified's own, with the key its
    // worker made. A url is one row, so a restart, or adding the same url on the workers page,
    // leaves one.
    for url in &enrolled {
        boss.enroll(url, None)?;
    }
    if let Some((url, key)) = local_worker {
        boss.enroll(url, Some(key))?;
    }
    // Retention keeps up with the clock once an hour, which is plenty for settings counted in days.
    let swept = boss.clone();
    spawn(async move {
        let mut hourly = tokio::time::interval(Duration::from_secs(60 * 60));
        loop {
            hourly.tick().await;
            let settings = swept.db().settings();
            if let Err(e) = settings.and_then(|settings| swept.sweep(&settings)) {
                eprintln!("retention failed: {e}");
            }
        }
    });
    for repo in &boss.repos {
        boss.fetch(repo).await;
    }
    let resuming = interrupted.len();
    if resuming > 0 {
        println!("resuming {resuming} runs a previous boss left going");
    }
    for id in interrupted {
        spawn(resume(boss.clone(), id, "the boss restarted".into(), None));
    }
    if boss.pipelines().is_empty() {
        println!("no pipedefs yet. add some and restart the boss");
    }
    // Parsed now, the first page load of each pipeline needs no python either. Fetching parsed
    // the repos' already.
    let parsing = boss.clone();
    spawn(async move {
        for name in parsing.pipelines() {
            let _ = shown_pipeline(&parsing, &name).await;
        }
    });

    match &boss.tls {
        Some(tls) => {
            println!("boss web ui at https://{}:{port}", tls.name);
            if let Some(https) = tls.https() {
                let names = https.names.join(", ");
                println!("certificate for {names}, expires {}", https.expires);
            }
        }
        None => println!("boss web ui at http://[::1]:{port}"),
    }
    println!("artifacts on port {artifact_port}");
    let tls = boss.tls.as_ref();
    tokio::try_join!(
        serve(listener, tls, router(boss.clone())),
        serve(artifacts, tls, artifact_router(boss.clone())),
    )?;
    Ok(())
}

/// Serves `app` on `listener`, over HTTPS with `tls`.
async fn serve(listener: TcpListener, tls: Option<&tls::Tls>, app: Router) -> std::io::Result<()> {
    let service = app.into_make_service_with_connect_info::<tls::Peer>();
    match tls {
        Some(tls) => axum::serve(tls::listen(listener, tls)?, service).await,
        None => axum::serve(tls::PlainListener(listener), service).await,
    }
}

/// Every page and API route, behind the guard that checks who may do what.
fn router(boss: Shared) -> Router {
    Router::new()
        .route("/api/pipelines", get(get_pipelines))
        .route("/api/events", get(events))
        .route("/api/start-run/{name}", post(start_run))
        .route("/api/push-hook", post(push_hook))
        .route("/api/cancel-run/{run}", post(cancel_run))
        .route("/api/restart/{run}", post(restart))
        .route("/api/start-task/{task}", post(start_disabled))
        .route("/api/settings", put(put_settings))
        .route("/api/startup-error", post(startup_error))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/users", get(get_users))
        .route("/api/add-user", post(add_user))
        .route("/api/set-role", post(set_role))
        .route("/api/set-password", post(set_password))
        .route("/api/remove-user", post(remove_user))
        .route("/api/new-token", post(new_token))
        .route("/api/revoke-tokens", post(revoke_tokens))
        .route("/api/new-certificate", post(new_certificate))
        .route("/api/revoke-credential", post(revoke_credential))
        .route("/api/new-passkey-options", post(new_passkey_options))
        .route("/api/new-passkey", post(new_passkey))
        .route("/api/passkey-login-options", post(passkey_login_options))
        .route("/api/passkey-login", post(passkey_login))
        .route("/api/secrets", get(get_secrets))
        .route("/api/set-secret", post(set_secret))
        .route("/api/remove-secret", post(remove_secret))
        .route("/api/workers", get(get_workers))
        .route("/api/add-worker", post(add_worker))
        .route("/api/forget-worker", post(forget_worker))
        .route("/api/sweep-worker", post(sweep_worker))
        .route("/api/update-worker", post(update_worker))
        .route("/api/set-worker-disabled", post(set_worker_disabled))
        .route("/api/worker-terminal/stream", get(worker_terminal_stream))
        .route("/api/worker-terminal/{action}", post(worker_terminal_post))
        .route("/api/run/{id}", get(get_run))
        .route("/api/run/{id}/events", get(run_events))
        .route("/api/run/{id}/views", get(get_views))
        .route("/api/task/{id}/log", get(get_task_log))
        .route("/api/task/{id}/events", get(task_events))
        .route(
            "/api/run/{id}/artifact/{task}/{name}",
            get(get_run_artifact),
        )
        .route("/api/run/{id}/artifact/{task}", get(get_only_artifact))
        .route(
            "/api/pipeline/{name}/run/{run}/events",
            get(pipeline_run_events),
        )
        .route(
            "/api/pipeline/{name}/task_history/{task}/events",
            get(task_history_events),
        )
        .route(
            "/api/pipeline/{name}/run/{run}/artifact/{task}/{artifact}",
            get(get_pipeline_artifact),
        )
        // The homepage's "Try now": one curl|sh, then these bytes. The files themselves are copied
        // into place at deploy (see DL_DIR); nothing here writes them.
        .route("/install.sh", get(install_sh))
        .route("/dl/{name}", get(download_binary))
        // Pages of the web ui. The frontend reads the path and decides what to show.
        .route("/", get(page))
        .route("/pipeline/{name}", get(page))
        .route("/pipeline/{name}/task_history/{task}", get(page))
        .route("/task/{id}", get(page))
        .route("/workers", get(page))
        .route("/settings", get(page))
        .route("/users", get(page))
        .route("/secrets", get(page))
        .route("/login", get(page))
        .route("/{*path}", get(get_embedded_asset))
        .layer(middleware::from_fn_with_state(boss.clone(), guard))
        .with_state(boss)
}

pub(crate) type Failure = (StatusCode, String);

/// Milliseconds since 1970. A clock set before 1970 reads as 1970.
pub(crate) fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub(crate) fn internal(e: impl ToString) -> Failure {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

pub(crate) fn not_found(what: impl std::fmt::Display) -> Failure {
    (StatusCode::NOT_FOUND, format!("no {what}"))
}

pub(crate) fn bad_request(why: impl ToString) -> Failure {
    (StatusCode::BAD_REQUEST, why.to_string())
}

fn unprocessable(why: impl ToString) -> Failure {
    (StatusCode::UNPROCESSABLE_ENTITY, why.to_string())
}

pub(crate) fn conflict(why: impl ToString) -> Failure {
    (StatusCode::CONFLICT, why.to_string())
}

fn unauthorized(why: impl ToString) -> Failure {
    (StatusCode::UNAUTHORIZED, why.to_string())
}

fn parse_id(id: &str) -> Result<Uuid, Failure> {
    Uuid::parse_str(id).map_err(|_| bad_request(format!("{id:?} is not a uuid")))
}

/// Saves the settings and applies them at once, so what they no longer keep is gone by the time
/// this returns.
async fn put_settings(
    State(boss): State<Shared>,
    Json(settings): Json<Settings>,
) -> Result<Json<Swept>, Failure> {
    for days in [settings.artifact_days, settings.log_days].iter().flatten() {
        if !(1..=36500).contains(days) {
            let why = format!("keep things 1 to 36500 days, or forever, not {days} days");
            return Err(bad_request(why));
        }
    }
    // Deleting first makes the room a full disk needs to save them.
    let swept = boss.sweep(&settings).map_err(internal)?;
    boss.db().set_settings(&settings).map_err(internal)?;
    Ok(Json(swept))
}

/// An SSE stream that starts with a snapshot, then sends every event `wanted` keeps of any part of
/// it. A client too slow to keep up gets a fresh snapshot rather than a gap. `snapshot` is in parts,
/// each a message of its own, so a page can show the first before the rest arrive; none means there
/// is no such thing to watch. Gzipped when the browser takes gzip (`headers`), which shrinks a
/// snapshot about fourfold: each message is flushed through on its own, so none waits for the next.
fn live<S: Serialize + Send + Sync + 'static>(
    boss: Shared,
    headers: &HeaderMap,
    snapshot: impl Fn(&Db) -> rusqlite::Result<Vec<S>> + Send + 'static,
    wanted: impl Fn(&S, &Event) -> bool + Send + 'static,
) -> Result<Response, Failure> {
    let (mut current, mut events) = boss.subscribe(&snapshot).map_err(internal)?;
    if current.is_empty() {
        return Err((StatusCode::NOT_FOUND, "not found".into()));
    }
    let gzip = accepts(headers, "gzip");
    // One gzip stream for the whole connection, at the default level: the fastest left a snapshot
    // a fifth bigger.
    let mut wire = gzip.then(|| GzEncoder::new(vec![], Compression::default()));

    let (tx, rx) = mpsc::channel::<Vec<u8>>(64);
    let build = format!("id: {}\n", build());
    spawn(async move {
        // Events the page does not want say nothing to it, so they do not put off the ping.
        let ping = sleep(PING);
        tokio::pin!(ping);
        loop {
            for part in &current {
                let message = [build.as_bytes(), &sse_message(&Live::Snapshot(part))].concat();
                if !send(&tx, &mut wire, message).await {
                    return;
                }
            }
            // A fresh snapshot shows what the db had that the stream missed, but not a change of
            // the pipelines, which a snapshot holds as they were when the stream opened: a stream
            // holding them ends instead, and the browser opens it again.
            let holds_pipelines = current
                .iter()
                .any(|part| wanted(part, &Event::PipelinesChanged));
            loop {
                let received = tokio::select! {
                    _ = tx.closed() => return,
                    received = events.recv() => Some(received),
                    () = &mut ping => None,
                };
                let message = match received {
                    Some(Ok(event)) if current.iter().any(|part| wanted(part, &event)) => {
                        // Ended, the stream is opened again by the browser, to a snapshot of the
                        // pipelines as they are now.
                        if event == Event::PipelinesChanged {
                            return;
                        }
                        sse_message(&Live::<&S>::Event(event))
                    }
                    Some(Ok(_)) => continue,
                    // Fell behind, the one error: the sender is the boss's, held here, so it never
                    // closes.
                    Some(Err(_)) if holds_pipelines => return,
                    Some(Err(_)) => break,
                    // A named event rather than the usual comment, which browsers keep from the
                    // page: hearing nothing, not even this, is how the page tells a lost boss from
                    // a quiet one. It has data, since browsers drop an event without any.
                    None => b"event: ping\ndata: ping\n\n".to_vec(),
                };
                if !send(&tx, &mut wire, message).await {
                    return;
                }
                ping.set(sleep(PING));
            }
            let fresh = boss.subscribe(&snapshot);
            let fresh = fresh.inspect_err(|e| eprintln!("could not take a fresh snapshot: {e}"));
            match fresh {
                Ok((fresh, rx)) if !fresh.is_empty() => (current, events) = (fresh, rx),
                _ => return,
            }
        }
    });

    let body = Body::from_stream(ReceiverStream::new(rx).map(Ok::<_, Infallible>));
    let sse = [
        (header::CONTENT_TYPE, "text/event-stream"),
        (header::CACHE_CONTROL, "no-cache"),
        (header::VARY, "accept-encoding"),
    ];
    let encoded = gzip.then_some([(header::CONTENT_ENCODING, "gzip")]);
    Ok((sse, encoded, body).into_response())
}

/// Sends `message` down a live stream, as it is or through `gzip`, all of it, so the browser can
/// read it now. False once the browser is gone, or if gzip failed, which ends the stream; the
/// browser reconnects and starts over.
async fn send(
    tx: &mpsc::Sender<Vec<u8>>,
    gzip: &mut Option<GzEncoder<Vec<u8>>>,
    message: Vec<u8>,
) -> bool {
    let bytes = match gzip {
        None => message,
        // A sync flush: everything written so far comes out, and the stream goes on after it.
        Some(gzip) => match gzip.write_all(&message).and_then(|()| gzip.flush()) {
            Ok(()) => std::mem::take(gzip.get_mut()),
            Err(_) => return false,
        },
    };
    tx.send(bytes).await.is_ok()
}

/// How often a live stream says it is still there when there is nothing else to say.
const PING: Duration = Duration::from_secs(15);

/// One SSE message of `data` as JSON, on one line: serde_json writes no line breaks.
fn sse_message(data: &impl Serialize) -> Vec<u8> {
    // Serializing our own plain structs cannot fail. If it somehow did, an empty message is
    // harmless.
    let json = serde_json::to_vec(data).unwrap_or_default();
    [b"data: ".as_slice(), &json, b"\n\n"].concat()
}

/// What valid_pipeline_name lets through, for whoever named one it does not.
const NAMES: &str = "pipedef names are letters, digits, '-' and '_'";

/// Pipeline names end up in URLs.
fn valid_pipeline_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    !name.is_empty() && name.chars().all(plain)
}

/// A browser that could not start the web ui says why, and the boss logs it: the page alone would
/// show it only to whoever is holding that browser.
async fn startup_error(headers: HeaderMap, body: String) {
    let agent = text_header(&headers, header::USER_AGENT);
    let said: String = body.chars().take(2000).collect();
    println!("a browser could not start the web ui ({agent}): {said:?}");
}

/// Musl binaries `install.sh` tells curl to fetch. Deploy copies them here (see deploy.sh); this
/// process only reads them. They are not 0666, unlike the db: a stranger pipes them into a shell,
/// so only the person who deploys can write them.
const DL_DIR: &str = "/var/tmp/bettertest/dl";

/// The binary `name` in `dl`, if it is one install.sh downloads.
fn binary_file(dl: &Path, name: &str) -> Option<PathBuf> {
    matches!(name, "bettertest-x86_64" | "bettertest-aarch64").then(|| dl.join(name))
}

/// `x86_64` when the query says nothing. `aarch64` is the other accepted value. Anything else is
/// refused: the choice is written into a shell script.
fn download_arch(query: Option<&str>) -> Result<&'static str, &'static str> {
    let pairs = query.into_iter().flat_map(|query| query.split('&'));
    let mut chosen = pairs.filter_map(|pair| pair.strip_prefix("arch="));
    match (chosen.next(), chosen.next()) {
        (None | Some("x86_64"), None) => Ok("x86_64"),
        (Some("aarch64"), None) => Ok("aarch64"),
        _ => Err("arch is x86_64 or aarch64"),
    }
}

/// `https://host:port` from the request, or 400. It goes into a shell script, links and passkeys'
/// origin, so it may only be a host and a port.
fn public_origin(https: bool, host: &str) -> Result<String, Failure> {
    let ok = host.len() <= 253
        && host.chars().any(|c| c.is_ascii_alphanumeric())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'));
    let origin = ok.then(|| format!("{}://{host}", if https { "https" } else { "http" }));
    origin.ok_or_else(|| bad_request("need a plain Host header"))
}

/// Downloads the binary, puts it on `~/.local/bin`, and runs unified with helloworld's task. The
/// label is the one a worker of this architecture already has, so the example needs nothing enrolled.
fn install_script(origin: &str, arch: &str) -> String {
    let label = if arch == "aarch64" { "arm" } else { "x86" };
    format!(
        r#"#!/bin/sh
set -eu
bindir=$HOME/.local/bin
mkdir -p "$bindir" "$HOME/bettertest"
curl -fsSL "{origin}/dl/bettertest-{arch}" -o "$bindir/bettertest"
chmod 755 "$bindir/bettertest"
cat > "$HOME/bettertest/hello.py" << 'PY'
from bettertest import Labels, task


class Label(Labels):
    {label} = "{label}"


@task(labels=[Label.{label}])
def hello():
    print("hello, world")
PY
exec "$bindir/bettertest" unified "$HOME/bettertest/hello.py"
"#
    )
}

async fn install_sh(
    State(boss): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, Failure> {
    let arch = download_arch(uri.query()).map_err(bad_request)?;
    // bettertest.dev proxies this script here (site/vercel.json) and names itself in
    // X-Forwarded-Host, so the download it names stays on bettertest.dev.
    let forwarded = header::HeaderName::from_static("x-forwarded-host");
    let origin = match text_header(&headers, forwarded) {
        "" => boss.origin(&headers)?,
        host => public_origin(true, host)?,
    };
    let headers = [
        (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
        (header::CACHE_CONTROL, "no-cache"),
    ];
    Ok((headers, install_script(&origin, arch)).into_response())
}

async fn download_binary(
    State(boss): State<Shared>,
    AxumPath(name): AxumPath<String>,
) -> Result<Response, Failure> {
    let path = binary_file(&boss.dl, &name).ok_or_else(|| not_found("such binary"))?;
    let body = file_body(&path, format!("{name} in {}", boss.dl.display())).await?;
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::CACHE_CONTROL, "no-cache"),
    ];
    Ok((headers, body).into_response())
}

/// What `command` writes to its stdout, a tar stream, as a response. The command lives on until
/// it has written all of it, or the response is dropped.
pub(crate) fn tar_response(command: &mut tokio::process::Command) -> Result<Response, Failure> {
    let piped = command.stdin(Stdio::null()).stdout(Stdio::piped()).spawn();
    let mut child = piped.map_err(internal)?;
    let stdout = child.stdout.take().ok_or_else(|| internal("no stdout"))?;
    // The response reads stdout after this returns, so the command must not be killed with it.
    spawn(async move { child.wait().await });
    let body = Body::from_stream(ReaderStream::new(stdout));
    Ok(([(header::CONTENT_TYPE, client::TAR)], body).into_response())
}

/// The file at `path` as a response body, streamed, with its length. 404 says there is no `what`.
pub(crate) async fn file_body(
    path: &Path,
    what: impl std::fmt::Display,
) -> Result<impl IntoResponse, Failure> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| match e.kind() {
            // A path under a file (`app.deb/x`) is no more there than one under nothing.
            ErrorKind::NotFound | ErrorKind::NotADirectory => not_found(&what),
            _ => internal(e),
        })?;
    let metadata = file.metadata().await.map_err(internal)?;
    // A directory opens too, and would fail only once read, halfway through the response.
    if metadata.is_dir() {
        return Err((StatusCode::NOT_FOUND, format!("{what} is a directory")));
    }
    Ok((
        [(header::CONTENT_LENGTH, metadata.len().to_string())],
        Body::from_stream(ReaderStream::new(file)),
    ))
}

/// Every page: the document, with what the app starts from (`Boot`) written into it. `/` is the
/// first pipeline's, served here rather than redirected to, a round trip. A session in use is sent
/// again.
async fn page(
    State(boss): State<Shared>,
    ConnectInfo(peer): ConnectInfo<tls::Peer>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    let index = EmbeddedWebAssets::get("index.html").ok_or_else(|| not_found("the web ui"))?;
    let (me, user) = who(&boss, &headers, &peer)?;
    // As the API tells them, only to those who may read.
    let read = me.role >= Role::Read;
    let boot = Boot {
        build: build(),
        first: boss.pipelines().into_iter().next().filter(|_| read),
        https: boss.tls.as_ref().and_then(tls::Tls::https).filter(|_| read),
        settings: boss.db().settings().ok().filter(|_| read),
        me,
        artifact_port: boss.artifact_port,
    };
    let html = with_boot(&index.data, &boot).into_bytes();
    let gzip = accepts(&headers, "gzip").then(|| {
        let mut enc = GzEncoder::new(vec![], Compression::best());
        enc.write_all(&html).ok()?;
        enc.finish().ok()
    });
    let gzip = gzip.flatten();
    let common = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        // It names who the browser is: no shared cache may keep it.
        (header::CACHE_CONTROL, "private, no-cache"),
        (header::VARY, "accept-encoding, cookie"),
    ];
    let encoded = gzip.as_ref().map(|_| [(header::CONTENT_ENCODING, "gzip")]);
    let body = (common, encoded, gzip.unwrap_or(html));
    Ok((user.and(kept_session(&headers)), body).into_response())
}

/// `index` with `boot` before its `<header>` (minified, it has no `</head>`).
fn with_boot(index: &[u8], boot: &Boot) -> String {
    // A name holding "</script>" would end the script: in JSON, `<` occurs only in strings.
    let json = serde_json::to_string(boot).unwrap_or_default();
    let json = json.replace('<', "\\u003c");
    let script = format!(r#"<script id="boot" type="application/json">{json}</script><header"#);
    String::from_utf8_lossy(index).replacen("<header", &script, 1)
}

/// Header `name` as text, or "" without one.
fn text_header(headers: &HeaderMap, name: header::HeaderName) -> &str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// A file of the web ui. A path with a slash after it is no route, so ends up here: `/login/` is
/// `/login`. Still percent-encoded, with one slash in front, it stays on this boss.
async fn get_embedded_asset(headers: HeaderMap, uri: Uri) -> Response {
    let path = uri.path().trim_matches(['/', '\\']);
    if uri.path().ends_with('/') {
        let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
        return Redirect::permanent(&format!("/{path}{query}")).into_response();
    }
    embedded::<EmbeddedWebAssets>(&headers, path)
}

/// A file of the web ui, as the smallest copy build.rs made of it that the browser takes.
fn embedded<Files: rust_embed::RustEmbed>(headers: &HeaderMap, path: &str) -> Response {
    let Some(file) = Files::get(path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let copy = [("br", "br"), ("gzip", "gz")]
        .into_iter()
        .filter(|(name, _)| accepts(headers, name))
        .find_map(|(name, extension)| Some((name, Files::get(&format!("{path}.{extension}"))?)));
    // Everything has a content hash or, under assets/, a version in its name. index.html names the
    // hashed shell: the pages serve it, but it may be asked for.
    let cache = if path == "index.html" {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    let headers = [
        (header::CONTENT_TYPE, file.metadata.mimetype()),
        (header::CACHE_CONTROL, cache),
        (header::VARY, "accept-encoding"),
    ];
    let encoded = (copy.as_ref()).map(|(name, _)| [(header::CONTENT_ENCODING, *name)]);
    (headers, encoded, copy.map_or(file.data, |(_, c)| c.data)).into_response()
}

/// Whether the browser takes `encoding`: `gzip;q=0` refuses gzip. Names are matched
/// case-insensitively, as the spec says.
fn accepts(headers: &HeaderMap, encoding: &str) -> bool {
    text_header(headers, header::ACCEPT_ENCODING)
        .split(',')
        .any(|part| {
            let mut params = part.split(';').map(str::trim);
            let named = (params.next()).is_some_and(|name| name.eq_ignore_ascii_case(encoding));
            named
                && params.all(|param| match param.split_once('=') {
                    Some((name, q)) if name.trim().eq_ignore_ascii_case("q") => {
                        q.trim().parse::<f64>().ok().is_none_or(|q| q > 0.0)
                    }
                    _ => true,
                })
        })
}

impl Boss {
    fn db(&self) -> MutexGuard<'_, Db> {
        lock(&self.db)
    }

    fn pipelines(&self) -> Vec<String> {
        lock(&self.pipedefs).keys().cloned().collect()
    }

    fn pipedef(&self, name: &str) -> Result<Pipedef, Failure> {
        let found = lock(&self.pipedefs).get(name).cloned();
        found.ok_or_else(|| not_found(format!("pipeline {name}")))
    }

    fn origin(&self, headers: &HeaderMap) -> Result<String, Failure> {
        public_origin(self.tls.is_some(), text_header(headers, header::HOST))
    }

    /// Fetches `repo` and adds the pipelines its default branch has. A fetch that fails leaves the
    /// mirror as it was, which is still worth reading.
    async fn fetch(&self, repo: &Arc<Repo>) {
        if let Err(e) = repo.fetch().await {
            eprintln!("could not fetch {}: {e}", repo.public);
        }
        let found = match repo.pipelines("HEAD").await {
            Ok(found) => found,
            Err(e) => {
                eprintln!("could not list the pipedefs of {}: {e}", repo.public);
                return;
            }
        };
        // The lock ends with this block, before anything below waits.
        let names: Vec<String> = {
            let mut pipedefs = lock(&self.pipedefs);
            for name in found {
                if !valid_pipeline_name(&name) {
                    eprintln!("{} has pipedef {name}: {NAMES}", repo.public);
                    continue;
                }
                match pipedefs.get(&name) {
                    Some(pipedef) if pipedef.is_in(repo) => {}
                    Some(_) => eprintln!(
                        "{} has pipedef {name}, but pipeline {name} exists already",
                        repo.public
                    ),
                    None => {
                        pipedefs.insert(name, Pipedef::Repo(repo.clone()));
                    }
                }
            }
            let ours = pipedefs.iter().filter(|(_, p)| p.is_in(repo));
            ours.map(|(name, _)| name.clone()).collect()
        };
        // What the pages show is the default branch as of this fetch: forgotten, then read again.
        // Compared as shown, not by source: every pipedef that does not parse has source "".
        let mut changed = false;
        for name in names {
            let before = lock(&self.shown).remove(&name).map(|shown| shown.pipeline);
            let after = shown_pipeline(self, &name).await;
            if let Err((_, e)) = &after {
                eprintln!("could not read pipeline {name}: {e}");
            }
            changed |= before != after.ok();
        }
        // Open tabs show the pipelines as their streams' snapshots had them.
        if changed {
            let _ = self.record(|_| Ok((Event::PipelinesChanged, ())));
        }
    }

    /// Tells the forge how `pipeline`, in a repo, is doing on `commit`.
    async fn report(
        &self,
        pipeline: &str,
        commit: Option<&Commit>,
        state: &str,
        description: &str,
        link: Option<&str>,
    ) {
        let (Ok(Pipedef::Repo(repo)), Some(commit)) = (self.pipedef(pipeline), commit) else {
            return;
        };
        let reported = repo.report(&self.http, &commit.sha, pipeline, state, description, link);
        if let Err(e) = reported.await {
            let at = commit.label();
            eprintln!(
                "could not tell {} about {pipeline} at {at}: {e}",
                repo.public
            );
        }
    }

    /// Writes to the db and broadcasts the resulting event under one lock. Paired with
    /// `subscribe`, this is what makes "snapshot, then live events" gapless.
    fn record<T>(
        &self,
        write: impl FnOnce(&Db) -> rusqlite::Result<(Event, T)>,
    ) -> rusqlite::Result<T> {
        let db = self.db();
        let (event, value) = write(&db)?;
        self.broadcast(event);
        Ok(value)
    }

    /// Err only means nobody is watching right now.
    fn broadcast(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Takes a snapshot and subscribes to events under the same lock `record` holds. Every event
    /// is either already in the snapshot or arrives on the receiver. Never both, never neither.
    fn subscribe<S>(
        &self,
        snapshot: impl FnOnce(&Db) -> rusqlite::Result<S>,
    ) -> rusqlite::Result<(S, broadcast::Receiver<Event>)> {
        let db = self.db();
        Ok((snapshot(&db)?, self.events.subscribe()))
    }

    /// `record`, for a write of task `task`'s whose failing is no reason to stop its run: it says so
    /// in the boss's log, that it could not record the task's `what`, and the task cannot pass.
    fn record_or_log(
        &self,
        task: Uuid,
        what: &str,
        write: impl FnOnce(&Db) -> rusqlite::Result<Event>,
    ) {
        if let Err(e) = self.record(|db| Ok((write(db)?, ()))) {
            eprintln!("could not record task {task}'s {what}: {e}");
            lock(&self.lost)
                .entry(task)
                .or_default()
                .insert(format!("{what}: {e}"));
        }
    }

    /// `record`, for the end of a task or a run: while the disk is full it tries again, so the run
    /// waits for room rather than go on unrecorded.
    async fn record_surely(&self, what: &str, write: impl Fn(&Db) -> rusqlite::Result<Event>) {
        while let Err(e) = self.record(|db| Ok((write(db)?, ()))) {
            eprintln!("could not record {what}: {e}");
            if e.sqlite_error_code() != Some(rusqlite::ErrorCode::DiskFull) {
                return;
            }
            sleep(Duration::from_secs(5)).await;
        }
    }

    /// Records the state task `task` ended in: passed, failed or skipped, and what the db lost of it.
    /// An interrupted run skips none: it goes on with the tasks that have not ended.
    async fn set_task_state(&self, run: &Run, task: Uuid, state: TaskState) {
        let interrupted = lock(&self.going)
            .get(&run.id)
            .is_some_and(|this| this.interrupted);
        if state != TaskState::Skipped || !interrupted {
            let what = format!("task {task} as {}", state.as_str());
            self.record_surely(&what, |db| {
                let at = now();
                db.set_task_state(task, state, at)?;
                Ok(Event::TaskState {
                    pipeline: run.pipeline.clone(),
                    run: run.id,
                    task,
                    state,
                    at,
                })
            })
            .await;
        }
        let lost = lock(&self.lost).remove(&task);
        if let Some(lost) = lost {
            let lost: Vec<String> = lost.into_iter().collect();
            self.log(
                task,
                format!("the boss could not keep this task's {}", lost.join("; ")),
            );
        }
        self.task_ended(task);
    }

    /// Deletes the logs and artifacts `settings` keep no longer, a batch at a time so that
    /// running tasks can log in between, and the sessions that expired. Says how many tasks lost
    /// their log, and how many their artifacts. Artifacts first: they make room on a full disk.
    fn sweep(&self, settings: &Settings) -> rusqlite::Result<Swept> {
        let now = now();
        const DAY: u64 = 24 * 60 * 60 * 1000;
        let cutoff = |days: u32| now.saturating_sub(u64::from(days) * DAY);
        let (mut logs, mut artifacts) = (0, 0);
        if let Some(days) = settings.artifact_days {
            loop {
                let tasks = self.db().expiring_artifacts(cutoff(days))?;
                if tasks.is_empty() {
                    break;
                }
                // Files first: should forgetting them fail, the next sweep deletes them again
                // rather than leaving files nothing refers to.
                for task in &tasks {
                    delete_artifact_files(*task);
                }
                self.db().forget_artifacts(&tasks, now)?;
                artifacts += tasks.len();
            }
        }
        if let Some(days) = settings.log_days {
            while let n @ 1.. = self.db().expire_logs(cutoff(days), now)? {
                logs += n;
            }
        }
        self.db().expire_sessions(now)?;
        if logs + artifacts > 0 {
            println!("retention deleted the logs of {logs} tasks and the artifacts of {artifacts}");
        }
        Ok(Swept { logs, artifacts })
    }

    fn log(&self, task: Uuid, line: String) {
        let stream = LogStream::Bettertest;
        self.log_line(task, LogLine { stream, line });
    }

    fn log_line(&self, task: Uuid, line: LogLine) {
        self.record_or_log(task, "log lines", |db| {
            db.append_log(task, &line)?;
            Ok(Event::Log { task, line })
        });
    }
}

#[cfg(test)]
#[path = "../../test/boss.rs"]
mod tests;
