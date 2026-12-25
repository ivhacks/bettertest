// Talks to workers. The boss and the dispatch command both run tasks through here, so a task does
// exactly the same thing whether it was kicked from the web ui or from a laptop.

use crate::{
    text,
    workdir::{self, RemoveOnDrop},
    worker::{FromBoss as ImageFromBoss, StartSandbox, Started},
};
use bettertest_shared::{
    Artifact, ArtifactImage, Image, LogLine, LogStream, PLAYWRIGHT_REPORT, Run, Sandbox, Task,
    Tests, duration, valid_artifact_name,
};
use openssl::hash::{Hasher, MessageDigest};
use reqwest::{
    Client, Response,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue},
    multipart::Form,
};
use std::{collections::BTreeMap, fs, path::Path, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    sync::{Notify, watch},
};
use uuid::Uuid;

pub fn http() -> reqwest::Result<Client> {
    Client::builder().connect_timeout(CONNECT).build()
}

/// How long a connection may take to open: a worker or forge that has gone says nothing at all.
const CONNECT: Duration = Duration::from_secs(10);

/// A worker, as the boss and dispatch call it: its url, and a client that shows it its key on
/// every call (see worker.rs), and nobody else.
#[derive(Clone)]
pub struct WorkerClient {
    pub url: String,
    pub http: Client,
    /// Told whenever the boss finds the worker quiet for QUIET (see follow_worker), so a call waiting
    /// on it gives up. Dispatch follows no such stream: never told.
    pub quiet: Arc<Notify>,
}

impl WorkerClient {
    /// The worker at `url`, shown `key`. None shows none, and the worker refuses every call.
    pub fn new(url: &str, key: Option<&str>) -> Result<Self, String> {
        let mut headers = HeaderMap::new();
        if let Some(key) = key {
            let bad = |_| "a worker's key is letters and digits".to_string();
            let mut value = HeaderValue::from_str(&format!("Bearer {key}")).map_err(bad)?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let http = Client::builder()
            .connect_timeout(CONNECT)
            .default_headers(headers)
            .build()
            .map_err(text)?;
        let url = url.to_string();
        let quiet = Arc::default();
        Ok(Self { url, http, quiet })
    }

    /// Why the worker is lost, once it has gone quiet. A call can take as long as it likes (a big
    /// image pull, a vm booting) while the worker says something on its stream, which
    /// an old worker does too; a frozen or unplugged one says nothing anywhere.
    pub async fn lost(&self) -> String {
        self.quiet.notified().await;
        lost(&self.url)
    }

    /// What `call` to the worker gave, unless the worker is lost first (see lost).
    pub async fn unless_lost<T>(&self, call: impl Future<Output = T>) -> Result<T, String> {
        tokio::select! {
            done = call => Ok(done),
            reason = self.lost() => Err(reason),
        }
    }
}

/// The sandbox a task's commands go to, if any.
pub type Target = Option<Sandboxed>;

/// A started sandbox: `container` or `vm`, and the id the worker handed out.
#[derive(Clone)]
pub struct Sandboxed {
    kind: &'static str,
    id: String,
}

/// What a task hands back to whoever started it, and what it asks them for.
pub trait TaskIo {
    fn log_line(&mut self, line: LogLine);

    fn log(&mut self, line: String) {
        let stream = LogStream::Bettertest;
        self.log_line(LogLine { stream, line });
    }

    /// What the task said of its tests: how many failed, and the names of those that did.
    fn tests(&mut self, _tests: Tests, _failures: Vec<String>) {}

    /// The trace the task's page opens in the Playwright report it kept with playwright().
    fn playwright_trace(&mut self, _trace: String) {}

    /// The value of each secret of `names`, which the task declared. Err says why it cannot have
    /// them, and the task fails.
    fn secrets(&mut self, names: &[String]) -> Result<BTreeMap<String, String>, String> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        Err(format!(
            "secrets come from a boss, and dispatch has none: run {} in a run of the pipeline",
            names.join(", ")
        ))
    }

    /// Where artifact `image` of the run is, a `docker save` tarball to start the task's
    /// container from. Err says why there is none.
    fn artifact(&self, image: &ArtifactImage) -> Result<PathBuf, String> {
        Err(no_run(image))
    }

