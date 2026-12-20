// Tests of client.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use bettertest_shared::{Artifact, Run, Task, Tests};
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// An event named `event` carrying `data`.
fn sse(event: &str, data: &str) -> SseEvent {
    let (event, data) = (event.to_string(), data.to_string());
    SseEvent { event, data }
}

#[test]
fn events_split_across_chunks() {
    let mut decoder = SseDecoder::default();
    assert_eq!(decoder.feed(b"event: stdout\nda"), vec![]);
    assert_eq!(
        decoder.feed(b"ta: hello\n\nevent: exit\ndata: 0\n\n"),
        vec![sse("stdout", "hello"), sse("exit", "0"),]
    );
}

/// What the worker's SSE encoder can send besides one-line events: keep-alive comments, a line
/// broken over several data fields, an event with no name. Data loses one space after its colon,
/// no more. A keep-alive comes out as a nameless, empty message, which every caller ignores.
#[test]
fn events_with_comments_several_data_lines_and_no_name() {
    let mut decoder = SseDecoder::default();
    let stream = b":\n\nevent: stdout\ndata: one\ndata:two\ndata:  three\n\ndata: plain\n\n";
    assert_eq!(
        decoder.feed(stream),
        vec![
            sse("message", ""),
            sse("stdout", "one\ntwo\n three"),
            sse("message", "plain"),
        ]
    );
}

struct Memo {
    lines: Vec<String>,
    wait: bool,
    tests: Vec<(Tests, Vec<String>)>,
    run: Run,
    cancel: tokio::sync::watch::Sender<Option<String>>,
}

impl TaskIo for Memo {
    fn log_line(&mut self, line: LogLine) {
        self.lines.push(line.line);
    }

    fn outputs(&self) -> Result<PathBuf, String> {
        Ok(PathBuf::from("."))
    }

    fn saved(&mut self, _: Artifact) {}

    fn tests(&mut self, tests: Tests, failures: Vec<String>) {
        self.tests.push((tests, failures));
    }

    // A task of a run, when the test plays the boss: the boss waits on a busy worker.
    fn boss(&self) -> Option<FromBoss<'_>> {
        self.wait.then(|| FromBoss {
            run: &self.run,
            name: Some("boss.example"),
            port: 7357,
            token: Some("t0ken"),
            cancelled: self.cancel.subscribe(),
        })
    }
}

fn memo(wait: bool) -> Memo {
    Memo {
        lines: vec![],
        wait,
        tests: vec![],
        run: Run {
            id: uuid::Uuid::new_v4(),
            pipeline: "p".to_string(),
            state: bettertest_shared::RunState::Running,
            stages: vec![],
            commit: Some(bettertest_shared::Commit {
                sha: "3fe66e3".to_string(),
                branch: "main".to_string(),
            }),
        },
        cancel: tokio::sync::watch::channel(None).0,
    }
}

fn task() -> Task {
    Task {
        name: "noop".to_string(),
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
    }
}

/// Serves `replies` in order, one HTTP request each, and keeps the requests that arrived.
fn serve(replies: Vec<Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(vec![]));
    let requests = seen.clone();
    std::thread::spawn(move || {
        for reply in replies {
            let Ok((mut sock, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 65536];
            let mut got = Vec::new();
            loop {
                let n = sock.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
                if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&got[..end]);
                    let length = headers.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if name.eq_ignore_ascii_case("content-length") {
                            value.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    });
                    // A request without a body (a DELETE) has no length.
                    if got.len() >= end + 4 + length.unwrap_or(0) {
                        break;
                    }
                }
            }
            requests
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&got).into_owned());
            let _ = sock.write_all(&reply);
        }
    });
    (format!("http://127.0.0.1:{port}"), seen)
}

