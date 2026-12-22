// Interactive PTY terminal sessions on a worker, driven over HTTP POST + SSE (no WebSockets).

use crate::lock;
use axum::response::sse::{Event, KeepAlive, Sse};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    convert::Infallible,
    ffi::CStr,
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::CommandExt,
    },
    path::Path,
    pin::Pin,
    process::{Child, Command},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    thread,
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_stream::{Stream, wrappers::ReceiverStream};
use uuid::Uuid;

#[derive(Deserialize)]
pub struct OpenQuery {
    pub cols: Option<u16>,
    pub rows: Option<u16>,
}

#[derive(Deserialize, Serialize)]
pub struct Resize {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Serialize)]
struct Ready {
    id: Uuid,
}

#[derive(Serialize)]
struct Exited {
    code: i32,
}

enum Output {
    Data(Vec<u8>),
    Exit(i32),
}

/// Active interactive PTY sessions on this worker.
#[derive(Default)]
pub struct Terminals {
    sessions: Mutex<HashMap<Uuid, Arc<Session>>>,
}

struct Session {
    master: Mutex<File>,
    master_fd: RawFd,
    pid: libc::pid_t,
    child: Mutex<Option<Child>>,
    closed: AtomicBool,
}

impl Terminals {
    /// Spawns a new interactive shell attached to a PTY of `cols`×`rows` and returns an SSE stream
    /// that begins with `ready` (carrying the session id), streams base64-encoded `data` chunks,
    /// and ends with `exit`. Dropping the stream terminates and reaps the shell.
    pub fn open(
        self: &Arc<Self>,
        cols: u16,
        rows: u16,
    ) -> io::Result<Sse<impl Stream<Item = Result<Event, Infallible>> + Send + 'static + use<>>>
    {
        let cols = clamp_dim(cols, 80);
        let rows = clamp_dim(rows, 24);
        let (master_fd, slave_fd) = open_pty(cols, rows)?;

        let shell = pick_shell();
        let slave_raw = slave_fd.as_raw_fd();
        let mut cmd = Command::new(&shell);
        cmd.env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor");
        if let Ok(home) = std::env::var("HOME")
            && Path::new(&home).is_dir()
        {
            cmd.current_dir(home);
        }
        // SAFETY: runs between fork and exec with only async-signal-safe libc calls.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::ioctl(slave_raw, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                for target in 0..=2 {
                    if libc::dup2(slave_raw, target) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                }
                if slave_raw > 2 {
                    libc::close(slave_raw);
                }
                Ok(())
            });
        }

        let child = cmd.spawn()?;
        // Parent must close the slave end so EOF/EIO arrives when the shell exits.
        drop(slave_fd);

        let pid = child.id() as libc::pid_t;
        let master_file = File::from(master_fd);
        let reader_file = master_file.try_clone()?;
        let master_raw = master_file.as_raw_fd();

        let id = Uuid::new_v4();
        let session = Arc::new(Session {
            master: Mutex::new(master_file),
            master_fd: master_raw,
            pid,
            child: Mutex::new(Some(child)),
            closed: AtomicBool::new(false),
        });
        lock(&self.sessions).insert(id, session.clone());

        let (tx, rx) = mpsc::channel(256);
        let reader_session = session.clone();
        let terminals_for_reader = Arc::clone(self);
        thread::spawn(move || {
            read_pty_loop(reader_file, reader_session, tx);
            terminals_for_reader.remove(id);
        });

        let stream = TerminalStream {
            ready: Some(id),
            rx: ReceiverStream::new(rx),
            _guard: SessionGuard {
                id,
                terminals: Arc::clone(self),
            },
        };
        Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
    }

    pub fn write(&self, id: Uuid, bytes: &[u8]) -> Result<(), Option<io::Error>> {
        let session = lock(&self.sessions).get(&id).cloned().ok_or(None)?;
        session.write(bytes).map_err(Some)
    }

    pub fn resize(&self, id: Uuid, cols: u16, rows: u16) -> Result<(), Option<io::Error>> {
        let session = lock(&self.sessions).get(&id).cloned().ok_or(None)?;
        let cols = clamp_dim(cols, 80);
        let rows = clamp_dim(rows, 24);
        session.resize(cols, rows).map_err(Some)
    }

    pub fn close(&self, id: Uuid) -> bool {
        let session = lock(&self.sessions).remove(&id);
        if let Some(session) = session {
            session.terminate();
            true
        } else {
            false
        }
    }

    fn remove(&self, id: Uuid) {
        lock(&self.sessions).remove(&id);
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        lock(&self.sessions).len()
    }
}

