use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, collections::HashMap, sync::Arc};
use uuid::Uuid;

// Pipeline structure, as dumped by the pipedef. This is the definition, not an instance.

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    // What a worker must have: the boss picks one that has every one of them.
    pub labels: Vec<String>,
    pub image: Option<Image>,
    pub vm: Option<String>,
    // The vm's architecture. None means the worker's own.
    pub arch: Option<Arch>,
    // How many seconds the task body may take. None means as long as it likes.
    pub timeout: Option<f64>,
    // The name of the pipeline's sandbox it runs in, one other tasks share too.
    pub sandbox: Option<String>,
    // The tasks it depends on, by name: it starts once all of them have passed, and is skipped if
    // one does not. Each is defined before it.
    pub needs: Vec<String>,
    // The names of the secrets it gets: the boss's values for them, in a read-only file its
    // commands find at BETTERTEST_SECRETS.
    pub secrets: Vec<String>,
    // Out of a normal run: skipped without a worker, unless Play starts it.
    #[serde(default)]
    pub disabled: bool,
    // The group this task belongs to, if any: shown as a colored box in the graph view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    // Those of `needs` of which one is enough (either()): it starts once one of them has passed,
    // on a worker that has that one's labels too. A task sent to a worker has only the one chosen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub either: Vec<String>,
    // It keeps its build directories on its worker (@cache): the boss runs it where it last
    // passed, when that worker is free.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cached: bool,
}

/// What a container starts from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Image {
    /// A docker image name (`debian:trixie`), or the URL of a `docker save` tarball.
    Name(String),
    /// A `docker save` tarball another task of the run published.
    Artifact(ArtifactImage),
}

/// Artifact `name` of task `task`, as an image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtifactImage {
    pub task: String,
    pub name: String,
}

impl std::fmt::Display for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Image::Name(name) => f.write_str(name),
            Image::Artifact(ArtifactImage { task, name }) => write!(f, "artifact {name} of {task}"),
        }
    }
}

