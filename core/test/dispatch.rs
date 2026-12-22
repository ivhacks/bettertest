// Tests of dispatch.rs, a child module of it (see the #[path] at its end).

use super::{entry, parse};
use crate::workdir;
use std::{path::PathBuf, process::ExitCode};

// Nothing listens on port 1: a worker there refuses every connection at once.
const NOBODY: &str = "http://127.0.0.1:1";

const PIPEDEF: &str = r#"
from bettertest import Labels, Sandbox, Stage, task

class Label(Labels):
    x86 = "x86"

SHARED = Sandbox(worker="http://127.0.0.1:1", image="debian:trixie")

class Build(Stage):
    labels = [Label.x86]

    @task()
    def by_labels():
        pass

class Install(Stage):
    @task(sandbox=SHARED)
    def in_shared():
        pass
"#;

fn pipedef() -> PathBuf {
    let dir = workdir::dir(&format!("dispatch-{}", uuid::Uuid::new_v4())).unwrap();
    let path = dir.join("app.py");
    std::fs::write(&path, PIPEDEF).unwrap();
    path
}

async fn dispatch(stage: &str, task: &str, worker: Option<&str>) -> Result<ExitCode, String> {
    let worker = worker.map(String::from);
    (entry(&pipedef(), stage, task, worker, &key_file()).await).map_err(|e| e.to_string())
}

/// A file holding the key of the workers of the tests in this process (see worker::key).
fn key_file() -> PathBuf {
    crate::worker::key().unwrap();
    crate::worker::key_file().unwrap()
}

/// Dispatch shows the worker its key, which it reads from a file: without one, it calls no worker.
#[tokio::test]
async fn dispatch_needs_the_worker_s_key() {
    let missing = workdir::dir("").unwrap().join("no-such-key");
    let ended = entry(&pipedef(), "Install", "in_shared", None, &missing).await;
    let why = ended.map_err(|e| e.to_string()).unwrap_err();
    assert!(
        why.starts_with(&format!(
            "could not read the worker's key from {}: ",
            missing.display()
        )),
        "{why}"
    );
    assert!(
        why.ends_with(
            "It is /var/tmp/bettertest/worker-key on the worker's machine: copy it here and name \
             the copy with --worker-key"
        ),
        "{why}"
    );
}

/// A stage or task the pipedef lacks, and a task that picks its worker by labels with no
/// --worker, are refused before any worker is called, saying which.
#[tokio::test]
async fn dispatch_refuses_what_it_cannot_run_saying_why() {
    let no_stage = dispatch("Deploy", "by_labels", None).await;
    assert_eq!(no_stage, Err(r#"pipedef has no stage "Deploy""#.into()));
    let no_task = dispatch("Build", "nope", None).await;
    assert_eq!(no_task, Err(r#"stage "Build" has no task "nope""#.into()));
    let by_labels = dispatch("Build", "by_labels", None).await;
    let refused = "this task picks its worker by labels: name one with --worker";
    assert_eq!(by_labels, Err(refused.into()));
}

/// A worker that cannot be reached fails the task (exit 1), rather than dispatch itself. A task in
/// one of the pipeline's sandboxes goes to the worker the sandbox names, with no --worker.
#[tokio::test]
async fn a_worker_out_of_reach_fails_the_task() {
    assert_eq!(
        dispatch("Build", "by_labels", Some(NOBODY)).await,
        Ok(ExitCode::from(1))
    );
    assert_eq!(
        dispatch("Install", "in_shared", None).await,
        Ok(ExitCode::from(1))
    );
}

/// A pipedef that cannot be read is named in the error, by dispatch and by parse: std's own said
/// only "No such file or directory (os error 2)", whichever of the arguments was wrong.
#[tokio::test]
async fn a_pipedef_that_cannot_be_read_is_named() {
    let missing = workdir::dir("")
        .unwrap()
        .join(format!("missing-{}.py", uuid::Uuid::new_v4()));
    let said = format!(
        "could not read {}: No such file or directory (os error 2)",
        missing.display()
    );
    let dispatched = entry(&missing, "Build", "by_labels", None, &key_file()).await;
    assert_eq!(dispatched.map_err(|e| e.to_string()), Err(said.clone()));
    let parsed = parse(&missing).await;
    assert_eq!(parsed.map_err(|e| e.to_string()), Err(said));
}
