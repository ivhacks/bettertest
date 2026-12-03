// Tests of worker.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr},
    os::unix::fs::OpenOptionsExt,
    time::Duration,
};

fn start_task(
    pipeline: Option<&str>,
    run: Option<&str>,
    boss_name: Option<&str>,
    boss_port: Option<u16>,
) -> StartTask {
    StartTask {
        pipedef: String::new(),
        stage: String::new(),
        task: String::new(),
        target: None,
        pipeline: pipeline.map(str::to_string),
        run: run.map(str::to_string),
        commit: None,
        boss_name: boss_name.map(str::to_string),
        boss_token: None,
        boss_port,
    }
}

fn address(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), port)
}

#[test]
fn boss_url_uses_the_port_from_the_start_task_address() {
    let run = "01234567-89ab-cdef-0123-456789abcdef";
    let req = start_task(Some("app"), Some(run), None, Some(8000));
    let url = boss_url(&req, address(8000)).unwrap();
    assert_eq!(url.as_deref(), Some("http://192.0.2.1:8000"));
}

#[test]
fn https_boss_url_uses_the_port_from_the_start_task_address() {
    let run = "01234567-89ab-cdef-0123-456789abcdef";
    let req = start_task(Some("app"), Some(run), Some("ci.example"), Some(8443));
    let url = boss_url(&req, address(8443)).unwrap();
    assert_eq!(url.as_deref(), Some("https://ci.example:8443"));
}

#[test]
fn dispatch_has_no_boss_url() {
    let req = start_task(None, None, None, None);
    assert_eq!(boss_url(&req, address(7357)).unwrap(), None);
}

#[test]
fn the_printed_listen_url_is_ipv6_loopback() {
    assert_eq!(listen_url(7358), "http://[::1]:7358");
    assert_eq!(listen_url(8001), "http://[::1]:8001");
}

const PIPEDEF: &str = "
from bettertest import Stage, task

class T(Stage):
    @task()
    def noop():
        pass

    @task()
    def sleep():
        import time
        time.sleep(30)
";

fn task_form(name: &str) -> reqwest::multipart::Form {
    reqwest::multipart::Form::new()
        .text("pipedef", PIPEDEF.to_string())
        .text("stage", "T")
        .text("task", name.to_string())
}

async fn worker(capacity: usize) -> String {
    worker_stopping(capacity, watch::channel(false).0).await
}

/// A worker that says on /events that it is stopping once `stopping` is true.
async fn worker_stopping(capacity: usize, stopping: watch::Sender<bool>) -> String {
    let shared = Shared {
        vms: Arc::new(vm::Vms::new(1)),
        slots: Arc::new(Semaphore::new(capacity)),
        ready: Arc::default(),
        capacity,
        quit: watch::channel(false).1,
    };
    let app = router(shared, vec!["x86".into()], capacity as u32, stopping);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let service = app.into_make_service_with_connect_info::<SocketAddr>();
        axum::serve(listener, service).await.unwrap();
    });
    format!("http://{addr}")
}

async fn until_exit(response: &mut reqwest::Response) -> String {
    let mut buf = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline {
        let chunk = tokio::time::timeout(Duration::from_secs(5), response.chunk())
            .await
            .unwrap()
            .unwrap();
        let Some(chunk) = chunk else { break };
        buf.extend_from_slice(&chunk);
        if buf.windows(4).any(|w| w == b"exit") {
            return String::from_utf8_lossy(&buf).into_owned();
        }
    }
    panic!("no exit in {}", String::from_utf8_lossy(&buf));
}

/// What a restart (SIGTERM) does first: every boss hears it on /events, and the worker waits for
/// each to hang up before its tasks end, so no boss takes their end for a failure.
#[tokio::test]
async fn a_stopping_worker_says_so_and_waits_for_the_boss_to_hang_up() {
    let stopping = watch::channel(false).0;
    let url = worker_stopping(1, stopping.clone()).await;
    let mut events = reqwest::get(format!("{url}/events")).await.unwrap();
    let mut decoder = client::SseDecoder::default();
    let mut next = async || loop {
        let chunk = timeout(Duration::from_secs(5), events.chunk()).await;
        let decoded = decoder.feed(&chunk.unwrap().unwrap().unwrap());
        if let Some((event, _)) = decoded.into_iter().next() {
            return event;
        }
    };
    assert_eq!(next().await, "worker");
    stopping.send_replace(true);
    assert_eq!(next().await, "stopping");
    // The stream stays open, holding the worker, until the boss hangs up.
    assert_eq!(stopping.receiver_count(), 1);
    drop(events);
    timeout(Duration::from_secs(5), stopping.closed())
        .await
        .expect("the hang-up reaches the worker");
}

