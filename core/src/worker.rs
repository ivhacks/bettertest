// The worker runs tasks and the sandboxes they run in. It keeps nothing between restarts: the boss
// (or dispatch) decides what runs where, and starts and stops sandboxes explicitly, so they can be
// shared by several tasks or started early to have them warm.

use crate::{
    auth,
    boss::{self, Failure, bad_request, conflict, internal, not_found, now},
    client, lock,
    pipedef::{self, line},
    terminal, text, tools, vm, workdir,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        ConnectInfo, MatchedPath, Multipart, Path, Request, State, multipart::MultipartError,
    },
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, post},
    serve::ListenerExt,
};
use bettertest_shared::{Arch, Sweep, SweepState, WorkerInfo, WorkerStats, valid_artifact_name};
use rustix::process::{
    Pid, Signal, WaitOptions, kill_process, kill_process_group, test_kill_process_group, waitpid,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    convert::Infallible,
    error::Error,
    ffi::OsString,
    fs, io,
    net::{IpAddr, SocketAddr},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path as FsPath, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::{Instant, SystemTime},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, UnixListener, UnixStream},
    process::{ChildStdin, Command},
    signal::unix::{SignalKind, signal},
    spawn,
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    time::{Duration, sleep, timeout},
};
use tokio_stream::{
    Stream, StreamExt,
    wrappers::{ReceiverStream, SplitStream, WatchStream},
};
use uuid::Uuid;

/// Listens on `port`: on every interface, or with `localhost` on loopback only, 127.0.0.1 and ::1
/// both, since a boss on this machine reaches its worker at either (127.0.0.1 or [::1]), and a
/// vm's calls through qemu arrive on 127.0.0.1.
async fn listen(port: u16, localhost: bool) -> io::Result<Vec<TcpListener>> {
    if !localhost {
        return Ok(vec![TcpListener::bind(("::", port)).await?]);
    }
    let v4 = TcpListener::bind(("127.0.0.1", port)).await?;
    // Port 0 is any free port: ::1 takes the one 127.0.0.1 got.
    let port = v4.local_addr()?.port();
    let mut listeners = vec![v4];
    // Without IPv6, ::1 cannot be bound, and nothing reaches the worker there either.
    match TcpListener::bind(("::1", port)).await {
        Ok(v6) => listeners.push(v6),
        Err(e) if e.kind() != io::ErrorKind::AddrInUse => {}
        Err(e) => return Err(e),
    }
    Ok(listeners)
}

pub const LISTEN_PORT: u16 = 7358;

/// Where a worker started on `port` is reached. Unified enrolls this same string, and `entry`
/// prints it, so the boss and the log cannot name two urls: a restart, or adding the printed url,
/// would otherwise be a second row.
pub(crate) fn listen_url(port: u16) -> String {
    format!("http://[::1]:{port}")
}

/// Where the worker keeps its key, which a boss shows on every call (see `need_key`). In the
/// workdir, so intern 2's worker has intern 1's key, and the bosses given it keep working.
pub fn key_file() -> io::Result<PathBuf> {
    Ok(workdir::dir("")?.join("worker-key"))
}

/// This worker's key, made on its first start: 32 random bytes, in hex. A worker started again, by
/// any user, has the same one.
pub fn key() -> Result<String, String> {
    let path = key_file().map_err(text)?;
    let failed = |e: io::Error| format!("could not make the worker's key {}: {e}", path.display());
    if !fs::exists(&path).map_err(failed)? {
        let new = auth::new_token()?.token;
        let partial = workdir::sibling(&path, &Uuid::new_v4().simple().to_string());
        workdir::write_with_mode(&partial, &format!("{new}\n"), 0o666).map_err(failed)?;
        let partial = workdir::RemoveOnDrop(partial);
        // Fails if a worker starting at the same time got there first: both then take its key.
        match fs::hard_link(&partial.0, &path) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(failed(e)),
            _ => {}
        }
    }
    let read = fs::read_to_string(&path);
    let key = read.map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let key = key.trim();
    if key.is_empty() {
        let why = "is empty: remove it, and start the worker again for a new key";
        return Err(format!("{} {why}", path.display()));
    }
    Ok(key.to_string())
}

/// The routes a vm calls (cloud-init's files, `ready`) and a task's reboot(), which show no key:
/// they answer only a caller on this machine (a vm's calls come through its qemu, a task is a
/// process here), and only for the id of a vm this worker started, 128 random bits.
const FROM_THIS_MACHINE: [&str; 3] = ["/vm/{id}/ready", "/vm/{id}/reboot", "/vm/{id}/{file}"];

/// Whether a call to `route` (None: no route) from `caller`, showing `shown` as its key, may go
/// through. Err says why not.
fn allowed(
    route: Option<&str>,
    caller: IpAddr,
    shown: Option<&str>,
    key: &str,
) -> Result<(), &'static str> {
    if route.is_some_and(|route| FROM_THIS_MACHINE.contains(&route)) {
        return match caller.to_canonical().is_loopback() {
            true => Ok(()),
            false => Err("only a vm or a task on this worker's machine calls this"),
        };
    }
    // Hashes are as long as each other, which a comparison in constant time needs.
    let same = |shown: &str| {
        let (shown, key) = (
            openssl::sha::sha256(shown.as_bytes()),
            openssl::sha::sha256(key.as_bytes()),
        );
        openssl::memcmp::eq(&shown, &key)
    };
    match shown {
        Some(shown) if same(shown) => Ok(()),
        Some(_) => Err(WRONG_KEY),
        None => Err(NO_KEY),
    }
}

/// What the worker answers a caller that shows no key, or another one: what to give the boss.
const NO_KEY: &str = "this worker needs its key: give the boss the one in \
                      /var/tmp/bettertest/worker-key on the worker's machine, on its Workers page";
const WRONG_KEY: &str = "that is not this worker's key: give the boss the one in \
                         /var/tmp/bettertest/worker-key on the worker's machine, on its Workers page";

/// Lets a call through only if `allowed`, else answers 401 and does nothing.
async fn need_key(
    State(key): State<Arc<str>>,
    ConnectInfo(caller): ConnectInfo<SocketAddr>,
    route: Option<MatchedPath>,
    request: Request,
    next: Next,
) -> Response {
    let header = request.headers().get(AUTHORIZATION);
    let shown = header.and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
    let route = route.as_ref().map(MatchedPath::as_str);
    match allowed(route, caller.ip(), shown, &key) {
        Ok(()) => next.run(request).await,
        Err(why) => (StatusCode::UNAUTHORIZED, why).into_response(),
    }
}

// Every container we start carries this label, so ones a crashed worker left behind can be found.
const CONTAINER_LABEL: &str = "bettertest.worker";

/// What `start-container` and `start-vm` take. The pipedef names the image's source, and the worker
/// fetches it.
#[derive(Serialize, Deserialize)]
pub struct StartSandbox {
    // A docker image name or the URL of a `docker save` tarball; for a vm, the URL of a qcow2 disk
    // image, the image's own. With `from_boss`, the path of a `docker save` tarball on the boss
    // that called: an artifact of its run.
    pub image: String,
    // A vm's architecture. None means this worker's own.
    pub arch: Option<Arch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_boss: Option<FromBoss>,
}

/// How a worker fetches an image from the boss that called it, at the address it called from: the
/// boss's name may be one DNS does not know (a LAN worker, a tailnet boss).
#[derive(Serialize, Deserialize)]
pub struct FromBoss {
    // The sha256 of the tarball, which names the image it loads as: a tarball rebuilt with other
    // contents is another image, and one loaded already is not fetched again.
    pub sha256: String,
    // Where the boss listens, at the IP it called from.
    pub port: u16,
    // When the boss speaks HTTPS: the name its certificate is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    // What to show a locked-down boss: a token of the task's, good while the container starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Started {
    pub id: String,
}

/// The fields of a `start-task` form, but for the pipedef, stage and task.
#[derive(Default)]
struct StartTask {
    // "container:<id>" or "vm:<id>". Absent for a task without a sandbox.
    target: Option<String>,
    // The pipeline and run the task belongs to. Absent when dispatch runs it outside any run.
    pipeline: Option<String>,
    run: Option<Uuid>,
    // Whether the run tests a commit, as a run of a pipeline in a git repo does. The task then runs
    // in a checkout of it, which the boss names by the run.
    commit: bool,
    // When the boss speaks HTTPS: the name its certificate is for.
    boss_name: Option<String>,
    // What to show the boss when fetching the commit and artifacts, so a locked-down boss lets the
    // task read what its run needs.
    boss_token: Option<String>,
    // The port the boss listens on, so this worker can call it at the IP of the start-task
    // connection. Absent for dispatch (no boss) and then unused.
    boss_port: Option<u16>,
    // The secrets the task declared, name to value. Absent when it declared none.
    secrets: Option<BTreeMap<String, String>>,
}

