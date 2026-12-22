// Tests of main.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use clap::Parser;

/// Docker is the one thing bettertest's tests need from the machine. A test that uses it calls
/// this first, so that without it the test fails saying so, not on whatever came back instead.
pub fn require_docker() {
    let info = std::process::Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .output();
    let why = match info {
        Ok(out) if out.status.success() => return,
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
        Err(e) => format!("could not run docker: {e}"),
    };
    panic!(
        "this test needs docker, the one thing the tests need from the machine: install it and \
         start its daemon, as the cloud VM's start script does. docker info said: {why}"
    );
}

fn parse(args: &[&str]) -> Command {
    Command::try_parse_from(args).unwrap()
}

#[test]
fn boss_port_defaults_to_7357() {
    let Command::Boss(boss) = parse(&["bettertest", "boss", "app.py"]) else {
        panic!("expected boss");
    };
    assert_eq!(boss.boss_port, 7357);
}

#[test]
fn worker_port_defaults_to_7358() {
    let Command::Worker { worker_port, .. } = parse(&["bettertest", "worker"]) else {
        panic!("expected worker");
    };
    assert_eq!(worker_port, 7358);
}

#[test]
fn unified_ports_default() {
    let Command::Unified { boss, worker_port } = parse(&["bettertest", "unified", "app.py"]) else {
        panic!("expected unified");
    };
    assert_eq!(boss.boss_port, 7357);
    assert_eq!(worker_port, 7358);
}

/// Artifacts get a port of their own, an origin apart from the boss's.
#[test]
fn artifact_port_defaults_to_7359_and_takes_a_flag() {
    let Command::Boss(boss) = parse(&["bettertest", "boss", "app.py"]) else {
        panic!("expected boss");
    };
    assert_eq!(boss.artifact_port, 7359);
    let flagged = ["bettertest", "unified", "--artifact-port", "8001", "app.py"];
    let Command::Unified { boss, .. } = parse(&flagged) else {
        panic!("expected unified");
    };
    assert_eq!(boss.artifact_port, 8001);
}

#[test]
fn boss_port_flag() {
    let Command::Boss(boss) = parse(&["bettertest", "boss", "--boss-port", "8000", "app.py"])
    else {
        panic!("expected boss");
    };
    assert_eq!(boss.boss_port, 8000);
}

#[test]
fn worker_port_flag() {
    let Command::Worker { worker_port, .. } =
        parse(&["bettertest", "worker", "--worker-port", "8001"])
    else {
        panic!("expected worker");
    };
    assert_eq!(worker_port, 8001);
}

#[test]
fn unified_takes_both_ports() {
    let Command::Unified { boss, worker_port } = parse(&[
        "bettertest",
        "unified",
        "--boss-port",
        "8000",
        "--worker-port",
        "8001",
        "app.py",
    ]) else {
        panic!("expected unified");
    };
    assert_eq!(boss.boss_port, 8000);
    assert_eq!(worker_port, 8001);
}

/// Unified takes what the boss does: sources on the command line or in a file, or both.
#[test]
fn unified_takes_the_boss_s_sources() {
    let Command::Unified { boss, .. } = parse(&["bettertest", "unified", "--sources", "s.txt"])
    else {
        panic!("expected unified");
    };
    assert_eq!(boss.sources_file, Some("s.txt".into()));
    assert!(Command::try_parse_from(["bettertest", "unified"]).is_err());
    assert!(Command::try_parse_from(["bettertest", "boss"]).is_err());
}

#[test]
fn port_zero_is_refused() {
    assert!(Command::try_parse_from(["bettertest", "boss", "--boss-port", "0", "app.py"]).is_err());
    assert!(Command::try_parse_from(["bettertest", "worker", "--worker-port", "0"]).is_err());
}

unsafe extern "C" {
    fn dup(fd: i32) -> i32;
    fn dup2(from: i32, to: i32) -> i32;
}

/// Run by `printing_to_a_full_disk_does_not_panic`, in a process of its own, since it points this
/// process's stdout and stderr at /dev/full for a moment.
#[test]
#[ignore]
fn print_to_dev_full() {
    use std::os::fd::AsRawFd;
    let full = std::fs::File::options()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let (stdout, stderr) = unsafe { (dup(1), dup(2)) };
    unsafe {
        dup2(full.as_raw_fd(), 1);
        dup2(full.as_raw_fd(), 2);
    }
    println!("a line the disk has no room for");
    eprintln!("nor this one");
    unsafe {
        dup2(stdout, 1);
        dup2(stderr, 2);
    }
}

