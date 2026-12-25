use bettertest_shared::{Pipeline, Run};
use rustix::process::{Pid, Signal, kill_process_group};
use serde::{Deserialize, Serialize};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};
use uuid::Uuid;

// The python half of bettertest travels inside the binary. Nothing is installed on any machine.
pub const LIBRARY: &str = include_str!("../../pylib/src/bettertest/__init__.py");
const GLUE: &str = include_str!("../scripts/glue.py");

/// A line of glue.py's input: the library, then the pipedef, then what to do with it (see glue.py).
pub fn line(value: impl Serialize) -> Vec<u8> {
    // Strings and JSON values always serialize.
    let mut line = serde_json::to_vec(&value).unwrap_or_default();
    line.push(b'\n');
    line
}

/// glue.py, started to do `command` with the pipedef, its pipes ready to talk to.
pub fn glue(command: &str) -> Result<Child, String> {
    Command::new("python3")
        // -u: unbuffered, so lines show up as a task prints them, not in bursts.
        .args(["-u", "-c", GLUE, command])
        // Tracebacks are read in the UI: plain, though Python 3.13+ colors them wherever the
        // machine sets FORCE_COLOR (to anything, even 0).
        .env("PYTHON_COLORS", "0")
        // With what it starts, so the boss can end all of it (see ask).
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start python3: {e}"))
}

/// Runs the pipedef in python and reads back its stages and tasks. Err is python's complaint.
pub async fn parse(pipedef: &str) -> Result<Pipeline, String> {
    let json = ask("parse", pipedef, None, |_| Err(String::new())).await?;
    serde_json::from_str(&json).map_err(|e| format!("pipedef dumped bad json: {e}"))
}

/// How long python may take to parse a pipedef, or to draw all of a run's views: a pipedef's top
/// level can hang, and a boss waits on parsing before it listens.
pub const PYTHON_TIME: Duration = Duration::from_secs(60);

/// A view's question to the boss, from log() in the library.
#[derive(Deserialize)]
struct Ask {
    log: Uuid,
}

/// Has glue.py do `command` with the pipedef and returns the line it answers with, answering its
/// questions for the logs of tasks with `log` meanwhile. Err is python's complaint. "views" draws
/// the pipedef's views of `run` as JSON for the results page (views_json in the library): none for
/// a pipedef that no longer loads.
pub async fn ask(
    command: &str,
    pipedef: &str,
    run: Option<&Run>,
    log: impl Fn(Uuid) -> Result<String, String>,
) -> Result<String, String> {
    let mut child = glue(command)?;
    let group = child
        .id()
        .and_then(|pid| Pid::from_raw(pid.try_into().ok()?));
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err("python3 has no pipes".into());
    };
    let input = [
        line(LIBRARY),
        line(pipedef),
        line(serde_json::json!({ "run": run })),
    ]
    .concat();
    // Owning stdin, this closes it once done, which ends a python still waiting for an answer.
    // None once python stops answering, or reading: what it says on stderr is why.
    let talk = async move {
        if stdin.write_all(&input).await.is_err() {
            return Ok(None);
        }
        let mut lines = BufReader::new(stdout).lines();
        let failed = |e: std::io::Error| format!("python3 failed: {e}");
        while let Some(line) = lines.next_line().await.map_err(failed)? {
            let Ok(Ask { log: task }) = serde_json::from_str(&line) else {
                return Ok(Some(line));
            };
            if stdin.write_all(&self::line(log(task)?)).await.is_err() {
                return Ok(None);
            }
        }
        Ok::<_, String>(None)
    };
    // Read alongside, or a pipedef that prints a lot fills the pipe and waits forever. An answer
    // does not wait for its end: a program the pipedef left running holds stderr open.
    let mut reading = tokio::spawn(async move {
        let mut complaint = vec![];
        let _ = stderr.read_to_end(&mut complaint).await;
        String::from_utf8_lossy(&complaint).into_owned()
    });
    let answered = async {
        let talked = talk.await;
        // A python that stopped answering has said why once it has ended.
        if let Ok(None) = talked {
            let _ = child.wait().await;
        }
        // The pipedef's top level ran here for this answer alone. What it started and left running
        // goes with python, rather than stay on the boss, holding stderr open.
        if let Some(group) = group {
            let _ = kill_process_group(group, Signal::KILL);
        }
        match talked? {
            Some(answer) => Ok(answer),
            None => {
                let complaint = (&mut reading).await.unwrap_or_default();
                // A notice is never blank.
                if complaint.trim().is_empty() {
                    Err(format!("python3 ended without answering {command}"))
                } else {
                    Err(complaint)
                }
            }
        }
    };
    let answer = tokio::time::timeout(PYTHON_TIME, answered).await;
    reading.abort();
    answer.map_err(|_| format!("{command} took over {}s", PYTHON_TIME.as_secs()))?
}

#[cfg(test)]
#[path = "../test/pipedef.rs"]
mod tests;