/// The machine a vm emulates. A worker runs its own at full speed (kvm), any other slowly.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    /// The label every worker of this architecture has.
    pub fn label(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86",
            Arch::Aarch64 => "arm",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sandbox {
    // As in Task.
    pub labels: Vec<String>,
    pub image: Option<Image>,
    pub vm: Option<String>,
    pub arch: Option<Arch>,
    // Its tasks may run at the same time, rather than take turns.
    pub parallel: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pipeline {
    pub tasks: Vec<Task>,
    // Sandboxes that several tasks share, by name. Each lives from the first task that uses it to
    // the last.
    pub sandboxes: BTreeMap<String, Sandbox>,
    // Groups that tasks belong to, by name: each a hex color (#rrggbb).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub groups: HashMap<String, String>,
    // The pipedef's constants (see pylib): AUTO_REBASE and any added later.
    #[serde(default)]
    pub constants: Constants,
}

/// A pipedef's constants, a finite list the library checks. All off by default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Constants {
    /// Rebase the run's commit onto the repo's default branch before any task runs.
    #[serde(default, rename = "AUTO_REBASE")]
    pub auto_rebase: bool,
}

// One execution of a pipeline. A run captures its own tasks when it is created, so
// history stays intact when the pipedef changes later.

/// Most in need of a look first: the grid and a run's results sort tasks by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    Fail,
    Running,
    #[default]
    Pending,
    Skipped,
    Pass,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Running,
    Pass,
    Fail,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskRun {
    pub id: Uuid,
    pub name: String,
    pub state: TaskState,
    // When it started and ended, in milliseconds since 1970 by the boss's clock.
    pub started: Option<u64>,
    pub ended: Option<u64>,
    // In a restart, a task it did not start again: the task run whose result it carries over.
    pub carried_from: Option<Uuid>,
    // The worker it ran on. None until it starts.
    #[serde(default)]
    pub worker: Option<String>,
    // This run leaves it out, skipped without a worker: disabled in the pipedef that started the
    // run, unless Play started it. Kept on the run so a later pipedef cannot rewrite
    // history.
    #[serde(default)]
    pub disabled: bool,
}

impl TaskRun {
    /// A task that has not run (yet).
    pub fn pending(id: Uuid, name: String) -> TaskRun {
        TaskRun {
            id,
            name,
            ..TaskRun::default()
        }
    }

    /// The task run that ran, and has the log and artifacts: its own, unless a restart carried it over.
    pub fn ran(&self) -> Uuid {
        self.carried_from.unwrap_or(self.id)
    }

    /// Whether its run can pass: it passed, or the run left it out.
    pub fn settled(&self) -> bool {
        self.state == TaskState::Pass || self.left_out()
    }

    /// Whether the run left it out: it is disabled, and was skipped. Play runs it.
    pub fn left_out(&self) -> bool {
        self.disabled && self.state == TaskState::Skipped
    }

    /// How long it ran, or has been running by `now`. None if it never started.
    pub fn runtime(&self, now: u64) -> Option<u64> {
        let ended = match self.state {
            TaskState::Running => now,
            _ => self.ended?,
        };
        Some(ended.saturating_sub(self.started?))
    }

    /// `event` is about this task.
    fn apply(&mut self, event: &Event) {
        match event {
            Event::TaskStarted { worker, at, .. } => {
                self.state = TaskState::Running;
                self.started = Some(*at);
                self.worker = Some(worker.clone());
            }
            // Put back to run again: as in the db, nothing of its last try stays.
            Event::TaskState {
                state: TaskState::Pending,
                ..
            } => {
                *self = TaskRun::pending(self.id, std::mem::take(&mut self.name));
            }
            Event::TaskState { state, at, .. } => {
                self.state = *state;
                if state.is_over() {
                    self.ended = Some(*at);
                }
            }
            _ => {}
        }
    }
}

impl TaskState {
    pub fn is_over(self) -> bool {
        matches!(self, Self::Pass | Self::Fail | Self::Skipped)
    }
}

/// "60ms", "3.4s", "42s", "1m 23s", "1h 02m": milliseconds, for people to read. Most of SQLite's
/// tests take under a tenth of a second, which tenths would show as "0.0s", as if they never ran.
pub fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 => format!("{ms}ms"),
        1..10 => format!("{}.{}s", seconds, ms % 1000 / 100),
        10..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: Uuid,
    pub pipeline: String,
    pub state: RunState,
    pub tasks: Vec<TaskRun>,
    // What the run tested, when its pipeline lives in a git repo.
    pub commit: Option<Commit>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Commit {
    pub sha: String,
    pub branch: String,
}

impl Commit {
    /// "main @ 3fe66e3", for people to read.
    pub fn label(&self) -> String {
        format!("{} @ {:.7}", self.branch, self.sha)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogStream {
    Stdout,
    Stderr,
    // Lines bettertest itself writes into a task's log, e.g. "starting container debian:bookworm".
    Bettertest,
}

/// A file a task published with artifact(). The boss keeps it once the task is done, because the
/// worker that made it may be gone by the time anyone wants it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    pub name: String,
    pub size: u64,
}

/// Where playwright() keeps Playwright's HTML report among a task's files: not an artifact, but
/// served beside them for the task's page.
pub const PLAYWRIGHT_REPORT: &str = "playwright-report";

/// Artifact names end up in file paths and URLs.
pub fn valid_artifact_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    !name.is_empty() && !name.starts_with('.') && name.chars().all(plain)
}

/// What a stream of a task said at once: a line, or several joined by '\n'. A log keeps them as
/// they came, rather than splitting them into lines nobody reads apart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub stream: LogStream,
    pub line: String,
}