    /// Where the artifacts the task publishes are saved.
    fn outputs(&self) -> Result<PathBuf, String>;

    /// An artifact the task published is saved in `outputs()`.
    fn saved(&mut self, _artifact: Artifact) {}

    /// The boss of the run the task is in. None for dispatch, which has neither: nothing cancels
    /// it, and a worker that says it is full (409) is the answer, where the boss would wait.
    fn boss(&self) -> Option<FromBoss<'_>> {
        None
    }
}

/// What a task of a run gets from its boss.
pub struct FromBoss<'a> {
    /// The task can fetch artifacts of this run from the boss.
    pub run: &'a Run,
    /// The name the boss's HTTPS certificate is for, when it speaks HTTPS. The task reaches the boss
    /// at the address the worker saw it call from, and checks the certificate against this name.
    pub name: Option<&'a str>,
    /// The port the boss listens on. The worker combines it with the IP of the start-task
    /// connection; TCP's source port is ephemeral, so this has to come along in the form.
    pub port: u16,
    /// What the task shows the boss to fetch artifacts.
    pub token: Option<&'a str>,
    /// The url of the repo the run's pipeline is in, credentials included, for a task that
    /// clones it. None for a pipeline that is a file.
    pub repo: Option<&'a str>,
    /// Says why, once the run is cancelled.
    pub cancelled: watch::Receiver<Option<String>>,
}

/// How long the boss waits before asking a worker again after it answered 409. The slot it still
/// holds belongs to a task that has already exited, or to a dispatch or another boss.
const BUSY_AGAIN: Duration = Duration::from_millis(200);

/// Runs one task on `worker` in a sandbox of its own: start it, run the task body, stop it. The
/// sandbox is `sandbox` (the stage's, say), else the task's. Returns whether the task passed.
pub async fn execute_task(
    worker: &WorkerClient,
    pipedef: &str,
    stage: &str,
    sandbox: Option<&Sandbox>,
    task: &Task,
    io: &mut impl TaskIo,
) -> bool {
    let sandbox = sandbox.cloned().unwrap_or_else(|| Sandbox {
        image: task.image.clone(),
        vm: task.vm.clone(),
        arch: task.arch,
        ..Default::default()
    });
    let ran = async {
        let target = start_sandbox(worker, &sandbox, io).await?;
        let passed = run_task(worker, pipedef, stage, task, &target, io).await;
        // A sandbox that will not stop is leaking worker resources. The task did not pass cleanly.
        stop_sandbox(worker, &target).await.map(|()| passed)
    };
    ran.await.unwrap_or_else(|e| {
        io.log(e);
        false
    })
}

/// Starts the sandbox on `worker`. Cancelling the run stops the wait at once: a VM can take
/// minutes to boot, and a cancelled run should not. The worker still finishes starting it, so it is
/// stopped as soon as it is up rather than left running.
pub async fn start_sandbox(
    worker: &WorkerClient,
    sandbox: &Sandbox,
    io: &mut impl TaskIo,
) -> Result<Target, String> {
    let (kind, (image, from_boss)) = match (&sandbox.image, &sandbox.vm) {
        (Some(image), _) => {
            io.log(format!("starting container {image}"));
            ("container", container(image, io).await?)
        }
        (None, Some(image)) => {
            io.log(format!("starting vm {image}"));
            ("vm", (image.clone(), None))
        }
        (None, None) => return Ok(None),
    };
    let target = |id| Some(Sandboxed { kind, id });
    let url = format!("{}/start-{kind}", worker.url);
    let arch = sandbox.arch;
    let request = (worker.http.post(&url)).json(&StartSandbox {
        image,
        arch,
        from_boss,
    });
    let mut cancelled = io.boss().map(|boss| boss.cancelled);
    // Ok is the sandbox's id, once it is up.
    let mut starting = tokio::spawn(async move {
        let response = check(&url, request.send().await).await?;
        let started: Started =
            (response.json().await).map_err(|e| format!("bad response from {url}: {e}"))?;
        Ok::<_, String>(started.id)
    });
    let reason = tokio::select! {
        started = &mut starting => {
            let id = started.map_err(text)??;
            io.log(format!("started {kind} {id}"));
            return Ok(target(id));
        }
        reason = cancellation(&mut cancelled) => reason,
        // A worker that froze may come back, and finish starting it.
        reason = worker.lost() => reason,
    };
    let worker = worker.clone();
    tokio::spawn(async move {
        if let Ok(Ok(id)) = starting.await {
            let _ = stop_sandbox(&worker, &target(id)).await;
        }
    });
    Err(reason)
}

