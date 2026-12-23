// Tests of worker.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use reqwest::Method;
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr},
    os::unix::fs::OpenOptionsExt,
    time::Duration,
};

fn address(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), port)
}

/// The worker calls the boss back at the address its call came from, on the port it said it
/// listens on: TCP's source port is not that.
#[test]
fn the_boss_url_has_the_port_the_boss_listens_on() {
    let http = boss_base(None, address(8000)).unwrap();
    assert_eq!(http, "http://192.0.2.1:8000");
    let https = boss_base(Some("ci.example"), address(8443)).unwrap();
    assert_eq!(https, "https://ci.example:8443");
}

#[test]
fn the_printed_listen_url_is_ipv6_loopback() {
    assert_eq!(listen_url(7358), "http://[::1]:7358");
    assert_eq!(listen_url(8001), "http://[::1]:8001");
}

/// Every route of the worker's, as its source has them, the terminal's under /terminal: a route
/// added later is among them, and so refuses a caller without the key, or the test fails.
fn routes() -> Vec<String> {
    let of = |source: &str, prefix: &str| {
        let calls = source.split(".route(").skip(1);
        let paths = calls.filter_map(|call| call.trim_start().strip_prefix('"')?.split('"').next());
        paths
            .map(|path| format!("{prefix}{path}"))
            .collect::<Vec<_>>()
    };
    let mut routes = of(include_str!("../src/worker.rs"), "");
    routes.extend(of(include_str!("../src/terminal.rs"), "/terminal"));
    routes
}

/// `route` with each `{param}` an id nobody has.
fn called(route: &str) -> String {
    let parts = route.split('/').map(|part| match part.starts_with('{') {
        true => Uuid::new_v4().simple().to_string(),
        false => part.to_string(),
    });
    parts.collect::<Vec<_>>().join("/")
}

/// A caller without the worker's key, or with another, gets 401 from every route, whatever the
/// method, and nothing happens: no sweep, no update, no task. The routes a vm calls take no key,
/// from this machine only (see `the_routes_a_vm_calls_answer_only_this_machine`).
#[tokio::test]
async fn every_route_refuses_a_caller_without_the_key() {
    let shared = shared(1, "/nonexistent/docker");
    let url = serve(shared.clone(), watch::channel(false).0).await;
    let routes = routes();
    assert!(routes.len() >= 18, "{routes:?}");
    assert!(
        routes.contains(&"/terminal/stream".to_string()),
        "{routes:?}"
    );
    let http = reqwest::Client::new();
    for route in routes.iter().map(String::as_str).chain(["/no-such-route"]) {
        let path = called(route);
        for method in [Method::GET, Method::POST, Method::PUT, Method::DELETE] {
            let request = || http.request(method.clone(), format!("{url}{path}"));
            let keyless = request().send().await.unwrap();
            let wrong = request().bearer_auth("not-the-key").send().await.unwrap();
            let unkeyed = request().header("authorization", KEY).send().await.unwrap();
            if FROM_THIS_MACHINE.contains(&route) {
                // From here, as a vm's calls are: no such vm.
                assert_ne!(
                    keyless.status(),
                    StatusCode::UNAUTHORIZED,
                    "{method} {route}"
                );
                continue;
            }
            for (refused, why) in [(keyless, NO_KEY), (wrong, WRONG_KEY), (unkeyed, NO_KEY)] {
                assert_eq!(
                    refused.status(),
                    StatusCode::UNAUTHORIZED,
                    "{method} {route}"
                );
                assert_eq!(refused.text().await.unwrap(), why, "{method} {route}");
            }
        }
    }
    assert_eq!(shared.stats.borrow().sweep, SweepState::Idle);
    assert!(!shared.updating.load(Ordering::SeqCst));
    assert_eq!(shared.holds.borrow().count, 0);
    // This worker's own, not TASKS: that is every worker's in the process, and other tests' tasks
    // end meanwhile.
    assert!(lock(&shared.forks).is_empty());
    assert_eq!(shared.slots.available_permits(), 1);
    // The key goes through.
    let health = keyed().get(format!("{url}/health")).send().await.unwrap();
    assert_eq!(health.text().await.unwrap(), "ok");
}

/// The routes a vm and a task's reboot() call show no key: they answer only a caller on this
/// machine, and only for a vm the worker started. Every other route takes the key from anywhere.
#[test]
fn the_routes_a_vm_calls_answer_only_this_machine() {
    let here = ["127.0.0.1", "::1", "::ffff:127.0.0.1"];
    let elsewhere = ["192.0.2.1", "2001:db8::1", "::ffff:192.0.2.1", "10.0.2.15"];
    for route in FROM_THIS_MACHINE {
        for ip in here {
            assert_eq!(allowed(Some(route), ip.parse().unwrap(), None, KEY), Ok(()));
        }
        for ip in elsewhere {
            let refused = allowed(Some(route), ip.parse().unwrap(), Some(KEY), KEY);
            let why = "only a vm or a task on this worker's machine calls this";
            assert_eq!(refused, Err(why), "{route} from {ip}");
        }
    }
    for ip in here.iter().chain(&elsewhere) {
        let ip = ip.parse().unwrap();
        assert_eq!(allowed(Some("/start-task"), ip, Some(KEY), KEY), Ok(()));
        assert_eq!(allowed(Some("/start-task"), ip, None, KEY), Err(NO_KEY));
        let longer = format!("{KEY}0");
        assert_eq!(
            allowed(Some("/start-task"), ip, Some(&longer), KEY),
            Err(WRONG_KEY)
        );
        assert_eq!(allowed(None, ip, Some(""), KEY), Err(WRONG_KEY));
    }
}

/// A worker makes its key once, 32 random bytes in hex, open to intern 2's worker, which then
/// has the same one.
#[test]
fn a_worker_s_key_is_made_once() {
    let key = key().unwrap();
    assert_eq!(key.len(), 64);
    assert!(key.chars().all(|c| c.is_ascii_hexdigit()), "{key}");
    assert_eq!(super::key().unwrap(), key);
    let mode = fs::metadata(key_file().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o666);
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
    // Nothing here sweeps: a stand-in that is not there.
    serve(shared(capacity, "/nonexistent/docker"), stopping).await
}

/// What a worker taking `capacity` tasks at once shares, sweeping with the program `docker`. An
/// update replaces a binary that is not there, and its reboot fails: neither is the machine's.
fn shared(capacity: usize, docker: &str) -> Shared {
    Shared {
        vms: Arc::new(vm::Vms::new(1)),
        slots: Arc::new(Semaphore::new(capacity)),
        capacity: capacity as u32,
        stats: Arc::default(),
        docker: docker.into(),
        exe: PathBuf::from("/nonexistent/bettertest"),
        package_update: Some("true".into()),
        reboot: "exit 1".into(),
        updating: Arc::default(),
        holds: Arc::new(watch::channel(Holds::new()).0),
        forks: Arc::default(),
        quit: watch::channel(false).1,
    }
}

/// The key of the workers these tests start.
const KEY: &str = "0123456789abcdef";

/// A client that shows the workers these tests start their key.
fn keyed() -> reqwest::Client {
    client::WorkerClient::new("", Some(KEY)).unwrap().http
}

/// How these tests call the worker at `url`, as a boss would.
fn worker_at(url: &str) -> client::WorkerClient {
    client::WorkerClient::new(url, Some(KEY)).unwrap()
}

