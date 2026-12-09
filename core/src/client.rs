// Talks to workers. The boss and the dispatch command both run tasks through here, so a task does
// exactly the same thing whether it was kicked from the web ui or from a laptop.

use crate::{
    workdir,
    worker::{StartSandbox, Started},
};
use bettertest_shared::{
    Artifact, LogLine, LogStream, Run, Sandbox, Stage, Task, Tests, duration, valid_artifact_name,
};
use reqwest::{Client, Response, multipart::Form};
use std::{fs, path::Path, path::PathBuf, time::Duration};
use tokio::{io::AsyncWriteExt, sync::watch};
use uuid::Uuid;

pub fn http() -> reqwest::Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
}

/// The sandbox a task's commands go to, as `start-task` names it. The worker hands out the ids.
#[derive(Clone)]
pub enum Target {
    None,
    Container(String),
    Vm(String),
}

/// What a task hands back to whoever started it, and what it asks them for.
pub trait TaskIo {
    fn log(&mut self, stream: LogStream, line: String);

    /// Lines that arrived together, which the boss writes in one go.
    fn log_lines(&mut self, lines: Vec<LogLine>) {
        for line in lines {
            self.log(line.stream, line.line);
        }
    }

    /// What the task said of its tests with tests().
    fn tests(&mut self, _tests: Tests) {}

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
    /// What the task shows the boss to fetch its checkout and artifacts.
    pub token: Option<&'a str>,
    /// Says why, once the run is cancelled.
    pub cancelled: watch::Receiver<Option<String>>,
}

/// How long the boss waits before asking a worker again after it answered 409. The slot it still
/// holds belongs to a task that has already exited, or to a dispatch, and is free within this.
const BUSY_AGAIN: Duration = Duration::from_millis(200);

enum StartError {
    /// The worker is already running as many tasks as it takes. The task did not start.
    Busy(String),
    Failed(String),
}

impl From<String> for StartError {
    fn from(value: String) -> Self {
        StartError::Failed(value)
    }
}

/// Runs one task on `worker` in a sandbox of its own: start it, run the task body, stop it. The
/// sandbox is the stage's if the stage declares one, else the task's. Returns whether the task
/// passed.
pub async fn execute_task(
    http: &Client,
    worker: &str,
    pipedef: &str,
    stage: &Stage,
    task: &Task,
    io: &mut impl TaskIo,
) -> bool {
    let sandbox = stage.sandbox.clone().unwrap_or_else(|| Sandbox {
        worker: task.worker.clone(),
        labels: task.labels.clone(),
        image: task.image.clone(),
        vm: task.vm.clone(),
        arch: task.arch,
        parallel: false,
    });
    let cancelled = io.boss().map(|boss| boss.cancelled);
    let mut log = |stream, line| io.log(stream, line);
    let target = match start_sandbox(http, worker, &sandbox, &mut log, cancelled).await {
        Ok(target) => target,
        Err(e) => {
            io.log(LogStream::Bettertest, e);
            return false;
        }
    };
    let passed = run_task(http, worker, pipedef, &stage.name, task, &target, io).await;
    // A sandbox that will not stop is leaking worker resources. The task did not pass cleanly.
    match stop_sandbox(http, worker, &target).await {
        Ok(()) => passed,
        Err(e) => {
            io.log(LogStream::Bettertest, e);
            false
        }
    }
}

/// Starts the sandbox on `worker`. Cancelling the run stops the wait at once: a VM can take
/// minutes to boot, and a cancelled run should not. The worker still finishes starting it, so it is
/// stopped as soon as it is up rather than left running.
pub async fn start_sandbox(
    http: &Client,
    worker: &str,
    sandbox: &Sandbox,
    log: &mut impl FnMut(LogStream, String),
    mut cancelled: Option<watch::Receiver<Option<String>>>,
) -> Result<Target, String> {
    let (kind, image, target): (_, _, fn(String) -> Target) = match (&sandbox.image, &sandbox.vm) {
        (Some(image), _) => ("container", image, Target::Container),
        (None, Some(image)) => ("vm", image, Target::Vm),
        (None, None) => return Ok(Target::None),
    };
    log(LogStream::Bettertest, format!("starting {kind} {image}"));
    let url = format!("{worker}/start-{kind}");
    let (image, arch) = (image.clone(), sandbox.arch);
    let request = http.post(&url).json(&StartSandbox { image, arch });
    // Ok is the sandbox's id, once it is up.
    let mut starting = tokio::spawn(async move {
        let response = check(&url, request.send().await).await?;
        let started: Started =
            (response.json().await).map_err(|e| format!("bad response from {url}: {e}"))?;
        Ok::<_, String>(started.id)
    });
    let id = tokio::select! {
        started = &mut starting => started.map_err(|e| e.to_string())??,
        reason = cancellation(&mut cancelled) => {
            let (http, worker) = (http.clone(), worker.to_string());
            tokio::spawn(async move {
                if let Ok(Ok(id)) = starting.await {
                    let _ = stop_sandbox(&http, &worker, &target(id)).await;
                }
            });
            return Err(reason);
        }
    };
    log(LogStream::Bettertest, format!("started {kind} {id}"));
    Ok(target(id))
}