/// What the worker starts a container of `image` from: its `image`, and its `from_boss` for an
/// artifact of the run, which the worker fetches from the boss. The boss says what is in it, so the
/// worker loads each tarball once and never a stale one.
async fn container(
    image: &Image,
    io: &impl TaskIo,
) -> Result<(String, Option<ImageFromBoss>), String> {
    let artifact = match image {
        Image::Name(name) => return Ok((name.clone(), None)),
        Image::Artifact(artifact) => artifact,
    };
    let path = io.artifact(artifact)?;
    let boss = io.boss().ok_or_else(|| no_run(artifact))?;
    let ArtifactImage { stage, task, name } = artifact;
    let sha256 = tokio::task::spawn_blocking(move || sha256(&path))
        .await
        .map_err(text)?
        .map_err(|e| format!("could not read {image}: {e}"))?;
    let from_boss = ImageFromBoss {
        sha256,
        port: boss.port,
        name: boss.name.map(str::to_string),
        token: boss.token.map(str::to_string),
    };
    let path = format!("/api/run/{}/artifact/{stage}/{task}/{name}", boss.run.id);
    Ok((path, Some(from_boss)))
}

/// Why `image` cannot be: only a run has artifacts, and dispatch is none.
fn no_run(image: &ArtifactImage) -> String {
    let ArtifactImage { stage, task, name } = image;
    format!(
        "the image is artifact {name} of {}, another task of the run, and dispatch has no run: \
         start a run of the pipeline instead",
        bettertest_shared::task_label(stage, task)
    )
}

/// The sha256 of the file at `path`, in hex, read a piece at a time: a tarball can be gigabytes.
fn sha256(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(
            "it is a directory, not a docker save tarball",
        ));
    }
    let mut hash = Hasher::new(MessageDigest::sha256()).map_err(std::io::Error::other)?;
    std::io::copy(&mut file, &mut hash)?;
    let digest = hash.finish().map_err(std::io::Error::other)?;
    Ok(crate::auth::hex(&digest))
}

pub async fn stop_sandbox(worker: &WorkerClient, target: &Target) -> Result<(), String> {
    let Some(Sandboxed { kind, id }) = target else {
        return Ok(());
    };
    let url = format!("{}/{kind}/{id}", worker.url);
    let sent = worker.unless_lost(worker.http.delete(&url).send()).await?;
    check(&url, sent).await.map(drop)
}