async fn serve(shared: Shared, stopping: watch::Sender<bool>) -> String {
    let app = router(shared, vec!["x86".into()], stopping, KEY);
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
    let mut events = keyed().get(format!("{url}/events")).send().await.unwrap();
    let mut decoder = client::SseDecoder::default();
    let mut next = async || loop {
        let chunk = timeout(Duration::from_secs(5), events.chunk()).await;
        let decoded = decoder.feed(&chunk.unwrap().unwrap().unwrap());
        // What it measures of its machine comes and goes meanwhile.
        if let Some(decoded) = decoded.into_iter().find(|d| d.event != "stats") {
            return decoded.event;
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
    let client = keyed();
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
    assert_eq!(refused(no_boss).await, r#"bad run "not a uuid""#);
    let bad_name = form()
        .text("run", "01234567-89ab-cdef-0123-456789abcdef")
        .text("boss_name", "evil.example/x?");
    assert_eq!(refused(bad_name).await, "bad boss name");
}

#[tokio::test]
async fn a_running_task_still_fills_the_worker() {
    let url = worker(1).await;
    let client = keyed();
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
    let client = keyed();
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
    run_form(client, url, form).await
}

/// The SSE stream of the task `form` starts, up to its exit.
async fn run_form(client: &reqwest::Client, url: &str, form: reqwest::multipart::Form) -> String {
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

/// The lines of every `event` in the SSE stream `log`: an event holds several when they came
/// together, a `data:` field each.
fn events(log: &str, event: &str) -> Vec<String> {
    let prefix = format!("event: {event}\n");
    let data = |e: &str| {
        e.lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .map(str::to_string)
            .collect()
    };
    (log.split("\n\n"))
        .filter_map(|e| e.strip_prefix(&prefix).map(data))
        .collect::<Vec<Vec<String>>>()
        .concat()
}

/// Lines a task prints within LINES_WAIT of each other cross to the boss as one event, not an
/// event a line, which took most of the worker's and the boss's time on SQLite's tests. A line
/// after a pause comes in an event of its own, so the log still shows it while the task runs.
#[tokio::test]
async fn lines_printed_together_are_sent_together() {
    let url = worker(1).await;
    let pipedef = "\
import time
from bettertest import Stage, task


class T(Stage):
    @task()
    def talk():
        for i in range(100):
            print(f'line {i}')
        time.sleep(0.5)
        print('after a pause')
";
    let request = keyed().post(format!("{url}/start-task"));
    let mut response = request
        .multipart(form(pipedef, "talk"))
        .send()
        .await
        .unwrap();
    let log = until_event(&mut response, "exit").await;
    let stdout: Vec<&str> = (log.split("\n\n"))
        .filter(|e| e.starts_with("event: stdout\n"))
        .collect();
    let mut lines: Vec<String> = (0..100).map(|i| format!("line {i}")).collect();
    lines.push("after a pause".into());
    assert_eq!(events(&log, "stdout"), lines, "{log}");
    // A loaded machine may split the hundred lines, but not into anything like a hundred events.
    assert!((2..=5).contains(&stdout.len()), "{log}");
    assert_eq!(
        stdout.last(),
        Some(&"event: stdout\ndata: after a pause"),
        "{log}"
    );
}

/// Lines held for one stream go before a line of the other, so the log shows stdout and stderr in
/// the order the task printed them, not each stream's lines bunched together.
#[tokio::test]
async fn stdout_and_stderr_keep_their_order() {
    let url = worker(1).await;
    // Each line waits until the worker has read the one before: two pipes say nothing of which
    // line came first once both hold one, so a sleep between them failed on a busy machine (the
    // 12/16 run). A socket's TIOCOUTQ is what its reader has not taken yet.
    let pipedef = "\
import fcntl
import struct
import sys
import termios
import time
from bettertest import Stage, task


def say(text, stream):
    print(text, file=stream)
    while struct.unpack('i', fcntl.ioctl(stream.fileno(), termios.TIOCOUTQ, bytes(4)))[0]:
        time.sleep(0.001)


class T(Stage):
    @task()
    def talk():
        for i in range(10):
            say(f'out {i}', sys.stdout)
            say(f'err {i}', sys.stderr)
";
    let request = keyed().post(format!("{url}/start-task"));
    let mut response = request
        .multipart(form(pipedef, "talk"))
        .send()
        .await
        .unwrap();
    let log = until_event(&mut response, "exit").await;
    let printed: Vec<String> = (log.split("\n\n"))
        .filter_map(|e| {
            e.strip_prefix("event: stdout\n")
                .or(e.strip_prefix("event: stderr\n"))
        })
        .flat_map(|e| e.lines().filter_map(|l| l.strip_prefix("data: ")))
        .map(str::to_string)
        .collect();
    let expected: Vec<String> = (0..10)
        .flat_map(|i| [format!("out {i}"), format!("err {i}")])
        .collect();
    assert_eq!(printed, expected, "{log}");
}

/// What `pump` sends for what a task writes to its stdout and stderr, until both end.
async fn pumped(write: impl AsyncFnOnce(UnixStream, UnixStream)) -> Vec<(&'static str, String)> {
    let (stdout, task_stdout) = UnixStream::pair().unwrap();
    let (stderr, task_stderr) = UnixStream::pair().unwrap();
    let (tx, mut rx) = mpsc::channel(100);
    let written = write(task_stdout, task_stderr);
    let (pumped, ()) = tokio::join!(pump(stdout, stderr, &tx), written);
    pumped.unwrap();
    drop(tx);
    let mut sent = vec![];
    while let Some(event) = rx.recv().await {
        sent.push(event);
    }
    sent
}

/// A line of the other stream, while lines of one are held, ends their event, so neither stream's
/// lines overtake the other's. What is held when the task exits is sent.
#[tokio::test]
async fn pump_keeps_the_streams_in_order_and_sends_all_at_the_end() {
    let pause = || tokio::time::sleep(Duration::from_millis(5));
    let sent = pumped(async |mut stdout, mut stderr| {
        stdout.write_all(b"out 1\nout 2\n").await.unwrap();
        pause().await;
        stderr.write_all(b"err 1\n").await.unwrap();
        pause().await;
        stdout.write_all(b"out 3\r\n").await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        stdout.write_all(b"last").await.unwrap();
    })
    .await;
    assert_eq!(
        sent,
        [
            ("stdout", "out 1\nout 2".into()),
            ("stderr", "err 1".into()),
            ("stdout", "out 3".into()),
            ("stdout", "last".into()),
        ]
    );
}

/// SSE cannot carry a carriage return: a redraw of a progress bar is a line of its own, and a line's
/// ending \r\n is a plain line break, in each line of an event.
#[tokio::test]
async fn pump_turns_carriage_returns_into_lines() {
    let sent = pumped(async |mut stdout, _stderr| {
        stdout.write_all(b"\r10%\r20%\r\ndone\r\n").await.unwrap();
    })
    .await;
    assert_eq!(sent, [("stdout", "10%\n20%\ndone".into())]);
}

/// A last line with no newline, longer than any buffer between the task and the boss, arrives
/// whole once the task ends.
#[tokio::test]
async fn pump_sends_a_long_last_line_whole() {
    let line = "x".repeat(10_000_000);
    let printed = line.clone();
    let sent = pumped(async move |mut stdout, _stderr| {
        stdout.write_all(printed.as_bytes()).await.unwrap();
    })
    .await;
    assert_eq!(sent, [("stdout", line)]);
}

#[tokio::test]
async fn run_sends_commands_into_the_container_and_back() {
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let pipedef = "\
from bettertest import Stage, run, task


class C(Stage):
    @task()
    def commands():
        run('echo out; echo err >&2; cd /tmp && touch here')
        run('ls /tmp/here && exit 3')
        run('echo never')
";
    let log = run_in_container(&client, &url, &id, pipedef).await;
    // Stdout and stderr come through pipes of their own, so only each one's order is certain.
    assert_eq!(
        events(&log, "stdout"),
        [
            "$ echo out; echo err >&2; cd /tmp && touch here",
            "out",
            "$ ls /tmp/here && exit 3",
            "/tmp/here",
        ]
    );
    assert_eq!(events(&log, "stderr"), ["err"]);
    // The command's own exit code: exit ends it, not the shell that ran it.
    assert_eq!(events(&log, "exit"), ["3"]);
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

/// A command's stdout and stderr come through pipes of their own, and python gathers each one's
/// lines for a moment, but a line of the other stream goes in its place: the log keeps the order
/// the command printed them in. Two pipes keep no order between them, so lines of each printed a
/// moment apart can reach the worker together, which then cannot tell which came first: under load,
/// 10 ms apart did. So the command prints each stream's turn only once the last has come through
/// (it waits for a file this test makes in its channel, mounted at /.bettertest).
#[tokio::test]
async fn a_command_s_stdout_and_stderr_keep_their_order() {
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let channel = channel(&id).unwrap();
    let pipedef = "\
from bettertest import Stage, run, task


class C(Stage):
    @task()
    def commands():
        run('seen() { until [ -e /.bettertest/seen-$1 ]; do sleep 0.01; done; }; '
            'for i in 0 1 2 3 4; do echo out $i; echo more $i; seen more-$i; '
            'echo err $i >&2; seen err-$i; done')
";
    let form = reqwest::multipart::Form::new()
        .text("pipedef", pipedef)
        .text("stage", "C")
        .text("task", "commands")
        .text("target", format!("container:{id}"));
    let response = client.post(format!("{url}/start-task")).multipart(form);
    let mut response = response.send().await.unwrap();
    assert!(response.status().is_success(), "{}", response.status());
    let mut decoder = client::SseDecoder::default();
    let mut printed = vec![];
    let mut exit = None;
    while exit.is_none() {
        let chunk = timeout(Duration::from_secs(20), response.chunk()).await;
        let chunk = chunk.expect("the command's next line").unwrap();
        let chunk = chunk.unwrap_or_else(|| panic!("no exit after {printed:?}"));
        for event in decoder.feed(&chunk) {
            match event.event.as_str() {
                "stdout" | "stderr" => {
                    for line in event.data.lines() {
                        // The first is the command itself.
                        if !printed.is_empty() {
                            let seen = format!("seen-{}", line.replace(' ', "-"));
                            fs::write(channel.join(seen), "").unwrap();
                        }
                        printed.push(line.to_string());
                    }
                }
                "exit" => exit = Some(event.data),
                _ => {}
            }
        }
    }
    let expected: Vec<String> = (0..5)
        .flat_map(|i| [format!("out {i}"), format!("more {i}"), format!("err {i}")])
        .collect();
    assert_eq!(printed[1..], expected);
    assert_eq!(exit.unwrap(), "0");
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn the_container_never_reads_its_commands_as_ended() {
    // Its loop would close and reopen the FIFO at the end, throwing away a name written between.
    // And start-container returns only once the loop holds it: docker run alone returns before
    // that, and this read then found no writer about once in 500 runs under load.
    let url = worker(1).await;
    let client = keyed();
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
    let client = keyed();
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

/// A task hung in a container (a deadlocked SQLite script) dies with what it started there once
/// its caller hangs up, as on a timeout, while the container goes on running its other tasks: in a
/// parallel stage, the hung processes would otherwise hold a CPU until the stage ends.
#[tokio::test]
async fn a_hung_task_in_a_container_dies_with_its_children_and_the_others_go_on() {
    let url = worker(2).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let target = format!("container:{id}");
    let pipedef = |command: &str| {
        let task = format!("    @task()\n    def commands():\n        run({command:?})\n");
        format!("from bettertest import Stage, run, task\n\n\nclass C(Stage):\n{task}")
    };
    let hangs = pipedef("sleep 600 & echo /proc/$$ /proc/$! > /tmp/hung; wait");
    let hangs = tokio::time::timeout(
        Duration::from_secs(3),
        run_task(&client, &url, Some(&target), &hangs),
    );
    let waits = pipedef(
        "until [ -s /tmp/hung ]; do sleep 0.1; done; for i in $(seq 100); do \
         [ -z \"$(ls -d $(cat /tmp/hung) 2>/dev/null)\" ] && exit 0; sleep 0.1; done; exit 1",
    );
    let (hung, log) = tokio::join!(hangs, run_task(&client, &url, Some(&target), &waits));
    assert!(hung.is_err(), "{hung:?}");
    assert_eq!(
        events(&log, "exit"),
        ["0"],
        "the hung processes still run: {log}"
    );
    // The container still runs what comes next.
    let next = run_in_container(&client, &url, &id, &pipedef("echo next")).await;
    assert_eq!(events(&next, "stdout"), ["$ echo next", "next"]);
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
        .args(["buildx", "build", "--load", "--quiet", "--tag", image, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dockerfile = b"FROM debian:trixie\nVOLUME /work\n";
    build.stdin.take().unwrap().write_all(dockerfile).unwrap();
    assert!(build.wait().unwrap().success());
    let url = worker(1).await;
    let client = keyed();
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
    let client = keyed();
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
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let pipedef = "\
from bettertest import Stage, run, task, tests


class C(Stage):
    @task()
    def commands():
        out = run('echo 2 errors; echo out of 9 tests')
        assert out == '2 errors\\nout of 9 tests\\n', repr(out)
        tests(total=9, failed=2, failures=[f't-{n}' for n in range(12)])
";
    let log = run_in_container(&client, &url, &id, pipedef).await;
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    // The first ten names are kept.
    let said = r#"{"total": 9, "failed": 2, "failures": ["t-0", "t-1", "t-2", "t-3", "t-4", "t-5", "t-6", "t-7", "t-8", "t-9"]}"#;
    assert_eq!(events(&log, "tests"), [said]);
    // Before exit, so the caller has the counts when it records how the task ended.
    assert!(log.find("event: tests") < log.find("event: exit"));
}

/// cache() keeps a directory of the container for the next container on the worker whose key
/// files say the same, and starts another key empty.
#[tokio::test]
async fn a_cache_outlives_its_container_under_its_key() {
    let url = worker(1).await;
    let client = keyed();
    // Each run of the test makes a cache of its own.
    let name = format!("test-{}", Uuid::new_v4());
    let pipedef = |lock: &str, command: &str| {
        format!(
            "\
from pathlib import Path

from bettertest import Stage, cache, run, task


class C(Stage):
    @task()
    def commands():
        Path('Cargo.lock').write_text('{lock}')
        cache('{name}', key_files=['Cargo.lock'], path='/root/.cargo/registry')
        run('{command}')
"
        )
    };
    let steps = [
        ("a", "echo kept > /root/.cargo/registry/f"),
        ("a", "test \"$(cat /root/.cargo/registry/f)\" = kept"),
        ("b", "test ! -e /root/.cargo/registry/f"),
        // The files are the container's user's: only it can clear them away.
        ("a", "rm /root/.cargo/registry/f"),
    ];
    for (lock, command) in steps {
        let id = start_container(&client, &url, "debian:trixie").await;
        let log = run_in_container(&client, &url, &id, &pipedef(lock, command)).await;
        client
            .delete(format!("{url}/container/{id}"))
            .send()
            .await
            .unwrap();
        assert_eq!(events(&log, "exit"), ["0"], "{command}: {log}");
    }
    let ours = || {
        let caches = fs::read_dir(workdir::dir("caches").unwrap()).unwrap();
        let paths = caches.map(|entry| entry.unwrap().path());
        paths
            .filter(|path| path.to_string_lossy().contains(&name))
            .collect::<Vec<_>>()
    };
    // Using a cache again makes it new to a sweep, which goes by when it was last used.
    // A day, not more: a sweep in another test, at the same time, removes caches unused for two
    // weeks.
    let long_ago = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    for path in ours() {
        fs::File::open(path)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
    }
    let id = start_container(&client, &url, "debian:trixie").await;
    let log = run_in_container(&client, &url, &id, &pipedef("a", "true")).await;
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    let used = |path: &PathBuf| fs::metadata(path).unwrap().modified().unwrap();
    let recent = SystemTime::now() - Duration::from_secs(60);
    let mut ages: Vec<bool> = ours().iter().map(|path| used(path) > recent).collect();
    ages.sort();
    assert_eq!(ages, [false, true]);
    for path in ours() {
        fs::remove_dir(path).unwrap();
    }
}

/// The tasks of a stage that shares its container each call cache() for the same path: the second
/// finds the link the first made there, and keeps it. rmdir refused it ("Not a directory").
#[tokio::test]
async fn cache_again_in_the_same_container_keeps_its_link() {
    let url = worker(1).await;
    let client = keyed();
    let name = format!("test-{}", Uuid::new_v4());
    let pipedef = format!(
        "\
from pathlib import Path

from bettertest import Stage, cache, run, task


class C(Stage):
    @task()
    def commands():
        Path('Cargo.lock').write_text('a')
        cache('{name}', key_files=['Cargo.lock'], path='/root/.cargo/registry')
        run('test -d /root/.cargo/registry/')
"
    );
    let id = start_container(&client, &url, "debian:trixie").await;
    let mut logs = vec![];
    for _ in 0..2 {
        logs.push(run_in_container(&client, &url, &id, &pipedef).await);
    }
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    for entry in fs::read_dir(workdir::dir("caches").unwrap()).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().contains(&name) {
            fs::remove_dir(path).unwrap();
        }
    }
    for log in logs {
        assert_eq!(events(&log, "exit"), ["0"], "{log}");
    }
}

/// A container that goes away while a command runs in it (docker restarting, say) fails the task,
/// which waited forever for an exit code nobody would write.
#[tokio::test]
async fn a_container_gone_mid_command_fails_its_task() {
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let pipedef = "\
from bettertest import Stage, run, task


class C(Stage):
    @task()
    def commands():
        run('echo started; sleep 60')
";
    let kill = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let killed = tokio::process::Command::new("docker")
            .args(["kill", &id])
            .output()
            .await
            .unwrap();
        assert!(killed.status.success(), "{killed:?}");
    };
    let task = run_in_container(&client, &url, &id, pipedef);
    let ended = tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(task, kill) });
    let ended = ended.await;
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    let (log, ()) = ended.expect("the task never ended");
    assert_eq!(events(&log, "exit"), ["1"], "{log}");
    assert!(
        log.contains("RuntimeError: the shell running the command was killed"),
        "{log}"
    );
}

/// A command that kills the shell running it, in a container still up, fails its task: that
/// shell never wrote the exit code run() waited for, forever.
#[tokio::test]
async fn a_command_that_kills_its_shell_fails_its_task() {
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let pipedef = |command: &str| {
        let task = format!("    @task()\n    def commands():\n        run({command:?})\n");
        format!("from bettertest import Stage, run, task\n\n\nclass C(Stage):\n{task}")
    };
    let kills = pipedef("kill -KILL 0");
    let task = run_in_container(&client, &url, &id, &kills);
    let ended = tokio::time::timeout(Duration::from_secs(30), task).await;
    let log = ended.expect("the task never ended");
    let next = run_in_container(&client, &url, &id, &pipedef("echo next")).await;
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(events(&log, "exit"), ["1"], "{log}");
    assert!(
        log.contains("RuntimeError: the shell running the command was killed"),
        "{log}"
    );
    // The container still runs what comes next.
    assert_eq!(events(&next, "stdout"), ["$ echo next", "next"]);
}

/// Makes a cache named `name` under `dir`, with a file in it, last used `days` days before `now`.
fn old_cache(dir: &FsPath, name: &str, now: SystemTime, days: u64) -> PathBuf {
    let cache = dir.join(name);
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("f"), "kept").unwrap();
    let used = now - Duration::from_secs(days * 24 * 60 * 60);
    fs::File::open(&cache).unwrap().set_modified(used).unwrap();
    cache
}

/// A sweep removes the caches no task has used for CACHE_MAX_AGE, and keeps the others while the
/// disk is not low.
#[test]
fn a_sweep_removes_caches_unused_for_two_weeks() {
    let dir = workdir::dir(&format!("prune-{}", Uuid::new_v4())).unwrap();
    let now = SystemTime::now();
    let stale = old_cache(&dir, "stale", now, 15);
    let older = old_cache(&dir, "older", now, 30);
    let recent = old_cache(&dir, "recent", now, 13);
    let today = old_cache(&dir, "today", now, 0);
    let mut asked = 0;
    let disk_low = || {
        asked += 1;
        false
    };
    prune_caches(&dir, now, disk_low).unwrap();
    assert!(!stale.exists());
    assert!(!older.exists());
    assert!(recent.join("f").exists());
    assert!(today.join("f").exists());
    // Only once the old ones are gone, and once is enough: the rest are newer still.
    assert_eq!(asked, 1);
    let left: BTreeSet<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, BTreeSet::from(["recent".into(), "today".into()]));
    fs::remove_dir_all(dir).unwrap();
}

/// While the disk stays low, a sweep removes caches least recently used first, and stops once it
/// is not, or no cache is left.
#[test]
fn a_low_disk_removes_the_least_recently_used_caches_first() {
    let dir = workdir::dir(&format!("prune-{}", Uuid::new_v4())).unwrap();
    let now = SystemTime::now();
    let caches = [
        old_cache(&dir, "b", now, 1),
        old_cache(&dir, "a", now, 3),
        old_cache(&dir, "c", now, 0),
        old_cache(&dir, "d", now, 2),
    ];
    // Low until two have gone: each answer comes after the removal before it.
    let mut lows = [true, true, false].into_iter();
    prune_caches(&dir, now, || lows.next().unwrap()).unwrap();
    assert_eq!(lows.next(), None);
    let [b, a, c, d] = caches;
    assert!(!a.exists());
    assert!(!d.exists());
    assert!(b.join("f").exists());
    assert!(c.join("f").exists());

    // Still low with every cache gone: the sweep ends there.
    prune_caches(&dir, now, || true).unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir_all(dir).unwrap();
}

/// A cache a sweep could not remove all of no longer has its key's name, so no task finds it half
/// there, and the next sweep removes the rest first, however recent and whatever the disk.
#[test]
fn a_cache_half_removed_is_out_of_reach_and_goes_next_time() {
    let dir = workdir::dir(&format!("prune-{}", Uuid::new_v4())).unwrap();
    let now = SystemTime::now();
    let cache = old_cache(&dir, "cargo-0123456789abcdef", now, 0);
    // A directory it may not empty, as one the container's root wrote would be to the worker.
    let locked = cache.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("f"), "root's").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    // Making it made the cache new again.
    let long_ago = now - Duration::from_secs(20 * 24 * 60 * 60);
    fs::File::open(&cache)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    // Root may remove it anyway: then there is nothing left for this test to show.
    let removed = dir.join(".removing-cargo-0123456789abcdef");
    prune_caches(&dir, now, || false).unwrap();
    assert!(!cache.exists());
    if removed.exists() {
        assert!(removed.join("locked/f").exists());
        fs::set_permissions(removed.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::File::open(&removed).unwrap().set_modified(now).unwrap();
        prune_caches(&dir, now, || false).unwrap();
        assert!(!removed.exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_missing_program_is_named_as_not_installed() {
    let mut command = tokio::process::Command::new("bettertest-no-such-program");
    let err = output(&mut command, None).await.unwrap_err();
    assert_eq!(
        err,
        "bettertest-no-such-program is not installed on this worker"
    );
}

/// A body cut short while it streams into a command names where it came from: the response's own
/// url, since nobody passes one beside it.
#[tokio::test]
async fn a_body_cut_short_names_its_url() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request).unwrap();
        // Promises 100 bytes, sends 5, and hangs up.
        let head = "HTTP/1.1 200 OK\r\ncontent-length: 100\r\nconnection: close\r\n\r\nhello";
        stream.write_all(head.as_bytes()).unwrap();
    });
    let url = format!("http://127.0.0.1:{port}/image.tar");
    let response = keyed().get(&url).send().await.unwrap();
    let mut cat = tokio::process::Command::new("cat");
    let err = output(&mut cat, Some(response)).await.unwrap_err();
    let said = format!("lost connection to {url}: ");
    assert!(err.starts_with(&said), "{err}");
}

/// A command that says more than a pipe holds before it has read all it is given still gets all of
/// it and ends: tar unpacking a checkout whose files' times are in the future (a clock ahead of the
/// worker's) warns of each one on stderr, and waited, with the worker feeding it, forever.
#[tokio::test]
async fn a_command_that_talks_before_reading_all_its_input_is_fed_all_of_it() {
    let body = vec![b'x'; 4 << 20];
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let sent = body.clone();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request).unwrap();
        let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", sent.len());
        stream.write_all(head.as_bytes()).unwrap();
        let _ = stream.write_all(&sent);
    });
    let response = reqwest::get(format!("http://127.0.0.1:{port}/source.tar"))
        .await
        .unwrap();
    // 1 MB on stderr and 1 MB on stdout first, more than their pipes hold, then all of stdin.
    let mut command = tokio::process::Command::new("sh");
    let script = "head -c 1048576 /dev/zero >&2; head -c 1048576 /dev/zero; wc -c >&2";
    command.args(["-c", script]);
    let fed = timeout(
        Duration::from_secs(20),
        output(&mut command, Some(response)),
    )
    .await;
    let out = fed
        .expect("the command and the worker wait for each other")
        .unwrap();
    assert_eq!(out.len(), 1 << 20);
}

