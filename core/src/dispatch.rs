use crate::{client, pipedef};
use bettertest_shared::{LogLine, LogStream, TASKS};
use std::{
    error::Error,
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Runs one task straight on its worker, no boss involved, and prints its log to the terminal.
/// The worker cannot tell the difference: it is the same code path the boss uses.
/// `worker` is for a task that picks its worker by labels: dispatch has no workers to pick from.
/// It also overrides a worker url the pipedef names. `key` is the file holding the worker's key.
pub async fn entry(
    path: &Path,
    task_name: &str,
    worker: Option<String>,
    key: &Path,
) -> Result<ExitCode, Box<dyn Error>> {
    let source = read(path)?;
    let pipeline = pipedef::parse(&source).await?;
    let task = pipeline.task(TASKS, task_name);
    let task = task.ok_or_else(|| format!("pipedef has no task {task_name:?}"))?;

    // A task in one of the pipeline's sandboxes gets one of its own.
    let sandbox = (task.sandbox.as_ref()).and_then(|name| pipeline.sandboxes.get(name));
    let named = sandbox.map_or(&task.worker, |s| &s.worker);
    let worker = worker.or_else(|| named.clone());
    let worker = worker.ok_or("this task picks its worker by labels: name one with --worker")?;

    let key = std::fs::read_to_string(key).map_err(|e| {
        format!(
            "could not read the worker's key from {}: {e}. It is /var/tmp/bettertest/worker-key \
             on the worker's machine: copy it here and name the copy with --worker-key",
            key.display()
        )
    })?;
    let worker = client::WorkerClient::new(&worker, Some(key.trim()))?;
    let io = &mut Terminal;
    let passed = client::execute_task(&worker, &source, TASKS, sandbox, task, io).await;
    Ok(ExitCode::from(u8::from(!passed)))
}

/// Prints the pipedef's tasks as JSON. Does not touch a worker.
pub async fn parse(path: &Path) -> Result<(), Box<dyn Error>> {
    let pipeline = pipedef::parse(&read(path)?).await?;
    println!("{}", serde_json::to_string_pretty(&pipeline)?);
    Ok(())
}

/// The pipedef at `path`. Err names it: std's error alone ("No such file or directory") does not.
fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("could not read {}: {e}", path.display()))
}

/// Dispatch runs one task outside any run. Its log goes to the terminal, and the artifacts it
/// publishes to the current directory.
struct Terminal;

impl client::TaskIo for Terminal {
    fn log_line(&mut self, LogLine { stream, line }: LogLine) {
        match stream {
            LogStream::Stdout => println!("{line}"),
            LogStream::Stderr => eprintln!("{line}"),
            LogStream::Bettertest => eprintln!("[bettertest] {line}"),
        }
    }

    fn outputs(&self) -> Result<PathBuf, String> {
        Ok(PathBuf::from("."))
    }
}

#[cfg(test)]
#[path = "../test/dispatch.rs"]
mod tests;