/// Runs the task body on `worker`, in an already started sandbox. Returns whether it passed. The
/// task's timeout counts from when the worker has started it: a worker that says it is full (409)
/// is asked again, quietly, as often as it takes, and none of that time counts.
pub async fn run_task(
    worker: &WorkerClient,
    pipedef: &str,
    stage: &str,
    task: &Task,
    target: &Target,
    io: &mut impl TaskIo,
) -> bool {
    // A timeout too big for a Duration is as good as none.
    let limit = (task.timeout)
        .and_then(|t| Duration::try_from_secs_f64(t).ok())
        .unwrap_or(Duration::MAX);
    let url = format!("{}/start-task", worker.url);
    let secrets = match io.secrets(&task.secrets) {
        Ok(secrets) => secrets,
        Err(e) => {
            io.log(e);
            return false;
        }
    };
    // A map of strings always serializes.
    let secrets =
        (!secrets.is_empty()).then(|| serde_json::to_string(&secrets).unwrap_or_default());
    let target = (target.as_ref()).map(|Sandboxed { kind, id }| format!("{kind}:{id}"));
    let mut fields = vec![
        ("pipedef", Some(pipedef.to_string())),
        ("stage", Some(stage.to_string())),
        ("task", Some(task.name.clone())),
        ("target", target),
        ("secrets", secrets),
    ];
    if let Some(boss) = io.boss() {
        fields.extend([
            ("pipeline", Some(boss.run.pipeline.clone())),
            ("run", Some(boss.run.id.to_string())),
            ("boss_port", Some(boss.port.to_string())),
            ("commit", boss.run.commit.as_ref().map(|c| c.sha.clone())),
            ("repo", boss.repo.map(str::to_string)),
            ("boss_token", boss.token.map(str::to_string)),
            ("boss_name", boss.name.map(str::to_string)),
        ]);
    }
    let mut cancelled = io.boss().map(|boss| boss.cancelled);
    let started = loop {
        let form = (fields.iter()).fold(Form::new(), |form, (field, value)| match value {
            Some(value) => form.text(*field, value.clone()),
            None => form,
        });
        // The worker answers once the task runs.
        let sent = tokio::select! {
            sent = worker.http.post(&url).multipart(form).send() => sent,
            reason = cancellation(&mut cancelled) => break Err(reason),
            reason = worker.lost() => break Err(reason),
        };
        let busy = matches!(&sent, Ok(r) if r.status() == reqwest::StatusCode::CONFLICT);
        match check(&url, sent).await {
            Ok(response) => break Ok(response),
            // The boss's own count said this worker had a slot. The worker disagreed: a task
            // that just exited still held its permit, or a dispatch or another boss is using one.
            // Wait, as for any busy worker: the task has not started.
            Err(_) if busy && cancelled.is_some() => {}
            Err(e) => break Err(e),
        }
        tokio::select! {
            () = tokio::time::sleep(BUSY_AGAIN) => {}
            reason = cancellation(&mut cancelled) => break Err(reason),
        }
    };
    let ended = match started {
        // Giving up drops the connection to the worker, which kills the task and all it started.
        Ok(response) => tokio::time::timeout(limit, follow_task(worker, response, io))
            .await
            .unwrap_or_else(|_| {
                let ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
                Err(format!("timed out after {}", duration(ms)))
            }),
        Err(e) => Err(e),
    };
    let (said, passed) = match ended {
        Ok(code) => (format!("exit code {code}"), code == 0),
        Err(e) => (e, false),
    };
    io.log(said);
    passed
}

/// What a task said of its tests with tests(), as the worker sends it on.
#[derive(serde::Deserialize)]
struct Said {
    #[serde(flatten)]
    tests: Tests,
    failures: Vec<String>,
}

/// Streams the task body's output into the log, saves the artifacts it published, and returns its
/// exit code.
async fn follow_task(
    worker: &WorkerClient,
    mut response: Response,
    io: &mut impl TaskIo,
) -> Result<i32, String> {
    let url = response.url().clone();
    let mut events = SseDecoder::default();
    let mut cancelled = io.boss().map(|boss| boss.cancelled);
    let mut report = None;
    loop {
        // Hanging up makes the worker kill the task. The caller still stops its sandbox.
        let chunk = tokio::select! {
            chunk = tokio::time::timeout(QUIET, response.chunk()) => chunk,
            reason = cancellation(&mut cancelled) => return Err(reason),
        };
        let chunk = match chunk {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => return Err(format!("{url} ended without an exit code")),
            Ok(Err(e)) => return Err(format!("lost connection to {url}: {}", why(&e))),
            // Frozen, unplugged or gone off the network: a dead machine never says goodbye.
            Err(_) => return Err(lost(&worker.url)),
        };
        for SseEvent { event, data } in events.feed(&chunk) {
            match event.as_str() {
                "stdout" | "stderr" => {
                    let stream = LogStream::parse(&event).unwrap_or(LogStream::Stdout);
                    io.log_line(LogLine { stream, line: data });
                }
                // playwright()'s report, no artifact: saved with its trace, which retention goes by.
                "artifact" if data.ends_with(&format!("/{PLAYWRIGHT_REPORT}")) => {
                    report = Some(data)
                }
                "artifact" => {
                    let outputs = io.outputs()?;
                    let saving = save_artifact(worker, &data, &outputs);
                    let artifact = worker.unless_lost(saving).await??;
                    let kept = format!("kept artifact {} ({} bytes)", artifact.name, artifact.size);
                    io.log(kept);
                    io.saved(artifact);
                }
                "tests" => {
                    let said: Said = serde_json::from_str(&data)
                        .map_err(|e| format!("bad tests {data:?}: {e}"))?;
                    let tests = said.tests;
                    io.log(format!("{} tests, {} failed", tests.total, tests.failed));
                    io.tests(tests, said.failures);
                }
                // A path in the report, which goes in a url: nothing that leads out of it.
                "playwright" if data.is_empty() || data.split('/').all(valid_artifact_name) => {
                    if let Some(report) = report.take() {
                        let outputs = io.outputs()?;
                        worker
                            .unless_lost(save_artifact(worker, &report, &outputs))
                            .await??;
                    }
                    io.playwright_trace(data)
                }
                "playwright" => return Err(format!("bad Playwright trace {data:?}")),
                "exit" => {
                    return data.parse().map_err(|_| format!("bad exit code {data:?}"));
                }
                _ => {}
            }
        }
    }
}

