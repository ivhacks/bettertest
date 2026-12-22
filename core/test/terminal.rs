// Tests of terminal.rs, a child module of it (see the #[path] at its end), so they reach what it
// keeps private.

use super::*;
use std::{fs, time::Duration};
use tokio::{net::TcpListener, time::timeout};
use tokio_stream::StreamExt;

/// The terminal routes, served on a runtime of their own with one thread: what blocks that thread
/// holds up every request.
fn serve() -> (String, Arc<Terminals>) {
    let terminals = Arc::new(Terminals::default());
    let app = router(terminals.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            tx.send(listener.local_addr().unwrap()).unwrap();
            axum::serve(listener, app).await.unwrap();
        });
    });
    (format!("http://{}", rx.recv().unwrap()), terminals)
}

/// A terminal opened over SSE: its id, and its events as they come.
struct Opened {
    id: String,
    body: std::pin::Pin<Box<dyn Stream<Item = reqwest::Result<axum::body::Bytes>> + Send>>,
    buf: String,
}

impl Opened {
    async fn open(base: &str) -> Opened {
        let url = format!("{base}/stream?cols=90&rows=30");
        let resp = reqwest::get(url).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = Box::pin(resp.bytes_stream());
        let mut opened = Opened {
            id: String::new(),
            body,
            buf: String::new(),
        };
        let (event, id) = opened.event().await.unwrap();
        assert_eq!(event, "ready");
        opened.id = id;
        opened
    }

    /// The next event and its data, or None once the stream has ended. Keep-alives are skipped.
    async fn event(&mut self) -> Option<(String, String)> {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let field = |name: &str| {
                    let mut lines = block.lines();
                    let value = lines.find_map(|l| l.strip_prefix(name)).unwrap_or_default();
                    value.trim().to_string()
                };
                let event = field("event:");
                if !event.is_empty() {
                    return Some((event, field("data:")));
                }
                continue;
            }
            let chunk = timeout(Duration::from_secs(10), self.body.next()).await;
            let chunk = chunk.expect("no event for 10 s")?.unwrap();
            self.buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    }

    /// What the shell writes, until it is `done`.
    async fn output_until(&mut self, done: impl Fn(&str) -> bool) -> String {
        let mut output = String::new();
        while !done(&output) {
            let (event, data) = self.event().await.expect("the stream ended");
            assert_eq!(event, "data", "{output}");
            output.push_str(&String::from_utf8_lossy(&STANDARD.decode(data).unwrap()));
        }
        output
    }

    async fn post(&self, base: &str, action: &str, body: impl Into<reqwest::Body>) -> StatusCode {
        let url = format!("{base}/{}/{action}", self.id);
        let resp = reqwest::Client::new().post(url).body(body);
        let resp = resp.header("content-type", "application/json").send().await;
        resp.unwrap().status()
    }
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what}");
}

#[tokio::test]
async fn keys_go_in_resizes_take_and_hanging_up_ends_the_shell() {
    let (base, terminals) = serve();
    let mut term = Opened::open(&base).await;
    assert_eq!(lock(&terminals.0).len(), 1);
    let size = r#"{"cols": 120, "rows": 40}"#;
    assert_eq!(
        term.post(&base, "resize", size).await,
        StatusCode::NO_CONTENT
    );
    let keys = "echo hello-pty && stty size\n";
    assert_eq!(
        term.post(&base, "input", keys).await,
        StatusCode::NO_CONTENT
    );
    let output = term.output_until(|o| o.contains("40 120")).await;
    assert!(output.contains("hello-pty"), "{output}");
    drop(term);
    eventually("the terminal stays open", || lock(&terminals.0).is_empty()).await;
}