// The same lowercase names go over the wire, into the db, and into CSS classes.
macro_rules! names {
    ($ty:ident { $($variant:ident = $name:literal),+ $(,)? }) => {
        impl $ty {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }

            pub fn parse(s: &str) -> Option<Self> {
                match s { $($name => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

names!(Arch { X86_64 = "x86_64", Aarch64 = "aarch64" });
names!(Role { None = "none", Read = "read", Write = "write", Admin = "admin" });
names!(TaskState { Pending = "pending", Running = "running", Pass = "pass", Fail = "fail", Skipped = "skipped" });
names!(RunState { Running = "running", Pass = "pass", Fail = "fail" });
names!(LogStream { Stdout = "stdout", Stderr = "stderr", Bettertest = "bettertest" });

// How many runs the pipeline page shows, and a page of a task's history.
pub const RECENT_RUNS: usize = 50;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PipelineSnapshot {
    pub name: String,
    // Every pipeline the boss knows, for the tabs.
    pub pipelines: Vec<String>,
    // The pipedef as it is right now. Err holds python's complaint when it does not parse.
    pub pipeline: Result<Arc<Pipeline>, String>,
    // Newest first. Shared, so a page can tell a run that did not change by its pointer alone.
    #[serde(with = "compact")]
    pub runs: Vec<Arc<Run>>,
}

/// A snapshot's runs on the wire, a quarter of their JSON as the API and views have it: each task a
/// list rather than an object, its id the difference from the one before it (a run's ids count up
/// from one random id) and each of its times the difference from the time before it. A disabled
/// task ends with `true`; an enabled one leaves that out, so a pipeline of thousands of tasks does
/// not grow by a `false` on every one.
mod compact {
    use super::*;
    use serde::{
        Deserializer, Serializer,
        de::{self, SeqAccess, Visitor},
        ser::SerializeSeq,
    };
    use std::marker::PhantomData;

    struct Task<S> {
        id: u128,
        name: S,
        state: TaskState,
        started: Option<i64>,
        ended: Option<i64>,
        carried_from: Option<Uuid>,
        // Its place in the run's workers.
        worker: Option<usize>,
        disabled: bool,
    }

    impl<S: serde::Serialize> serde::Serialize for Task<S> {
        fn serialize<Ser: Serializer>(&self, to: Ser) -> Result<Ser::Ok, Ser::Error> {
            let mut seq = to.serialize_seq(Some(if self.disabled { 8 } else { 7 }))?;
            seq.serialize_element(&self.id)?;
            seq.serialize_element(&self.name)?;
            seq.serialize_element(&self.state)?;
            seq.serialize_element(&self.started)?;
            seq.serialize_element(&self.ended)?;
            seq.serialize_element(&self.carried_from)?;
            seq.serialize_element(&self.worker)?;
            if self.disabled {
                seq.serialize_element(&true)?;
            }
            seq.end()
        }
    }

    impl<'de, S: serde::Deserialize<'de>> serde::Deserialize<'de> for Task<S> {
        fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            from.deserialize_seq(TaskVisitor(PhantomData))
        }
    }

    struct TaskVisitor<S>(PhantomData<S>);

    impl<'de, S: serde::Deserialize<'de>> Visitor<'de> for TaskVisitor<S> {
        type Value = Task<S>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a task of a snapshot")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let missing = |n| de::Error::invalid_length(n, &self);
            Ok(Task {
                id: seq.next_element()?.ok_or_else(|| missing(0))?,
                name: seq.next_element()?.ok_or_else(|| missing(1))?,
                state: seq.next_element()?.ok_or_else(|| missing(2))?,
                started: seq.next_element()?.ok_or_else(|| missing(3))?,
                ended: seq.next_element()?.ok_or_else(|| missing(4))?,
                carried_from: seq.next_element()?.ok_or_else(|| missing(5))?,
                worker: seq.next_element()?.flatten(),
                disabled: seq.next_element()?.unwrap_or(false),
            })
        }
    }

    type Wire<S> = (Uuid, S, RunState, Option<Commit>, Vec<Task<S>>, Vec<String>);

    pub fn serialize<S: Serializer>(runs: &[Arc<Run>], to: S) -> Result<S::Ok, S::Error> {
        let wire = runs.iter().map(|run| {
            let (mut last, mut at) = (0, 0);
            let mut time =
                |t: Option<u64>| t.map(|t| t.wrapping_sub(std::mem::replace(&mut at, t)) as i64);
            // Each worker once per run, and each task its place among them.
            let mut workers: Vec<String> = vec![];
            let tasks = run.tasks.iter().map(|t| {
                let id = t.id.as_u128();
                let worker = t.worker.as_ref().map(|worker| {
                    workers.iter().position(|w| w == worker).unwrap_or_else(|| {
                        workers.push(worker.clone());
                        workers.len() - 1
                    })
                });
                Task {
                    id: id.wrapping_sub(std::mem::replace(&mut last, id)),
                    name: t.name.as_str(),
                    state: t.state,
                    started: time(t.started),
                    ended: time(t.ended),
                    carried_from: t.carried_from,
                    worker,
                    disabled: t.disabled,
                }
            });
            (
                run.id,
                run.pipeline.as_str(),
                run.state,
                run.commit.clone(),
                tasks.collect(),
                workers,
            )
        });
        to.collect_seq(wire.collect::<Vec<Wire<&str>>>())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Arc<Run>>, D::Error> {
        let wire: Vec<Wire<String>> = Deserialize::deserialize(from)?;
        let runs = wire
            .into_iter()
            .map(|(id, pipeline, state, commit, tasks, workers)| {
                let (mut last, mut at) = (0u128, 0u64);
                let mut time = |t: Option<i64>| {
                    t.map(|t| {
                        at = at.wrapping_add(t as u64);
                        at
                    })
                };
                let tasks = tasks.into_iter().map(|task| {
                    last = last.wrapping_add(task.id);
                    TaskRun {
                        id: Uuid::from_u128(last),
                        name: task.name,
                        state: task.state,
                        started: time(task.started),
                        ended: time(task.ended),
                        carried_from: task.carried_from,
                        worker: task.worker.and_then(|w| workers.get(w).cloned()),
                        disabled: task.disabled,
                    }
                });
                Arc::new(Run {
                    id,
                    pipeline,
                    state,
                    tasks: tasks.collect(),
                    commit,
                })
            });
        Ok(runs.collect())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskSnapshot {
    // The boss's clock when it took the snapshot, to tell how long a running task has been at it.
    pub now: u64,
    pub run: Run,
    // For a task a restart carried over: the run that really ran it. The log and artifacts are that
    // run's.
    pub carried_from: Option<Uuid>,
    // When retention deleted the task's log and its artifacts, if it has.
    pub log_deleted: Option<u64>,
    pub artifacts_deleted: Option<u64>,
    // The task of the run it is about.
    pub task: Uuid,
    // The worker it ran on. None until it starts.
    pub worker: Option<String>,
    pub lines: Vec<LogLine>,
    pub artifacts: Vec<Artifact>,
    // The trace the page opens in the Playwright report the task kept, by its path in the report,
    // or '' for the report itself (the test had no trace).
    pub playwright_trace: Option<String>,
}

/// A page of a task's history: the runs of its pipeline that had a task of its name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistorySnapshot {
    // The boss's clock when it took the snapshot, to tell how long a running task has been at it.
    pub now: u64,
    pub pipeline: String,
    pub task: String,
    // Whether these are the newest runs, which new ones join.
    pub newest: bool,
    // Newest first, each with this task alone.
    pub runs: Vec<Run>,
    // Whether there are runs older than these.
    pub older: bool,
}

/// What people can change on the settings page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    // How many days after a task ends its artifacts and its log are kept. None keeps them forever.
    pub artifact_days: Option<u32>,
    pub log_days: Option<u32>,
}

/// What saving the settings deleted right away: how many tasks lost their log and their artifacts.
#[derive(Serialize, Deserialize)]
pub struct Swept {
    pub logs: usize,
    pub artifacts: usize,
}

/// What a user may do, each role everything the one before it may. The logged-out user has one too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    // Nothing at all: not even look.
    None,
    Read,
    // Start and restart runs, add workers.
    Write,
    // Settings and users too.
    Admin,
}

/// Who the browser is: its user, or the logged-out user when it has not logged in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Me {
    pub name: String,
    // What it may do: its user's role, or the logged-out user's if that is more.
    pub role: Role,
    pub logged_in: bool,
}