/// A task's files on this worker: `src/` is where it runs, holding the commit its run tests,
/// `inputs/` holds the artifacts it fetched from the boss, and `outputs/` is where artifact() puts
/// what it publishes. The caller fetches those before it hangs up. Removed when dropped, so a
/// worker keeps nothing once the task is over.
struct TaskFiles {
    id: Uuid,
    dir: PathBuf,
}

/// The tasks whose files are under tasks/ now, of every worker in this process, so a sweep leaves
/// them be.
static TASKS: Mutex<BTreeSet<Uuid>> = Mutex::new(BTreeSet::new());

impl TaskFiles {
    fn create() -> io::Result<Self> {
        let id = Uuid::new_v4();
        let dir = workdir::dir("tasks")?.join(id.to_string());
        // Before the directory is there, so a sweep that finds it knows it is in use. Dropping
        // takes it out, whether or not the directory was made.
        lock(&TASKS).insert(id);
        let files = Self { id, dir };
        for sub in ["", "inputs", "outputs", "src"] {
            workdir::shared_dir(&files.dir.join(sub))?;
        }
        Ok(files)
    }

    /// The names of the files the task published, sorted.
    fn published(&self) -> io::Result<Vec<String>> {
        let mut names = vec![];
        for entry in fs::read_dir(self.dir.join("outputs"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            // artifact() only ever writes files and directories with valid names. Anything else is
            // not ours to hand out.
            let kind = entry.file_type()?;
            if (kind.is_file() || kind.is_dir()) && valid_artifact_name(&name) {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }
}

impl Drop for TaskFiles {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        lock(&TASKS).remove(&self.id);
    }
}

type Fork = Arc<AsyncMutex<Option<(String, ChildStdin, Pid)>>>;

/// What the worker's handlers share: its VMs, and a permit for each task it may run at once.
#[derive(Clone)]
struct Shared {
    vms: Arc<vm::Vms>,
    slots: Arc<Semaphore>,
    /// How many slots there are (`worker --tasks`).
    capacity: u32,
    /// The machine's memory and disk as last measured, and the worker's sweeps, which /events
    /// tells each boss.
    stats: Arc<watch::Sender<WorkerStats>>,
    /// The program a sweep prunes with: docker, or a stand-in in tests, which must never prune the
    /// machine's own.
    docker: String,
    /// The binary an update replaces: this one, or a stand-in in tests, which must never replace
    /// the real one.
    exe: PathBuf,
    /// Stand-in package-update command for tests; None determines the distro from /etc/os-release.
    package_update: Option<String>,
    /// How an update reboots the machine, a command for sh: REBOOT, or a stand-in in tests, which
    /// must never reboot it.
    reboot: String,
    /// True from when an update starts until it fails, or for good once it has gone through: the
    /// worker then starts no task.
    updating: Arc<AtomicBool>,
    /// The holds on this worker of the runs in progress that use it (see `hold`).
    holds: Arc<watch::Sender<Holds>>,
    /// Per pipeline, the pipedef of its last task, and the stdin and pid of the python that forks
    /// its tasks (see glue.py).
    forks: Arc<Mutex<HashMap<Option<String>, Fork>>>,
    /// True once the worker is stopping and its tasks have to end.
    quit: watch::Receiver<bool>,
}

/// `labels` are what tasks can pick this worker by, besides its architecture's. `capacity` is how
/// many tasks it runs at once. `port` is where it listens (`--worker-port`, 7358 unless told
/// otherwise).
/// `localhost`: listen on loopback only (127.0.0.1 and ::1), for the worker `unified` runs in its
/// own process and for a `worker --localhost` beside its boss. Otherwise on every interface, as a
/// dedicated worker that bosses on other machines use.
pub async fn entry(
    mut labels: Vec<String>,
    capacity: u32,
    port: u16,
    localhost: bool,
) -> Result<(), Box<dyn Error>> {
    // Labels go into pipedefs as enum values and onto the workers page: keep them plain names.
    if let Some(bad) = labels.iter().find(|l| !valid_artifact_name(l)) {
        return Err(format!("label {bad:?}: labels are letters, digits, '.', '-' and '_'").into());
    }
    let native = vm::NATIVE.label().to_string();
    labels.retain(|l| *l != native);
    labels.insert(0, native);
    // Before anything is removed as left over: a worker started again by mistake, while this one
    // still runs, fails here rather than take this one's containers, vms and tasks with it.
    let listeners = listen(port, localhost).await?;
    let key = key()?;
    // Anything left over is from a worker process that died. Nothing will ever stop it otherwise.
    // Failing to clean up is worth a warning, not worth refusing to start.
    if let Err(e) = remove_leftover_containers().await {
        eprintln!("could not remove leftover containers: {e}");
    }
    if let Err(e) = vm::remove_leftovers().await {
        eprintln!("could not remove leftover vms: {e}");
    }
    for name in ["tasks", "containers"] {
        if let Err(e) = workdir::dir(name).and_then(fs::remove_dir_all) {
            eprintln!("could not remove leftover {name}: {e}");
        }
    }
    // Only this user's: another's worker may be running, and its are not ours to read or remove.
    for leftover in fs::read_dir(SECRETS_DIR).into_iter().flatten().flatten() {
        let path = leftover.path();
        let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
    }
    // Now rather than when the first vm starts. Without them, vms fail and say why.
    if let Err(e) = tools::path("") {
        eprintln!("{e}");
    }

    let mut terminate = signal(SignalKind::terminate())?;
    let (stopping, _) = watch::channel(false);
    let (quit, quitting) = watch::channel(false);
    let shared = Shared {
        vms: Arc::new(vm::Vms::new(port)),
        slots: Arc::new(Semaphore::new(capacity as usize)),
        capacity,
        stats: Arc::default(),
        docker: "docker".into(),
        exe: std::env::current_exe()?,
        package_update: None,
        reboot: REBOOT.into(),
        updating: Arc::default(),
        holds: Arc::new(watch::channel(Holds::new()).0),
        forks: Arc::default(),
        quit: quitting,
    };
    spawn(keep_measuring(shared.clone()));
    let router = router(shared.clone(), labels, stopping.clone(), &key);

    println!("worker listening on {}", listen_url(port));
    println!(
        "this worker's key, for the bosses that use it: {}",
        key_file()?.display()
    );
    // start-task learns the boss's address from the connection it arrives on.
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    // One router on each address it listens on.
    let mut listeners = listeners.into_iter();
    let listener = listeners.next().expect("listen binds at least one");
    for other in listeners {
        let service = service.clone();
        spawn(async move {
            let _ = axum::serve(other.tap_io(crate::no_delay), service).await;
        });
    }
    tokio::select! {
        served = axum::serve(listener.tap_io(crate::no_delay), service) => served?,
        _ = terminate.recv() => {}
    }
    // A restart (SIGTERM, as systemctl and docker send) ends the tasks it cuts short, but they did
    // not fail: they run again once the worker is back. Each boss hears that on /events and hangs
    // up once it has taken note. Only then do the tasks end, so no boss takes that for a failure.
    stopping.send_replace(true);
    let _ = timeout(GOODBYE, stopping.closed()).await;
    quit.send_replace(true);
    let _ = timeout(GOODBYE, shared.slots.acquire_many(capacity)).await;
    // Nothing else the worker started may outlive it either (the pythons that fork its tasks, its
    // vms' qemu): systemd would find it left over.
    for pid in children() {
        reap(pid).await;
    }
    Ok(())
}

/// How long a stopping worker waits for its bosses to hang up, then for its tasks to end. Docker
/// kills what is still running 10 s after asking it to stop.
const GOODBYE: Duration = Duration::from_secs(3);

/// Every route but those FROM_THIS_MACHINE answers only a caller that shows `key`.
fn router(shared: Shared, labels: Vec<String>, stopping: watch::Sender<bool>, key: &str) -> Router {
    let (capacity, stats) = (shared.capacity, shared.stats.clone());
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route(
            "/events",
            get(move || {
                events(
                    labels.clone(),
                    capacity,
                    stats.subscribe(),
                    stopping.subscribe(),
                )
            }),
        )
        .route("/sweep", post(sweep))
        .route("/update", post(update))
        .route("/hold", get(hold))
        .route("/start-container", post(start_container))
        .route("/container/{id}", delete(delete_container))
        .route("/start-vm", post(start_vm))
        .route("/vm/{id}", delete(delete_vm))
        .route("/vm/{id}/reboot", post(reboot_vm))
        .route("/vm/{id}/ready", post(vm_ready))
        .route("/vm/{id}/{file}", get(vm_cloud_init))
        .route("/start-task", post(start_task))
        .route("/output/{id}/{name}", get(get_output))
        .nest_service("/terminal", terminal::router(Arc::default()))
        // Last, so it covers every route above, and calls that match none.
        .layer(middleware::from_fn_with_state(Arc::from(key), need_key))
        .with_state(shared)
}

/// For the boss: what this worker is, then its `stats` as they change (every minute, and around a
/// sweep), and keep-alives, for as long as it is up. The boss counts the worker as connected while
/// this stream lasts. A worker that is stopping says `stopping`, and waits for the boss to hang up.
async fn events(
    labels: Vec<String>,
    capacity: u32,
    stats: watch::Receiver<WorkerStats>,
    stopping: watch::Receiver<bool>,
) -> impl IntoResponse {
    let info = WorkerInfo {
        // Only for people to read, so a machine without one is fine.
        hostname: fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|name| name.trim().to_string())
            .unwrap_or_default(),
        arch: vm::NATIVE,
        version: env!("CARGO_PKG_VERSION").to_string(),
        labels,
        capacity,
    };
    let hello = Event::default().event("worker").json_data(info);
    // Holding the receiver until the boss hangs up, which is what the stopping worker waits for.
    let stopping = WatchStream::from_changes(stopping)
        .filter(|stopping| *stopping)
        .map(|_| Event::default().event("stopping"));
    let stats = WatchStream::new(stats).map(|stats| {
        Event::default()
            .event("stats")
            .json_data(stats)
            .unwrap_or_default()
    });
    let stream = tokio_stream::once(hello.unwrap_or_default()).chain(stats.merge(stopping));
    Sse::new(stream.map(Ok::<_, Infallible>))
        .keep_alive(KeepAlive::new().interval(client::KEEP_ALIVE))
}

async fn start_container(
    ConnectInfo(caller): ConnectInfo<SocketAddr>,
    Json(req): Json<StartSandbox>,
) -> Result<Json<Started>, Failure> {
    let image = match &req.from_boss {
        Some(from) => artifact_image(&req.image, from, caller).await?,
        None if req.image.starts_with("http://") || req.image.starts_with("https://") => {
            let name = format!("bettertest-artifact:{}", cache_key(&req.image));
            let request = client::http().map_err(internal)?.get(&req.image);
            load_image(&name, &req.image, request)
                .await
                .map_err(internal)?;
            name
        }
        None => req.image,
    };
    let id = Uuid::new_v4().to_string();
    // In a task of its own, so a caller that hangs up (a boss restarting) does not stop it midway.
    // One started for a caller gone is removed, as is one that could not start (docker run leaves
    // that behind, created): nothing else but the worker's next start would remove either.
    let (started, outcome) = oneshot::channel();
    let starting = id.clone();
    spawn(async move {
        let up = run_container(&starting, &image).await;
        if up.is_err() {
            let _ = remove_container(&starting).await;
        }
        if let Err(Ok(())) = started.send(up) {
            let _ = remove_container(&starting).await;
        }
    });
    outcome.await.map_err(internal)?.map_err(internal)?;
    Ok(Json(Started { id }))
}

/// Starts container `id` of `image`, serving its commands.
async fn run_container(id: &str, image: &str) -> Result<(), String> {
    let channel = channel(id).map_err(text)?;
    workdir::shared_dir(&channel).map_err(text)?;
    let mount = format!("{}:/.bettertest:z", channel.display());
    // Every container sees the worker's caches; cache() in python links a task's own in.
    let caches = workdir::dir("caches").map_err(text)?;
    let caches = format!("{}:/.bettertest-caches:z", caches.display());
    // Where a task that declares secrets finds them (see SecretsFile), read-only.
    let secrets = container_secrets(id).map_err(text)?;
    let secrets = format!("{}:/run/secrets:ro,z", secrets.display());
    let mut mkfifo = Command::new("mkfifo");
    output(
        mkfifo.args(["-m", "666"]).arg(channel.join("commands")),
        None,
    )
    .await?;
    let mut run = Command::new("docker");
    run.args(["run", "--detach", "--init", "--label", CONTAINER_LABEL])
        .args(["--name", id, "--volume", &mount, "--volume", &caches])
        .args(["--volume", &secrets])
        .args(["--entrypoint", "/bin/sh", image, "-c", SERVE_COMMANDS]);
    output(&mut run, None).await?;
    // docker run returns before the loop opens `commands`, which run() needs open.
    docker(&["exec", id, "sh", "-c", ": >/.bettertest/commands"]).await?;
    Ok(())
}

/// The container's main process, from start to delete: it runs each command run() names in
/// `commands` in the background, so a parallel stage's tasks run at once, with no docker exec each
/// (60 ms). The outer subshell exits at once, so tini reaps the command. Open for writing too, the
/// FIFO never reads as ended: reopening it would lose a name written in between. A second tini gives
/// the command a process group, killed once its task dies (see run()). The shell holds `exit` open
/// from the start, and the command does not, so a shell killed before it said the exit code (a
/// command's `kill 0`) ends it, rather than leave run() waiting for it.
const SERVE_COMMANDS: &str = r#"while read -r name; do
    ( /sbin/docker-init -s -- sh -c 'exec 3> $0/exit
        (. $0/command) < $0/alive > $0/out 2> $0/err 3>&-
        echo $? >&3' /.bettertest/$name & )
done 0<> /.bettertest/commands"#;

/// The directory on the worker a container shares with the tasks that run commands in it.
fn channel(id: &str) -> io::Result<PathBuf> {
    Ok(workdir::dir("containers")?.join(id))
}

async fn delete_container(Path(id): Path<Uuid>) -> Result<(), Failure> {
    remove_container(&id.to_string()).await.map_err(internal)
}

/// Removes container `id`, the anonymous volumes its image declares, and what the worker keeps for
/// it, whether or not docker could.
async fn remove_container(id: &str) -> Result<(), String> {
    let removed = docker(&["rm", "--force", "--volumes", id]).await;
    let _ = fs::remove_dir_all(PathBuf::from(SECRETS_DIR).join(id));
    let channel = channel(id).and_then(fs::remove_dir_all).map_err(text);
    removed.map(drop).and(channel)
}

/// Where the worker keeps the secrets of the tasks running now: tmpfs, so a value never reaches a
/// disk, and none outlives a reboot. Others may add to it (intern 2's worker), but not list it.
const SECRETS_DIR: &str = if cfg!(test) {
    "/dev/shm/bettertest-test-secrets"
} else {
    "/dev/shm/bettertest-secrets"
};

/// Where task `task`'s commands find its secrets, in its container or vm: a file of its own, since
/// a parallel stage's tasks share the sandbox at once.
fn sandbox_secrets(task: Uuid) -> String {
    format!("/run/secrets/{task}.yaml")
}

/// SECRETS_DIR, made if it is not there yet.
fn secrets_dir() -> io::Result<PathBuf> {
    let root = PathBuf::from(SECRETS_DIR);
    if fs::DirBuilder::new().mode(0o700).create(&root).is_ok() {
        fs::set_permissions(&root, fs::Permissions::from_mode(0o1733))?;
    }
    Ok(root)
}

/// The directory container `id` sees at /run/secrets, made now. Others may pass through it, which
/// the container's user may be, but not list it.
fn container_secrets(id: &str) -> io::Result<PathBuf> {
    let dir = secrets_dir()?.join(id);
    fs::DirBuilder::new().mode(0o711).create(&dir)?;
    // umask may have taken some of that away.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o711))?;
    Ok(dir)
}

/// The secrets a task declared, as a YAML mapping: `"NAME": "value"` a line. Every key and value is
/// double-quoted and anything but plain printable text escaped, so any string reads back as it
/// was, and each line is JSON too, for a sandbox without a YAML parser.
fn secrets_yaml(secrets: &BTreeMap<String, String>) -> String {
    let quoted = |text: &str| {
        let mut quoted = String::from('"');
        for c in text.chars() {
            match c {
                '"' => quoted.push_str("\\\""),
                '\\' => quoted.push_str("\\\\"),
                // YAML's printable characters, but for its line and paragraph separators and the
                // byte order mark, which a parser may take for more than text.
                ' '..='~'
                | '\u{a0}'..='\u{2027}'
                | '\u{202a}'..='\u{d7ff}'
                | '\u{e000}'..='\u{fefe}'
                | '\u{ff00}'..='\u{fffd}'
                | '\u{10000}'.. => quoted.push(c),
                _ => quoted.push_str(&format!("\\u{:04x}", u32::from(c))),
            }
        }
        quoted.push('"');
        quoted
    };
    let lines = secrets
        .iter()
        .map(|(name, value)| format!("{}: {}\n", quoted(name), quoted(value)));
    lines.collect()
}

/// A task's secrets file, where its commands find it, which goes once the task is over. Removed
/// before the task's end is told, so the next task in the same sandbox does not lose its own; or,
/// when the task ends some other way (its caller hung up), once this is dropped.
struct SecretsFile(Option<SecretsPlace>);

enum SecretsPlace {
    // On this worker: a task's own, or in the directory a container sees.
    Worker(PathBuf),
    // In a vm, which the worker reaches over ssh: the vm's id, and the file's path in it.
    Vm(Arc<vm::Vms>, String, String),
}

impl SecretsPlace {
    async fn remove(self) {
        match self {
            SecretsPlace::Worker(path) => {
                let _ = fs::remove_file(path);
            }
            SecretsPlace::Vm(vms, id, path) => {
                let removed = vms.as_root(&id, &format!("rm -f {path}"), "").await;
                if let Err(e) = removed {
                    eprintln!("could not remove the secrets of a task in vm {id}: {e}");
                }
            }
        }
    }
}

impl SecretsFile {
    /// Writes `secrets` where a task in `sandbox` (`("vm", id)`, say) reads them. Ok is the file's
    /// path as the task's commands see it, and the file, which removes it.
    async fn write(
        vms: &Arc<vm::Vms>,
        sandbox: Option<(&str, &str)>,
        task: Uuid,
        secrets: &BTreeMap<String, String>,
    ) -> Result<(String, SecretsFile), String> {
        let yaml = secrets_yaml(secrets);
        let (path, place) = match sandbox {
            Some(("vm", id)) => {
                // Root's, and read-only for everyone else, in /run, which does not outlive the
                // vm's next boot.
                let path = sandbox_secrets(task);
                let script =
                    format!("mkdir -p /run/secrets && rm -f {path} && umask 0222 && cat > {path}");
                vms.as_root(id, &script, &yaml).await?;
                let place = SecretsPlace::Vm(vms.clone(), id.to_string(), path.clone());
                (path, place)
            }
            // Read by the container's user, whoever that is: no one else can list its directory.
            Some(("container", id)) => {
                let file = secrets_dir()
                    .map_err(text)?
                    .join(id)
                    .join(format!("{task}.yaml"));
                workdir::write_with_mode(&file, &yaml, 0o444).map_err(text)?;
                (sandbox_secrets(task), SecretsPlace::Worker(file))
            }
            _ => {
                let file = secrets_dir().map_err(text)?.join(format!("{task}.yaml"));
                workdir::write_with_mode(&file, &yaml, 0o400).map_err(text)?;
                (file.display().to_string(), SecretsPlace::Worker(file))
            }
        };
        Ok((path, SecretsFile(Some(place))))
    }

    async fn remove(mut self) {
        if let Some(place) = self.0.take() {
            place.remove().await;
        }
    }
}

impl Drop for SecretsFile {
    fn drop(&mut self) {
        let Some(place) = self.0.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(place.remove());
        }
    }
}

async fn remove_leftover_containers() -> Result<(), String> {
    let label = format!("label={CONTAINER_LABEL}");
    let ids = docker(&["ps", "--all", "--quiet", "--filter", &label]).await?;
    if !ids.is_empty() {
        println!("removing {} leftover containers", ids.lines().count());
        // Not waited for, so the worker serves meanwhile: docker cannot kill a process the kernel
        // holds in uninterruptible sleep (state D), and tries for 12 s before it says so.
        let mut rm = Command::new("docker");
        rm.args(["rm", "--force", "--volumes"])
            .args(ids.split_whitespace());
        rm.stdout(Stdio::null()).spawn().map_err(text)?;
    }
    Ok(())
}

async fn docker(args: &[&str]) -> Result<String, String> {
    output(Command::new("docker").args(args), None).await
}

/// Runs a command to completion, streaming the body of `response`, if any, into its stdin. Ok is
/// its stdout; Err explains what went wrong.
pub async fn output(
    command: &mut Command,
    response: Option<reqwest::Response>,
) -> Result<String, String> {
    let program = command.as_std().get_program().display().to_string();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => format!("{program} is not installed on this worker"),
            _ => format!("could not run {program}: {e}"),
        })?;
    let stdin = child.stdin.take();
    let feed = async {
        if let (Some(mut response), Some(mut stdin)) = (response, stdin) {
            let url = response.url().clone();
            let lost = |e: reqwest::Error| format!("lost connection to {url}: {}", client::why(&e));
            while let Some(chunk) = response.chunk().await.map_err(lost)? {
                (stdin.write_all(&chunk).await)
                    .map_err(|e| format!("{program} stopped reading: {e}"))?;
            }
        }
        Ok(())
    };
    // Its output read while it is fed: a command that says more than a pipe holds before it has
    // read all it is given (tar warning of each file whose time is in the future) would otherwise
    // wait for us to read, and we for it to. Not killed when dropped: that closes stdin, which ends
    // tar and docker load anyway.
    let waited = async { child.wait_with_output().await.map_err(text) };
    let ((), output) = tokio::try_join!(feed, waited)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{program} failed: {stderr}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// How long a download no task has used stays in downloads/.