impl Session {
    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut master = lock(&self.master);
        master.write_all(bytes)?;
        master.flush()
    }

    fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        // Hold master mutex so the fd cannot be dropped concurrently.
        let _guard = lock(&self.master);
        set_winsize(self.master_fd, cols, rows)
    }

    fn terminate(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        // Hang up the shell's process group first, then escalate to SIGKILL if it ignores SIGHUP.
        unsafe {
            libc::kill(-self.pid, libc::SIGHUP);
            libc::kill(self.pid, libc::SIGHUP);
        }
        let child = lock(&self.child).take();
        let pid = self.pid;
        if let Some(mut child) = child {
            thread::spawn(move || {
                for _ in 0..20 {
                    if let Ok(Some(_)) = child.try_wait() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                    libc::kill(pid, libc::SIGKILL);
                }
                let _ = child.wait();
            });
        }
    }

    fn wait_exit_code(&self) -> i32 {
        let mut child = lock(&self.child).take();
        if let Some(ref mut c) = child
            && let Ok(status) = c.wait()
        {
            return status.code().unwrap_or(-1);
        }
        0
    }
}

fn read_pty_loop(mut reader: File, session: Arc<Session>, tx: mpsc::Sender<Output>) {
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if tx.blocking_send(Output::Data(buf[..n].to_vec())).is_err() {
                    session.terminate();
                    return;
                }
            }
            // Linux returns EIO on the master fd once all slave fds close.
            Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let code = session.wait_exit_code();
    let _ = tx.blocking_send(Output::Exit(code));
}

struct SessionGuard {
    id: Uuid,
    terminals: Arc<Terminals>,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.terminals.close(self.id);
    }
}

struct TerminalStream {
    ready: Option<Uuid>,
    rx: ReceiverStream<Output>,
    _guard: SessionGuard,
}