impl Me {
    /// Why this browser may not do what needs `needs`, as the boss answers it.
    pub fn refused(&self, needs: Role) -> String {
        let (name, role, needs) = (&self.name, self.role.as_str(), needs.as_str());
        match self.logged_in {
            false => format!("log in to do this: it needs {needs} access"),
            true => format!("{name} has {role} access, and this needs {needs}"),
        }
    }
}

/// A row of the users page: a user and the ways it logs in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub role: Role,
    pub passwords: u32,
    // API tokens, for scripts and curl.
    pub tokens: u32,
    // Its client certificates, for certificate login.
    pub certs: Vec<Certificate>,
    pub keys: Vec<Passkey>,
}

/// A client certificate a user logs in with: the credential's id, its name, and when it expires.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Certificate {
    pub id: i64,
    pub label: String,
    pub expires: String,
}

/// The most client certificates one user may have.
pub const MOST_CERTIFICATES: usize = 5;

/// A passkey a user logs in with: the credential's id and its name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Passkey {
    pub id: i64,
    pub label: String,
}

/// The most passkeys one user may have.
pub const MOST_PASSKEYS: usize = 5;

/// The certificate the boss presents over HTTPS, for the settings page. None: plain HTTP.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Https {
    pub names: Vec<String>,
    pub expires: String,
    pub days_left: i32,
}