fn http_reply(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

#[tokio::test]
async fn the_boss_retries_when_the_worker_is_briefly_busy() {
    let busy =
        "this worker is busy: it runs as many tasks at once as it was started to (worker --tasks)";
    let (url, seen) = serve(vec![
        http_reply("409 Conflict", busy),
        http_reply("200 OK", "event: exit\ndata: 0\n\n"),
    ]);
    let mut io = memo(true);
    let passed = run_task(
        &http().unwrap(),
        &url,
        "",
        "T",
        &task(),
        &Target::None,
        &mut io,
    )
    .await;
    // Waiting for the worker's slot says nothing: the task had not started.
    assert!(passed, "{:?}", io.lines);
    assert_eq!(io.lines, ["exit code 0"]);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

/// A stand-in worker whose start-task answers 409 to its first `busy` calls, then starts the task
/// and sends `stream` as its body. Its url, and when it started the task, once it has.
async fn worker_busy_then(
    busy: usize,
    stream: axum::body::Body,
) -> (String, tokio::sync::oneshot::Receiver<std::time::Instant>) {
    use axum::{http::StatusCode, response::IntoResponse};
    let calls = Arc::new(Mutex::new(0));
    let body = Arc::new(Mutex::new(Some(stream)));
    let (started, accepted) = tokio::sync::oneshot::channel();
    let started = Arc::new(Mutex::new(Some(started)));
    let start_task = move |_form: axum::body::Bytes| async move {
        let call = {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            *calls
        };
        if call <= busy {
            return (StatusCode::CONFLICT, "this worker is busy").into_response();
        }
        if let Some(started) = started.lock().unwrap().take() {
            let _ = started.send(std::time::Instant::now());
        }
        let body = body.lock().unwrap().take().unwrap_or_default();
        ([(CONTENT_TYPE, "text/event-stream")], body).into_response()
    };
    let app = axum::Router::new().route("/start-task", axum::routing::post(start_task));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, accepted)
}

/// `task()`, with a timeout of `seconds`.
fn timed(seconds: f64) -> Task {
    Task {
        timeout: Some(seconds),
        ..task()
    }
}

/// A task whose worker stays full longer than the task's timeout does not time out: its timeout
/// counts only once the worker has started it, and it then has all of it.
#[tokio::test]
async fn waiting_for_the_worker_s_slot_does_not_count_toward_the_timeout() {
    // Five 409s, 200 ms apart: about a second of waiting, for a task that may take 300 ms.
    let (url, _) = worker_busy_then(5, "event: exit\ndata: 0\n\n".into()).await;
    let mut io = memo(true);
    let begun = std::time::Instant::now();
    let passed = run_task(
        &http().unwrap(),
        &url,
        "",
        "T",
        &timed(0.3),
        &Target::None,
        &mut io,
    )
    .await;
    assert!(begun.elapsed() >= 4 * BUSY_AGAIN, "{:?}", begun.elapsed());
    assert!(passed, "{:?}", io.lines);
    assert_eq!(io.lines, ["exit code 0"]);
}

/// Once the worker has started the task, its timeout runs: a body that outlasts it is cut short,
/// that long after it started, however long it waited for the worker before.
#[tokio::test]
async fn the_timeout_counts_from_when_the_worker_starts_the_task() {
    // A body that never ends, and never says a word.
    let forever = tokio_stream::pending::<Result<axum::body::Bytes, std::convert::Infallible>>();
    let (url, accepted) = worker_busy_then(5, axum::body::Body::from_stream(forever)).await;
    let mut io = memo(true);
    let begun = std::time::Instant::now();
    let passed = run_task(
        &http().unwrap(),
        &url,
        "",
        "T",
        &timed(0.5),
        &Target::None,
        &mut io,
    )
    .await;
    let (ended, accepted) = (std::time::Instant::now(), accepted.await.unwrap());
    assert!(!passed);
    assert_eq!(io.lines, [format!("timed out after {}", duration(500))]);
    // It waited about a second for the slot, then ran its 500 ms in full, and no longer.
    assert!(accepted - begun >= 4 * BUSY_AGAIN, "{:?}", accepted - begun);
    let ran = ended - accepted;
    assert!(ran >= Duration::from_millis(500), "{ran:?}");
    assert!(ran < Duration::from_millis(900), "{ran:?}");
}

/// A cancel ends the wait for a worker that keeps saying it is full, at once.
#[tokio::test]
async fn a_cancel_ends_the_wait_for_a_full_worker() {
    let (url, mut accepted) = worker_busy_then(usize::MAX, axum::body::Body::empty()).await;
    let mut io = memo(true);
    let cancel = io.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        cancel.send_replace(Some("cancelled".to_string()));
    });
    let begun = std::time::Instant::now();
    let passed = run_task(
        &http().unwrap(),
        &url,
        "",
        "T",
        &timed(60.0),
        &Target::None,
        &mut io,
    )
    .await;
    assert!(!passed);
    assert!(
        begun.elapsed() < Duration::from_secs(2),
        "{:?}",
        begun.elapsed()
    );
    assert_eq!(io.lines, ["cancelled"]);
    assert!(accepted.try_recv().is_err(), "the worker never started it");
}