#[test]
fn printing_to_a_full_disk_does_not_panic() {
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "tests::print_to_dev_full",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    let output = String::from_utf8_lossy(&child.stdout);
    assert!(child.status.success(), "{output}");
    assert!(output.contains("1 passed"), "{output}");
}

/// A task still going when its command ends keeps a runtime that works until the process is gone.
/// The prober waits until tokio would refuse blocking work, as a runtime being torn down does, and
/// only then lets the task ask for some: a boss going on with a run once its worker said it was
/// restarting read the pipedef just then, got "background task failed", and failed the run.
#[test]
fn a_task_still_going_as_the_command_ends_is_not_refused() {
    use std::sync::{Arc, atomic::*, mpsc};
    let (go, wait) = mpsc::channel();
    let (read, result) = mpsc::channel();
    let (handle, runtime) = mpsc::channel();
    let ended = Arc::new(AtomicBool::new(false));
    let over = ended.clone();
    let prober = std::thread::spawn(move || {
        let runtime: tokio::runtime::Handle = runtime.recv().unwrap();
        loop {
            let ran = Arc::new(AtomicBool::new(false));
            let probe = runtime.spawn_blocking({
                let ran = ran.clone();
                move || ran.store(true, Ordering::SeqCst)
            });
            std::thread::sleep(std::time::Duration::from_millis(10));
            let refused = probe.is_finished() && !ran.load(Ordering::SeqCst);
            if refused || over.load(Ordering::SeqCst) {
                return go.send(()).unwrap();
            }
        }
    });
    let command = async move {
        let (started, holding) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            // Holds a worker thread, as a busy one would, until the prober says.
            started.send(()).unwrap();
            wait.recv().unwrap();
            let metadata = tokio::fs::metadata("/").await;
            read.send(metadata.map(|_| ()).map_err(|e| e.to_string()))
                .unwrap();
        });
        holding.await.unwrap();
        handle.send(tokio::runtime::Handle::current()).unwrap();
    };
    block_on(command).unwrap();
    ended.store(true, Ordering::SeqCst);
    prober.join().unwrap();
    let timeout = std::time::Duration::from_secs(10);
    assert_eq!(result.recv_timeout(timeout), Ok(Ok(())));
}

/// A file in a fresh scratch directory, holding `text`.
fn sources_file(text: &str) -> PathBuf {
    let dir = crate::workdir::dir("tests")
        .unwrap()
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("sources.txt");
    std::fs::write(&file, text).unwrap();
    file
}

/// What `boss --sources <file> <more>` says, for a boss that cannot start: it says why before it
/// listens, so nothing here takes a port.
async fn boss_with_sources(file: &std::path::Path, more: &[&str]) -> String {
    let mut args = vec!["bettertest", "boss", "--sources", file.to_str().unwrap()];
    args.extend(more);
    let Command::Boss(boss) = parse(&args) else {
        panic!("expected boss");
    };
    boss.serve(None).await.unwrap_err().to_string()
}

