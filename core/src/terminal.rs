// A shell on the worker, in a terminal of its own (a pty), for an admin on the workers page: what
// it writes goes out over SSE, and keys, resizes and the close come in as POSTs.

use crate::{
    boss::{Failure, internal, not_found},
    lock,
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustix::{
    fs::{Mode, OFlags},
    process::{Pid, Signal, kill_process_group},
    pty::OpenptFlags,
    termios::Winsize,
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    convert::Infallible,
    io,
    os::fd::OwnedFd,
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    process::{Child, Command},
    spawn,
    sync::{Notify, mpsc},
    time::timeout,
};
use tokio_stream::{Stream, StreamExt, wrappers::ReceiverStream};
use uuid::Uuid;

#[derive(Deserialize)]
struct Size {
    cols: u16,
    rows: u16,
}

/// The terminals open on this worker, by id.
#[derive(Default)]
pub struct Terminals(Mutex<HashMap<Uuid, Arc<Session>>>);

struct Session {
    // The master end, non-blocking: a write the shell has no room for waits without a thread.
    master: AsyncFd<OwnedFd>,
    close: Notify,
}

type Shared = Arc<Terminals>;

/// The worker's `/terminal` routes.
pub fn router(terminals: Shared) -> Router {
    Router::new()
        .route("/stream", get(stream))
        .route("/{id}/input", post(input))
        .route("/{id}/resize", post(resize))
        .route("/{id}/close", post(close))
        .with_state(terminals)
}

/// The user's shell in a new terminal of `size`: a `ready` event with its id, then what it writes,
/// base64 `data` events, then `exit` with its code once it is gone. Hanging up ends it.
async fn stream(
    State(terminals): State<Shared>,
    Query(size): Query<Size>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Failure> {
    let (master, shell) = start_shell(size).map_err(internal)?;
    // SAFETY: an OwnedFd is open, and the same fd, until it is dropped.
    let master = unsafe { AsyncFd::register(master) }.map_err(internal)?;
    let close = Notify::new();
    let session = Arc::new(Session { master, close });
    let id = Uuid::new_v4();
    lock(&terminals.0).insert(id, session.clone());
    let (tx, rx) = mpsc::channel(16);
    spawn(async move {
        let ended = relay(&session, shell, &tx).await;
        lock(&terminals.0).remove(&id);
        if let Some(status) = ended {
            // -1 for a signal, as for a task.
            let code = status.code().unwrap_or(-1);
            let _ = tx
                .send(Event::default().event("exit").data(code.to_string()))
                .await;
        }
    });
    let ready = Event::default().event("ready").data(id.to_string());
    let events = tokio_stream::once(ready).chain(ReceiverStream::new(rx));
    Ok(Sse::new(events.map(Ok)).keep_alive(KeepAlive::default()))
}

/// Sends what the shell writes to `tx` until it exits, which is Some, or until whoever watches
/// hangs up or closes the window, which ends it.
async fn relay(
    session: &Session,
    mut shell: Child,
    tx: &mpsc::Sender<Event>,
) -> Option<ExitStatus> {
    let mut buf = vec![0; 4096];
    let send = |bytes: &[u8]| tx.send(Event::default().event("data").data(STANDARD.encode(bytes)));
    // Until EIO: nothing has the terminal open any more. The shell may still run, its own output
    // sent elsewhere.
    let mut open = true;
    let gone = loop {
        tokio::select! {
            read = session.read(&mut buf), if open => match read {
                Ok(n) if n > 0 => {
                    let _ = send(buf.get(..n).unwrap_or_default()).await;
                }
                _ => open = false,
            },
            // A job it left running in the background may still have the terminal open: what
            // the shell wrote last is all there is of it, and a pty holds less than this.
            status = shell.wait() => {
                for _ in 0..16 {
                    let Ok(n @ 1..) = session.try_read(&mut buf) else { break };
                    if send(buf.get(..n).unwrap_or_default()).await.is_err() {
                        break;
                    }
                }
                break status.ok();
            }
            () = tx.closed() => break None,
            () = session.close.notified() => break None,
        }
    };
    if gone.is_some() {
        return gone;
    }
    // As a terminal closing does: a hangup, which the shell passes on to its jobs, then a kill for
    // what ignores it.
    let pid = shell
        .id()
        .and_then(|pid| Pid::from_raw(pid.try_into().ok()?));
    if let Some(pid) = pid {
        let _ = kill_process_group(pid, Signal::HUP);
        let grace = Duration::from_millis(200);
        if timeout(grace, shell.wait()).await.is_err() {
            let _ = kill_process_group(pid, Signal::KILL);
            let _ = shell.wait().await;
        }
    }
    None
}

impl Session {
    async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let read = |fd: &OwnedFd| Ok(rustix::io::read(fd, &mut *buf)?);
        self.master.async_io(Interest::READABLE, read).await
    }

    /// What can be read without waiting.
    fn try_read(&self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(rustix::io::read(self.master.get_ref(), buf)?)
    }

    async fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let write = |fd: &OwnedFd| Ok(rustix::io::write(fd, bytes)?);
            let n = self.master.async_io(Interest::WRITABLE, write).await?;
            bytes = bytes.get(n..).unwrap_or_default();
        }
        Ok(())
    }
}

