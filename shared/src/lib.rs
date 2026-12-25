use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

// Pipeline structure, as dumped by the pipedef. This is the definition, not an instance.

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    // The worker's url, or None to have the boss pick a worker with every one of `labels`.
    pub worker: Option<String>,
    pub labels: Vec<String>,
    pub image: Option<Image>,
    pub vm: Option<String>,
    // The vm's architecture. None means the worker's own.
    pub arch: Option<Arch>,
    // How many seconds the task body may take. None means as long as it likes.
    pub timeout: Option<f64>,
    // The name of the pipeline's sandbox it runs in, one other tasks share too.
    pub sandbox: Option<String>,
    // The tasks it depends on, as (stage, task): it starts once all of them have passed, and is
    // skipped if one does not. Each is defined before it.
    pub needs: Vec<(String, String)>,
    // The names of the secrets it gets: the boss's values for them, in a read-only file its
    // commands find at BETTERTEST_SECRETS.
    pub secrets: Vec<String>,
    // Out of a normal run: skipped without a worker, unless Restart Task asks for it.
    #[serde(default)]
    pub disabled: bool,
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

/// Artifact `name` of task `stage.task`, as an image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtifactImage {
    pub stage: String,
    pub task: String,
    pub name: String,
}

impl std::fmt::Display for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Image::Name(name) => f.write_str(name),
            Image::Artifact(ArtifactImage { stage, task, name }) => {
                write!(f, "artifact {name} of {}", task_label(stage, task))
            }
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub name: String,
    // Always None: tasks share the pipeline's sandboxes, not a stage's. It goes with the stages.
    pub sandbox: Option<Sandbox>,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sandbox {
    // As in Task.
    pub worker: Option<String>,
    pub labels: Vec<String>,
    pub image: Option<Image>,
    pub vm: Option<String>,
    pub arch: Option<Arch>,
    // Its tasks may run at the same time, rather than take turns.
    pub parallel: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pipeline {
    pub stages: Vec<Stage>,
    // Sandboxes that several tasks share, by name. Each lives from the first task that uses it to
    // the last.
    pub sandboxes: BTreeMap<String, Sandbox>,
}

// One execution of a pipeline. A run captures its own stage/task structure when it is created,
// so history stays intact when the pipedef changes later.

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
    // What the task said of its tests with tests(). None if it said nothing.
    pub tests: Option<Tests>,
    // This run leaves it out, skipped without a worker: disabled in the pipedef that started the
    // run, unless Restart Task started it. Kept on the run so a later pipedef cannot rewrite history.
    #[serde(default)]
    pub disabled: bool,
}