impl Stream for TerminalStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if let Some(id) = self.ready.take() {
            let ev = Event::default()
                .event("ready")
                .json_data(Ready { id })
                .unwrap_or_else(|_| Event::default().event("ready").data(id.to_string()));
            return Poll::Ready(Some(Ok(ev)));
        }
        match Pin::new(&mut self.rx).poll_next(cx) {
            Poll::Ready(Some(Output::Data(bytes))) => {
                let encoded = STANDARD.encode(bytes);
                Poll::Ready(Some(Ok(Event::default().event("data").data(encoded))))
            }
            Poll::Ready(Some(Output::Exit(code))) => {
                let ev = Event::default()
                    .event("exit")
                    .json_data(Exited { code })
                    .unwrap_or_else(|_| Event::default().event("exit").data(code.to_string()));
                Poll::Ready(Some(Ok(ev)))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn clamp_dim(val: u16, default: u16) -> u16 {
    if val == 0 { default } else { val.clamp(2, 500) }
}

fn pick_shell() -> String {
    if let Ok(sh) = std::env::var("SHELL")
        && !sh.is_empty()
        && Path::new(&sh).exists()
    {
        return sh;
    }
    if Path::new("/bin/bash").exists() {
        return "/bin/bash".into();
    }
    "/bin/sh".into()
}

fn open_pty(cols: u16, rows: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    // SAFETY: standard POSIX PTY creation sequence supported by both glibc and musl.
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if master == -1 {
            return Err(io::Error::last_os_error());
        }
        let master = OwnedFd::from_raw_fd(master);
        if libc::grantpt(master.as_raw_fd()) != 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::unlockpt(master.as_raw_fd()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = [0 as libc::c_char; 256];
        if libc::ptsname_r(master.as_raw_fd(), buf.as_mut_ptr(), buf.len()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let slave_path = CStr::from_ptr(buf.as_ptr());
        let slave = libc::open(
            slave_path.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        );
        if slave == -1 {
            return Err(io::Error::last_os_error());
        }
        let slave = OwnedFd::from_raw_fd(slave);
        set_winsize(master.as_raw_fd(), cols, rows)?;
        Ok((master, slave))
    }
}

fn set_winsize(fd: RawFd, cols: u16, rows: u16) -> io::Result<()> {
    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCSWINSZ takes a pointer to winsize.
    let rc = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) };
    if rc == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        extract::{Path as AxPath, Query, State},
        http::StatusCode,
        routing::{get, post},
    };
    use tokio::net::TcpListener;
    use tokio_stream::StreamExt;

    async fn spawn_terminal_server() -> (String, Arc<Terminals>) {
        let terminals = Arc::new(Terminals::default());
        let app = Router::new()
            .route(
                "/terminal/stream",
                get(
                    |State(t): State<Arc<Terminals>>, Query(q): Query<OpenQuery>| async move {
                        t.open(q.cols.unwrap_or(80), q.rows.unwrap_or(24))
                            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
                    },
                ),
            )
            .route(
                "/terminal/{id}/input",
                post(
                    |State(t): State<Arc<Terminals>>,
                     AxPath(id): AxPath<Uuid>,
                     body: axum::body::Bytes| async move {
                        match t.write(id, &body) {
                            Ok(()) => StatusCode::NO_CONTENT,
                            Err(None) => StatusCode::NOT_FOUND,
                            Err(Some(_)) => StatusCode::INTERNAL_SERVER_ERROR,
                        }
                    },
                ),
            )
            .route(
                "/terminal/{id}/resize",
                post(
                    |State(t): State<Arc<Terminals>>,
                     AxPath(id): AxPath<Uuid>,
                     axum::Json(sz): axum::Json<Resize>| async move {
                        match t.resize(id, sz.cols, sz.rows) {
                            Ok(()) => StatusCode::NO_CONTENT,
                            Err(None) => StatusCode::NOT_FOUND,
                            Err(Some(_)) => StatusCode::INTERNAL_SERVER_ERROR,
                        }
                    },
                ),
            )
            .route(
                "/terminal/{id}/close",
                post(
                    |State(t): State<Arc<Terminals>>, AxPath(id): AxPath<Uuid>| async move {
                        if t.close(id) {
                            StatusCode::NO_CONTENT
                        } else {
                            StatusCode::NOT_FOUND
                        }
                    },
                ),
            )
            .with_state(terminals.clone());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), terminals)
    }

    #[tokio::test]
    async fn pty_roundtrip_resize_and_teardown_over_http_sse() {
        let (base, terminals) = spawn_terminal_server().await;
        let client = reqwest::Client::new();
        let resp = client
            .get(format!("{base}/terminal/stream?cols=90&rows=30"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let mut stream = resp.bytes_stream();

        let mut buf = String::new();
        let mut session_id: Option<String> = None;
        let mut output = String::new();

        // Read SSE ready event
        while session_id.is_none() {
            let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(idx) = buf.find(
                "

",
            ) {
                let block = buf[..idx].to_string();
                buf.drain(..idx + 2);
                let mut event = "";
                let mut data = "";
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("event:") {
                        event = v.trim();
                    } else if let Some(v) = line.strip_prefix("data:") {
                        data = v.trim();
                    }
                }
                if event == "ready" {
                    let parsed: serde_json::Value = serde_json::from_str(data).unwrap();
                    session_id = Some(parsed["id"].as_str().unwrap().to_string());
                }
            }
        }
        let id = session_id.unwrap();
        assert_eq!(terminals.count(), 1);

        // Resize to 120x40
        let r = client
            .post(format!("{base}/terminal/{id}/resize"))
            .json(&Resize {
                cols: 120,
                rows: 40,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);

        // Send command via HTTP POST
        let r = client
            .post(format!("{base}/terminal/{id}/input"))
            .body(
                "echo hello-ghostty-pty && stty size
",
            )
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);

        // Read output until we see both our echo and the resized dimensions "40 120"
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !output.contains("hello-ghostty-pty") || !output.contains("40 120") {
            let chunk = tokio::time::timeout_at(deadline, stream.next())
                .await
                .expect("timed out waiting for PTY output")
                .unwrap()
                .unwrap();
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(idx) = buf.find(
                "

",
            ) {
                let block = buf[..idx].to_string();
                buf.drain(..idx + 2);
                let mut event = "";
                let mut data = "";
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("event:") {
                        event = v.trim();
                    } else if let Some(v) = line.strip_prefix("data:") {
                        data = v.trim();
                    }
                }
                if event == "data"
                    && let Ok(bytes) = STANDARD.decode(data)
                {
                    output.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
        }
        assert!(output.contains("hello-ghostty-pty"));
        assert!(output.contains("40 120"));

        // Dropping the SSE stream must cleanly close and reap the session
        drop(stream);
        for _ in 0..50 {
            if terminals.count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(terminals.count(), 0);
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
}