#[tokio::test]
async fn dispatch_does_not_retry_a_busy_worker() {
    let busy =
        "this worker is busy: it runs as many tasks at once as it was started to (worker --tasks)";
    let (url, seen) = serve(vec![http_reply("409 Conflict", busy)]);
    let mut io = memo(false);
    let passed = run_task(
        &http().unwrap(),
        &url,
        "",
        "T",
        &task(),
        &Target::None,
        &mut io,
    )
    .await;
    assert!(!passed);
    assert!(
        io.lines.iter().any(|line| line.contains(busy)),
        "{:?}",
        io.lines
    );
    assert!(
        !io.lines.iter().any(|line| line.starts_with("waiting:")),
        "{:?}",
        io.lines
    );
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn multibyte_character_split_across_chunks() {
    let mut decoder = SseDecoder::default();
    let bytes = "event: stdout\ndata: 🤘\n\n".as_bytes();
    let middle_of_emoji = bytes.len() - 4;
    assert_eq!(decoder.feed(&bytes[..middle_of_emoji]), vec![]);
    assert_eq!(
        decoder.feed(&bytes[middle_of_emoji..]),
        vec![sse("stdout", "🤘")]
    );
}

/// The lines of an event, which the worker sent together, stay together in the log: one entry,
/// one row of the db, rather than one for each line.
#[tokio::test]
async fn an_event_s_lines_are_one_entry_of_the_log() {
    let (url, _) = serve(vec![http_reply(
        "200 OK",
        "event: stdout\ndata: test 1... Ok\ndata: test 2... Ok\n\nevent: stderr\ndata: warning\n\nevent: exit\ndata: 0\n\n",
    )]);
    let mut io = memo(false);
    let passed = run_task(
        &http().unwrap(),
        &url,
        "",
        "T",
        &task(),
        &Target::None,
        &mut io,
    )
    .await;
    assert!(passed, "{:?}", io.lines);
    assert_eq!(
        io.lines,
        ["test 1... Ok\ntest 2... Ok", "warning", "exit code 0"]
    );
}

#[tokio::test]
async fn test_counts_are_logged_and_kept() {
    let (url, _) = serve(vec![http_reply(
        "200 OK",
        "event: stdout\ndata: 2 errors out of 1234 tests\n\nevent: tests\ndata: {\"total\":1234,\"failed\":2,\"failures\":[\"a-1\",\"b-2\"]}\n\nevent: exit\ndata: 1\n\n",
    )]);
    let mut io = memo(false);
    let passed = run_task(
        &http().unwrap(),
        &url,
        "",
        "T",
        &task(),
        &Target::None,
        &mut io,
    )
    .await;
    assert!(!passed);
    assert_eq!(
        io.tests,
        [(
            Tests {
                total: 1234,
                failed: 2
            },
            vec!["a-1".to_string(), "b-2".to_string()]
        )]
    );
    assert_eq!(
        io.lines[..2],
        ["2 errors out of 1234 tests", "1234 tests, 2 failed"]
    );
}

/// The fields of the multipart form in `request`, in order.
fn form_fields(request: &str) -> Vec<(String, String)> {
    let parts = request.split("form-data; name=\"").skip(1);
    parts
        .filter_map(|part| {
            let (name, rest) = part.split_once('"')?;
            let (_, value) = rest.split_once("\r\n\r\n")?;
            let (value, _) = value.split_once("\r\n--")?;
            Some((name.to_string(), value.to_string()))
        })
        .collect()
}

#[tokio::test]
async fn a_task_of_a_run_tells_the_worker_about_its_boss_and_dispatch_does_not() {
    let exit = || http_reply("200 OK", "event: exit\ndata: 0\n\n");
    let (url, seen) = serve(vec![exit(), exit()]);
    let mut of_run = memo(true);
    let run_id = of_run.run.id.to_string();
    let target = Some(Sandboxed {
        kind: "container",
        id: "c1".to_string(),
    });
    assert!(
        run_task(
            &http().unwrap(),
            &url,
            "P",
            "T",
            &task(),
            &target,
            &mut of_run
        )
        .await
    );
    let mut dispatched = memo(false);
    assert!(
        run_task(
            &http().unwrap(),
            &url,
            "P",
            "T",
            &task(),
            &Target::None,
            &mut dispatched
        )
        .await
    );
    let seen = seen.lock().unwrap();
    let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
    let mut sent = form_fields(&seen[0]);
    sent.sort();
    let mut expected = vec![
        pair("boss_name", "boss.example"),
        pair("boss_port", "7357"),
        pair("boss_token", "t0ken"),
        pair("commit", "3fe66e3"),
        pair("pipedef", "P"),
        pair("pipeline", "p"),
        pair("run", &run_id),
        pair("stage", "T"),
        pair("target", "container:c1"),
        pair("task", "noop"),
    ];
    expected.sort();
    assert_eq!(sent, expected);
    let dispatch = vec![
        pair("pipedef", "P"),
        pair("stage", "T"),
        pair("task", "noop"),
    ];
    assert_eq!(form_fields(&seen[1]), dispatch);
}

/// An error status whose body never ends: check reads the start of it and gives up there.
#[tokio::test]
async fn check_reads_only_the_start_of_an_endless_error_body() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut buf = [0u8; 65536];
        let _ = sock.read(&mut buf);
        let _ = sock.write_all(b"HTTP/1.1 500 Internal Server Error\r\n\r\n");
        // Without a length the body lasts until the connection closes, which it does not: 16 MB
        // and then silence, more than an error message needs and less than a test may hold.
        for _ in 0..256 {
            if sock.write_all(&[b'x'; 65536]).is_err() {
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(60));
    });
    let sent = http().unwrap().get(&url).send().await;
    let checked = tokio::time::timeout(Duration::from_secs(10), check(&url, sent)).await;
    let err = checked.expect("check kept reading").expect_err("500");
    let said = format!("{url} said 500 Internal Server Error: ");
    assert_eq!(err, format!("{said}{}", "x".repeat(4096)));
}