const DOWNLOAD_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Removes what downloads/ holds that no task has used for DOWNLOAD_MAX_AGE: artifacts depends()
/// and get_artifact() fetched (see pylib), and the locks left over. A lock a task holds stays.
fn prune_downloads(dir: &FsPath) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|used| used.elapsed().is_ok_and(|age| age > DOWNLOAD_MAX_AGE));
        if !old {
            continue;
        }
        if path.extension().is_some_and(|ext| ext == "lock") {
            let Ok(lock) = fs::File::open(&path) else {
                continue;
            };
            if rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                .is_ok()
            {
                let _ = fs::remove_file(&path);
            }
        } else if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

/// FNV-1a. A stable name for a cached download, derived from its URL. The pipedef names the source;
/// this cache is the worker's, and a later change at the same URL is not fetched again.
pub fn cache_key(url: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in url.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// The image of the `docker save` tarball at `path` on the boss that called from `caller`, loaded
/// unless one of the same contents is here already.
async fn artifact_image(
    path: &str,
    from: &FromBoss,
    caller: SocketAddr,
) -> Result<String, Failure> {
    let sha = &from.sha256;
    if sha.len() != 64 || !sha.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        return Err(bad_request(format!("bad sha256 {sha:?}")));
    }
    if !path.starts_with("/api/run/") {
        return Err(bad_request(format!("bad path {path:?}")));
    }
    let address = SocketAddr::new(caller.ip().to_canonical(), from.port);
    let (url, request) = boss_get(from.name.as_deref(), address, path, from.token.as_deref())?;
    let name = format!("bettertest-artifact:{sha}");
    load_image(&name, &url, request).await.map_err(internal)?;
    Ok(name)
}