/// A worker started while another listens on its port leaves the running one's files alone: it
/// cannot start, so it has nothing to clean up after.
#[tokio::test]
async fn a_worker_that_cannot_listen_removes_nothing_of_the_one_that_does() {
    let running = TcpListener::bind(("::", 0)).await.unwrap();
    let port = running.local_addr().unwrap().port();
    let task = workdir::dir("tasks")
        .unwrap()
        .join(Uuid::new_v4().to_string());
    workdir::shared_dir(&task).unwrap();
    let started = entry(vec![], 1, port, false).await;
    let err = started.expect_err("the port is taken").to_string();
    assert!(err.contains("in use"), "{err}");
    assert!(task.exists(), "the running worker's task files are gone");
    fs::remove_dir_all(task).unwrap();
}

/// Tasks that start a process of their own and print its pid: one waits for it, one leaves it
/// running, and one waits for it longer than its timeout lets it.
const STARTS_A_PROCESS: &str = "
import subprocess
from bettertest import Stage, task

class T(Stage):
    @task()
    def waits():
        child = subprocess.Popen([\"sleep\", \"300\"])
        print(child.pid, flush=True)
        child.wait()

    @task()
    def leaves():
        child = subprocess.Popen([\"sleep\", \"300\"])
        print(child.pid, flush=True)

    @task()
    def slow():
        child = subprocess.Popen([\"sleep\", \"300\"])
        print(child.pid, flush=True)
        child.wait()
";

fn form(pipedef: &str, task: &str) -> reqwest::multipart::Form {
    reqwest::multipart::Form::new()
        .text("pipedef", pipedef.to_string())
        .text("stage", "T")
        .text("task", task.to_string())
}

/// Starts task `task` of `pipedef` on the worker at `url`, and returns what it said, to its exit.
async fn said(url: &str, pipedef: &str, task: &str) -> String {
    let client = keyed();
    let request = client.post(format!("{url}/start-task"));
    let mut response = request.multipart(form(pipedef, task)).send().await.unwrap();
    until_event(&mut response, "exit").await
}

/// A worker runs a pipedef's top level once for all its tasks, each a fork of the python that ran
/// it: running the sqlite pipeline's for each of its 1520 tasks took longer than many of them do.
/// A pipedef that changed runs again. Each task still starts from the pipedef as its top level
/// left it, whatever the tasks before it did.
#[tokio::test]
async fn a_pipedef_runs_once_for_all_its_tasks_and_again_once_changed() {
    let url = worker(2).await;
    let ran = workdir::dir("pipedef-runs")
        .unwrap()
        .join(Uuid::new_v4().to_string());
    let pipedef = |version: u32| {
        format!(
            r#"
from bettertest import Stage, task

with open({ran:?}, "a") as f:
    f.write("{version}\n")
seen = []

class T(Stage):
    @task()
    def count():
        seen.append(1)
        print(f"version {version}, seen {{len(seen)}}")
"#
        )
    };
    for version in [1, 1, 1, 2, 2, 1] {
        let log = said(&url, &pipedef(version), "count").await;
        assert_eq!(events(&log, "exit"), ["0"], "{log}");
        let seen = format!("version {version}, seen 1");
        assert_eq!(events(&log, "stdout"), [seen], "{log}");
    }
    assert_eq!(fs::read_to_string(&ran).unwrap(), "1\n2\n1\n");
    fs::remove_file(&ran).unwrap();
}

/// A task reads nothing on stdin, though the python it is a fork of reads every task's request
/// there, tokens and all: two tasks asked for at once arrive while it still runs the pipedef, and
/// it reads them in one go.
#[tokio::test]
async fn a_task_reads_no_other_task_s_request_on_stdin() {
    let url = worker(2).await;
    let pipedef = "
import sys, time
from bettertest import Stage, task

time.sleep(0.5)

class T(Stage):
    @task()
    def peek():
        print(repr(sys.stdin.read()))
";
    let (first, second) = tokio::join!(said(&url, pipedef, "peek"), said(&url, pipedef, "peek"));
    for log in [first, second] {
        assert_eq!(events(&log, "stdout"), ["''"], "{log}");
    }
}

/// Two pipelines' tasks started on one worker at once (a push starts every pipeline of the commit
/// together) must both run: starting the second pipedef's python must not kill the first one's
/// before it has forked the task it was already given.
#[tokio::test]
async fn tasks_of_two_pipedefs_started_at_once_both_run() {
    let url = worker(2).await;
    let pipedef = |name: &str| {
        format!(
            "import time\nfrom bettertest import Stage, task\n\ntime.sleep(0.5)\n\nclass T(Stage):\n    @task()\n    def {name}():\n        print('{name} ran')\n"
        )
    };
    let start = |pipedef: String, task: &'static str| {
        let url = url.clone();
        async move {
            let client = keyed();
            let request = client.post(format!("{url}/start-task"));
            let response = request.multipart(form(&pipedef, task)).send();
            let mut response = timeout(Duration::from_secs(20), response).await;
            match response {
                Err(_) => format!("{task}: no answer in 20s"),
                Ok(Err(e)) => format!("{task}: {e}"),
                Ok(Ok(ref mut r)) if !r.status().is_success() => {
                    format!("{task}: {}", r.status())
                }
                Ok(Ok(mut r)) => until_event(&mut r, "exit").await,
            }
        }
    };
    let (a, b) = tokio::join!(start(pipedef("one"), "one"), start(pipedef("two"), "two"));
    assert_eq!(events(&a, "stdout"), ["one ran"], "{a}");
    assert_eq!(events(&b, "stdout"), ["two ran"], "{b}");
}

/// Two pipelines whose tasks take turns on one worker each keep their python: neither runs its
/// pipedef's top level again for every task of the other.
#[tokio::test]
async fn pipelines_taking_turns_on_a_worker_each_run_their_pipedef_once() {
    let url = worker(1).await;
    let ran = workdir::dir("pipedef-runs")
        .unwrap()
        .join(Uuid::new_v4().to_string());
    let pipedef = |name: &str| {
        format!(
            "from bettertest import Stage, task\n\nwith open({ran:?}, 'a') as f:\n    f.write('{name}\\n')\n\nclass T(Stage):\n    @task()\n    def go():\n        print('{name}')\n"
        )
    };
    let run = Uuid::new_v4().to_string();
    for name in ["a", "b", "a", "b", "a"] {
        let form = form(&pipedef(name), "go")
            .text("pipeline", name)
            .text("run", run.clone());
        let request = keyed().post(format!("{url}/start-task"));
        let mut response = request.multipart(form).send().await.unwrap();
        let log = until_event(&mut response, "exit").await;
        assert_eq!(events(&log, "stdout"), [name], "{log}");
    }
    assert_eq!(fs::read_to_string(&ran).unwrap(), "a\nb\n");
    fs::remove_file(&ran).unwrap();
}

/// A python that died (the OOM killer, a pkill) is started again for the next task, rather than
/// failing it. A task it forked that still ran fails, since only that python could say how it
/// ended.
#[tokio::test]
async fn a_task_runs_though_the_python_of_its_pipedef_was_killed() {
    let url = worker(2).await;
    let pipedef = "
import os, time
from bettertest import Stage, task

PYTHON = os.getpid()

class T(Stage):
    @task()
    def pid():
        print(PYTHON)

    @task()
    def wait():
        print(PYTHON)
        time.sleep(60)
";
    let request = keyed().post(format!("{url}/start-task"));
    let mut waiting = request
        .multipart(form(pipedef, "wait"))
        .send()
        .await
        .unwrap();
    let log = until_event(&mut waiting, "stdout").await;
    let [python] = &events(&log, "stdout")[..] else {
        panic!("{log}");
    };
    Command::new("kill")
        .args(["-KILL", python])
        .status()
        .await
        .unwrap();
    until_gone(python).await;
    // Only that python could learn how the task it forked ended: the task fails.
    let log = until_event(&mut waiting, "exit").await;
    assert_eq!(events(&log, "exit"), ["-1"], "{log}");
    let log = said(&url, pipedef, "pid").await;
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    let pid = events(&log, "stdout");
    assert_eq!(pid.len(), 1, "{log}");
    assert_ne!(pid, std::slice::from_ref(python), "{log}");
}

/// What a pipedef's top level raises on the worker, each of its tasks raises, with the traceback.
#[tokio::test]
async fn every_task_of_a_pipedef_whose_top_level_raises_fails_saying_why() {
    let url = worker(1).await;
    let pipedef = "from bettertest import Stage, task\n\nraise ValueError('no config')\n";
    for _ in 0..2 {
        let log = said(&url, pipedef, "noop").await;
        assert_eq!(events(&log, "exit"), ["1"], "{log}");
        let stderr = events(&log, "stderr");
        assert!(
            stderr
                .iter()
                .any(|l| l.contains(r#"File "pipedef.py", line 3"#)),
            "{log}"
        );
        assert_eq!(
            stderr.last().map(String::as_str),
            Some("ValueError: no config")
        );
    }
}

/// A program the pipedef's top level started is a child of the python that forks its tasks too.
/// It ending while a task runs is no task's end: that python once took it for one, lost the thread
/// that reports how tasks end, and every task of the pipeline from then on ran forever.
#[tokio::test]
async fn a_program_the_top_level_started_ending_ends_no_task() {
    let url = worker(1).await;
    let pipedef = "
import subprocess, time
from bettertest import Stage, task

subprocess.Popen(['sleep', '0.3'])

class T(Stage):
    @task()
    def outlasts():
        time.sleep(1)
        print('done')
";
    for _ in 0..2 {
        let log = said(&url, pipedef, "outlasts").await;
        assert_eq!(events(&log, "stdout"), ["done"], "{log}");
        assert_eq!(events(&log, "exit"), ["0"], "{log}");
    }
}

/// A task's exit code reaches the caller, and one a signal killed exits -1. The python the task is a
/// fork of reports it, as its parent, so a task that ends without python's exit or by another
/// program's still says how it ended.
#[tokio::test]
async fn a_task_s_exit_code_reaches_the_caller() {
    let url = worker(1).await;
    let pipedef = "
import os, signal, sys
from bettertest import Stage, task

class T(Stage):
    @task()
    def three():
        sys.exit(3)

    @task()
    def killed():
        os.kill(os.getpid(), signal.SIGKILL)

    @task()
    def five():
        os._exit(5)

    @task()
    def raised():
        raise ValueError('no')

    @task()
    def replaced():
        os.execvp('sh', ['sh', '-c', 'exit 6'])
";
    for (task, code) in [
        ("three", "3"),
        ("killed", "-1"),
        ("five", "5"),
        ("raised", "1"),
        ("replaced", "6"),
    ] {
        let log = said(&url, pipedef, task).await;
        assert_eq!(events(&log, "exit"), [code], "{task}: {log}");
    }
}

/// A task holds its stdout and stderr, and nothing of the tasks around it: the python it is a fork
/// of holds the connection of each running task's exit code, and one a task kept open would hide
/// from the worker that python dying.
#[tokio::test]
async fn a_task_holds_no_connection_of_another_task() {
    let url = worker(2).await;
    let pipedef = "
import os, time
from bettertest import Stage, task

class T(Stage):
    @task()
    def wait():
        print('waiting', flush=True)
        time.sleep(30)

    @task()
    def sockets():
        sockets = []
        for fd in sorted(os.listdir('/proc/self/fd'), key=int):
            # The one listdir read the directory through is closed already.
            if os.path.exists(f'/proc/self/fd/{fd}') and os.readlink(f'/proc/self/fd/{fd}').startswith('socket:'):
                sockets.append(int(fd))
        print(sockets)
";
    let client = keyed();
    let request = client.post(format!("{url}/start-task"));
    let mut waiting = request
        .multipart(form(pipedef, "wait"))
        .send()
        .await
        .unwrap();
    until_event(&mut waiting, "stdout").await;
    let log = said(&url, pipedef, "sockets").await;
    assert_eq!(events(&log, "stdout"), ["[1, 2]"], "{log}");
}

/// A changed pipedef starts a new python, and the old one, though it reads no more requests, still
/// reports how the tasks it forked end.
#[tokio::test]
async fn a_task_of_a_pipedef_that_changed_meanwhile_still_ends_with_its_code() {
    let url = worker(2).await;
    let pipedef = |version: u32| {
        format!(
            "import sys, time\nfrom bettertest import Stage, task\n\nVERSION = {version}\n\nclass T(Stage):\n    @task()\n    def slow():\n        print('started', flush=True)\n        time.sleep(1)\n        sys.exit(4)\n\n    @task()\n    def quick():\n        pass\n"
        )
    };
    let client = keyed();
    let request = client.post(format!("{url}/start-task"));
    let mut slow = request
        .multipart(form(&pipedef(1), "slow"))
        .send()
        .await
        .unwrap();
    until_event(&mut slow, "stdout").await;
    let log = said(&url, &pipedef(2), "quick").await;
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    let log = until_event(&mut slow, "exit").await;
    assert_eq!(events(&log, "exit"), ["4"], "{log}");
}

/// A task that returns ends without python's exit, which freed every object the pipedef made,
/// copying each page its fork shares with the python it came from: with 8 tasks at once that
/// took most of a task's cost to the worker (19 ms of CPU a task, 6 without, measured on 200
/// tasks of `run("true")`). So nothing of the pipedef is torn down in a task, and what the task
/// printed last, with no line break after it, still reaches the caller.
#[tokio::test]
async fn a_task_that_returns_ends_without_tearing_python_down() {
    let url = worker(1).await;
    let pipedef = r#"
import os
from bettertest import Stage, task

class TornDown:
    def __del__(self, write=os.write):
        write(1, b"torn down\n")

KEPT = TornDown()

class T(Stage):
    @task()
    def done():
        print("done", end="")
"#;
    for _ in 0..2 {
        let log = said(&url, pipedef, "done").await;
        assert_eq!(events(&log, "exit"), ["0"], "{log}");
        assert_eq!(events(&log, "stdout"), ["done"], "{log}");
    }
}

/// What python's exit does that a task can see still happens without it: a thread the task left
/// running finishes, and atexit handlers run, before the task ends.
#[tokio::test]
async fn a_task_that_returns_waits_for_its_threads() {
    let url = worker(1).await;
    let pipedef = r#"
import threading, time
from bettertest import Stage, task

class T(Stage):
    @task()
    def threaded():
        threading.Thread(target=lambda: (time.sleep(0.3), print("thread done"))).start()
"#;
    let log = said(&url, pipedef, "threaded").await;
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    assert_eq!(events(&log, "stdout"), ["thread done"], "{log}");
}

#[tokio::test]
async fn a_task_that_returns_runs_its_atexit_handlers() {
    let url = worker(1).await;
    let pipedef = r#"
import atexit
from bettertest import Stage, task

class T(Stage):
    @task()
    def registered():
        atexit.register(print, "atexit ran")
"#;
    let log = said(&url, pipedef, "registered").await;
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    assert_eq!(events(&log, "stdout"), ["atexit ran"], "{log}");
}

/// Reads `response` until it has said `event`, within 10 s. What it said so far.
async fn until_event(response: &mut reqwest::Response, event: &str) -> String {
    let mut said = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while events(&said, event).is_empty() {
        let chunk = tokio::time::timeout_at(deadline, response.chunk()).await;
        let Ok(Some(chunk)) = chunk.unwrap_or_else(|_| panic!("no {event} in 10s: {said}")) else {
            panic!("the stream ended without {event}: {said}");
        };
        said.push_str(&String::from_utf8_lossy(&chunk));
    }
    said
}

/// Whether process `pid` is still running: not gone, and not a zombie waiting to be reaped.
fn running(pid: &str) -> bool {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    // "pid (comm) state ...": the state follows the command's closing parenthesis.
    let state = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.trim().chars().next());
    state.is_some_and(|state| state != 'Z')
}

/// Waits up to 10 s for process `pid` to end.
async fn until_gone(pid: &str) {
    for _ in 0..100 {
        if !running(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("process {pid} is still running");
}

/// Cancelling a run, a newer commit replacing it, and the boss restarting all come to the worker as
/// the boss hanging up: the task ends, and so does every process it started.
#[tokio::test]
async fn hanging_up_kills_the_task_and_what_it_started() {
    let url = worker(1).await;
    let client = keyed();
    let mut response = client
        .post(format!("{url}/start-task"))
        .multipart(form(STARTS_A_PROCESS, "waits"))
        .send()
        .await
        .unwrap();
    let said = until_event(&mut response, "stdout").await;
    let pid = events(&said, "stdout").remove(0);
    assert!(running(&pid), "{said}");
    drop(response);
    until_gone(&pid).await;
    // And its slot is free again.
    let next = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert_eq!(next.status(), StatusCode::OK);
}

/// A task that starts a server and returns has ended: the process it left running holds the
/// task's stdout open, and must not keep its run waiting until that process exits on its own.
#[tokio::test]
async fn a_task_that_leaves_a_process_running_still_ends() {
    let url = worker(1).await;
    let mut response = keyed()
        .post(format!("{url}/start-task"))
        .multipart(form(STARTS_A_PROCESS, "leaves"))
        .send()
        .await
        .unwrap();
    let said = until_event(&mut response, "exit").await;
    assert_eq!(events(&said, "exit"), ["0"], "{said}");
    let pid = events(&said, "stdout").remove(0);
    // A worker keeps nothing of a task once it is over, a process included.
    until_gone(&pid).await;
}

/// What the boss logs of a task: what came together, an entry each.
struct Lines(Vec<String>);

impl client::TaskIo for Lines {
    fn log_line(&mut self, line: bettertest_shared::LogLine) {
        self.0.push(line.line);
    }

    fn outputs(&self) -> Result<PathBuf, String> {
        Err("this task publishes nothing".into())
    }
}

/// `@task(timeout=2.5)`: the caller gives up on the task after 2.5 seconds, which kills it and what
/// it started, and the task fails saying so. The limit counts from the request, so it covers the
/// worker handing the task to python and python reading the pipedef: at 0.5s a busy machine (the
/// whole suite at once) timed the task out before it named its child.
#[tokio::test]
async fn a_task_past_its_timeout_fails_and_leaves_nothing_running() {
    let url = worker(1).await;
    let slow = bettertest_shared::Task {
        name: "slow".into(),
        worker: Some(url.clone()),
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        timeout: Some(2.5),
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled: false,
    };
    let mut lines = Lines(vec![]);
    let target = client::Target::None;
    let started = std::time::Instant::now();
    let passed = client::run_task(
        &worker_at(&url),
        STARTS_A_PROCESS,
        "T",
        &slow,
        &target,
        &mut lines,
    )
    .await;
    assert!(!passed);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    let pid = lines.0.first().unwrap().clone();
    assert_eq!(lines.0, [pid.clone(), "timed out after 2.5s".to_string()]);
    until_gone(&pid).await;
}

/// What a task prints reaches its log as it printed it, line for line: blank lines (which SSE
/// sends as an event with no data line), spaces, a progress bar's redraws, a line of 8 MB
/// and 100 000 short lines, in time.
#[tokio::test]
async fn a_task_s_output_reaches_the_log_line_for_line_however_much_there_is() {
    const PRINTS: &str = "
from bettertest import Stage, task

class T(Stage):
    @task()
    def prints():
        print('first')
        print()
        print('  indented ')
        print('\\r10%\\r100%\\r')
        print('\\r')
        print('x' * 8_000_000)
        for n in range(100_000):
            print(n)
        print()
";
    let url = worker(1).await;
    let task = bettertest_shared::Task {
        name: "prints".into(),
        worker: Some(url.clone()),
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled: false,
    };
    let mut lines = Lines(vec![]);
    let started = std::time::Instant::now();
    let target = client::Target::None;
    let passed = client::run_task(&worker_at(&url), PRINTS, "T", &task, &target, &mut lines).await;
    let took = started.elapsed();
    assert!(passed, "{:?}", lines.0.last());
    // Lines that came together are one entry of the log, shown as the lines they are.
    let lines: Vec<&str> = lines.0.iter().flat_map(|entry| entry.split('\n')).collect();
    let mut expected = vec!["first".to_string(), String::new(), "  indented ".into()];
    expected.extend(["10%".to_string(), "100%".into(), String::new()]);
    expected.push("x".repeat(8_000_000));
    expected.extend((0..100_000).map(|n| n.to_string()));
    expected.extend([String::new(), "exit code 0".into()]);
    assert_eq!(lines.len(), expected.len());
    let first_wrong = lines.iter().zip(&expected).position(|(a, b)| a != b);
    assert_eq!(first_wrong, None);
    assert!(took < Duration::from_secs(20), "{took:?}");
}

/// The sqlite pipedef's script tasks, run against a stand-in testfixture that prints what the real
/// one does (test/tester.tcl's finalize_testing): the summary line gives the test counts, and the
/// exit code alone says whether the script passed, as under testrunner.tcl. The failed tests are
/// those its last line names.
#[tokio::test]
async fn the_sqlite_pipedef_reads_testfixture_s_summary_and_exit_code() {
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let outcomes = [
        // Passed.
        (
            "select1-1.1... Ok\nSQLite 2026-10-16 14:45:20 555e07ef\n\
             0 errors out of 1234 tests on host Linux 64-bit\nAll memory allocations freed - no leaks",
            "exit 0",
            Some(r#"{"total": 1234, "failed": 0, "failures": []}"#),
            "0",
        ),
        // Tests failed.
        (
            "select1-1.2...\nExpected: [1]\n     Got: [2]\nSQLite 2026-10-16 14:45:20 555e07ef\n\
             3 errors out of 1234 tests on host Linux 64-bit\n!Failures on these tests: select1-1.2",
            "exit 1",
            Some(r#"{"total": 1234, "failed": 3, "failures": ["select1-1.2"]}"#),
            "1",
        ),
        // Every test passed, then the script leaked: it fails, with no failed test (an error).
        (
            "SQLite 2026-10-16 14:45:20 555e07ef\n0 errors out of 1234 tests on host Linux 64-bit\n\
             Unfreed memory: 96 bytes in 2 allocations",
            "exit 1",
            Some(r#"{"total": 1234, "failed": 0, "failures": []}"#),
            "1",
        ),
        // Crashed before its summary: no test counts, and the signal's exit code.
        ("select1-1.1... Ok", "kill -SEGV $$", None, "139"),
    ];
    for (printed, then, tests, exit) in outcomes {
        let fake = format!("#!/bin/sh\ncat <<'END'\n{printed}\nEND\n{then}\n");
        let pipedef = format!(
            "{}\n\nimport shlex\n\n\nclass C(Stage):\n    labels = (Label.x86,)\n\n    @task()\n    \
             def commands():\n        fake = shlex.quote({})\n        \
             run(f\"mkdir -p /work /build && printf %s {{fake}} > /build/testfixture\")\n        \
             run(\"chmod +x /build/testfixture\")\n        script(\"test/select1.test\")()\n",
            include_str!("../../pipedefs/sqlite.py"),
            serde_json::to_string(&fake).unwrap(),
        );
        let log = run_in_container(&client, &url, &id, &pipedef).await;
        assert_eq!(events(&log, "tests"), Vec::from_iter(tests), "{log}");
        assert_eq!(events(&log, "exit"), [exit], "{log}");
        assert!(
            events(&log, "stdout").contains(&format!("testfixture exited {exit}")),
            "{log}"
        );
    }
    client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
}

/// Cached vm images, docker-loaded tarballs and repo mirrors are named by cache_key: a new name
/// for the same url would download each again beside the old one on every upgraded install.
#[test]
fn cache_keys_stay_the_names_existing_caches_have() {
    let debian =
        "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2";
    assert_eq!(cache_key(""), "cbf29ce484222325");
    assert_eq!(cache_key(debian), "fa0975d49654b7e4");
    assert_eq!(
        cache_key("http://forge:3000/team/app.git"),
        "df3605fa1c0864cf"
    );
}

/// A pipedef whose top level never ends reads none of its tasks' requests, and once they fill its
/// python's stdin, writing another waits. That holds up its own pipeline, never another's.
#[tokio::test]
async fn a_pipedef_whose_top_level_hangs_holds_up_no_other_pipeline() {
    let url = worker(4).await;
    let hangs = "import time\ntime.sleep(600)\n";
    // Requests this long fill a pipe: 64 KiB, or 256 KiB with 16 KiB pages.
    let name = "x".repeat(400_000);
    for _ in 0..3 {
        let form = form(hangs, &name).text("pipeline", "hangs");
        let form = form.text("run", Uuid::new_v4().to_string());
        let request = keyed().post(format!("{url}/start-task"));
        tokio::spawn(request.multipart(form).send());
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let healthy = said(&url, PIPEDEF, "noop");
    let log = timeout(Duration::from_secs(20), healthy)
        .await
        .expect("held up");
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
}

/// What a stopping worker kills last: every process it started itself, whichever thread did.
#[tokio::test(flavor = "multi_thread")]
async fn children_are_every_process_the_worker_started() {
    let mut started = vec![];
    for _ in 0..4 {
        let child = tokio::spawn(async {
            tokio::process::Command::new("sleep")
                .arg("300")
                .kill_on_drop(true)
                .spawn()
                .unwrap()
        });
        started.push(child.await.unwrap());
    }
    let pids: Vec<super::Pid> = (started.iter())
        .map(|c| super::Pid::from_raw(c.id().unwrap() as i32).unwrap())
        .collect();
    let children = super::children();
    for pid in &pids {
        assert!(children.contains(pid), "{pid} not in {children:?}");
    }
    // Killed and reaped, which tokio never does for a Child nobody waits on: no zombie left for
    // init, at once rather than after GOODBYE each.
    let killing = tokio::time::Instant::now();
    for pid in pids {
        super::reap(pid).await;
        let proc = format!("/proc/{}", pid.as_raw_pid());
        assert!(!std::path::Path::new(&proc).exists(), "{proc}");
    }
    assert!(
        killing.elapsed() < Duration::from_secs(2),
        "{:?}",
        killing.elapsed()
    );
}

/// A task that keeps a Playwright report: a directory, which reaches the caller whole, its links
/// left out and open to every user, but no artifact, and the trace its page opens, of the first
/// test that failed, its last try.
#[tokio::test]
async fn a_playwright_report_arrives_as_a_directory_with_the_trace_to_open() {
    use bettertest_shared::{Artifact, LogLine, Task};
    use std::os::unix::fs::PermissionsExt;

    struct Kept {
        outputs: PathBuf,
        saved: Vec<Artifact>,
        playwright_trace: Option<String>,
        log: Vec<String>,
    }
    impl client::TaskIo for Kept {
        fn log_line(&mut self, line: LogLine) {
            self.log.push(line.line);
        }
        fn outputs(&self) -> Result<PathBuf, String> {
            Ok(self.outputs.clone())
        }
        fn saved(&mut self, artifact: Artifact) {
            self.saved.push(artifact);
        }
        fn playwright_trace(&mut self, trace: String) {
            self.playwright_trace = Some(trace);
        }
    }

    let pipedef = r#"
import base64, io, json, os, zipfile
from bettertest import Stage, playwright, task

REPORT = {"files": [{"fileName": "counter.spec.js", "tests": [
    {"testId": "c0ffee-01", "title": "adds one", "outcome": "expected"},
    {"testId": "c0ffee-02", "title": "adds two", "outcome": "unexpected", "results": [
        {"attachments": [{"name": "trace", "path": "data/a.zip"}]},
        {"attachments": [{"name": "screenshot", "path": "data/c.png"},
                         {"name": "trace", "path": "data/b.zip"}]},
    ]},
    {"testId": "c0ffee-03", "title": "adds three", "outcome": "unexpected"},
]}]}


class T(Stage):
    @task()
    def report():
        os.makedirs("report/data")
        os.makedirs("report/trace")
        zipped = io.BytesIO()
        with zipfile.ZipFile(zipped, "w") as z:
            z.writestr("report.json", json.dumps(REPORT))
        data = base64.b64encode(zipped.getvalue()).decode()
        with open("report/index.html", "w") as f:
            f.write(f'<template id="playwrightReportBase64">data:application/zip;base64,{data}</template>')
        for name, text in [("trace/index.html", "viewer"), ("data/a.zip", "a"), ("data/b.zip", "bb")]:
            with open(f"report/{name}", "w") as f:
                f.write(text)
        os.symlink("/etc/passwd", "report/data/passwd")
        playwright("report")
"#;
    let outputs = workdir::dir("tests")
        .unwrap()
        .join(Uuid::new_v4().to_string());
    let mut kept = Kept {
        outputs: outputs.clone(),
        saved: vec![],
        playwright_trace: None,
        log: vec![],
    };
    let task = Task {
        name: "report".into(),
        worker: None,
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled: false,
    };
    let url = worker(1).await;
    let passed = client::execute_task(&worker_at(&url), pipedef, "T", None, &task, &mut kept).await;
    assert!(passed, "{:?}", kept.log);

    let report = outputs.join("playwright-report");
    let index = fs::read_to_string(report.join("index.html")).unwrap();
    let mut files = vec![];
    for (path, text) in [
        ("trace/index.html", "viewer"),
        ("data/a.zip", "a"),
        ("data/b.zip", "bb"),
    ] {
        assert_eq!(fs::read_to_string(report.join(path)).unwrap(), text);
        files.push(report.join(path));
    }
    assert!(fs::symlink_metadata(report.join("data/passwd")).is_err());
    let mode = |path: &PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for dir in [&report, &report.join("data"), &report.join("trace")] {
        assert_eq!(mode(dir), 0o777, "{}", dir.display());
    }
    assert!(files.iter().all(|file| mode(file) == 0o666));
    assert!(index.contains("playwrightReportBase64"));
    assert_eq!(kept.saved, []);
    assert_eq!(kept.playwright_trace.as_deref(), Some("data/b.zip"));
    fs::remove_dir_all(outputs).unwrap();
}

/// A report playwright() refuses, its index.html holding no data, has been published by then, but
/// the boss keeps none of it: no trace says it is there, so retention would never find it.
#[tokio::test]
async fn a_report_playwright_refused_is_not_kept() {
    use bettertest_shared::{LogLine, Task};

    struct Kept {
        outputs: PathBuf,
        log: Vec<String>,
    }
    impl client::TaskIo for Kept {
        fn log_line(&mut self, line: LogLine) {
            self.log.push(line.line);
        }
        fn outputs(&self) -> Result<PathBuf, String> {
            Ok(self.outputs.clone())
        }
    }

    let pipedef = r#"
import os
from bettertest import Stage, playwright, task


class T(Stage):
    @task()
    def report():
        os.makedirs("report")
        with open("report/index.html", "w") as f:
            f.write("<html>not a report</html>")
        playwright("report")
"#;
    let outputs = workdir::dir("tests")
        .unwrap()
        .join(Uuid::new_v4().to_string());
    let mut kept = Kept {
        outputs: outputs.clone(),
        log: vec![],
    };
    let task = Task {
        name: "report".into(),
        worker: None,
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled: false,
    };
    let url = worker(1).await;
    let passed = client::execute_task(&worker_at(&url), pipedef, "T", None, &task, &mut kept).await;
    assert!(!passed);
    let log = kept.log.join("\n");
    assert!(log.contains("its index.html has no data"), "{log}");
    assert!(!outputs.join("playwright-report").exists(), "{log}");
    let _ = fs::remove_dir_all(outputs);
}

/// What every task with secrets is sent: names and values no YAML or JSON reader would take
/// as they are.
fn awkward_secrets() -> serde_json::Value {
    serde_json::json!({
        "API_KEY": "k3y",
        "yes": "a \"quoted\" \\ back\nslash: é 😀 \u{2028}\u{85}\u{feff}\u{7}\u{7f}\t#x",
    })
}

/// The task C.commands of `pipedef`, in `target`, with `awkward_secrets`.
async fn run_with_secrets(
    client: &reqwest::Client,
    url: &str,
    target: Option<&str>,
    pipedef: &str,
) -> String {
    let mut form = reqwest::multipart::Form::new()
        .text("pipedef", pipedef.to_string())
        .text("stage", "C")
        .text("task", "commands")
        .text("secrets", awkward_secrets().to_string());
    if let Some(target) = target {
        form = form.text("target", target.to_string());
    }
    run_form(client, url, form).await
}

/// Every line of the secrets file is JSON too: read the way the docs show for a sandbox without a
/// YAML parser, it gives back what was sent, quotes, backslashes, line breaks and all.
#[test]
fn the_secrets_file_reads_back_as_it_was_sent() {
    let secrets: BTreeMap<String, String> = serde_json::from_value(awkward_secrets()).unwrap();
    let yaml = secrets_yaml(&secrets);
    assert_eq!(yaml.lines().count(), 2, "{yaml}");
    let read = "import json, sys\n\
                lines = sys.stdin.read().splitlines()\n\
                print(json.dumps(json.loads('{' + ','.join(lines) + '}')))";
    let mut python = std::process::Command::new("python3")
        .args(["-c", read])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    python
        .stdin
        .take()
        .unwrap()
        .write_all(yaml.as_bytes())
        .unwrap();
    let out = python.wait_with_output().unwrap();
    let back: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(back, awkward_secrets());
    // A name is quoted the same way: the worker takes the boss's names as they come, and no name
    // can break the file or add a key.
    let names = BTreeMap::from([("A: \"b\"\n\"C\": d".to_string(), "v".to_string())]);
    let yaml = secrets_yaml(&names);
    assert_eq!(yaml, "\"A: \\\"b\\\"\\u000a\\\"C\\\": d\": \"v\"\n");
}

/// A container task's secrets are a file its commands find at BETTERTEST_SECRETS, which not even
/// the container's root can change. Once the task is over the file is gone, and a task that
/// declared none finds no file and no BETTERTEST_SECRETS.
#[tokio::test]
async fn a_container_task_reads_its_secrets_from_a_read_only_file_gone_once_it_ends() {
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let pipedef = "\
from bettertest import Stage, run, task


class C(Stage):
    @task()
    def commands():
        run('echo $BETTERTEST_SECRETS; id -u; grep -c . $BETTERTEST_SECRETS')
        run('echo changed > $BETTERTEST_SECRETS || rm $BETTERTEST_SECRETS || echo read-only')
";
    let target = format!("container:{id}");
    let log = run_with_secrets(&client, &url, Some(&target), pipedef).await;
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    let printed: Vec<String> = events(&log, "stdout")
        .into_iter()
        .filter(|line| !line.starts_with('$'))
        .collect();
    let [path, user, lines, read_only] = &printed[..] else {
        panic!("{log}");
    };
    // The task's own file, named by its id.
    let name = path.strip_prefix("/run/secrets/").unwrap();
    let task = name.strip_suffix(".yaml").unwrap();
    assert!(task.parse::<Uuid>().is_ok(), "{path}");
    assert_eq!([user, lines, read_only], ["0", "2", "read-only"]);
    assert!(
        events(&log, "stderr")
            .concat()
            .contains("Read-only file system"),
        "{log}"
    );
    // Gone from the worker before the exit event, so the next task in the container cannot lose
    // a file of its own to this one's going.
    assert!(
        !std::path::Path::new(SECRETS_DIR)
            .join(&id)
            .join(name)
            .exists()
    );

    let after = "\
from bettertest import Stage, run, task


class C(Stage):
    @task()
    def commands():
        run('ls -A /run/secrets; echo \"[${BETTERTEST_SECRETS-}]\"')
";
    let log = run_in_container(&client, &url, &id, after).await;
    let printed: Vec<String> = events(&log, "stdout")
        .into_iter()
        .filter(|line| !line.starts_with('$'))
        .collect();
    assert_eq!(printed, ["[]"], "{log}");
    let deleted = client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert!(deleted.status().is_success(), "{}", deleted.status());
    assert!(!std::path::Path::new(SECRETS_DIR).join(&id).exists());
}

/// The tasks of a parallel stage share one container at once, each with its own secrets: each finds
/// its own file at BETTERTEST_SECRETS while the other's is there too, and each goes once its task
/// is over.
#[tokio::test]
async fn tasks_at_once_in_one_container_each_read_their_own_secrets() {
    let url = worker(2).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    // Each waits until both files are there, prints its own, then marks that it saw both and waits
    // for the other's mark: a task that ended at once would take its file with it while the other
    // still waited to see two. Each wait gives up after 30 s, so a regression fails, not hangs.
    let pipedef = "\
from bettertest import Stage, run, task

WAIT = 'wait2() { i=0; while [ $(ls $1 | wc -l) -lt 2 ]; do i=$((i+1)); [ $i -lt 300 ] || exit 1; sleep 0.1; done; }'


class C(Stage):
    @task()
    def commands():
        run(WAIT + '; wait2 /run/secrets; cat $BETTERTEST_SECRETS; mkdir -p /tmp/seen; touch /tmp/seen/$(basename $BETTERTEST_SECRETS); wait2 /tmp/seen')
";
    let target = format!("container:{id}");
    let start = |value: &str| {
        let form = reqwest::multipart::Form::new()
            .text("pipedef", pipedef)
            .text("stage", "C")
            .text("task", "commands")
            .text("target", target.clone())
            .text("secrets", serde_json::json!({"KEY": value}).to_string());
        run_form(&client, &url, form)
    };
    let (a, b) = tokio::join!(start("a"), start("b"));
    for (log, value) in [(a, "a"), (b, "b")] {
        assert_eq!(events(&log, "exit"), ["0"], "{log}");
        let printed: Vec<String> = events(&log, "stdout")
            .into_iter()
            .filter(|line| !line.starts_with('$'))
            .collect();
        assert_eq!(printed, [format!("\"KEY\": \"{value}\"")], "{log}");
    }
    let left = fs::read_dir(std::path::Path::new(SECRETS_DIR).join(&id)).unwrap();
    assert_eq!(left.count(), 0);
    let deleted = client
        .delete(format!("{url}/container/{id}"))
        .send()
        .await
        .unwrap();
    assert!(deleted.status().is_success(), "{}", deleted.status());
}

/// A task without a sandbox reads its secrets on the worker, from a file only the worker's user
/// may read, gone once the task is over.
#[tokio::test]
async fn a_task_without_a_sandbox_reads_its_secrets_on_the_worker() {
    let url = worker(1).await;
    let client = keyed();
    let pipedef = "\
import json
import os
import subprocess

from bettertest import Stage, task


class C(Stage):
    @task()
    def commands():
        path = os.environ['BETTERTEST_SECRETS']
        print(path)
        print(oct(os.stat(path).st_mode & 0o777))
        lines = open(path).read().splitlines()
        print(json.dumps(json.loads('{' + ','.join(lines) + '}')))
        subprocess.run(['sh', '-c', 'test -r \"$BETTERTEST_SECRETS\" && echo inherited'], check=True)
";
    let log = run_with_secrets(&client, &url, None, pipedef).await;
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
    let printed = events(&log, "stdout");
    let [path, mode, read, inherited] = &printed[..] else {
        panic!("{log}");
    };
    assert!(
        path.starts_with(SECRETS_DIR) && path.ends_with(".yaml"),
        "{path}"
    );
    assert_eq!(mode, "0o400");
    let read: serde_json::Value = serde_json::from_str(read).unwrap();
    assert_eq!(read, awkward_secrets());
    assert_eq!(inherited, "inherited");
    assert!(!std::path::Path::new(path).exists());
}

#[test]
fn memory_comes_from_proc_meminfo_in_bytes() {
    let meminfo = "MemTotal:        8029336 kB\nMemFree:          412104 kB\n\
                   MemAvailable:    3981220 kB\nBuffers:            1024 kB\n";
    assert_eq!(memory(meminfo), Some((8029336 * 1024, 3981220 * 1024)));
    // A kernel before 3.14 has no MemAvailable.
    assert_eq!(
        memory("MemTotal:        8029336 kB\nMemFree:  412104 kB\n"),
        None
    );
    assert_eq!(memory(""), None);
}

#[test]
fn this_machine_measures_up() {
    let mut stats = WorkerStats::default();
    measure(&mut stats).unwrap();
    assert!(stats.memory_total > 0, "{stats:?}");
    assert!(stats.memory_available <= stats.memory_total, "{stats:?}");
    assert!(stats.disk_total > 0, "{stats:?}");
    assert!(stats.disk_available <= stats.disk_total, "{stats:?}");
}

/// The disk is low under 15% of it free, or under 20 GiB on a disk where 15% is more; then the
/// worker sweeps, unless it swept within the last 15 minutes.
#[test]
fn a_worker_sweeps_by_itself_once_its_disk_is_low_and_not_again_too_soon() {
    const GIB: u64 = 1 << 30;
    let disk = |total: u64, available: u64, swept: Option<u64>| WorkerStats {
        disk_total: total,
        disk_available: available,
        swept: swept.map(|at| Sweep { at, freed: 0 }),
        ..WorkerStats::default()
    };
    let now = 100 * 60 * 1000;
    // A 100 GiB disk: low under 15 GiB.
    assert!(!needs_sweep(&disk(100 * GIB, 16 * GIB, None), now));
    assert!(needs_sweep(&disk(100 * GIB, 14 * GIB, None), now));
    // A 2 TiB disk: under 20 GiB, not under 15% (307 GiB).
    assert!(!needs_sweep(&disk(2048 * GIB, 100 * GIB, None), now));
    assert!(needs_sweep(&disk(2048 * GIB, 19 * GIB, None), now));
    // An 8 GiB disk: under 1.2 GiB.
    assert!(!needs_sweep(&disk(8 * GIB, 2 * GIB, None), now));
    assert!(needs_sweep(&disk(8 * GIB, GIB, None), now));
    // Not measured yet.
    assert!(!needs_sweep(&WorkerStats::default(), now));
    // Swept 14 minutes ago, and the disk is still low: not yet. 15 minutes: again.
    let minutes_ago = |m: u64| Some(now - m * 60 * 1000);
    assert!(!needs_sweep(&disk(100 * GIB, GIB, minutes_ago(14)), now));
    assert!(needs_sweep(&disk(100 * GIB, GIB, minutes_ago(15)), now));
}

#[test]
fn a_sweep_removes_the_files_of_ended_tasks_only() {
    let dir = workdir::dir(&format!("sweep-{}", Uuid::new_v4())).unwrap();
    let (running, ended) = (Uuid::new_v4(), Uuid::new_v4());
    lock(&TASKS).insert(running);
    for name in [running.to_string(), ended.to_string(), "not-a-task".into()] {
        fs::create_dir_all(dir.join(&name).join("src")).unwrap();
        fs::write(dir.join(&name).join("src/file"), "x").unwrap();
    }
    remove_ended_tasks(&dir).unwrap();
    lock(&TASKS).remove(&running);
    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    let mut expected = vec![running.to_string(), "not-a-task".into()];
    expected.sort();
    assert_eq!(left, expected);
    fs::remove_dir_all(dir).unwrap();
}

/// The next `stats` event on a worker's /events stream.
async fn next_stats(
    events: &mut reqwest::Response,
    decoder: &mut client::SseDecoder,
) -> WorkerStats {
    loop {
        let chunk = timeout(Duration::from_secs(10), events.chunk()).await;
        let chunk = chunk.expect("stats in time").unwrap().unwrap();
        for event in decoder.feed(&chunk) {
            if event.event == "stats" {
                return serde_json::from_str(&event.data).unwrap();
            }
        }
    }
}

/// A sweep waits for the running task to end, starting no other meanwhile, then prunes docker and
/// removes what ended tasks left, but never a cache or a running task's files, and tells each boss
/// how it went. One at a time.
#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_waits_for_running_tasks_then_prunes_and_says_so() {
    let (scratch, docker, asked) = stand_in_docker();
    let url = serve(shared(1, &docker), watch::channel(false).0).await;
    // What an ended task left behind, and a cache, which a sweep keeps.
    let leftover = workdir::dir("tasks")
        .unwrap()
        .join(Uuid::new_v4().to_string());
    fs::create_dir_all(&leftover).unwrap();
    let cache = workdir::dir("caches")
        .unwrap()
        .join(format!("sweep-{}", Uuid::new_v4()));
    fs::create_dir_all(&cache).unwrap();

    let mut events = keyed().get(format!("{url}/events")).send().await.unwrap();
    let mut decoder = client::SseDecoder::default();
    let idle = next_stats(&mut events, &mut decoder).await;
    assert_eq!(idle.sweep, SweepState::Idle);

    let client = keyed();
    let running = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("sleep"))
        .send()
        .await
        .unwrap();
    assert!(running.status().is_success(), "{}", running.status());
    // Held, as a run's boss holds it, so the sweep waits however long the task took to start: the
    // grace since the worker started may be over already, and a sweep only waiting that long
    // starts before /events says it waits.
    let hold = client.get(format!("{url}/hold")).send().await.unwrap();
    assert!(hold.status().is_success(), "{}", hold.status());
    let sweep = client.post(format!("{url}/sweep")).send().await.unwrap();
    assert_eq!(sweep.status(), StatusCode::ACCEPTED);
    let waiting = next_stats(&mut events, &mut decoder).await;
    assert_eq!(waiting.sweep, SweepState::Waiting);
    let again = client.post(format!("{url}/sweep")).send().await.unwrap();
    assert_eq!(again.status(), StatusCode::CONFLICT);
    // Once nothing holds this worker, the sweep starts when the grace is over.
    drop(hold);
    let mut stats = next_stats(&mut events, &mut decoder).await;
    while stats.sweep != SweepState::Sweeping {
        stats = next_stats(&mut events, &mut decoder).await;
    }
    let refused = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let why = refused.text().await.unwrap();
    assert!(why.contains("this worker is sweeping"), "{why}");
    // Docker waits for the running task.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!asked.exists());

    // Hanging up ends the task, and frees its slot for the sweep.
    drop(running);
    while stats.sweep != SweepState::Idle {
        stats = next_stats(&mut events, &mut decoder).await;
    }
    assert!(
        stats.swept.as_ref().is_some_and(|s| s.at >= now() - 60_000),
        "{stats:?}"
    );
    assert!(stats.disk_total > 0, "{stats:?}");
    assert_eq!(
        fs::read_to_string(&asked).unwrap(),
        "system prune --all --force\nbuilder prune --all --force\n"
    );
    assert!(!leftover.exists());
    assert!(cache.exists());
    fs::remove_dir_all(cache).unwrap();
    fs::remove_dir_all(scratch).unwrap();
}

/// Without docker, a sweep still does the rest, and ends.
#[tokio::test]
async fn a_sweep_without_docker_still_removes_leftovers() {
    let url = worker(1).await;
    let leftover = workdir::dir("tasks")
        .unwrap()
        .join(Uuid::new_v4().to_string());
    fs::create_dir_all(&leftover).unwrap();
    let mut events = keyed().get(format!("{url}/events")).send().await.unwrap();
    let mut decoder = client::SseDecoder::default();
    next_stats(&mut events, &mut decoder).await;
    let sweep = keyed().post(format!("{url}/sweep")).send().await.unwrap();
    assert_eq!(sweep.status(), StatusCode::ACCEPTED);
    let mut stats = next_stats(&mut events, &mut decoder).await;
    while stats.swept.is_none() {
        stats = next_stats(&mut events, &mut decoder).await;
    }
    assert_eq!(stats.sweep, SweepState::Idle);
    assert!(!leftover.exists());
}

/// A stand-in for docker that notes what it was asked, in a scratch directory: the machine's own
/// docker is never pruned. The directory, the stand-in, and the file of what it was asked.
fn stand_in_docker() -> (PathBuf, String, PathBuf) {
    let scratch = workdir::dir(&format!("sweep-{}", Uuid::new_v4())).unwrap();
    let docker = scratch.join("docker");
    let asked = scratch.join("asked");
    let script = format!("#!/bin/sh\necho \"$@\" >> {}\n", asked.display());
    fs::write(&docker, script).unwrap();
    fs::set_permissions(&docker, fs::Permissions::from_mode(0o755)).unwrap();
    (scratch, docker.to_string_lossy().into_owned(), asked)
}

/// A run in progress holds the workers it used: what it left there, an image an earlier stage
/// built, a later stage may need. A sweep waits until nothing has held the worker for HOLD_GRACE,
/// so a hold that drops and comes back (a boss restarting) keeps it waiting, and meanwhile the
/// worker still runs tasks.
#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_waits_until_no_run_holds_the_worker() {
    let (scratch, docker, asked) = stand_in_docker();
    let shared = shared(1, &docker);
    let url = serve(shared.clone(), watch::channel(false).0).await;
    let client = keyed();
    let hold = client.get(format!("{url}/hold")).send().await.unwrap();
    assert!(hold.status().is_success(), "{}", hold.status());
    let sweep = client.post(format!("{url}/sweep")).send().await.unwrap();
    assert_eq!(sweep.status(), StatusCode::ACCEPTED);

    let mut ran = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert!(ran.status().is_success(), "{}", ran.status());
    until_exit(&mut ran).await;
    drop(ran);
    tokio::time::sleep(HOLD_GRACE * 2).await;
    assert_eq!(shared.stats.borrow().sweep, SweepState::Waiting);

    // Held again within the grace: still waiting.
    drop(hold);
    tokio::time::sleep(HOLD_GRACE / 3).await;
    let hold = client.get(format!("{url}/hold")).send().await.unwrap();
    tokio::time::sleep(HOLD_GRACE * 2).await;
    assert_eq!(shared.stats.borrow().sweep, SweepState::Waiting);
    assert!(!asked.exists());

    drop(hold);
    let released = Instant::now();
    let mut stats = shared.stats.subscribe();
    let swept = stats.wait_for(|s| s.swept.is_some() && s.sweep == SweepState::Idle);
    timeout(Duration::from_secs(10), swept)
        .await
        .unwrap()
        .unwrap();
    assert!(released.elapsed() >= HOLD_GRACE, "{:?}", released.elapsed());
    assert_eq!(
        fs::read_to_string(&asked).unwrap(),
        "system prune --all --force\nbuilder prune --all --force\n"
    );
    fs::remove_dir_all(scratch).unwrap();
}

/// A `docker save` tarball of an image whose /which says `which`, built with buildx, and its sha256.
fn saved_image(which: &str) -> (Vec<u8>, String) {
    let tag = format!("bettertest-test-artifact-{which}");
    let mut build = std::process::Command::new("docker")
        .args(["buildx", "build", "--load", "--quiet", "--tag", &tag, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dockerfile = format!("FROM debian:trixie\nRUN echo {which} > /which\n");
    (build.stdin.take().unwrap())
        .write_all(dockerfile.as_bytes())
        .unwrap();
    assert!(build.wait().unwrap().success());
    let saved = std::process::Command::new("docker")
        .args(["save", &tag])
        .output()
        .unwrap();
    assert!(saved.status.success());
    let sha = crate::auth::hex(&openssl::sha::sha256(&saved.stdout));
    // The worker loads it as the content it is, not as this tag, and must not find it loaded yet.
    for name in [tag, format!("bettertest-artifact:{sha}")] {
        let _ = std::process::Command::new("docker")
            .args(["rmi", "--force", &name])
            .output();
    }
    (saved.stdout, sha)
}

/// A boss that serves `tarball` as an artifact to whoever shows token t0ken, and counts how often
/// it did. Ok is its port.
async fn artifact_boss(tarball: Arc<Mutex<Vec<u8>>>, fetched: Arc<Mutex<u32>>) -> u16 {
    let serve = async move |headers: axum::http::HeaderMap| {
        if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer t0ken") {
            return Err(StatusCode::UNAUTHORIZED);
        }
        *fetched.lock().unwrap() += 1;
        Ok(tarball.lock().unwrap().clone())
    };
    let app =
        axum::Router::new().route("/api/run/{run}/artifact/{stage}/{task}/{name}", get(serve));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    port
}

/// What /which says in container `id`.
fn which(id: &str) -> String {
    let cat = std::process::Command::new("docker")
        .args(["exec", id, "cat", "/which"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&cat.stdout).trim().to_string()
}

/// An image that is an artifact of the run comes from the boss that called, with the task's
/// token, and is loaded once for each content: the same tarball again is not fetched, and one
/// rebuilt with other contents under the same name is fetched and loaded anew, never the old one.
#[tokio::test]
async fn an_artifact_image_is_fetched_from_the_boss_once_for_each_content() {
    crate::tests::require_docker();
    let (one, one_sha) = saved_image("one");
    let (two, two_sha) = saved_image("two");
    assert_ne!(one_sha, two_sha);
    let (tarball, fetched) = (Arc::new(Mutex::new(one)), Arc::new(Mutex::new(0)));
    let port = artifact_boss(tarball.clone(), fetched.clone()).await;
    let url = worker(1).await;
    let client = keyed();
    let run = Uuid::new_v4();
    let start = async |sha: &str, token: &str| {
        let image = format!("/api/run/{run}/artifact/Build/image/app.tar");
        let from_boss = serde_json::json!({"sha256": sha, "port": port, "token": token});
        let request = serde_json::json!({"image": image, "arch": null, "from_boss": from_boss});
        let sent = client.post(format!("{url}/start-container")).json(&request);
        let response = sent.send().await.unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        match serde_json::from_str::<Started>(&body) {
            Ok(started) if status.is_success() => Ok(started.id),
            _ => Err(format!("{status}: {body}")),
        }
    };
    let delete = async |id: &str| {
        let deleted = client.delete(format!("{url}/container/{id}")).send();
        assert!(deleted.await.unwrap().status().is_success());
    };

    let first = start(&one_sha, "t0ken").await.unwrap();
    assert_eq!(which(&first), "one");
    assert_eq!(*fetched.lock().unwrap(), 1);
    let again = start(&one_sha, "t0ken").await.unwrap();
    assert_eq!(which(&again), "one");
    assert_eq!(
        *fetched.lock().unwrap(),
        1,
        "the same content is loaded already"
    );

    *tarball.lock().unwrap() = two;
    let rebuilt = start(&two_sha, "t0ken").await.unwrap();
    assert_eq!(which(&rebuilt), "two");
    assert_eq!(*fetched.lock().unwrap(), 2);

    // Without the task's token a locked-down boss says no, and the worker says what it said.
    let three_sha = "a".repeat(64);
    let refused = start(&three_sha, "wrong").await.unwrap_err();
    assert!(refused.contains("401 Unauthorized"), "{refused}");
    let bad = start("not a sha", "t0ken").await.unwrap_err();
    assert_eq!(bad, r#"400 Bad Request: bad sha256 "not a sha""#);

    for id in [first, again, rebuilt] {
        delete(&id).await;
    }
    for sha in [one_sha, two_sha] {
        let name = format!("bettertest-artifact:{sha}");
        let _ = std::process::Command::new("docker")
            .args(["rmi", "--force", &name])
            .output();
    }
}

/// The boss's name may be one DNS does not know, a tailnet's seen from a LAN worker: the worker
/// reaches the boss at the address it called from, whatever the name, and puts the name in the
/// url, where TLS checks the certificate against it.
#[tokio::test]
async fn the_boss_is_reached_where_it_called_from_whatever_dns_says_of_its_name() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let name = "boss.tailnet.invalid";
    let https = boss_base(Some(name), address).unwrap();
    assert_eq!(https, format!("https://{name}:{}", address.port()));
    assert_eq!(
        boss_base(None, address).unwrap(),
        format!("http://{address}")
    );
    assert!(boss_base(Some("evil.example/x?"), address).is_err());
    let (url, get) = boss_get(Some(name), address, "/api/x", None).unwrap();
    assert_eq!(url, format!("https://{name}:{}/api/x", address.port()));
    // No DNS knows the name, yet the request comes, to the address the boss called from.
    let sent = tokio::spawn(get.send());
    let accepted = timeout(Duration::from_secs(5), listener.accept()).await;
    assert!(accepted.unwrap().is_ok());
    sent.abort();
}

/// A worker updating with stand-ins for its binary, `<scratch>/bettertest`, which says "old", and
/// for its reboot, which leaves `<scratch>/rebooted` (or fails, unless `reboots`). Ok is the
/// worker's url and the scratch directory.
async fn updating_worker_with(package_update: String, reboots: bool) -> (String, PathBuf) {
    let scratch = workdir::dir(&format!("update-{}", Uuid::new_v4())).unwrap();
    let exe = scratch.join("bettertest");
    fs::write(&exe, "old").unwrap();
    let reboot = match reboots {
        true => format!("touch {}", scratch.join("rebooted").display()),
        false => "echo no reboot for you >&2; exit 1".into(),
    };
    let shared = Shared {
        exe,
        package_update: Some(package_update),
        reboot,
        ..shared(1, "/nonexistent/docker")
    };
    (serve(shared, watch::channel(false).0).await, scratch)
}

async fn updating_worker(reboots: bool) -> (String, PathBuf) {
    updating_worker_with("true".into(), reboots).await
}

/// A binary that runs anywhere: a shell script, over 2 MB like a real one, which axum's limit on a
/// request body would refuse.
fn new_binary() -> Vec<u8> {
    let script = "#!/bin/sh\necho bettertest 9.9.9\nexit 0\n";
    [script.as_bytes(), &[b'#'; 3 << 20], b"\n"].concat()
}

fn sha256_hex(bytes: &[u8]) -> String {
    crate::auth::hex(&openssl::sha::sha256(bytes))
}

/// An update arrives with its sha256, which it has to match; it then waits for the running task to
/// end, starting no other and taking no second update meanwhile, moves the new binary over the old
/// one, answers, and reboots.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_waits_for_running_tasks_then_replaces_the_binary_and_reboots() {
    let (url, scratch) = updating_worker(true).await;
    let (exe, new, rebooted) = (
        scratch.join("bettertest"),
        scratch.join("bettertest.new"),
        scratch.join("rebooted"),
    );
    let client = keyed();
    let binary = new_binary();
    let post = |body: Vec<u8>, sha256: &str| {
        let request = client.post(format!("{url}/update"));
        request
            .header(client::SHA256_HEADER, sha256)
            .body(body)
            .send()
    };

    // Changed on the way.
    let damaged = post(binary.clone(), &sha256_hex(b"something else"))
        .await
        .unwrap();
    assert_eq!(damaged.status(), StatusCode::BAD_REQUEST);
    let why = damaged.text().await.unwrap();
    assert!(why.contains("it changed on the way"), "{why}");
    // Not a program this machine runs.
    let junk = b"not a binary".to_vec();
    let refused = post(junk.clone(), &sha256_hex(&junk)).await.unwrap();
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let why = refused.text().await.unwrap();
    assert!(why.contains("does not run on this worker"), "{why}");
    let empty = post(vec![], &sha256_hex(b"")).await.unwrap();
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
    // Nothing to say it came whole.
    let unsure = client.post(format!("{url}/update")).body(binary.clone());
    let unsure = unsure.send().await.unwrap();
    assert_eq!(unsure.status(), StatusCode::BAD_REQUEST);
    assert_eq!(fs::read(&exe).unwrap(), b"old");
    assert!(!new.exists());

    let running = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("sleep"))
        .send()
        .await
        .unwrap();
    assert!(running.status().is_success(), "{}", running.status());
    let sha256 = sha256_hex(&binary);
    let updating = spawn(post(binary.clone(), &sha256));
    // Received, and waiting for the task.
    while !new.exists() {
        if updating.is_finished() {
            let answer = updating.await.unwrap().unwrap();
            panic!("{}: {}", answer.status(), answer.text().await.unwrap());
        }
        sleep(Duration::from_millis(20)).await;
    }
    let again = post(binary.clone(), &sha256).await.unwrap();
    assert_eq!(again.status(), StatusCode::CONFLICT);
    let refused = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let why = refused.text().await.unwrap();
    assert!(why.contains("this worker is updating"), "{why}");
    sleep(Duration::from_millis(300)).await;
    assert!(!updating.is_finished());
    assert_eq!(fs::read(&exe).unwrap(), b"old");

    // Hanging up ends the task, and frees its slot for the update.
    drop(running);
    let updated = updating.await.unwrap().unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(fs::read(&exe).unwrap(), binary);
    let mode = fs::metadata(&exe).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert!(!new.exists());
    // The reboot comes once the answer is out.
    assert!(!rebooted.exists());
    timeout(Duration::from_secs(10), async {
        while !rebooted.exists() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a reboot");
    // Rebooting, it starts no task.
    let refused = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    fs::remove_dir_all(scratch).unwrap();
}

/// A worker that cannot reboot (no root, no sudo) keeps the new binary for its next start, and goes
/// on running tasks meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_that_cannot_reboot_goes_on_running_tasks() {
    let (url, scratch) = updating_worker(false).await;
    let client = keyed();
    let binary = new_binary();
    let updated = client
        .post(format!("{url}/update"))
        .header(client::SHA256_HEADER, sha256_hex(&binary))
        .body(binary.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(fs::read(scratch.join("bettertest")).unwrap(), binary);
    // Once it has failed to reboot, a moment after answering.
    let started = timeout(Duration::from_secs(10), async {
        loop {
            let started = client
                .post(format!("{url}/start-task"))
                .multipart(task_form("noop"))
                .send()
                .await
                .unwrap();
            if started.status() != StatusCode::CONFLICT {
                return started;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("tasks again");
    assert!(started.status().is_success(), "{}", started.status());
    fs::remove_dir_all(scratch).unwrap();
}

/// An image with no files at all, so no /bin/sh: its container starts docker's init, which
/// cannot run the command loop, and exits.
fn image_without_a_shell() -> &'static str {
    crate::tests::require_docker();
    let image = "bettertest-test-noshell";
    let mut import = std::process::Command::new("docker")
        .args(["import", "-", image])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // An empty tar archive: two blocks of zeros.
    import.stdin.take().unwrap().write_all(&[0; 1024]).unwrap();
    assert!(import.wait().unwrap().success());
    image
}

/// The containers, running or not, made from `image`.
fn containers_of(image: &str) -> String {
    let ps = std::process::Command::new("docker")
        .args([
            "ps",
            "--all",
            "--quiet",
            "--filter",
            &format!("ancestor={image}"),
        ])
        .output()
        .unwrap();
    String::from_utf8(ps.stdout).unwrap()
}

/// A container that cannot start fails start-container, and leaves no container behind: docker
/// keeps one that exited, and nothing but the worker's next start would remove it.
#[tokio::test]
async fn a_container_that_cannot_start_leaves_nothing_behind() {
    let image = image_without_a_shell();
    let url = worker(1).await;
    let response = keyed()
        .post(format!("{url}/start-container"))
        .json(&serde_json::json!({"image": image}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let why = response.text().await.unwrap();
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{why}");
    assert_eq!(containers_of(image), "");
}

/// A caller that hangs up while its container starts (a boss restarting, say) leaves no container
/// behind: nothing but the worker's next start would remove it.
#[tokio::test]
async fn a_container_whose_caller_hangs_up_while_it_starts_leaves_nothing() {
    crate::tests::require_docker();
    // An image of its own, so the containers of other tests are none of this one's.
    let image = "bettertest-test-hangup";
    let mut build = std::process::Command::new("docker")
        .args(["buildx", "build", "--load", "--quiet", "--tag", image, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dockerfile = b"FROM debian:trixie\nLABEL bettertest.test=hangup\n";
    build.stdin.take().unwrap().write_all(dockerfile).unwrap();
    assert!(build.wait().unwrap().success());
    let url = worker(1).await;
    // A connection of its own, closed by dropping it, which is what a boss that dies does.
    let mut connection = tokio::net::TcpStream::connect(url.trim_start_matches("http://"))
        .await
        .unwrap();
    let body = serde_json::json!({"image": image}).to_string();
    let request = format!(
        "POST /start-container HTTP/1.1\r\nhost: worker\r\ncontent-type: application/json\r\n\
         authorization: Bearer {KEY}\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    connection.write_all(request.as_bytes()).await.unwrap();
    // Hung up on once docker has the container, before the worker has answered.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while containers_of(image).is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no container started"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(connection);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !containers_of(image).is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a container is left"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Deleting a container removes what the worker kept for it too: its command channel and the
/// directory its tasks' secrets go in.
#[tokio::test]
async fn deleting_a_container_removes_its_channel_and_secrets() {
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, "debian:trixie").await;
    let kept = [channel(&id).unwrap(), PathBuf::from(SECRETS_DIR).join(&id)];
    for dir in &kept {
        assert!(dir.is_dir(), "no {}", dir.display());
    }
    let deleted = client.delete(format!("{url}/container/{id}")).send();
    assert!(deleted.await.unwrap().status().is_success());
    for dir in &kept {
        assert!(!dir.exists(), "{} outlived its container", dir.display());
    }
}

/// A task in a container this worker does not have is refused before it starts, as one in a vm it
/// does not have is, whether the container never was, is gone, or its id is no uuid at all (and so
/// could name a path outside containers/). A target of no known kind is a bad request.
#[tokio::test]
async fn a_task_in_a_container_the_worker_does_not_have_is_refused() {
    let url = worker(1).await;
    let client = keyed();
    let start = async |target: &str| {
        let form = task_form("noop").text("target", target.to_string());
        let sent = client.post(format!("{url}/start-task")).multipart(form);
        let response = sent.send().await.unwrap();
        // A task that started streams until its caller hangs up: no body to wait for.
        match response.status() {
            StatusCode::OK => (StatusCode::OK, String::new()),
            status => (status, response.text().await.unwrap()),
        }
    };
    let never = Uuid::new_v4();
    let refused = start(&format!("container:{never}")).await;
    let why = format!("no container {never}");
    assert_eq!(refused, (StatusCode::NOT_FOUND, why));
    // A channel there, but under a name that is no container's id.
    fs::create_dir_all(channel("c1").unwrap().join("commands")).unwrap();
    for target in ["container:c1", "container:../containers/c1"] {
        let (status, why) = start(target).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{target}: {why}");
    }
    let _ = fs::remove_dir_all(channel("c1").unwrap());
    let refused = start(&format!("vm:{never}")).await;
    assert_eq!(refused, (StatusCode::NOT_FOUND, format!("no vm {never}")));
    for target in ["box:1", "container"] {
        let (status, why) = start(target).await;
        assert_eq!(
            (status, why.as_str()),
            (StatusCode::BAD_REQUEST, "bad target")
        );
    }
}

/// A task's artifacts are the files and directories with valid names it left in outputs/, sorted:
/// a link could lead anywhere on the worker, and a name artifact() refuses is not one it wrote.
#[test]
fn a_task_publishes_only_files_and_directories_of_valid_names() {
    let files = TaskFiles::create().unwrap();
    let outputs = files.dir.join("outputs");
    fs::write(outputs.join("b.txt"), "b").unwrap();
    fs::create_dir(outputs.join("a-report")).unwrap();
    fs::write(outputs.join(".hidden"), "").unwrap();
    fs::write(outputs.join("with space"), "").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", outputs.join("passwd")).unwrap();
    std::os::unix::fs::symlink("/", outputs.join("root")).unwrap();
    assert_eq!(files.published().unwrap(), ["a-report", "b.txt"]);
    let dir = files.dir.clone();
    drop(files);
    assert!(!dir.exists());
}

/// An artifact whose copy was cut short is not published: a full disk left a whole file's first
/// part, or nothing, which the boss kept and listed like any other.
#[tokio::test]
async fn an_artifact_cut_short_is_not_published() {
    let url = worker(1).await;
    let pipedef = r#"
import resource

from bettertest import Stage, artifact, task

class T(Stage):
    @task()
    def cut_short():
        with open("whole", "wb") as f:
            f.write(b"x" * 100_000)
        # No more than 4 KiB per file from here on, like a disk with that much room left.
        resource.setrlimit(resource.RLIMIT_FSIZE, (4096, 4096))
        try:
            artifact("whole", name="whole")
        except OSError as e:
            print(e.strerror)
"#;
    let log = said(&url, pipedef, "cut_short").await;
    assert_eq!(
        events(&log, "stdout"),
        ["$ artifact whole", "File too large"],
        "{log}"
    );
    assert_eq!(events(&log, "artifact"), [] as [String; 0], "{log}");
    assert_eq!(events(&log, "exit"), ["0"], "{log}");
}

/// A boss name goes into the url the task fetches from: nothing in it may make that another url.
#[test]
fn a_boss_name_that_would_change_the_url_is_refused() {
    let ok = boss_base(Some("ci-1.Example.com"), address(8443)).unwrap();
    assert_eq!(ok, "https://ci-1.Example.com:8443");
    for bad in [
        "",
        "a:1",
        "a@b",
        "a/b",
        "a?b",
        "a#b",
        "a b",
        "[::1]",
        "ci.example\n",
    ] {
        let refused = boss_base(Some(bad), address(8443));
        assert!(refused.is_err(), "{bad:?} gave {refused:?}");
    }
    let v6 = SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 7357);
    assert_eq!(boss_base(None, v6).unwrap(), "http://[::1]:7357");
}

/// What YAML could take for more than text is escaped (controls, DEL and C1, its line and
/// paragraph separators, the byte order mark, the noncharacters), and the rest of Unicode, emoji
/// included, is written as it is.
#[test]
fn the_secrets_file_escapes_exactly_what_yaml_would_misread() {
    let value = "\t\u{7f}\u{85}\u{a0}é\u{2028}\u{2029}\u{feff}\u{fffe}\u{ffff}🦀";
    let secrets = BTreeMap::from([("K".to_string(), value.to_string())]);
    assert_eq!(
        secrets_yaml(&secrets),
        "\"K\": \"\\u0009\\u007f\\u0085\u{a0}é\\u2028\\u2029\\ufeff\\ufffe\\uffff🦀\"\n"
    );
    assert_eq!(secrets_yaml(&BTreeMap::new()), "");
}

/// The boss fetches only what a task published, by a name artifact() gives: a name that could
/// reach elsewhere is refused, and one the task did not publish is not found.
#[tokio::test]
async fn an_output_is_fetched_by_a_valid_name_of_a_running_task_only() {
    let url = worker(1).await;
    let client = keyed();
    let get = async |path: &str| {
        let response = client.get(format!("{url}/output/{path}")).send();
        response.await.unwrap().status()
    };
    let task = Uuid::new_v4();
    assert_eq!(
        get(&format!("{task}/.secret")).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(get(&format!("{task}/app.deb")).await, StatusCode::NOT_FOUND);
    assert_eq!(get("not-a-task/app.deb").await, StatusCode::BAD_REQUEST);
}

/// An update refused before it was installed leaves the worker as it was: it starts tasks, and
/// takes the next update.
#[tokio::test]
async fn a_refused_update_leaves_the_worker_running_tasks() {
    let (url, scratch) = updating_worker(false).await;
    let client = keyed();
    let empty = client.post(format!("{url}/update"));
    let empty = empty.header(client::SHA256_HEADER, sha256_hex(b"")).send();
    let empty = empty.await.unwrap();
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
    assert_eq!(empty.text().await.unwrap(), "no binary came");
    assert!(!scratch.join("bettertest.new").exists());
    let ran = run_form(&client, &url, task_form("noop")).await;
    assert_eq!(events(&ran, "exit"), ["0"]);
    // Past the one-at-a-time check, to the binary's.
    let again = client.post(format!("{url}/update"));
    let again = again
        .header(client::SHA256_HEADER, sha256_hex(b"y"))
        .body("x");
    let again = again.send().await.unwrap();
    assert_eq!(again.status(), StatusCode::BAD_REQUEST);
    let why = again.text().await.unwrap();
    assert!(why.contains("it changed on the way"), "{why}");
}

/// Every task of a boss fetches its checkout with the one client the worker keeps for that boss:
/// making one sets up OpenSSL, about 8 ms of CPU a task. So the tasks' requests go over one
/// connection, which the client keeps open between them.
#[tokio::test]
async fn the_tasks_of_a_boss_share_its_client_and_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connections = Arc::new(Mutex::new(0));
    let counted = connections.clone();
    let listener = listener.tap_io(move |_| *counted.lock().unwrap() += 1);
    let app = axum::Router::new().route("/api/run/{run}/source.tar", get(|| async { "tar" }));
    tokio::spawn(async move { axum::serve(listener, app).await });
    for _ in 0..3 {
        let source = format!("/api/run/{}/source.tar", Uuid::new_v4());
        let (_, request) = boss_get(None, address, &source, None).unwrap();
        assert_eq!(request.send().await.unwrap().text().await.unwrap(), "tar");
    }
    assert_eq!(*connections.lock().unwrap(), 1);
}

/// A boss over HTTPS gets a client of its own name and address, and a worker that hears from
/// ever more of them keeps no more than BOSS_CLIENTS.
#[test]
fn a_worker_keeps_a_client_for_each_of_a_few_bosses() {
    for port in 1..=3 * BOSS_CLIENTS as u16 {
        boss_client(Some("boss.example"), address(port)).unwrap();
        assert!(lock(&CLIENTS).len() <= BOSS_CLIENTS);
    }
}

/// An image that is the URL of a `docker save` tarball is fetched from that URL, by the worker
/// itself, and loaded under a name of the URL's.
#[tokio::test]
async fn an_image_url_is_a_tarball_the_worker_fetches_and_loads() {
    crate::tests::require_docker();
    let (tarball, _) = saved_image("url");
    let app = axum::Router::new().route(
        "/app.tar",
        get(move || {
            let tarball = tarball.clone();
            async move { tarball }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let image = format!("http://{}/app.tar", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let url = worker(1).await;
    let client = keyed();
    let id = start_container(&client, &url, &image).await;
    assert_eq!(which(&id), "url");
    let deleted = client.delete(format!("{url}/container/{id}")).send();
    assert!(deleted.await.unwrap().status().is_success());
    let name = format!("bettertest-artifact:{}", cache_key(&image));
    let _ = std::process::Command::new("docker")
        .args(["rmi", "--force", &name])
        .output();
}

/// The addresses of this machine that are not loopback, IPv4 and IPv6.
fn non_loopback() -> Vec<IpAddr> {
    let mut ips = vec![];
    for (remote, local) in [("192.0.2.1:9", "0.0.0.0:0"), ("[2001:db8::1]:9", "[::]:0")] {
        // A connected UDP socket sends nothing; it only picks the address this machine uses.
        if let Ok(socket) = std::net::UdpSocket::bind(local)
            && socket.connect(remote).is_ok()
            && let Ok(addr) = socket.local_addr()
            && !addr.ip().is_unspecified()
        {
            ips.push(addr.ip());
        }
    }
    ips
}

async fn reaches(ip: IpAddr, port: u16) -> bool {
    tokio::net::TcpStream::connect((ip, port)).await.is_ok()
}

/// Unified's own worker, and a worker --localhost beside its boss, listen on loopback only:
/// 127.0.0.1 and ::1 reach them, no other address of this machine does.
#[tokio::test]
async fn a_localhost_worker_is_reached_on_loopback_only() {
    let listeners = listen(0, true).await.unwrap();
    let port = listeners[0].local_addr().unwrap().port();
    let bound = listeners
        .iter()
        .map(|l| l.local_addr().unwrap().ip())
        .collect::<Vec<_>>();
    assert!(bound.iter().all(IpAddr::is_loopback), "{bound:?}");
    for ip in [
        IpAddr::from([127, 0, 0, 1]),
        IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1]),
    ] {
        assert!(reaches(ip, port).await, "loopback {ip} does not reach it");
    }
    let outside = non_loopback();
    assert!(!outside.is_empty(), "no address besides loopback to try");
    for ip in outside {
        assert!(!reaches(ip, port).await, "{ip} reached a localhost worker");
    }
}

/// A dedicated worker, bettertest worker, still listens on every interface.
#[tokio::test]
async fn a_dedicated_worker_listens_on_every_interface() {
    let listeners = listen(0, false).await.unwrap();
    let port = listeners[0].local_addr().unwrap().port();
    let outside = non_loopback();
    assert!(!outside.is_empty(), "no address besides loopback to try");
    for ip in outside {
        assert!(
            reaches(ip, port).await,
            "{ip} does not reach a dedicated worker"
        );
    }
}

/// A worker update runs its package upgrade after draining tasks and before replacing the binary
/// and rebooting.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_runs_package_update_before_replacing_binary_and_rebooting() {
    let scratch = workdir::dir(&format!("update-pkg-{}", Uuid::new_v4())).unwrap();
    let exe = scratch.join("bettertest");
    let log = scratch.join("order.log");
    let rebooted = scratch.join("rebooted");
    fs::write(&exe, "old").unwrap();
    let shared = Shared {
        exe: exe.clone(),
        package_update: Some(format!(
            "test \"$(cat {})\" = old && echo pkg >> {}",
            exe.display(),
            log.display()
        )),
        reboot: format!(
            "echo reboot >> {} && touch {}",
            log.display(),
            rebooted.display()
        ),
        ..shared(1, "/nonexistent/docker")
    };
    let url = serve(shared, watch::channel(false).0).await;
    let client = keyed();
    let binary = new_binary();
    let updated = client
        .post(format!("{url}/update"))
        .header(client::SHA256_HEADER, sha256_hex(&binary))
        .body(binary.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(fs::read(&exe).unwrap(), binary);
    timeout(Duration::from_secs(10), async {
        while !rebooted.exists() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a reboot");
    assert_eq!(fs::read_to_string(&log).unwrap(), "pkg\nreboot\n");
    fs::remove_dir_all(scratch).unwrap();
}

/// If the OS package update fails, the error is returned to the caller, the old binary is left in
/// place, no reboot happens, and the worker goes back to running tasks.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_package_update_reports_the_error_and_does_not_reboot() {
    let (url, scratch) =
        updating_worker_with("echo 'mirror unreachable' >&2; exit 1".into(), true).await;
    let client = keyed();
    let binary = new_binary();
    let updated = client
        .post(format!("{url}/update"))
        .header(client::SHA256_HEADER, sha256_hex(&binary))
        .body(binary)
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let why = updated.text().await.unwrap();
    assert!(why.contains("package update failed"), "{why}");
    assert!(why.contains("mirror unreachable"), "{why}");
    assert_eq!(fs::read(scratch.join("bettertest")).unwrap(), b"old");
    assert!(!scratch.join("bettertest.new").exists());
    sleep(Duration::from_millis(400)).await;
    assert!(!scratch.join("rebooted").exists());
    let started = client
        .post(format!("{url}/start-task"))
        .multipart(task_form("noop"))
        .send()
        .await
        .unwrap();
    assert!(started.status().is_success(), "{}", started.status());
    fs::remove_dir_all(scratch).unwrap();
}

/// package_update_command picks the right distro command from /etc/os-release.
#[test]
fn package_update_command_picks_distro() {
    assert_eq!(
        package_update_command("ID=fedora\nVERSION_ID=44\n", false).unwrap(),
        "sudo -n dnf update -y"
    );
    assert_eq!(
        package_update_command("ID=fedora\n", true).unwrap(),
        "dnf update -y"
    );
    assert_eq!(
        package_update_command("ID=ubuntu\nID_LIKE=debian\n", false).unwrap(),
        "sudo -n env DEBIAN_FRONTEND=noninteractive apt-get update && sudo -n env DEBIAN_FRONTEND=noninteractive apt-get upgrade -y"
    );
    assert_eq!(
        package_update_command("ID=debian\n", true).unwrap(),
        "env DEBIAN_FRONTEND=noninteractive apt-get update && env DEBIAN_FRONTEND=noninteractive apt-get upgrade -y"
    );
    assert_eq!(
        package_update_command("ID=arch\n", false).unwrap(),
        "sudo -n pacman -Syu --noconfirm"
    );
    assert_eq!(
        package_update_command("ID=endeavouros\nID_LIKE=arch\n", false).unwrap(),
        "sudo -n pacman -Syu --noconfirm"
    );
    let err = package_update_command("ID=gentoo\n", false).unwrap_err();
    assert!(err.contains("unsupported distro"), "{err}");
}