/// `dispatch` of a task in one of the pipeline's sandboxes: the task gets one of its own, on the
/// worker that sandbox names, rather than running with none (where run() says it has no sandbox).
#[tokio::test]
async fn dispatch_runs_a_task_of_a_pipeline_sandbox_in_one() {
    let (url, seen) = serve(vec![
        http_reply("200 OK", r#"{"id":"c1"}"#),
        http_reply("200 OK", "event: exit\ndata: 0\n\n"),
        http_reply("200 OK", ""),
    ]);
    let source = r#"
from bettertest import Sandbox, Stage, run, task

DEBIAN = Sandbox(worker="WORKER", image="debian:trixie")

class Install(Stage):
    @task(sandbox=DEBIAN)
    def package():
        run("apt-get install -y curl")
"#
    .replace("WORKER", &url);
    let file = std::env::temp_dir().join(format!("dispatch-{}.py", uuid::Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    let ended = crate::dispatch::entry(&file, "Install", "package", None).await;
    fs::remove_file(&file).unwrap();
    assert_eq!(ended.unwrap(), std::process::ExitCode::SUCCESS);
    let seen = seen.lock().unwrap();
    let lines: Vec<&str> = seen.iter().filter_map(|r| r.lines().next()).collect();
    assert_eq!(
        lines,
        [
            "POST /start-container HTTP/1.1",
            "POST /start-task HTTP/1.1",
            "DELETE /container/c1 HTTP/1.1"
        ]
    );
    assert!(
        seen[0].ends_with(r#"{"image":"debian:trixie","arch":null}"#),
        "{}",
        seen[0]
    );
    let target = ("target".to_string(), "container:c1".to_string());
    assert!(form_fields(&seen[1]).contains(&target));
}

/// What a task printed just before its timeout ran out is in its log: it says where the task was
/// when it was killed. The worker sends lines that came together as one event, a `data:` field
/// each, and the log keeps them together, as one entry.
#[tokio::test]
async fn the_last_lines_before_a_timeout_stay_in_the_log() {
    let mut task = task();
    task.timeout = Some(0.015);
    // A loaded machine may take longer than the timeout to deliver the line; then try again.
    for _ in 0..10 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.read(&mut [0u8; 65536]);
            let reply = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n\
                         event: stdout\ndata: fts5aa-1.1... Ok\ndata: stuck in fts5aa-1.2\n\n";
            let _ = sock.write_all(reply.as_bytes());
            // Then nothing, as a task that hangs.
            std::thread::sleep(Duration::from_secs(5));
        });
        let mut io = memo(false);
        let passed = run_task(
            &http().unwrap(),
            &url,
            "",
            "T",
            &task,
            &Target::None,
            &mut io,
        )
        .await;
        assert!(!passed);
        assert_eq!(
            io.lines.last().map(String::as_str),
            Some("timed out after 15ms")
        );
        if io.lines.len() > 1 {
            let said = [
                "fts5aa-1.1... Ok\nstuck in fts5aa-1.2",
                "timed out after 15ms",
            ];
            assert_eq!(io.lines, said);
            return;
        }
    }
    panic!("the line the task printed before it timed out never reached its log");
}

/// Dispatch runs a task outside any run, which has no artifacts: a task whose image is one fails,
/// saying so, and no worker is asked for anything.
#[tokio::test]
async fn dispatch_cannot_start_a_container_from_an_artifact() {
    let image = bettertest_shared::ArtifactImage {
        stage: "Build".into(),
        task: "app_image".into(),
        name: "app.tar".into(),
    };
    let task = Task {
        image: Some(bettertest_shared::Image::Artifact(image)),
        ..task()
    };
    let mut dispatched = memo(false);
    // Nothing listens there: asking would fail otherwise.
    let worker = "http://127.0.0.1:9";
    let passed = execute_task(
        &http().unwrap(),
        worker,
        "P",
        "Use",
        None,
        &task,
        &mut dispatched,
    )
    .await;
    assert!(!passed);
    assert_eq!(
        dispatched.lines,
        [
            "starting container artifact app.tar of Build.app_image",
            "the image is artifact app.tar of Build.app_image, an earlier task of the run, and \
             dispatch has no run: start a run of the pipeline instead",
        ]
    );
}

/// An artifact image is named by what is in it, read a piece at a time; a directory artifact is
/// no tarball.
#[test]
fn an_artifact_s_sha256_is_of_its_contents() {
    let dir = crate::workdir::dir(&format!("sha-{}", uuid::Uuid::new_v4())).unwrap();
    let file = dir.join("app.tar");
    let contents = vec![7u8; (1 << 16) * 3 + 5];
    fs::write(&file, &contents).unwrap();
    let expected = crate::auth::hex(&openssl::sha::sha256(&contents));
    assert_eq!(sha256(&file).unwrap(), expected);
    let err = sha256(&dir).unwrap_err().to_string();
    assert_eq!(err, "it is a directory, not a docker save tarball");
    fs::remove_dir_all(&dir).unwrap();
}

/// An event ends at a blank line whose two line breaks come in separate chunks, or with the
/// chunk after a search found none in what had come.
#[test]
fn an_event_s_end_split_across_chunks() {
    let mut decoder = SseDecoder::default();
    assert_eq!(decoder.feed(b"event: exit\ndata: 0\n"), vec![]);
    assert_eq!(decoder.feed(b"\n"), vec![sse("exit", "0")]);
    assert_eq!(decoder.feed(b"data: a"), vec![]);
    assert_eq!(decoder.feed(b""), vec![]);
    assert_eq!(decoder.feed(b"\n"), vec![]);
    assert_eq!(
        decoder.feed(b"\ndata: b\n\ndata: c"),
        vec![sse("message", "a"), sse("message", "b")]
    );
    assert_eq!(decoder.feed(b"\n\n"), vec![sse("message", "c")]);
}

/// A task that prints one huge line sends an event megabytes long, in thousands of chunks. The
/// decoder searched all it held for an event's end at each one: 4 MB in 1 KB chunks took minutes.
#[test]
fn a_huge_event_in_small_chunks_decodes_in_time() {
    let line = "x".repeat(4 << 20);
    let stream = format!("event: stdout\ndata: {line}\n\nevent: exit\ndata: 0\n\n");
    let mut decoder = SseDecoder::default();
    let started = std::time::Instant::now();
    let mut events = vec![];
    for chunk in stream.as_bytes().chunks(1024) {
        events.extend(decoder.feed(chunk));
    }
    let took = started.elapsed();
    assert_eq!(events, [sse("stdout", &line), sse("exit", "0")]);
    assert!(took < Duration::from_secs(5), "{took:?}");
}

/// A chunk can hold many events, a busy task's whole burst. The decoder moved what followed each
/// one along the buffer as it took it: 200,000 events in one 1.8 MB chunk took over 2 s.
#[test]
fn many_events_in_one_chunk_decode_in_time() {
    let stream = "data: x\n\n".repeat(200_000);
    let mut decoder = SseDecoder::default();
    let started = std::time::Instant::now();
    let events = decoder.feed(stream.as_bytes());
    let took = started.elapsed();
    assert_eq!(events.len(), 200_000);
    assert!(events.iter().all(|e| *e == sse("message", "x")));
    assert!(took < Duration::from_secs(2), "{took:?}");
    // Nothing of them is left to come out again.
    assert_eq!(decoder.feed(b"data: y\n\n"), vec![sse("message", "y")]);
}

/// What a task's stream from its worker says, and what the task's log then ends with.
async fn followed(stream: &str) -> (bool, Vec<String>) {
    let (url, _) = serve(vec![http_reply("200 OK", stream)]);
    let mut io = memo(false);
    let target = Target::None;
    let passed = run_task(&http().unwrap(), &url, "", "T", &task(), &target, &mut io).await;
    (passed, io.lines)
}

/// A stream from the worker that breaks its protocol fails the task, saying how, rather than
/// passing it or waiting forever.
#[tokio::test]
async fn a_stream_that_breaks_the_protocol_fails_the_task() {
    let (passed, lines) = followed("event: stdout\ndata: hi\n\n").await;
    assert!(!passed);
    let ended = lines.last().unwrap();
    assert!(
        ended.ends_with("/start-task ended without an exit code"),
        "{ended}"
    );

    for (stream, said) in [
        ("event: exit\ndata: zero\n\n", "bad exit code \"zero\""),
        ("event: exit\ndata: \n\n", "bad exit code \"\""),
        ("event: tests\ndata: {\"total\": 1}\n\n", "bad tests"),
        (
            "event: playwright\ndata: ../../etc\n\n",
            "bad Playwright trace \"../../etc\"",
        ),
        (
            "event: playwright\ndata: data/\n\n",
            "bad Playwright trace \"data/\"",
        ),
        (
            "event: artifact\ndata: x/../../db\n\n",
            "the worker published a bad artifact",
        ),
    ] {
        let (passed, lines) = followed(stream).await;
        assert!(!passed, "{stream}");
        assert!(
            lines.last().unwrap().starts_with(said),
            "{stream}: {lines:?}"
        );
    }
}

/// Keep-alives, events of no name or of names this boss does not know, and a test with no
/// trace go by; the exit code, negative for a signal, decides.
#[tokio::test]
async fn what_the_boss_does_not_know_goes_by() {
    let stream = ":\n\nevent: newer\ndata: x\n\nevent: playwright\ndata: \n\n\
                  event: playwright\ndata: data/3f.zip\n\nevent: exit\ndata: -1\n\n";
    let (passed, lines) = followed(stream).await;
    assert!(!passed);
    assert_eq!(lines, ["exit code -1"]);
    let (passed, lines) = followed("event: exit\ndata: 0\n\nevent: stdout\ndata: late\n\n").await;
    assert!(passed);
    assert_eq!(lines, ["exit code 0"]);
}