/// Loads the `docker save` tarball that `request` fetches from `url` as image `name`, unless an
/// image of that name is here already.
async fn load_image(name: &str, url: &str, request: reqwest::RequestBuilder) -> Result<(), String> {
    if docker(&["image", "inspect", name]).await.is_ok() {
        return Ok(());
    }
    // One load per image at a time: containers starting together on this worker's slots wait
    // here, and then find it loaded.
    let dir = workdir::dir("downloads").map_err(text)?;
    let lock_path = dir.join(format!(".image-{}.lock", cache_key(name)));
    let _lock = tokio::task::spawn_blocking(move || -> io::Result<fs::File> {
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o666)
            .open(lock_path)?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)?;
        Ok(lock)
    })
    .await
    .map_err(text)?
    .map_err(text)?;
    if docker(&["image", "inspect", name]).await.is_ok() {
        return Ok(());
    }
    let response = client::check(url, request.send().await).await?;
    let stdout = output(Command::new("docker").arg("load"), Some(response)).await?;
    // docker load prints "Loaded image: <name>", or "Loaded image ID: <id>" for untagged images.
    let Some(loaded) = stdout.lines().find_map(|line| {
        line.strip_prefix("Loaded image: ")
            .or_else(|| line.strip_prefix("Loaded image ID: "))
    }) else {
        return Err(format!("unexpected docker load output: {stdout}"));
    };
    docker(&["tag", loaded.trim(), name]).await.map(drop)
}

async fn start_vm(
    State(Shared { vms, .. }): State<Shared>,
    Json(req): Json<StartSandbox>,
) -> Result<Json<Started>, Failure> {
    let id = vms.start(&req.image, req.arch).await.map_err(internal)?;
    Ok(Json(Started { id }))
}

async fn reboot_vm(
    State(Shared { vms, .. }): State<Shared>,
    Path(id): Path<String>,
) -> Result<(), Failure> {
    vms.reboot(&id).await.map_err(|e| {
        // The task log is the response body. Say it here too: a journal that only has the
        // request line hides a boot that never called back.
        eprintln!("reboot {id} failed: {e}");
        internal(e)
    })
}

async fn delete_vm(
    State(Shared { vms, .. }): State<Shared>,
    Path(id): Path<String>,
) -> Result<(), Failure> {
    vms.delete(&id)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, e))
}

// The two endpoints below are for the vm itself, not for the boss. It reaches the worker at
// 10.0.2.2, qemu's address for the host.

async fn vm_cloud_init(
    State(Shared { vms, .. }): State<Shared>,
    Path((id, file)): Path<(String, String)>,
) -> Result<String, StatusCode> {
    vms.cloud_init(&id, &file).ok_or(StatusCode::NOT_FOUND)
}