/// A new API token, shown this once: the db keeps only its hash.
#[derive(Serialize, Deserialize)]
pub struct NewToken {
    pub token: String,
}

/// A new client certificate, shown this once: its label, its PKCS#12 file (base64) and the file's
/// password.
#[derive(Serialize, Deserialize)]
pub struct NewCertificate {
    pub label: String,
    pub p12: String,
    pub password: String,
}

/// A worker the boss knows: one added on the workers page, or `unified`'s own. The boss keeps
/// a connection to each (the worker's `/events` stream) for as long as it can, which is what makes
/// it connected.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Worker {
    pub url: String,
    // What the worker said about itself. None while the boss cannot reach it.
    pub info: Option<WorkerInfo>,
    // When it last connected or disconnected, in milliseconds since 1970 by the boss's clock.
    pub since: u64,
    // Why the boss cannot reach it, once it has tried.
    pub problem: Option<String>,
    // The tasks running on it now.
    pub tasks: Vec<WorkerTask>,
    // Its machine's memory and disk, as it last measured them. None while the boss cannot reach it.
    pub stats: Option<WorkerStats>,
    // The boss is sending it a new bettertest binary, which it installs once its tasks end, then
    // reboots. Meanwhile it gets no task.
    #[serde(default)]
    pub updating: bool,
    // Turned off on the workers page: stays connected and visible, but gets no new tasks until
    // turned back on.
    #[serde(default)]
    pub disabled: bool,
}

/// What a worker measures of its machine, every minute and after each sweep, in bytes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkerStats {
    pub memory_total: u64,
    pub memory_available: u64,
    // Of the filesystem that holds the worker's files.
    pub disk_total: u64,
    pub disk_available: u64,
    pub sweep: SweepState,
    // The last sweep since the worker started.
    pub swept: Option<Sweep>,
}

/// Where a worker is with sweeping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SweepState {
    #[default]
    Idle,
    // Asked for, and waiting for the runs that hold the worker to end. Meanwhile only they get its
    // slots.
    Waiting,
    // Under way: the worker starts no task until it is over.
    Sweeping,
}

/// A sweep that is over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sweep {
    // When it ended, in milliseconds since 1970 by the worker's clock.
    pub at: u64,
    // How much more disk was available after it than before.
    pub freed: u64,
}