/// bash, or sh, in the user's home directory, as a login would start it, in a new terminal: its
/// session's, and its standard input and output. Ok is the terminal's master end, non-blocking.
///
/// The packages run the worker as a user whose login shell is nologin, and systemd puts that in
/// `SHELL`. Execing `$SHELL` then prints "This account is currently not available." and exits.
fn start_shell(size: Size) -> io::Result<(OwnedFd, Child)> {
    let master =
        rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
    rustix::pty::grantpt(&master)?;
    rustix::pty::unlockpt(&master)?;
    let name = rustix::pty::ptsname(&master, Vec::new())?;
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
    let slave = rustix::fs::open(name, flags, Mode::empty())?;
    resize_terminal(&master, size)?;
    rustix::io::ioctl_fionbio(&master, true)?;
    let login = r#"cd 2>/dev/null; exec "$(command -v bash || echo sh)""#;
    let mut shell = Command::new("sh");
    shell.args(["-c", login]);
    shell
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor");
    shell.stdin(Stdio::from(slave.try_clone()?));
    shell.stdout(Stdio::from(slave.try_clone()?));
    shell.stderr(Stdio::from(slave));
    // SAFETY: between fork and exec, only system calls.
    unsafe {
        shell.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?)
        });
    }
    Ok((master, shell.spawn()?))
}

fn resize_terminal(master: &OwnedFd, Size { cols, rows }: Size) -> io::Result<()> {
    let size = Winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    Ok(rustix::termios::tcsetwinsize(master, size)?)
}

fn session(terminals: &Terminals, id: Uuid) -> Result<Arc<Session>, Failure> {
    let session = lock(&terminals.0).get(&id).cloned();
    session.ok_or_else(|| not_found(format!("terminal {id}")))
}

async fn input(
    State(terminals): State<Shared>,
    Path(id): Path<Uuid>,
    keys: Bytes,
) -> Result<StatusCode, Failure> {
    let session = session(&terminals, id)?;
    session.write(&keys).await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resize(
    State(terminals): State<Shared>,
    Path(id): Path<Uuid>,
    Json(size): Json<Size>,
) -> Result<StatusCode, Failure> {
    let session = session(&terminals, id)?;
    resize_terminal(session.master.get_ref(), size).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn close(
    State(terminals): State<Shared>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Failure> {
    let session = lock(&terminals.0).remove(&id);
    let session = session.ok_or_else(|| not_found(format!("terminal {id}")))?;
    session.close.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[path = "../test/terminal.rs"]
mod tests;