async fn vm_ready(
    State(Shared { vms, .. }): State<Shared>,
    Path(id): Path<String>,
) -> Result<(), StatusCode> {
    vms.ready(&id).then_some(()).ok_or(StatusCode::NOT_FOUND)
}

/// Streams the task body's output as SSE: `stdout` and `stderr` lines, then an `artifact` event
/// for each file it published (`<id>/<name>`, for `GET /output/<id>/<name>`), then `exit`. The
/// files stay until the caller hangs up, so it fetches them as the events arrive.
async fn start_task(
    State(shared): State<Shared>,
    ConnectInfo(caller): ConnectInfo<SocketAddr>,
    mut form: Multipart,
) -> Result<impl IntoResponse, Failure> {
    if shared.updating.load(Ordering::SeqCst) {
        return Err(conflict(
            "this worker is updating: it starts tasks again once it has rebooted",
        ));
    }
    // Held while the task process is running. Released when that process has exited, before the
    // exit event: the boss starts the next task as soon as it sees that event, and the connection
    // stays open until the boss has read it. Holding the permit until hangup makes the next
    // start-task a 409 on a worker that takes one task at a time.
    let Ok(slot) = shared.slots.clone().try_acquire_owned() else {
        if shared.stats.borrow().sweep == SweepState::Sweeping {
            return Err(conflict(
                "this worker is sweeping: it starts tasks again once it is done",
            ));
        }
        return Err(conflict(
            "this worker is busy: it runs as many tasks at once as it was started to (worker --tasks)",
        ));
    };
    let bad = |e: MultipartError| bad_request(e.body_text());
    let (mut pipedef, mut stage, mut task) = (None, None, None);
    let mut req = StartTask::default();
    while let Some(field) = form.next_field().await.map_err(bad)? {
        let name = field.name().unwrap_or_default().to_string();
        let text = field.text().await.map_err(bad)?;
        match name.as_str() {
            "pipedef" => pipedef = Some(text),
            "stage" => stage = Some(text),
            "task" => task = Some(text),
            "target" => req.target = Some(text),
            "pipeline" => req.pipeline = Some(text),
            "run" => match Uuid::parse_str(&text) {
                Ok(run) => req.run = Some(run),
                Err(_) => return Err(bad_request(format!("bad run {text:?}"))),
            },
            "commit" => req.commit = true,
            "boss_token" => req.boss_token = Some(text),
            "boss_name" => req.boss_name = Some(text),
            "secrets" => match serde_json::from_str(&text) {
                Ok(secrets) => req.secrets = Some(secrets),
                Err(e) => return Err(bad_request(format!("bad secrets: {e}"))),
            },
            "boss_port" => match text.parse::<u16>() {
                Ok(port) if port != 0 => req.boss_port = Some(port),
                _ => return Err(bad_request(format!("bad boss_port {text:?}"))),
            },
            _ => return Err(bad_request(format!("unknown field {name:?}"))),
        }
    }
    let missing = |field: &str| bad_request(format!("{field} is missing"));
    let pipedef = pipedef.ok_or_else(|| missing("pipedef"))?;
    let stage = stage.ok_or_else(|| missing("stage"))?;
    let task = task.ok_or_else(|| missing("task"))?;
    let files = TaskFiles::create().map_err(internal)?;

    // Where run() in python sends commands: the task's sandbox, as `start-task` names it
    // (`container:<id>`, `vm:<id>`), or none.
    let sandbox = req.target.as_deref().map(|t| t.split_once(':'));
    let target = match sandbox {
        None => serde_json::Value::Null,
        Some(Some(("container", id))) => {
            let commands = channel(id).map_err(internal)?.join("commands");
            // As for a vm: not one this worker started (or one deleted since), rather than a task
            // whose every run() fails. An id is a uuid, so none reaches outside containers/.
            if Uuid::parse_str(id).is_err() || !commands.exists() {
                return Err(not_found(format!("container {id}")));
            }
            let caches = workdir::dir("caches").map_err(internal)?;
            serde_json::json!({
                "kind": "container", "id": id, "commands": commands, "caches": caches,
            })
        }
        Some(Some(("vm", id))) => {
            let options = (shared.vms.ssh(id)).ok_or_else(|| not_found(format!("vm {id}")))?;
            let reboot = format!("http://127.0.0.1:{}/vm/{id}/reboot", shared.vms.port);
            let tool = |name| tools::path(name).map_err(internal);
            serde_json::json!({
                "kind": "vm", "reboot": reboot, "options": options,
                "ssh": tool("ssh")?, "scp": tool("scp")?,
            })
        }
        Some(_) => return Err(bad_request("bad target")),
    };
    let address = SocketAddr::new(
        caller.ip().to_canonical(),
        req.boss_port.unwrap_or(boss::LISTEN_PORT),
    );
    let name = req.boss_name.as_deref();
    // A task of no run has no boss to fetch from: dispatch is not one.
    let boss = req.run.map(|_| boss_base(name, address)).transpose()?;
    if let (true, Some(run)) = (req.commit, req.run) {
        let source = format!("/api/run/{run}/source.tar");
        let (url, request) = boss_get(name, address, &source, req.boss_token.as_deref())?;
        let response = client::check(&url, request.send().await)
            .await
            .map_err(internal)?;
        let mut tar = Command::new("tar");
        tar.args(["-x", "-C"]).arg(files.dir.join("src"));
        output(&mut tar, Some(response))
            .await
            .map_err(|e| internal(format!("could not unpack {url}: {e}")))?;
    }

    let (secrets_path, secrets) = match &req.secrets {
        Some(secrets) => {
            let written = SecretsFile::write(&shared.vms, sandbox.flatten(), files.id, secrets);
            let (path, file) = (written.await)
                .map_err(|e| internal(format!("could not write the task's secrets: {e}")))?;
            (Some(path), Some(file))
        }
        None => (None, None),
    };

    let listener = UnixListener::bind(files.dir.join("s")).map_err(internal)?;
    let payload = line(serde_json::json!({
        "secrets": secrets_path,
        "target": target,
        "files": {
            "dir": files.dir,
            "boss": boss,
            "boss_token": req.boss_token,
            // Where the boss is, when its url names a host DNS may not know (HTTPS).
            "boss_address": name.map(|_| address.to_string()),
            "run": req.run,
            // Where depends() and get_artifact() keep what they fetched, for the next task.
            "downloads": workdir::dir("downloads").map_err(internal)?,
        },
        "task": [stage, task],
    }));
    // The python of the pipeline's last task forks this one, if it ran this pipedef. Another's
    // stdin closes, and it forks what it was given, then exits. A pipedef whose top level hangs
    // reads no requests, and once they fill its stdin, writing another waits: for its pipeline only.
    let fork = (lock(&shared.forks).entry(req.pipeline.clone()).or_default()).clone();
    let mut pid = None;
    let start = async {
        let mut fork = fork.lock().await;
        let mut python = fork.take().filter(|(source, ..)| *source == pipedef);
        if let Some((_, stdin, old)) = &mut python {
            pid = Some(*old);
            if stdin.write_all(&payload).await.is_err() {
                python = None; // It died (OOM, a pkill).
            }
        }
        if python.is_none() {
            let mut child = pipedef::glue("start").map_err(internal)?;
            let mut stdin = (child.stdin.take()).ok_or_else(|| internal("python3 has no stdin"))?;
            pid = child.id().and_then(|id| Pid::from_raw(id as i32));
            // Rather than killed when dropped.
            spawn(async move { child.wait().await });
            let payload = [line(pipedef::LIBRARY), line(pipedef.as_str()), payload].concat();
            (stdin.write_all(&payload).await).map_err(internal)?;
            python = pid.map(|pid| (pipedef, stdin, pid));
        }
        *fork = python;
        drop(fork);
        let accept = async || Ok(listener.accept().await.map_err(internal)?.0);
        Ok([accept().await?, accept().await?, accept().await?])
    };
    // A pipedef whose top level never ends gets as long as parsing would, then its python goes.
    let Ok(channels) = timeout(pipedef::PYTHON_TIME, start).await else {
        lock(&shared.forks).remove(&req.pipeline);
        if let Some(pid) = pid {
            gone(pid).await;
        }
        return Err(internal("python3 did not start the task"));
    };
    let [code, stdout, stderr] = channels?;
    // The task's process group: the task, which connected its stdout, and all it started.
    let cred = stdout.peer_cred().ok();
    let pgid = cred.and_then(|cred| Pid::from_raw(cred.pid()?));
    let kill = async move || {
        if let Some(pgid) = pgid {
            group_gone(pgid).await;
        }
    };
    let mut code = BufReader::new(code).lines();

    let (tx, rx) = mpsc::channel(64);
    let mut quit = shared.quit;
    spawn(async move {
        let finished = async {
            tokio::try_join!(pump(stdout, stderr, &tx), async {
                let code = code.next_line().await.ok().flatten();
                // Python kills the group before it passes on the exit code: what the task left
                // running would hold its pipes open. With none, the python that forked it died.
                if code.is_none() {
                    kill().await;
                }
                Ok(code)
            })
        };
        let status = tokio::select! {
            _ = tx.closed() => Err(()), // The caller hung up.
            Ok(_) = quit.wait_for(|quit| *quit) => Err(()), // The worker is stopping.
            status = finished => status, // Err: the caller hung up mid-line.
        };
        let Ok((_, code)) = status else {
            // The slot is free once the task is gone: a stopping worker waits for that.
            return kill().await;
        };
        // The task is no longer running. Free the slot before the caller hears that, so it can
        // start another task while it is still reading this stream.
        drop(slot);
        if let Some(secrets) = secrets {
            secrets.remove().await;
        }
        // No exit code means the python that forked it died, the only one that learns how it ended.
        let code = code.and_then(|code| code.parse().ok()).unwrap_or(-1);
        let published = match files.published() {
            Ok(published) => published,
            Err(e) => {
                let line = format!("could not list the task's artifacts: {e}");
                let _ = tx.send(("stderr", line)).await;
                vec![]
            }
        };
        for name in published {
            let artifact = format!("{}/{name}", files.id);
            if tx.send(("artifact", artifact)).await.is_err() {
                return;
            }
        }
        // What the task said of its tests with tests(), as one line of json, and of the test its
        // page opens with playwright().
        for said in ["tests", "playwright"] {
            if let Ok(data) = fs::read_to_string(files.dir.join(said)) {
                let _ = tx.send((said, data)).await;
            }
        }
        let _ = tx.send(("exit", code.to_string())).await;
        // Dropping `files` removes them, so wait until the caller has what it wants.
        tx.closed().await;
    });

    let stream = ReceiverStream::new(rx)
        .map(|(event, data)| Ok::<_, Infallible>(Event::default().event(event).data(data)));
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(client::KEEP_ALIVE)))
}