/// A worker's streams say something at least this often: a keep-alive, when nothing else.
pub const KEEP_ALIVE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 15 });

/// Silence for longer means the worker is gone, even when the connection never said so.
pub const QUIET: Duration = KEEP_ALIVE.saturating_mul(3);

/// What a task's log says of worker `url` gone quiet.
fn lost(url: &str) -> String {
    let quiet = QUIET.as_secs();
    format!("lost {url}: it has said nothing for {quiet}s, not even a keep-alive")
}

/// The reason, once `cancelled` says the run is cancelled. Never, without a `cancelled`.
pub async fn cancellation(cancelled: &mut Option<watch::Receiver<Option<String>>>) -> String {
    if let Some(cancelled) = cancelled
        && let Ok(reason) = cancelled.wait_for(Option::is_some).await
    {
        return reason.clone().unwrap_or_default();
    }
    std::future::pending().await
}

/// Downloads `published` (`<id>/<name>`, from an `artifact` event) from the worker into `dir`.
/// The file appears under its name only once it is complete.
async fn save_artifact(
    worker: &WorkerClient,
    published: &str,
    dir: &Path,
) -> Result<Artifact, String> {
    let name = match published.split_once('/') {
        Some((id, name)) if Uuid::parse_str(id).is_ok() && valid_artifact_name(name) => name,
        _ => return Err(format!("the worker published a bad artifact {published:?}")),
    };
    let url = format!("{}/output/{published}", worker.url);
    let response = check(&url, worker.http.get(&url).send().await).await?;
    let failed = |e| format!("could not save artifact {name}: {e}");
    workdir::shared_dir(dir).map_err(|e| failed(e.to_string()))?;
    let tar = response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind == TAR);
    let saved = if tar {
        unpack(response, &dir.join(name)).await
    } else {
        save(response, &dir.join(name)).await
    };
    let size = saved.map_err(failed)?;
    Ok(Artifact {
        name: name.to_string(),
        size,
    })
}

/// Streams the body of `response` into a new file at `path`, through a partial one beside it, so
/// that `path` never holds half a file. Ok is its size.
pub async fn save(mut response: Response, path: &Path) -> Result<u64, String> {
    let partial = workdir::sibling(path, &Uuid::new_v4().simple().to_string());
    let file = workdir::new_shared_file(&partial).map_err(text)?;
    let partial = RemoveOnDrop(partial);
    let mut file = tokio::fs::File::from_std(file);
    let mut size = 0;
    let url = response.url().clone();
    let lost = |e| format!("lost connection to {url}: {}", why(&e));
    while let Some(chunk) = response.chunk().await.map_err(lost)? {
        file.write_all(&chunk).await.map_err(text)?;
        size += chunk.len() as u64;
    }
    file.flush().await.map_err(text)?;
    fs::rename(&partial.0, path).map_err(text)?;
    Ok(size)
}