#[tokio::test]
async fn a_terminal_that_is_gone_is_404() {
    let (base, _) = serve();
    let term = Opened::open(&base).await;
    assert_eq!(term.post(&base, "close", "").await, StatusCode::NO_CONTENT);
    assert_eq!(
        term.post(&base, "input", "ls\n").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(term.post(&base, "close", "").await, StatusCode::NOT_FOUND);
}

/// A big paste into a shell busy with something else fills the terminal's input, and the write
/// waits for room. It must wait without holding the thread every other request needs.
#[tokio::test]
async fn a_paste_the_shell_does_not_read_holds_up_nothing_else() {
    let (base, _) = serve();
    let mut term = Opened::open(&base).await;
    term.post(&base, "input", "sleep 20\n").await;
    term.output_until(|o| o.contains("sleep 20")).await;
    let paste = "x".repeat(1 << 20);
    let paste = tokio::spawn({
        let (base, id) = (base.clone(), term.id.clone());
        async move {
            let url = format!("{base}/{id}/input");
            let _ = reqwest::Client::new().post(url).body(paste).send().await;
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let other = timeout(Duration::from_secs(3), Opened::open(&base)).await;
    assert!(other.is_ok(), "a second terminal waited on the paste");
    paste.abort();
}

/// `exit` with a job still running in the background, which keeps the terminal open: the shell
/// is gone, and the browser has to hear so.
#[tokio::test]
async fn the_shell_exiting_ends_the_stream_while_a_job_holds_the_terminal() {
    let (base, terminals) = serve();
    let mut term = Opened::open(&base).await;
    term.post(&base, "input", "sleep 30 &\nexit 3\n").await;
    loop {
        let (event, data) = term.event().await.expect("the stream ended without exit");
        if event == "exit" {
            assert_eq!(data, "3");
            break;
        }
    }
    assert_eq!(term.event().await, None);
    eventually("the terminal stays open", || lock(&terminals.0).is_empty()).await;
}

/// A job that never stops writing to the terminal: the shell's exit still gets through.
#[tokio::test]
async fn the_shell_exiting_ends_the_stream_while_a_job_writes_on() {
    let (base, _) = serve();
    let mut term = Opened::open(&base).await;
    term.post(&base, "input", "yes spew > /dev/tty & sleep 0.5; exit 4\n")
        .await;
    loop {
        let (event, data) = term.event().await.expect("the stream ended without exit");
        if event == "exit" {
            assert_eq!(data, "4");
            break;
        }
    }
    assert_eq!(term.event().await, None);
}

/// A shell (here a program it became) that let go of the terminal still ends with the window.
#[tokio::test]
async fn hanging_up_ends_a_shell_that_let_go_of_the_terminal() {
    let (base, terminals) = serve();
    let mut term = Opened::open(&base).await;
    let keys = "echo pid=$$=; exec sleep 300 </dev/null >/dev/null 2>&1\n";
    term.post(&base, "input", keys).await;
    // The keys come back too, but with no number.
    let pid_in = |o: &str| {
        let mut numbers = o.split("pid=").skip(1);
        numbers.find_map(|rest| rest.split_once('=')?.0.parse::<u32>().ok())
    };
    let output = term.output_until(|o| pid_in(o).is_some()).await;
    let pid = pid_in(&output).unwrap();
    let proc = format!("/proc/{pid}");
    eventually("the shell keeps the terminal", || {
        fs::read_to_string(format!("{proc}/cmdline")).is_ok_and(|c| c.starts_with("sleep"))
    })
    .await;
    drop(term);
    eventually("the terminal stays open", || lock(&terminals.0).is_empty()).await;
    eventually("the shell outlives the window", || {
        !fs::exists(&proc).unwrap()
    })
    .await;
}

/// The shell gets the terminal's other end only: a master end it held, its own or another
/// terminal's, would keep that terminal open for as long as any job of it runs.
#[tokio::test]
async fn a_shell_holds_no_terminal_s_master_end() {
    let (base, _) = serve();
    let _other = Opened::open(&base).await;
    let mut term = Opened::open(&base).await;
    let keys = "echo masters=$(ls -l /proc/$$/fd | grep -c ptmx)=\n";
    term.post(&base, "input", keys).await;
    // The keys come back too, but with no number.
    let count = |o: &str| {
        let mut numbers = o.split("masters=").skip(1);
        numbers.find_map(|rest| rest.split_once('=')?.0.parse::<u32>().ok())
    };
    let output = term.output_until(|o| count(o).is_some()).await;
    assert_eq!(count(&output), Some(0), "{output}");
}

/// Whether this process still has the master end of terminal /dev/pts/`index` open.
fn holds_terminal(index: &str) -> bool {
    let fds = fs::read_dir("/proc/self/fdinfo").unwrap().flatten();
    let want = format!("tty-index:\t{index}");
    fds.filter_map(|fd| fs::read_to_string(fd.path()).ok())
        .any(|info| info.lines().any(|line| line == want))
}

/// A process the shell started in a session of its own keeps the terminal's other end open, so
/// reading the terminal never ends. Closing the window must still let go of it.
#[tokio::test]
async fn closing_lets_go_of_a_terminal_a_process_keeps() {
    let (base, terminals) = serve();
    let mut term = Opened::open(&base).await;
    let keys = "setsid sleep 30 & echo tty=$(tty)=\n";
    term.post(&base, "input", keys).await;
    // The keys come back too, but without the name.
    let named = |o: &str| {
        o.split_once("tty=/dev/pts/")
            .is_some_and(|(_, tty)| tty.contains('='))
    };
    let output = term.output_until(named).await;
    let (_, tty) = output.split_once("tty=/dev/pts/").unwrap();
    let index = tty.split('=').next().unwrap().to_string();
    assert!(holds_terminal(&index), "{output}");
    assert_eq!(term.post(&base, "close", "").await, StatusCode::NO_CONTENT);
    eventually("the terminal stays open", || lock(&terminals.0).is_empty()).await;
    eventually("the worker still holds the terminal", || {
        !holds_terminal(&index)
    })
    .await;
}

#[test]
fn worker_terminal_routes_require_admin() {
    use bettertest_shared::Role;
    for (method, path) in [
        ("GET", "/api/worker-terminal/stream"),
        ("POST", "/api/worker-terminal/input"),
        ("POST", "/api/worker-terminal/resize"),
        ("POST", "/api/worker-terminal/close"),
    ] {
        assert_eq!(crate::auth::needed(method, path), Some(Role::Admin));
    }
}