/// How many tests a task ran, and how many of them failed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tests {
    pub total: u64,
    pub failed: u64,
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

    /// Whether its result lets the stage, and the stages after it, count as done: it passed, or
    /// the run left it out.
    pub fn settled(&self) -> bool {
        self.state == TaskState::Pass || (self.disabled && self.state == TaskState::Skipped)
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
            Event::TaskStarted { at, .. } => {
                self.state = TaskState::Running;
                self.started = Some(*at);
            }
            // Put back to run again: as in the db, nothing of its last try stays.
            Event::TaskState {
                state: TaskState::Pending,
                ..
            } => {
                *self = TaskRun {
                    disabled: self.disabled,
                    ..TaskRun::pending(self.id, std::mem::take(&mut self.name))
                }
            }
            Event::TaskState { state, at, .. } => {
                self.state = *state;
                if state.is_over() {
                    self.ended = Some(*at);
                }
            }
            Event::TaskTests { tests, .. } => self.tests = Some(*tests),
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
pub struct StageRun {
    pub name: String,
    pub tasks: Vec<TaskRun>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: Uuid,
    pub pipeline: String,
    pub state: RunState,
    pub stages: Vec<StageRun>,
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

// How many runs the pipeline page shows.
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
        tests: Option<(u64, u64)>,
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
            seq.serialize_element(&self.tests)?;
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
                tests: seq.next_element()?.ok_or_else(|| missing(6))?,
                disabled: seq.next_element()?.unwrap_or(false),
            })
        }
    }

    type Wire<S> = (Uuid, S, RunState, Option<Commit>, Vec<(S, Vec<Task<S>>)>);

    pub fn serialize<S: Serializer>(runs: &[Arc<Run>], to: S) -> Result<S::Ok, S::Error> {
        let wire = runs.iter().map(|run| {
            let (mut last, mut at) = (0, 0);
            let mut time =
                |t: Option<u64>| t.map(|t| t.wrapping_sub(std::mem::replace(&mut at, t)) as i64);
            let stages = run.stages.iter().map(|stage| {
                let tasks = stage.tasks.iter().map(|t| {
                    let id =
                        t.id.as_u128()
                            .wrapping_sub(std::mem::replace(&mut last, t.id.as_u128()));
                    Task {
                        id,
                        name: t.name.as_str(),
                        state: t.state,
                        started: time(t.started),
                        ended: time(t.ended),
                        carried_from: t.carried_from,
                        tests: t.tests.map(|tests| (tests.total, tests.failed)),
                        disabled: t.disabled,
                    }
                });
                (stage.name.as_str(), tasks.collect())
            });
            (
                run.id,
                run.pipeline.as_str(),
                run.state,
                run.commit.clone(),
                stages.collect(),
            )
        });
        to.collect_seq(wire.collect::<Vec<Wire<&str>>>())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Arc<Run>>, D::Error> {
        let wire: Vec<Wire<String>> = Deserialize::deserialize(from)?;
        let runs = wire
            .into_iter()
            .map(|(id, pipeline, state, commit, stages)| {
                let (mut last, mut at) = (0u128, 0u64);
                let mut time = |t: Option<i64>| {
                    t.map(|t| {
                        at = at.wrapping_add(t as u64);
                        at
                    })
                };
                let stages = stages.into_iter().map(|(name, tasks)| {
                    let tasks = tasks.into_iter().map(|task| {
                        last = last.wrapping_add(task.id);
                        TaskRun {
                            id: Uuid::from_u128(last),
                            name: task.name,
                            state: task.state,
                            started: time(task.started),
                            ended: time(task.ended),
                            carried_from: task.carried_from,
                            tests: task.tests.map(|(total, failed)| Tests { total, failed }),
                            disabled: task.disabled,
                        }
                    });
                    StageRun {
                        name,
                        tasks: tasks.collect(),
                    }
                });
                Arc::new(Run {
                    id,
                    pipeline,
                    state,
                    stages: stages.collect(),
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
    pub stage: String,
    pub task: TaskRun,
    // The worker it ran on. None until it starts.
    pub worker: Option<String>,
    pub lines: Vec<LogLine>,
    pub artifacts: Vec<Artifact>,
    // The tests it failed, as it named them with tests().
    pub failures: Vec<String>,
    // The trace the page opens in the Playwright report the task kept, by its path in the report,
    // or '' for the report itself (the test had no trace).
    pub playwright_trace: Option<String>,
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

/// A worker the boss knows: one a pipedef named, or one added on the workers page. The boss keeps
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
    pub stage: String,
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
    TaskTests {
        pipeline: String,
        run: Uuid,
        task: Uuid,
        tests: Tests,
        failures: Vec<String>,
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
            | Event::TaskTests { pipeline, run, .. }
            | Event::RunFinished { pipeline, run, .. } => Some((pipeline, *run)),
            _ => None,
        }
    }

    /// The task the event is about, if it is about one.
    pub fn task(&self) -> Option<Uuid> {
        match self {
            Event::TaskStarted { task, .. }
            | Event::TaskState { task, .. }
            | Event::TaskTests { task, .. }
            | Event::Log { task, .. }
            | Event::Artifact { task, .. }
            | Event::PlaywrightTrace { task, .. } => Some(*task),
            _ => None,
        }
    }
}

/// The stage that holds every task of a pipeline. Pipedefs have no stages, only tasks and what they
/// depend on; runs, the db and the API still put tasks in one, and runs from before had several.
pub const TASKS: &str = "tasks";

/// What people call task `task` of `stage`.
pub fn task_label(stage: &str, task: &str) -> String {
    match stage {
        TASKS => task.to_string(),
        _ => format!("{stage}.{task}"),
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
        if let Event::RunFinished { state, .. } = event {
            self.state = *state;
        }
        let mut tasks = self.stages.iter_mut().flat_map(|s| &mut s.tasks);
        if let Some(t) = tasks.find(|t| Some(t.id) == event.task()) {
            t.apply(event);
        }
    }

    /// Every task of every stage, in order.
    pub fn tasks(&self) -> impl Iterator<Item = &TaskRun> {
        self.stages.iter().flat_map(|stage| &stage.tasks)
    }

    pub fn task(&self, stage: &str, task: &str) -> Option<&TaskRun> {
        let stage = self.stages.iter().find(|s| s.name == stage)?;
        stage.tasks.iter().find(|t| t.name == task)
    }

    /// The names of task `id` and of its stage.
    pub fn locate(&self, id: Uuid) -> Option<(&str, &str)> {
        self.stages.iter().find_map(|stage| {
            let task = stage.tasks.iter().find(|task| task.id == id)?;
            Some((stage.name.as_str(), task.name.as_str()))
        })
    }
}

impl Pipeline {
    /// Worker urls the pipedef names. The boss enrolls each one when the pipeline is loaded. A
    /// stage's sandbox needs no look: parse gives each of its tasks the stage's worker.
    pub fn workers(&self) -> Vec<&str> {
        let sandboxes = self.sandboxes.values().filter_map(|s| s.worker.as_deref());
        let tasks = self.stages.iter().flat_map(|stage| &stage.tasks);
        sandboxes
            .chain(tasks.filter_map(|task| task.worker.as_deref()))
            .collect()
    }

    /// The task named `stage.task`, if the pipedef has it.
    pub fn task(&self, stage: &str, task: &str) -> Option<&Task> {
        let stage = self.stages.iter().find(|s| s.name == stage)?;
        stage.tasks.iter().find(|t| t.name == task)
    }

    pub fn task_mut(&mut self, stage: &str, task: &str) -> Option<&mut Task> {
        let stage = self.stages.iter_mut().find(|s| s.name == stage)?;
        stage.tasks.iter_mut().find(|t| t.name == task)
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

impl TaskSnapshot {
    /// Taken whole, so what it says (a log line, most often) moves in rather than being copied.
    pub fn apply(&mut self, event: Event) {
        self.run.apply(&event);
        if event.task() != Some(self.task.id) {
            return;
        }
        self.task.apply(&event);
        match event {
            Event::Log { line, .. } => self.lines.push(line),
            Event::Artifact { artifact, .. } => self.artifacts.push(artifact),
            Event::TaskTests { failures, .. } => self.failures = failures,
            Event::PlaywrightTrace { trace, .. } => self.playwright_trace = Some(trace),
            Event::TaskStarted { worker, .. } => self.worker = Some(worker),
            // Put back to pending: its artifacts are gone, and a carried task's log was another's.
            Event::TaskState {
                state: TaskState::Pending,
                ..
            } => {
                self.worker = None;
                self.artifacts.clear();
                self.failures.clear();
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
