use crate::{client, pipedef};
use bettertest_shared::{LogLine, LogStream};
use std::{
    error::Error,
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Runs one task straight on its worker, no boss involved, and prints its log to the terminal.
/// The worker cannot tell the difference: it is the same code path the boss uses.
/// `worker` is for a task that picks its worker by labels: dispatch has no workers to pick from.
/// It also overrides a worker url the pipedef names.
pub async fn entry(
    path: &Path,
    stage_name: &str,
    task_name: &str,
    worker: Option<String>,
) -> Result<ExitCode, Box<dyn Error>> {
    let source = std::fs::read_to_string(path)?;
    let pipeline = pipedef::parse(&source).await?;
    let Some(stage) = pipeline.stages.iter().find(|s| s.name == stage_name) else {
        return Err(format!("pipedef has no stage {stage_name:?}").into());
    };
    let Some(task) = stage.tasks.iter().find(|t| t.name == task_name) else {
        return Err(format!("stage {stage_name:?} has no task {task_name:?}").into());
    };

    // A task in one of the pipeline's sandboxes gets one of its own.
    let mut stage = stage.clone();
    if let Some(name) = &task.sandbox {
        stage.sandbox = pipeline.sandboxes.get(name).cloned();
    }
    let named = stage.sandbox.as_ref().map_or(&task.worker, |s| &s.worker);
    let Some(worker) = worker.or_else(|| named.clone()) else {
        return Err("this task picks its worker by labels: name one with --worker".into());
    };

    let http = client::http()?;
    let passed = client::execute_task(&http, &worker, &source, &stage, task, &mut Terminal).await;
    Ok(ExitCode::from(u8::from(!passed)))
}

/// Prints the pipedef's stages and tasks as JSON. Does not touch a worker.
pub async fn parse(path: &Path) -> Result<(), Box<dyn Error>> {
    let source = std::fs::read_to_string(path)?;
    let pipeline = pipedef::parse(&source).await?;
    println!("{}", serde_json::to_string_pretty(&pipeline)?);
    Ok(())
}

/// Dispatch runs one task outside any run. Its log goes to the terminal, and the artifacts it
/// publishes to the current directory.
struct Terminal;

impl client::TaskIo for Terminal {
    fn log_lines(&mut self, lines: Vec<LogLine>) {
        for LogLine { stream, line } in lines {
            match stream {
                LogStream::Stdout => println!("{line}"),
                LogStream::Stderr => eprintln!("{line}"),
                LogStream::Bettertest => eprintln!("[bettertest] {line}"),
            }
        }
    }

    fn outputs(&self) -> Result<PathBuf, String> {
        Ok(PathBuf::from("."))
    }
}