impl WorkerStats {
    /// Whether the disk is low enough that the worker sweeps by itself: under 15% of it available,
    /// or, on a disk over 133 GiB, under 20 GiB. 15% is room on a small disk without sweeping one
    /// that is mostly empty; on a big one it would be hundreds of GiB, where 20 GiB still holds a
    /// big image build or a vm image download.
    pub fn disk_low(&self) -> bool {
        let threshold = (self.disk_total / 100 * 15).min(20 << 30);
        self.disk_available < threshold
    }
}

/// What a worker says about itself when the boss connects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerInfo {
    pub hostname: String,
    pub arch: Arch,
    pub version: String,
    // What tasks pick it by: its architecture's (x86 or arm), and any it was started with.
    pub labels: Vec<String>,
    // How many tasks it runs at once (`worker --tasks`).
    pub capacity: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerTask {
    pub id: Uuid,
    pub pipeline: String,
    pub run: Uuid,
    pub task: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkersSnapshot {
    // The boss's clock when it took the snapshot, to tell how long a worker has been up or down.
    pub now: u64,
    // Sorted by url.
    pub workers: Vec<Worker>,
}

/// A browser tab's one stream: the workers, then every pipeline, each a message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Part {
    Workers(WorkersSnapshot),
    Pipeline(PipelineSnapshot),
}

/// What the boss writes into every page, so the app starts without asking.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Boot {
    // The web ui's build, which every live stream names too: a page running another (open across
    // a deploy) loads anew.
    pub build: String,
    pub me: Me,
    pub first: Option<String>,
    pub https: Option<Https>,
    pub settings: Option<Settings>,
    // The port the boss serves the files tasks published on: an origin of their own, so what a
    // task made never acts as whoever looks at it.
    pub artifact_port: u16,
}

/// What a live SSE stream carries: first a snapshot of `S`, then events. The boss takes the
/// snapshot and subscribes to events under the same lock writers hold while they write and
/// broadcast, so an event is either already in the snapshot or arrives afterwards. Never both,
/// never neither. Both travel as one kind of SSE message so the browser can never reorder them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Live<S> {
    Snapshot(S),
    Event(Event),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    RunStarted(Run),
    TaskStarted {
        pipeline: String,
        run: Uuid,
        task: Uuid,
        worker: String,
        at: u64,
    },
    TaskState {
        pipeline: String,
        run: Uuid,
        task: Uuid,
        state: TaskState,
        at: u64,
    },
    RunFinished {
        pipeline: String,
        run: Uuid,
        state: RunState,
    },
    Log {
        task: Uuid,
        line: LogLine,
    },
    Artifact {
        task: Uuid,
        artifact: Artifact,
    },
    PlaywrightTrace {
        task: Uuid,
        trace: String,
    },
    // A fetch of a repo found pipelines, or pipedefs, other than the ones the pages show.
    PipelinesChanged,
    // Everything about the worker, as it is now.
    Worker(Box<Worker>),
    WorkerForgotten {
        url: String,
    },
}

impl Event {
    /// The pipeline and run the event is about, if it is about a run.
    pub fn run(&self) -> Option<(&str, Uuid)> {
        match self {
            Event::RunStarted(run) => Some((&run.pipeline, run.id)),
            Event::TaskStarted { pipeline, run, .. }
            | Event::TaskState { pipeline, run, .. }
            | Event::RunFinished { pipeline, run, .. } => Some((pipeline, *run)),
            _ => None,
        }
    }

    /// The task the event is about, if it is about one.
    pub fn task(&self) -> Option<Uuid> {
        match self {
            Event::TaskStarted { task, .. }
            | Event::TaskState { task, .. }
            | Event::Log { task, .. }
            | Event::Artifact { task, .. }
            | Event::PlaywrightTrace { task, .. } => Some(*task),
            _ => None,
        }
    }
}

/// The first 6 hex digits of a run's id, the way git abbreviates commit hashes. For people to read;
/// links and the API use the full id.
pub fn short_id(id: Uuid) -> String {
    format!("{:.6}", id.simple().to_string())
}