#[tokio::test]
async fn a_bad_start_task_form_is_refused_saying_why() {
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let refused = async |form: reqwest::multipart::Form| {
        let sent = client.post(format!("{url}/start-task")).multipart(form);
        let response = sent.send().await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        response.text().await.unwrap()
    };
    let form = || task_form("noop");
    let unknown = form().text("colour", "red");
    assert_eq!(refused(unknown).await, r#"unknown field "colour""#);
    for port in ["0", "x", "70000"] {
        let bad = form().text("boss_port", port);
        assert_eq!(refused(bad).await, format!("bad boss_port {port:?}"));
    }
    // The first bad field is the one named.
    let both = form().text("boss_port", "0").text("colour", "red");
    assert_eq!(refused(both).await, r#"bad boss_port "0""#);
    let none = reqwest::multipart::Form::new().text("stage", "T");
    assert_eq!(refused(none).await, "pipedef is missing");
    let no_task = reqwest::multipart::Form::new()
        .text("pipedef", "")
        .text("stage", "T");
    assert_eq!(refused(no_task).await, "task is missing");
    let no_boss = form().text("pipeline", "p").text("run", "not a uuid");
    assert_eq!(refused(no_boss).await, "bad pipeline, run or boss name");
}

#[tokio::test]
async fn a_running_task_still_fills_the_worker() {
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let first = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("sleep"))
        .send()
        .await
        .unwrap();
    assert!(first.status().is_success(), "{}", first.status());
    let second = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::CONFLICT);
    let body = second.text().await.unwrap();
    assert!(body.contains("this worker is busy"), "{body}");
}

#[tokio::test]
async fn a_finished_task_frees_its_slot_before_the_caller_hangs_up() {
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let mut first = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert!(first.status().is_success(), "{}", first.status());
    let log = until_exit(&mut first).await;
    assert!(log.contains("exit"), "{log}");
    // The first response is still open, which is when the boss learns the task exited and
    // starts the next one. The slot has to be free already.
    let second = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        second.status(),
        StatusCode::OK,
        "{}",
        second.text().await.unwrap()
    );
    drop(first);
}

#[test]
fn reboot_says_why_the_worker_refused() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut buf = [0u8; 8192];
        let _ = sock.read(&mut buf);
        let body = "vm abc did not come back within 1800s\n\
                    last lines of the vm console:\n\
                    emergency mode";
        let header = format!(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(header.as_bytes()).unwrap();
        sock.write_all(body.as_bytes()).unwrap();
    });
    let script = format!(
        r#"
import bettertest
bettertest._target = {{"kind": "vm", "reboot": "http://127.0.0.1:{port}/vm/abc/reboot"}}
try:
    bettertest.reboot()
except RuntimeError as e:
    text = str(e)
    assert "500" in text, text
    assert "did not come back" in text, text
    assert "emergency mode" in text, text
    assert "HTTP Error" not in text, text
else:
    raise SystemExit("reboot() swallowed the error")
"#
    );
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../pylib/src");
    let out = std::process::Command::new("python3")
        .env("PYTHONPATH", root)
        .arg("-c")
        .arg(&script)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