pub async fn stop_sandbox(http: &Client, worker: &str, target: &Target) -> Result<(), String> {
    let url = match target {
        Target::None => return Ok(()),
        Target::Container(id) => format!("{worker}/container/{id}"),
        Target::Vm(id) => format!("{worker}/vm/{id}"),
    };
    check(&url, http.delete(&url).send().await).await.map(drop)
}

/// Runs the task body on `worker`, in an already started sandbox. Returns whether it passed.
pub async fn run_task(
    http: &Client,
    worker: &str,
    pipedef: &str,
    stage: &str,
    task: &Task,
    target: &Target,
    io: &mut impl TaskIo,
) -> bool {
    // A timeout too big for a Duration is as good as none.
    let limit = task
        .timeout
        .and_then(|t| Duration::try_from_secs_f64(t).ok());
    let started = async {
        let mut said = false;
        loop {
            match start_task(http, worker, pipedef, stage, task, target, io).await {
                Ok(code) => return Ok(code),
                Err(StartError::Failed(e)) => return Err(e),
                // The boss's own count said this worker had a slot. The worker disagreed: a task
                // that just exited still held its permit, or a dispatch is using one. Wait.
                Err(StartError::Busy(why)) if io.boss().is_some() => {
                    if !said {
                        io.log(LogStream::Bettertest, format!("waiting: {why}"));
                        said = true;
                    }
                    let mut cancelled = io.boss().map(|boss| boss.cancelled);
                    tokio::select! {
                        () = tokio::time::sleep(BUSY_AGAIN) => {}
                        reason = cancellation(&mut cancelled) => return Err(reason),
                    }
                }
                Err(StartError::Busy(why)) => return Err(why),
            }
        }
    };
    let ended = match limit {
        // Giving up drops the connection to the worker, which kills the task and all it started.
        Some(limit) => tokio::time::timeout(limit, started).await.map_err(|_| {
            let ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
            format!("timed out after {}", duration(ms))
        }),
        None => Ok(started.await),
    };
    match ended.and_then(|exit| exit) {
        Ok(exit_code) => {
            io.log(LogStream::Bettertest, format!("exit code {exit_code}"));
            exit_code == 0
        }
        Err(e) => {
            io.log(LogStream::Bettertest, e);
            false
        }
    }
}

/// Streams the task body's output into the log, saves the artifacts it published, and returns its
/// exit code.
async fn start_task(
    http: &Client,
    worker: &str,
    pipedef: &str,
    stage: &str,
    task: &Task,
    target: &Target,
    io: &mut impl TaskIo,
) -> Result<i32, StartError> {
    let mut form = Form::new()
        .text("pipedef", pipedef.to_string())
        .text("stage", stage.to_string())
        .text("task", task.name.clone());
    match target {
        Target::None => {}
        Target::Container(id) => form = form.text("target", format!("container:{id}")),
        Target::Vm(id) => form = form.text("target", format!("vm:{id}")),
    }
    if let Some(boss) = io.boss() {
        form = form
            .text("pipeline", boss.run.pipeline.clone())
            .text("run", boss.run.id.to_string())
            .text("boss_port", boss.port.to_string());
        if let Some(commit) = &boss.run.commit {
            form = form.text("commit", commit.sha.clone());
        }
        if let Some(token) = boss.token {
            form = form.text("boss_token", token.to_string());
        }
        if let Some(name) = boss.name {
            form = form.text("boss_name", name.to_string());
        }
    }

    let url = format!("{worker}/start-task");
    let sent = http.post(&url).multipart(form).send().await;
    let busy = matches!(&sent, Ok(r) if r.status() == reqwest::StatusCode::CONFLICT);
    let mut response = match check(&url, sent).await {
        Err(e) if busy => return Err(StartError::Busy(e)),
        sent => sent?,
    };

    let mut events = SseDecoder::default();
    let mut cancelled = io.boss().map(|boss| boss.cancelled);
    // What the task printed waits up to LINES_WAIT to be logged with what it prints next.
    let mut lines = vec![];
    let mut log_at = None;
    let exit = 'stream: loop {
        let log_time = async {
            match log_at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        // Hanging up makes the worker kill the task. The caller still stops its sandbox.
        let chunk = tokio::select! {
            chunk = tokio::time::timeout(QUIET, response.chunk()) => chunk,
            reason = cancellation(&mut cancelled) => break Err(reason.into()),
            () = log_time => {
                io.log_lines(std::mem::take(&mut lines));
                log_at = None;
                continue;
            }
        };
        let chunk = match chunk {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => break Err(format!("{url} ended without an exit code").into()),
            Ok(Err(e)) => break Err(format!("lost connection to {url}: {}", why(&e)).into()),
            // Frozen, unplugged or gone off the network: a dead machine never says goodbye.
            Err(_) => {
                break Err(format!(
                    "lost {worker}: it has said nothing for {}s, not even a keep-alive",
                    QUIET.as_secs()
                )
                .into());
            }
        };
        for (event, data) in events.feed(&chunk) {
            match event.as_str() {
                "stdout" | "stderr" => {
                    let stream = LogStream::parse(&event).unwrap_or(LogStream::Stdout);
                    lines.push(LogLine { stream, line: data });
                }
                "artifact" => {
                    io.log_lines(std::mem::take(&mut lines));
                    let outputs = io.outputs()?;
                    let artifact = save_artifact(http, worker, &data, &outputs).await?;
                    let size = artifact.size;
                    io.log(
                        LogStream::Bettertest,
                        format!("kept artifact {} ({size} bytes)", artifact.name),
                    );
                    io.saved(artifact);
                }
                "tests" => {
                    io.log_lines(std::mem::take(&mut lines));
                    let tests: Tests = serde_json::from_str(&data)
                        .map_err(|e| format!("bad tests {data:?}: {e}"))?;
                    let said = format!("{} tests, {} failed", tests.total, tests.failed);
                    io.log(LogStream::Bettertest, said);
                    io.tests(tests);
                }
                "exit" => {
                    break 'stream data
                        .parse()
                        .map_err(|_| StartError::Failed(format!("bad exit code {data:?}")));
                }
                _ => {}
            }
        }
        if !lines.is_empty() && log_at.is_none() {
            log_at = Some(tokio::time::Instant::now() + LINES_WAIT);
        }
    };
    io.log_lines(lines);
    exit
}