/// The type of a directory artifact on the wire: a tar stream of what is in it.
pub const TAR: &str = "application/x-tar";

/// The header a boss sends a worker's update in: the sha256 of the binary, in hex, which the worker
/// checks before installing it.
pub const SHA256_HEADER: &str = "x-bettertest-sha256";

/// Unpacks the tar stream of `response` into a new directory at `path`, through a partial one
/// beside it, so that `path` never holds half of it. Ok is the size of its files.
async fn unpack(response: Response, path: &Path) -> Result<u64, String> {
    let partial = workdir::sibling(path, &Uuid::new_v4().simple().to_string());
    workdir::shared_dir(&partial).map_err(text)?;
    let mut tar = tokio::process::Command::new("tar");
    tar.arg("-x").arg("-C").arg(&partial);
    let unpacked = crate::worker::output(&mut tar, Some(response)).await;
    // Only files and directories, open to intern 2: a link could lead anywhere on the boss.
    let shared = unpacked.and_then(|_| workdir::share_tree(&partial).map_err(text));
    let renamed = shared.and_then(|size| fs::rename(&partial, path).map(|()| size).map_err(text));
    if renamed.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    renamed
}

/// A reqwest error with its causes: "error sending request" alone does not say that the name did
/// not resolve or the connection was refused.
pub fn why(e: &reqwest::Error) -> String {
    let causes = std::iter::successors(std::error::Error::source(e), |e| e.source());
    causes.fold(e.to_string(), |text, cause| format!("{text}: {cause}"))
}

/// Turns a failed request or an error status into a message worth putting in a task log.
pub async fn check(url: &str, sent: reqwest::Result<Response>) -> Result<Response, String> {
    let mut response = sent.map_err(|e| format!("could not reach {url}: {}", why(&e)))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    // Error pages can be endless.
    let mut body = vec![];
    while body.len() < 4096
        && let Ok(Some(chunk)) = response.chunk().await
    {
        body.extend_from_slice(&chunk);
    }
    body.truncate(4096);
    let body = String::from_utf8_lossy(&body);
    Err(format!("{url} said {status}: {body}"))
}

/// Reassembles server-sent events from network chunks. A chunk can end anywhere, even in the middle
/// of a multi-byte character, so bytes wait in `buffer` until a whole event (ending in a blank
/// line) has arrived.
#[derive(Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    /// How much of `buffer` holds no event's end. An event megabytes long (a task that prints one
    /// huge line) arrives in thousands of chunks, and searching it from its start for each one took
    /// time growing with the square of its length.
    searched: usize,
}

/// One server-sent event: its name ("message" when it has none) and its data.
#[derive(Debug, PartialEq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

impl SseDecoder {
    /// Returns every complete event received so far.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(chunk);
        let mut events = vec![];
        // Where the next event starts. The events before it go from the buffer at once, at the
        // end: draining each in turn moved all that followed it, for every event of the chunk.
        let mut start = 0;
        loop {
            let unsearched = self.buffer.get(self.searched..).unwrap_or_default();
            let Some(end) = unsearched.windows(2).position(|w| w == b"\n\n") else {
                break;
            };
            let end = self.searched + end + 2;
            events.push(SseEvent::parse(
                self.buffer.get(start..end).unwrap_or_default(),
            ));
            (start, self.searched) = (end, end);
        }
        self.buffer.drain(..start);
        // The last byte may be the first of a blank line's two.
        self.searched = self.buffer.len().saturating_sub(1);
        events
    }
}

impl SseEvent {
    /// The event in `block`, its lines up to the blank one that ends it.
    fn parse(block: &[u8]) -> SseEvent {
        let mut event = String::from("message");
        let mut data: Vec<&str> = vec![];
        let block = String::from_utf8_lossy(block);
        for line in block.lines() {
            if let Some(value) = line.strip_prefix("event:") {
                event = value.trim_start().to_string();
            } else if let Some(value) = line.strip_prefix("data:") {
                data.push(value.strip_prefix(' ').unwrap_or(value));
            }
        }
        let data = data.join("\n");
        SseEvent { event, data }
    }
}

#[cfg(test)]
#[path = "../test/client.rs"]
mod tests;