impl Run {
    pub fn apply(&mut self, event: &Event) {
        if event.run().is_none_or(|(_, run)| run != self.id) {
            return;
        }
        match event {
            Event::RunFinished { state, .. } => self.state = *state,
            // A run with a task put back to pending goes on, though it was over.
            Event::TaskState {
                state: TaskState::Pending,
                ..
            } => self.state = RunState::Running,
            _ => {}
        }
        let mut tasks = self.tasks.iter_mut();
        if let Some(t) = tasks.find(|t| Some(t.id) == event.task()) {
            t.apply(event);
        }
    }

    pub fn task(&self, name: &str) -> Option<&TaskRun> {
        self.tasks.iter().find(|t| t.name == name)
    }
}

impl Pipeline {
    pub fn task(&self, name: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.name == name)
    }

    pub fn task_mut(&mut self, name: &str) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|t| t.name == name)
    }

    /// Topological layer of each task (index into self.tasks): 0 for roots, max(deps) + 1 for
    /// others. Deterministic: depends only on the pipedef's declaration order and dependency edges.
    pub fn layers(&self) -> Vec<usize> {
        let index: HashMap<&str, usize> = self
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.name.as_str(), i))
            .collect();
        let mut layers = vec![0usize; self.tasks.len()];
        for (i, task) in self.tasks.iter().enumerate() {
            let depth = task
                .needs
                .iter()
                .filter_map(|n| index.get(n.as_str()).map(|&j| layers[j] + 1))
                .max()
                .unwrap_or(0);
            layers[i] = depth;
        }
        layers
    }
}

impl PipelineSnapshot {
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::RunStarted(run) if run.pipeline == self.name => {
                self.runs.insert(0, Arc::new(run.clone()));
                self.runs.truncate(RECENT_RUNS);
            }
            _ => {
                // Only the run the event changes becomes a new one.
                let id = event.run().map(|(_, id)| id);
                if let Some(run) = self.runs.iter_mut().find(|run| Some(run.id) == id) {
                    Arc::make_mut(run).apply(event);
                }
            }
        }
    }
}

impl HistorySnapshot {
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::RunStarted(mut run) => {
                run.tasks.retain(|task| task.name == self.task);
                if self.newest && run.pipeline == self.pipeline && !run.tasks.is_empty() {
                    self.runs.insert(0, run);
                    self.older |= self.runs.len() > RECENT_RUNS;
                    self.runs.truncate(RECENT_RUNS);
                }
            }
            _ => self.runs.iter_mut().for_each(|run| run.apply(&event)),
        }
    }
}

impl TaskSnapshot {
    pub fn task(&self) -> Option<&TaskRun> {
        self.run.tasks.iter().find(|t| t.id == self.task)
    }

    /// Taken whole, so what it says (a log line, most often) moves in rather than being copied.
    pub fn apply(&mut self, event: Event) {
        self.run.apply(&event);
        if event.task() != Some(self.task) {
            return;
        }
        match event {
            Event::Log { line, .. } => self.lines.push(line),
            Event::Artifact { artifact, .. } => self.artifacts.push(artifact),
            Event::PlaywrightTrace { trace, .. } => self.playwright_trace = Some(trace),
            Event::TaskStarted { worker, .. } => self.worker = Some(worker),
            // Put back to pending: its artifacts are gone, and a carried task's log was another's.
            Event::TaskState {
                state: TaskState::Pending,
                ..
            } => {
                self.worker = None;
                self.artifacts.clear();
                self.playwright_trace = None;
                if self.carried_from.take().is_some() {
                    self.lines.clear();
                }
            }
            _ => {}
        }
    }
}

impl WorkersSnapshot {
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Worker(worker) => {
                match self.workers.binary_search_by(|w| w.url.cmp(&worker.url)) {
                    Ok(at) => self.workers[at] = *worker,
                    Err(at) => self.workers.insert(at, *worker),
                }
            }
            Event::WorkerForgotten { url } => self.workers.retain(|w| w.url != url),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "../test/lib.rs"]
mod tests;