/// One write per line would take most of the boss's time.
const LINES_WAIT: Duration = Duration::from_millis(20);

/// A running task's stream from its worker carries a keep-alive every 15 seconds. Silence for
/// longer means the worker is gone, even when the connection never said so.
pub const QUIET: Duration = Duration::from_secs(45);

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
    http: &Client,
    worker: &str,
    published: &str,
    dir: &Path,
) -> Result<Artifact, String> {
    let name = match published.split_once('/') {
        Some((id, name)) if Uuid::parse_str(id).is_ok() && valid_artifact_name(name) => name,
        _ => return Err(format!("the worker published a bad artifact {published:?}")),
    };
    let url = format!("{worker}/output/{published}");
    let response = check(&url, http.get(&url).send().await).await?;
    let failed = |e| format!("could not save artifact {name}: {e}");
    workdir::shared_dir(dir).map_err(|e| failed(e.to_string()))?;
    let size = save(response, &url, &dir.join(name))
        .await
        .map_err(failed)?;
    Ok(Artifact {
        name: name.to_string(),
        size,
    })
}

/// Streams the body of `response`, from `url`, into a new file at `path`, through a partial one
/// beside it, so that `path` never holds half a file. Ok is its size.
pub async fn save(mut response: Response, url: &str, path: &Path) -> Result<u64, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let partial = path.with_file_name(format!(".{name}.{}", Uuid::new_v4().simple()));
    let file = workdir::new_shared_file(&partial).map_err(|e| e.to_string())?;
    let mut file = tokio::fs::File::from_std(file);
    let mut size = 0;
    let written = async {
        let lost = |e| format!("lost connection to {url}: {}", why(&e));
        while let Some(chunk) = response.chunk().await.map_err(lost)? {
            file.write_all(&chunk).await.map_err(|e| e.to_string())?;
            size += chunk.len() as u64;
        }
        file.flush().await.map_err(|e| e.to_string())?;
        fs::rename(&partial, path).map_err(|e| e.to_string())
    }
    .await;
    if written.is_err() {
        let _ = fs::remove_file(&partial);
    }
    written.map(|()| size)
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
}

impl SseDecoder {
    /// Returns every complete `(event, data)` pair received so far.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<(String, String)> {
        self.buffer.extend_from_slice(chunk);
        let mut events = vec![];
        while let Some(end) = self.buffer.windows(2).position(|w| w == b"\n\n") {
            let block: Vec<u8> = self.buffer.drain(..end + 2).collect();
            let mut event = String::from("message");
            let mut data: Vec<&str> = vec![];
            let block = String::from_utf8_lossy(&block);
            for line in block.lines() {
                if let Some(value) = line.strip_prefix("event:") {
                    event = value.trim_start().to_string();
                } else if let Some(value) = line.strip_prefix("data:") {
                    data.push(value.strip_prefix(' ').unwrap_or(value));
                }
            }
            if !data.is_empty() {
                events.push((event, data.join("\n")));
            }
        }
        events
    }
}

#[cfg(test)]
#[path = "../test/client.rs"]
mod tests;