/// Blank lines, indentation, `#` comments and the carriage returns of a file written on Windows
/// are no sources: a file of only those lists none, and the boss does not start. The sources on
/// the command line do not make up for it.
#[tokio::test]
async fn a_sources_file_of_comments_and_blank_lines_lists_no_sources() {
    let file = sources_file("# the forge, later\r\n\r\n   \t\n  # http://ci:TOKEN@forge/app.git\n");
    let said = format!("{} lists no sources", file.display());
    assert_eq!(boss_with_sources(&file, &[]).await, said);
    assert_eq!(boss_with_sources(&file, &["app.py"]).await, said);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// A sources file that lists one goes on to the next check: here a certificate that is not there.
#[tokio::test]
async fn a_sources_file_that_lists_one_is_taken() {
    let file = sources_file("# the forge\r\n  pipedefs  \r\n");
    let missing = file.with_file_name("missing.crt");
    let flags = [
        "--cert",
        missing.to_str().unwrap(),
        "--key",
        missing.to_str().unwrap(),
    ];
    let said = boss_with_sources(&file, &flags).await;
    let start = format!("could not use {} as a PEM certificate", missing.display());
    assert!(said.starts_with(&start), "{said}");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// A sources file that is not there keeps the boss from starting, saying which.
#[tokio::test]
async fn a_missing_sources_file_is_refused_saying_which() {
    let missing = std::path::Path::new("/nonexistent/bettertest/sources.txt");
    let said = boss_with_sources(missing, &["app.py"]).await;
    let start = format!("could not read sources from {}: ", missing.display());
    assert!(said.starts_with(&start), "{said}");
    assert!(said.contains("No such file"), "{said}");
}

/// --cert and --key come together or not at all, and ports past 65535 are refused.
#[test]
fn https_needs_both_a_certificate_and_its_key() {
    let both = [
        "bettertest",
        "boss",
        "--cert",
        "c.pem",
        "--key",
        "k.pem",
        "app.py",
    ];
    let Command::Boss(boss) = parse(&both) else {
        panic!("expected boss");
    };
    assert_eq!(boss.cert, Some("c.pem".into()));
    assert_eq!(boss.key, Some("k.pem".into()));
    assert!(Command::try_parse_from(["bettertest", "boss", "--cert", "c.pem", "app.py"]).is_err());
    assert!(Command::try_parse_from(["bettertest", "boss", "--key", "k.pem", "app.py"]).is_err());
    let big = ["bettertest", "worker", "--worker-port", "65536"];
    assert!(Command::try_parse_from(big).is_err());
}

/// A worker runs one task at a time unless told otherwise, never none, and takes labels one a flag.
#[test]
fn a_worker_takes_labels_and_a_task_count_of_one_or_more() {
    let Command::Worker { labels, tasks, .. } = parse(&["bettertest", "worker"]) else {
        panic!("expected worker");
    };
    assert_eq!((labels.len(), tasks), (0, 1));
    let flags = [
        "bettertest",
        "worker",
        "--label",
        "gpu",
        "--label",
        "pcba",
        "--tasks",
        "8",
    ];
    let Command::Worker { labels, tasks, .. } = parse(&flags) else {
        panic!("expected worker");
    };
    assert_eq!((labels, tasks), (vec!["gpu".into(), "pcba".into()], 8));
    assert!(Command::try_parse_from(["bettertest", "worker", "--tasks", "0"]).is_err());
}

/// Dispatch needs a stage and a task, and takes a worker's url; parse needs a pipedef.
#[test]
fn dispatch_needs_a_stage_and_a_task() {
    let flags = [
        "bettertest",
        "dispatch",
        "app.py",
        "-s",
        "Test",
        "-t",
        "unit",
        "-w",
        "http://w:7358",
    ];
    let Command::Dispatch {
        pipedef,
        stage,
        task,
        worker,
        worker_key,
    } = parse(&flags)
    else {
        panic!("expected dispatch");
    };
    assert_eq!(pipedef, PathBuf::from("app.py"));
    assert_eq!((stage.as_str(), task.as_str()), ("Test", "unit"));
    assert_eq!(worker.as_deref(), Some("http://w:7358"));
    // The key of a worker on this machine, unless told otherwise.
    assert_eq!(worker_key, PathBuf::from("/var/tmp/bettertest/worker-key"));
    assert!(Command::try_parse_from(["bettertest", "dispatch", "app.py", "-s", "Test"]).is_err());
    assert!(Command::try_parse_from(["bettertest", "parse"]).is_err());
}

/// A poisoned mutex still locks, its data as the panicking thread left it.
#[test]
fn a_poisoned_mutex_still_locks() {
    let mutex = std::sync::Arc::new(Mutex::new(1));
    let held = mutex.clone();
    let panicked = std::thread::spawn(move || {
        let mut guard = held.lock().unwrap();
        *guard = 2;
        panic!("on purpose");
    })
    .join();
    assert!(panicked.is_err());
    assert!(mutex.is_poisoned());
    assert_eq!(*lock(&mutex), 2);
}

/// worker --localhost is for a worker beside its boss; without it a worker listens everywhere.
#[test]
fn worker_localhost_is_off_unless_asked() {
    let Command::Worker { localhost, .. } = parse(&["bettertest", "worker"]) else {
        panic!("expected worker");
    };
    assert!(!localhost);
    let Command::Worker { localhost, .. } = parse(&["bettertest", "worker", "--localhost"]) else {
        panic!("expected worker");
    };
    assert!(localhost);
}