async fn start_container(client: &reqwest::Client, url: &str, image: &str) -> String {
    crate::tests::require_docker();
    let response = client
        .post(format!("{url}/start-container"))
        .json(&serde_json::json!({"image": image}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(
        status.is_success(),
        "start-container answered {status}: {body}"
    );
    serde_json::from_str::<Started>(&body).unwrap().id
}

/// The SSE stream of task C.commands of `pipedef`, run in container `id`, up to its exit.
async fn run_in_container(client: &reqwest::Client, url: &str, id: &str, pipedef: &str) -> String {
    run_task(client, url, Some(&format!("container:{id}")), pipedef).await
}

async fn run_task(
    client: &reqwest::Client,
    url: &str,
    target: Option<&str>,
    pipedef: &str,
) -> String {
    let mut form = reqwest::multipart::Form::new()
        .text("pipedef", pipedef.to_string())
        .text("stage", "C")
        .text("task", "commands");
    if let Some(target) = target {
        form = form.text("target", target.to_string());
    }
    let mut response = client
        .post(format!("{url}/start-task"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    let mut log = String::new();
    while !log.contains("event: exit\ndata: ") || !log.ends_with("\n\n") {
        let chunk = tokio::time::timeout(Duration::from_secs(20), response.chunk());
        let chunk = chunk.await.unwrap().unwrap().unwrap();
        log.push_str(&String::from_utf8_lossy(&chunk));
    }
    log
}

fn events(log: &str, event: &str) -> Vec<String> {
    let prefix = format!("event: {event}\ndata: ");
    (log.split("\n\n"))
        .filter_map(|e| e.strip_prefix(&prefix).map(str::to_string))
        .collect()
}

#[tokio::test]
async fn run_sends_commands_into_the_container_and_back() {
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let id = start_container(&client, &url, "debian:trixie").await;
    let pipedef = "\
from bettertest import Stage, run, task


class C(Stage):
    @task()
    def commands():
        run('echo out; echo err >&2; cd /tmp && touch here')
        run('ls /tmp/here && false')
        run('echo never')
";
    let log = run_in_container(&client, &url, &id, pipedef).await;
    // Stdout and stderr come through pipes of their own, so only each one's order is certain.
    assert_eq!(
        events(&log, "stdout"),
        [
            "$ echo out; echo err >&2; cd /tmp && touch here",
            "out",
            "$ ls /tmp/here && false",
            "/tmp/here",
        ]
    );
    assert_eq!(events(&log, "stderr"), ["err"]);
    assert_eq!(events(&log, "exit"), ["1"]);
    let channel = channel(&id).unwrap();
    assert!(channel.join("commands").exists());
    let deleted = client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert!(deleted.status().is_success(), "{}", deleted.status());
    assert!(!channel.exists());
}

#[tokio::test]
async fn the_container_never_reads_its_commands_as_ended() {
    // Its loop would close and reopen the FIFO at the end, throwing away a name written between.
    // And start-container returns only once the loop holds it: docker run alone returns before
    // that, and this read then found no writer about once in 500 runs under load.
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let id = start_container(&client, &url, "debian:trixie").await;
    let commands = channel(&id).unwrap().join("commands");
    let mut fifo = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(0o4000) // O_NONBLOCK
        .open(&commands)
        .unwrap();
    // With no writer left a read gives 0 bytes: the end. A writer that is there gives WouldBlock.
    let read = fifo.read(&mut [0; 1]);
    assert_eq!(
        read.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::WouldBlock)
    );
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn a_command_for_a_stopped_container_fails_instead_of_waiting() {
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let id = start_container(&client, &url, "debian:trixie").await;
    let stop = std::process::Command::new("docker")
        .args(["kill", &id])
        .output()
        .unwrap();
    assert!(stop.status.success());
    let pipedef = "\
from bettertest import Stage, run, task


class C(Stage):
    @task()
    def commands():
        run('true')
";
    let log = run_in_container(&client, &url, &id, pipedef);
    let log = tokio::time::timeout(Duration::from_secs(30), log).await;
    let log = log.expect("run() waited for a container that is gone");
    assert_eq!(events(&log, "exit"), ["1"]);
    let stderr = events(&log, "stderr").join("\n");
    assert!(
        stderr.contains("RuntimeError: the container is not running"),
        "{stderr}"
    );
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn deleting_a_container_deletes_the_volumes_its_image_declares() {
    crate::tests::require_docker();
    let image = "bettertest-test-volume";
    let mut build = std::process::Command::new("docker")
        .args(["build", "--quiet", "--tag", image, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dockerfile = b"FROM debian:trixie\nVOLUME /work\n";
    build.stdin.take().unwrap().write_all(dockerfile).unwrap();
    assert!(build.wait().unwrap().success());
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let id = start_container(&client, &url, image).await;
    let format = "{{range .Mounts}}{{.Name}}{{end}}";
    let inspect = std::process::Command::new("docker")
        .args(["inspect", "--format", format, &id])
        .output()
        .unwrap();
    let volume = String::from_utf8(inspect.stdout).unwrap();
    let volume = volume.trim();
    let exists = || {
        let inspect = std::process::Command::new("docker")
            .args(["volume", "inspect", volume])
            .output()
            .unwrap();
        inspect.status.success()
    };
    assert!(exists(), "no volume {volume:?}");
    let deleted = client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert!(deleted.status().is_success(), "{}", deleted.status());
    assert!(!exists(), "{volume} outlived its container");
}

#[tokio::test]
async fn each_task_runs_in_a_directory_of_its_own() {
    // The second runs on the python the first one left ready, started before either directory was.
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let pipedef = "\
import os

from bettertest import Labels, Stage, task


class L(Labels):
    x86 = 'x86'


class C(Stage):
    labels = (L.x86,)

    @task()
    def commands():
        print(os.getcwd())
";
    let mut dirs = vec![];
    for _ in 0..2 {
        let log = run_task(&client, &url, None, pipedef).await;
        assert_eq!(events(&log, "exit"), ["0"], "{log}");
        dirs.extend(events(&log, "stdout"));
    }
    assert_eq!(dirs.len(), 2);
    assert!(dirs.iter().all(|d| d.ends_with("/src")), "{dirs:?}");
    assert_ne!(dirs.first(), dirs.last());
}

#[tokio::test]
async fn run_returns_what_the_command_printed_and_tests_reach_the_caller() {
    let url = worker(1).await;
    let client = reqwest::Client::new();
    let id = start_container(&client, &url, "debian:trixie").await;
    let pipedef = "\
from bettertest import Stage, run, task, tests


class C(Stage):
    @task()
    def commands():
        out = run('echo 2 errors; echo out of 9 tests')
        assert out == '2 errors\\nout of 9 tests\\n', repr(out)
        tests(total=9, failed=2)
";
    let log = run_in_container(&client, &url, &id, pipedef).await;
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    assert_eq!(events(&log, "tests"), [r#"{"total": 9, "failed": 2}"#]);
    // Before exit, so the caller has the counts when it records how the task ended.
    assert!(log.find("event: tests") < log.find("event: exit"));
}

#[tokio::test]
async fn a_missing_program_is_named_as_not_installed() {
    let mut command = tokio::process::Command::new("bettertest-no-such-program");
    let err = output(&mut command).await.unwrap_err();
    assert_eq!(
        err,
        "bettertest-no-such-program is not installed on this worker"
    );
}