/// The url of the boss that called from `address`: `name` over HTTPS, the name its certificate is
/// for, which DNS may not know. boss_get reaches it at `address` anyway.
fn boss_base(name: Option<&str>, address: SocketAddr) -> Result<String, Failure> {
    // Nothing in the name that could turn the url into another one.
    let plain = |name: &str| {
        !name.is_empty()
            && (name.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
    };
    Ok(match name {
        None => format!("http://{address}"),
        Some(name) if plain(name) => format!("https://{name}:{}", address.port()),
        Some(_) => return Err(bad_request("bad boss name")),
    })
}

/// A GET of `path` on the boss's url (see boss_base), showing `token` to a locked-down boss, and that
/// url. It connects to `address` whatever DNS says of `name`, and checks the certificate against
/// `name`, with the machine's trust store.
fn boss_get(
    name: Option<&str>,
    address: SocketAddr,
    path: &str,
    token: Option<&str>,
) -> Result<(String, reqwest::RequestBuilder), Failure> {
    let url = format!("{}{path}", boss_base(name, address)?);
    let mut request = boss_client(name, address).map_err(internal)?.get(&url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    Ok((url, request))
}

/// The clients boss_get has made, one per boss name and the address it resolves to (none over
/// plain HTTP): making one sets up OpenSSL, about 8 ms of CPU, too much for every task. A worker
/// hears from few bosses; one that hears from more than BOSS_CLIENTS starts over.
static CLIENTS: Mutex<BTreeMap<Option<(String, SocketAddr)>, reqwest::Client>> =
    Mutex::new(BTreeMap::new());
const BOSS_CLIENTS: usize = 16;

fn boss_client(name: Option<&str>, address: SocketAddr) -> reqwest::Result<reqwest::Client> {
    let key = name.map(|name| (name.to_string(), address));
    let mut clients = lock(&CLIENTS);
    if let Some(client) = clients.get(&key) {
        return Ok(client.clone());
    }
    let mut http = reqwest::Client::builder();
    if let Some(name) = name {
        http = http.resolve(name, address);
    }
    let client = http.build()?;
    if clients.len() >= BOSS_CLIENTS {
        clients.clear();
    }
    clients.insert(key, client.clone());
    Ok(client)
}

/// Kills process `pid` and waits until it is gone, GOODBYE at most. A zombie is gone too: whoever
/// started it reaps it.
pub(crate) async fn gone(pid: Pid) {
    let _ = kill_process(pid, Signal::KILL);
    let status = format!("/proc/{pid}/status");
    let running = || fs::read_to_string(&status).is_ok_and(|status| !status.contains("State:\tZ"));
    wait_while(running).await;
}

/// Kills process group `pgid` and waits until all of it is gone and reaped, GOODBYE at most.
async fn group_gone(pgid: Pid) {
    let _ = kill_process_group(pgid, Signal::KILL);
    wait_while(|| test_kill_process_group(pgid).is_ok()).await;
}

/// Kills the worker's child `pid` and reaps it, GOODBYE at most. Not only until it is a zombie, as
/// gone() waits: init would reap that once the worker has exited, a moment after. And a zombie that
/// still has threads exiting cannot be reaped yet.
async fn reap(pid: Pid) {
    let _ = kill_process(pid, Signal::KILL);
    // Err: tokio reaped it, for the Child it waits on.
    wait_while(|| matches!(waitpid(Some(pid), WaitOptions::NOHANG), Ok(None))).await;
}

/// Waits while `busy`, checking every 10 ms, GOODBYE at most.
async fn wait_while(busy: impl Fn() -> bool) {
    let wait = async {
        while busy() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    let _ = timeout(GOODBYE, wait).await;
}

/// The worker's own child processes. Each thread lists those it started, each followed by a space.
fn children() -> Vec<Pid> {
    let threads = fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .flatten();
    let lists =
        threads.filter_map(|thread| fs::read_to_string(thread.path().join("children")).ok());
    let pids: String = lists.collect();
    pids.split_whitespace()
        .filter_map(|pid| Pid::from_raw(pid.parse().ok()?))
        .collect()
}

async fn get_output(Path((id, name)): Path<(Uuid, String)>) -> Result<Response, Failure> {
    if !valid_artifact_name(&name) {
        return Err(bad_request("bad artifact name"));
    }
    let path = workdir::dir("tasks").map_err(internal)?;
    let path = path.join(format!("{id}/outputs/{name}"));
    // A directory goes as a tar stream of what is in it.
    if path.is_dir() {
        let mut tar = Command::new("tar");
        return boss::tar_response(tar.arg("-c").arg("-C").arg(&path).arg("."));
    }
    let body = boss::file_body(&path, format!("output {name} of task {id}")).await?;
    Ok(body.into_response())
}

/// Sends `stdout` and `stderr` as SSE events named after them, a stream's lines that came within
/// LINES_WAIT in one: an event a line took most of the worker's and the boss's time. A line of the
/// other stream ends the event within LINES_WAIT. Err means the receiver hung up.
async fn pump(
    stdout: UnixStream,
    stderr: UnixStream,
    tx: &mpsc::Sender<(&'static str, String)>,
) -> Result<(), ()> {
    // Split raw bytes, not text: a task can print anything, including invalid UTF-8.
    let lines = |reader, event| {
        let lines = SplitStream::new(BufReader::new(reader).split(b'\n'));
        lines.map_while(Result::ok).map(move |bytes| (event, bytes))
    };
    let lines = lines(stdout, "stdout").merge(lines(stderr, "stderr"));
    // Boxed, or rustc cannot see that the task is Send.
    let mut chunks: Pin<Box<dyn Stream<Item = _> + Send>> =
        Box::pin(lines.chunks_timeout(1000, LINES_WAIT));
    while let Some(chunk) = chunks.next().await {
        let mut events: Vec<(_, String)> = vec![];
        for (event, bytes) in chunk {
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim_matches('\r');
            match events.last_mut() {
                Some((last, text)) if *last == event => {
                    text.push('\n');
                    text.push_str(line);
                }
                _ => events.push((event, line.to_string())),
            }
        }
        for (event, text) in events {
            // SSE cannot carry a carriage return. Progress bars use them to redraw a line, so
            // treat each redraw as its own line.
            tx.send((event, text.replace('\r', "\n")))
                .await
                .map_err(|_| ())?;
        }
    }
    Ok(())
}

const LINES_WAIT: Duration = Duration::from_millis(20);

/// Starts a sweep in the background, unless one is under way (409). Each boss hears how it went on
/// /events.
async fn sweep(State(shared): State<Shared>) -> Result<StatusCode, Failure> {
    if !shared.start_sweep() {
        return Err(conflict("this worker is sweeping already"));
    }
    spawn(shared.sweep("asked to"));
    Ok(StatusCode::ACCEPTED)
}

impl Shared {
    /// Measures the machine again, and tells each boss.
    fn measure(&self) {
        self.stats.send_modify(|stats| {
            if let Err(e) = measure(stats) {
                eprintln!("could not measure memory and disk: {e}");
            }
        });
    }

    /// Marks a sweep asked for, for `sweep` to do. False if one already is: one at a time.
    fn start_sweep(&self) -> bool {
        self.stats.send_if_modified(|stats| {
            let idle = stats.sweep == SweepState::Idle;
            if idle {
                stats.sweep = SweepState::Waiting;
            }
            idle
        })
    }

    /// Frees disk: what docker keeps that no container uses (images, stopped containers, networks,
    /// build cache), what tasks and downloads left behind, and caches that `cache()` keeps that no
    /// task has used for CACHE_MAX_AGE, then more of those, least recently used first, while the
    /// disk is still low. Vm images stay. Docker that fails, or is not there, is logged, and the
    /// rest goes on.
    async fn sweep(self, why: &'static str) {
        // A run in progress may need again what it left here, an image it built in an earlier
        // stage say, which pruning removes.
        unheld(self.holds.subscribe()).await;
        self.stats
            .send_modify(|stats| stats.sweep = SweepState::Sweeping);
        self.measure();
        let before = self.stats.borrow().disk_available;
        // Every slot, once the tasks running now have ended, and none starts until the sweep is
        // over: a task may be about to run an image it has just built, which pruning removes.
        let drained = self.slots.acquire_many(self.capacity).await;
        for prune in [["system", "prune"], ["builder", "prune"]] {
            let mut docker = Command::new(&self.docker);
            docker.args(prune).args(["--all", "--force"]);
            if let Err(e) = output(&mut docker, None).await {
                eprintln!("sweep: {e}");
            }
        }
        if let Err(e) = workdir::dir("tasks").and_then(|dir| remove_ended_tasks(&dir)) {
            eprintln!("sweep: could not remove what ended tasks left: {e}");
        }
        vm::remove_stale_temps("vm-images");
        vm::remove_stale_temps("tools");
        let disk_low = || {
            self.measure();
            self.stats.borrow().disk_low()
        };
        // While every slot is ours, no task is using a cache.
        let pruned =
            workdir::dir("caches").and_then(|dir| prune_caches(&dir, SystemTime::now(), disk_low));
        if let Ok(dir) = workdir::dir("downloads") {
            prune_downloads(&dir);
        }
        if let Err(e) = pruned {
            eprintln!("sweep: could not remove old caches: {e}");
        }
        drop(drained);
        self.measure();
        self.stats.send_modify(|stats| {
            let freed = stats.disk_available.saturating_sub(before);
            println!("swept ({why}): {freed} bytes freed");
            stats.sweep = SweepState::Idle;
            stats.swept = Some(Sweep { at: now(), freed });
        });
    }
}

/// Installs the bettertest binary a boss sends over this worker's own, once the tasks running now
/// have ended, then reboots the machine, which starts the new one. One update at a time (409). The
/// boss sends the binary's sha256 along, which it has to match (400). Answers once the binary is in
/// place; the reboot comes a moment later, so the answer gets out first.
async fn update(
    State(shared): State<Shared>,
    headers: HeaderMap,
    body: Body,
) -> Result<StatusCode, Failure> {
    let sha256 = headers.get(client::SHA256_HEADER);
    let Some(sha256) = sha256.and_then(|value| value.to_str().ok()) else {
        let why = format!("no {} header", client::SHA256_HEADER);
        drain(body).await;
        return Err(bad_request(why));
    };
    if shared.updating.swap(true, Ordering::SeqCst) {
        drain(body).await;
        return Err(conflict("this worker is updating already"));
    }
    // In a task of its own, so a boss that hangs up meanwhile leaves no update half done.
    let updated = spawn(shared.update(sha256.to_string(), body)).await;
    updated.map_err(internal)?.map(|()| StatusCode::OK)
}

/// Reads all of the `body` of an update about to be refused: the boss, still sending, would
/// otherwise hear of a broken pipe rather than why.
async fn drain(body: Body) {
    let mut chunks = body.into_data_stream();
    while let Some(Ok(_)) = chunks.next().await {}
}

/// Determines the worker's distro from `/etc/os-release` (`ID` and `ID_LIKE`) and returns the
/// shell command to upgrade its OS packages.
pub(crate) fn package_update_command(os_release: &str, is_root: bool) -> Result<String, String> {
    let mut tokens = Vec::new();
    for line in os_release.lines() {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        if matches!(key.trim(), "ID" | "ID_LIKE") {
            let unquoted = val.trim().trim_matches('"').trim_matches('\'');
            tokens.extend(unquoted.split_whitespace().map(str::to_ascii_lowercase));
        }
    }
    let has = |names: &[&str]| tokens.iter().any(|t| names.contains(&t.as_str()));
    let sudo = if is_root { "" } else { "sudo -n " };
    if has(&["fedora", "rhel", "centos", "rocky", "almalinux"]) {
        Ok(format!("{sudo}dnf update -y"))
    } else if has(&["ubuntu", "debian"]) {
        Ok(format!(
            "{sudo}env DEBIAN_FRONTEND=noninteractive apt-get update && \
             {sudo}env DEBIAN_FRONTEND=noninteractive apt-get upgrade -y"
        ))
    } else if has(&["arch", "archlinux"]) {
        Ok(format!("{sudo}pacman -Syu --noconfirm"))
    } else {
        Err(format!(
            "unsupported distro in /etc/os-release ({})",
            tokens.join(", ")
        ))
    }
}

/// How a worker reboots its machine: the first of these that works, for a worker that is root or
/// may reboot through sudo without a password.
const REBOOT: &str =
    "systemctl --no-ask-password reboot || sudo -n systemctl reboot || reboot || sudo -n reboot";

/// The most an update may be: the binary is about 22 MB, and a worker's disk is not for anything
/// that comes along.
const MOST_UPDATE_BYTES: u64 = 1 << 30;

impl Shared {
    /// Installs `body`, whose sha256 is `sha256`, as the worker's binary, and reboots once it has
    /// answered. Whatever fails leaves the binary as it was.
    async fn update(self, sha256: String, body: Body) -> Result<(), Failure> {
        let new = self.exe.with_added_extension("new");
        match self.install(&sha256, body, &new).await {
            Ok(drained) => {
                spawn(self.reboot(drained));
                Ok(())
            }
            Err(e) => {
                let _ = fs::remove_file(&new);
                self.updating.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    /// Writes `body` to `new`, beside the binary, checks it, then, once every slot is free, moves
    /// it over the binary. Ok holds every slot, so no task starts before the reboot.
    async fn install(
        &self,
        sha256: &str,
        body: Body,
        new: &FsPath,
    ) -> Result<OwnedSemaphorePermit, Failure> {
        let got = receive(body, new).await?;
        if !sha256.eq_ignore_ascii_case(&got) {
            return Err(bad_request(format!(
                "the binary's sha256 is {got}, not {sha256}: it changed on the way"
            )));
        }
        // One that does not run here would not bring the worker back after the reboot.
        let mut version = Command::new(new);
        (output(version.arg("--version"), None).await)
            .map_err(|e| bad_request(format!("the binary does not run on this worker: {e}")))?;
        let drained =
            (self.slots.clone().acquire_many_owned(self.capacity).await).map_err(internal)?;
        // Upgrade OS packages while no tasks are running and before replacing the binary or
        // rebooting. A failure aborts the update, reports the error, and skips the reboot so the
        // worker stays reachable and consistent.
        let pkg_cmd = match &self.package_update {
            Some(cmd) => cmd.clone(),
            None => {
                let os_release = fs::read_to_string("/etc/os-release")
                    .map_err(|e| internal(format!("could not read /etc/os-release: {e}")))?;
                let is_root = rustix::process::geteuid().is_root();
                package_update_command(&os_release, is_root)
                    .map_err(|e| internal(format!("package update failed: {e}")))?
            }
        };
        output(Command::new("sh").args(["-c", &pkg_cmd]), None)
            .await
            .map_err(|e| internal(format!("package update failed: {e}")))?;
        // Keeps the right to listen below port 1024 the old binary may have had. Only root may
        // give it, and this worker may well not be root: it is fine without.
        let mut setcap = Command::new("setcap");
        let _ = output(setcap.arg("cap_net_bind_service=+ep").arg(new), None).await;
        // On SELinux hosts (Fedora), ensure the staged file carries the policy context (e.g. bin_t)
        // before the atomic rename so systemd can exec it after reboot. Best-effort like setcap.
        let mut restorecon = Command::new("restorecon");
        let _ = output(restorecon.arg(new), None).await;
        // A rename replaces the binary at once, though it runs: the old one runs on until the reboot.
        fs::rename(new, &self.exe)
            .map_err(|e| internal(format!("could not replace {}: {e}", self.exe.display())))?;
        println!("updated {}: rebooting", self.exe.display());
        Ok(drained)
    }

    /// Reboots the machine, a moment after the update has been answered. Should that fail, the
    /// worker goes on with the old binary, running tasks again; the new one starts next time.
    async fn reboot(self, drained: OwnedSemaphorePermit) {
        sleep(Duration::from_millis(300)).await;
        let rebooted = output(Command::new("sh").args(["-c", &self.reboot]), None).await;
        // A reboot under way stops the worker; until then, updating, it starts no task.
        drop(drained);
        if let Err(e) = rebooted {
            eprintln!(
                "updated {}, but could not reboot ({}): {e}. The new binary starts when the worker \
                 is started again.",
                self.exe.display(),
                self.reboot
            );
            self.updating.store(false, Ordering::SeqCst);
        }
    }
}

/// Writes `body` to a new executable file at `path`, all of it on the disk, and returns its sha256
/// in hex. dd writes it, not the worker: a process the worker starts meanwhile holds a copy of each
/// file the worker has open until it execs, and running a file someone holds open for writing
/// fails, "Text file busy".
async fn receive(body: Body, path: &FsPath) -> Result<String, Failure> {
    let write = |e: io::Error| internal(format!("could not write {}: {e}", path.display()));
    let mut of = OsString::from("of=");
    of.push(path);
    let mut dd = Command::new("dd");
    dd.arg(of).args(["conv=fsync", "status=none"]);
    let mut dd = (dd.stdin(Stdio::piped()).kill_on_drop(true).spawn()).map_err(write)?;
    let mut file = dd.stdin.take().ok_or_else(|| internal("dd has no stdin"))?;
    // Ends with `file`, so dd has all there is and ends too, even when this fails: waiting for it
    // leaves no file to appear after the caller has removed it.
    let received = async move {
        let mut hash = openssl::sha::Sha256::new();
        let mut size = 0;
        let mut chunks = body.into_data_stream();
        while let Some(chunk) = chunks.next().await {
            let chunk =
                chunk.map_err(|e| bad_request(format!("lost the binary on the way: {e}")))?;
            size += chunk.len() as u64;
            if size > MOST_UPDATE_BYTES {
                return Err(bad_request("that is too big to be a bettertest binary"));
            }
            hash.update(&chunk);
            file.write_all(&chunk).await.map_err(write)?;
        }
        if size == 0 {
            return Err(bad_request("no binary came"));
        }
        Ok(crate::auth::hex(&hash.finish()))
    };
    let received = received.await;
    // conv=fsync: on the disk before the reboot.
    let written = dd.wait().await.map_err(write)?;
    let sha256 = received?;
    if !written.success() {
        return Err(internal(format!("dd could not write {}", path.display())));
    }
    // Whatever the umask.
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(path, executable).map_err(write)?;
    Ok(sha256)
}

/// The holds on a worker: how many there are, and since when there have been none (or since the
/// worker started, when the bosses had not held it yet).
struct Holds {
    count: u32,
    since: Instant,
}

impl Holds {
    fn new() -> Self {
        Self {
            count: 0,
            since: Instant::now(),
        }
    }
}

/// How long a sweep waits after the last hold ended: a hold that dropped may be a boss restarting,
/// or reconnecting after a network blip, for a run it goes on with.
const HOLD_GRACE: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(60)
};

/// Returns once nothing has held the worker for HOLD_GRACE.
async fn unheld(mut holds: watch::Receiver<Holds>) {
    loop {
        let left = match holds.wait_for(|h| h.count == 0).await {
            Ok(now) => HOLD_GRACE.saturating_sub(now.since.elapsed()),
            Err(_) => return,
        };
        if left.is_zero() {
            return;
        }
        let _ = timeout(left, holds.changed()).await;
    }
}

/// For a boss, for a run in progress that has used this worker: for as long as the boss keeps this
/// stream, no sweep starts (see `unheld`).
async fn hold(State(shared): State<Shared>) -> impl IntoResponse {
    shared.holds.send_modify(|h| h.count += 1);
    Sse::new(Held(shared.holds)).keep_alive(KeepAlive::new().interval(client::KEEP_ALIVE))
}

/// One hold, until the boss hangs up. It says nothing but keep-alives.
struct Held(Arc<watch::Sender<Holds>>);

impl Stream for Held {
    type Item = Result<Event, Infallible>;

    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Pending
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.send_modify(|h| {
            h.count = h.count.saturating_sub(1);
            if h.count == 0 {
                h.since = Instant::now();
            }
        });
    }
}

/// Measures the machine every minute, for each boss, and sweeps by itself once the disk is low.
async fn keep_measuring(shared: Shared) {
    loop {
        shared.measure();
        // systemd-tmpfiles ages out of /var/tmp what nothing touched for 30 days, and the worker
        // reads its key only when it starts: after that, it would start with a new one.
        let key = key_file().and_then(|path| fs::File::options().write(true).open(path));
        let _ = key.and_then(|file| file.set_modified(SystemTime::now()));
        // A copy: start_sweep changes the stats, which waits for every borrow of them to end.
        let stats = shared.stats.borrow().clone();
        if needs_sweep(&stats, now()) && shared.start_sweep() {
            println!(
                "sweeping: {} of {} bytes of disk available",
                stats.disk_available, stats.disk_total
            );
            spawn(shared.clone().sweep("the disk was low"));
        }
        sleep(MEASURE_EVERY).await;
    }
}

const MEASURE_EVERY: Duration = Duration::from_secs(60);

/// Whether the worker should sweep by itself: its disk is low (see WorkerStats::disk_low), and it
/// has not swept for COOLDOWN, so a disk a sweep cannot free is not swept over and over. `now` is
/// milliseconds since 1970.
fn needs_sweep(stats: &WorkerStats, now: u64) -> bool {
    let cooled = (stats.swept.as_ref()).is_none_or(|s| now.saturating_sub(s.at) >= COOLDOWN);
    stats.disk_low() && cooled
}

/// Milliseconds.
const COOLDOWN: u64 = 15 * 60 * 1000;

/// Fills in the machine's memory and the disk of the worker's files.
fn measure(stats: &mut WorkerStats) -> io::Result<()> {
    let meminfo = fs::read_to_string("/proc/meminfo")?;
    let memory = memory(&meminfo).ok_or_else(|| io::Error::other("/proc/meminfo has no memory"))?;
    (stats.memory_total, stats.memory_available) = memory;
    let disk = rustix::fs::statvfs(workdir::dir("")?)?;
    stats.disk_total = disk.f_blocks.saturating_mul(disk.f_frsize);
    stats.disk_available = disk.f_bavail.saturating_mul(disk.f_frsize);
    Ok(())
}

/// The total and available memory in /proc/meminfo's text, in bytes.
fn memory(meminfo: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
        let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
        Some(kib.saturating_mul(1024))
    };
    Some((field("MemTotal:")?, field("MemAvailable:")?))
}

/// How long a cache that no task has used stays on the worker.
const CACHE_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Removes the caches under `dir` (caches/) that no task has used for CACHE_MAX_AGE before `now`,
/// then, least recently used first, more of them for as long as `disk_low` says the disk is low.
/// A cache's modification time is when a task last used it (cache() in python sets it).
fn prune_caches(
    dir: &FsPath,
    now: SystemTime,
    mut disk_low: impl FnMut() -> bool,
) -> io::Result<()> {
    let mut caches = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        caches.push((entry.metadata()?.modified()?, entry.path()));
    }
    // What an earlier sweep failed to remove first, then the least recently used.
    caches.sort_by_key(|(used, path)| (!removing(path), *used));
    for (used, path) in caches {
        let old = now
            .duration_since(used)
            .is_ok_and(|age| age > CACHE_MAX_AGE);
        if !removing(&path) && !old && !disk_low() {
            break;
        }
        if let Err(e) = remove_cache(&path) {
            eprintln!("sweep: could not remove {}: {e}", path.display());
        }
    }
    Ok(())
}

/// Removes a cache, renamed first to a name cache() never gives one: removal can fail part way (on
/// files the container's root wrote, say), which must not leave the key half there for a task.
fn remove_cache(path: &FsPath) -> io::Result<()> {
    let mut removed = path.to_path_buf();
    if !removing(path) {
        let mut name = OsString::from(".removing-");
        name.push(path.file_name().unwrap_or_default());
        removed.set_file_name(name);
        fs::rename(path, &removed)?;
    }
    fs::remove_dir_all(removed)
}

/// Whether `path` is a cache a sweep has begun to remove.
fn removing(path: &FsPath) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(".removing-"))
}

/// Removes the directories under `dir` (tasks/) of tasks no longer running: each goes when its task
/// ends, unless removing it failed.
fn remove_ended_tasks(dir: &FsPath) -> io::Result<()> {
    let entries: Vec<fs::DirEntry> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    // Read after the directory: a task is in TASKS before its directory is there.
    let running = lock(&TASKS).clone();
    for entry in entries {
        let name = entry.file_name();
        let ended = Uuid::parse_str(&name.to_string_lossy()).is_ok_and(|id| !running.contains(&id));
        if ended && let Err(e) = fs::remove_dir_all(entry.path()) {
            eprintln!("sweep: could not remove {}: {e}", entry.path().display());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../test/worker.rs"]
mod tests;
