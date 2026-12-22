// Workers: the connection the boss keeps to each, and which one a task runs on.

use super::*;
use tokio_util::task::AbortOnDropHandle;

impl Running {
    /// The worker for task `task`: `named` (a url from the pipedef, or the worker a sandbox of this
    /// run is on), or one whose labels cover `labels` (see `pick_worker`), once it has a free slot.
    /// Only then does the task start (see start_task_on). While every match is busy it waits, still
    /// pending: no worker, no start time and nothing in its log, since nothing of it has run (its
    /// place in Boss::waiting says it waits). A slot goes to the oldest run waiting that can use it,
    /// so newer runs never keep a run waiting (one the boss went on with after a restart, say).
    pub(super) async fn claim(
        &self,
        task: Uuid,
        named: Option<&str>,
        labels: &[String],
    ) -> Result<String, Unclaimed> {
        let (boss, run) = (&*self.boss, &self.run);
        let order = (boss.db().run_order(run.id)).map_err(|e| Unclaimed::Refused(e.to_string()))?;
        let waiting = Waiting {
            boss,
            key: (order, task),
        };
        loop {
            // A cancelled run starts nothing more, though a slot be free: its cancel freed some.
            if self.cancelled.borrow().is_some() {
                return Err(Unclaimed::Cancelled);
            }
            // Listening before looking, so a slot freed in between is not missed.
            let freed = boss.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            // Read again each time: a sibling task may have held another worker meanwhile.
            let held: BTreeSet<String> = lock(&self.holds).keys().cloned().collect();
            let wake = {
                let db = boss.db();
                let mut workers = lock(&boss.workers);
                let mut queue = lock(&boss.waiting);
                let at = now();
                let older: Vec<&Wants> = queue.range(..waiting.key).map(|(_, w)| w).collect();
                let picked = pick_worker(&workers, named, labels, at, &older, &held);
                match picked.map_err(Unclaimed::Refused)? {
                    Some(worker) => {
                        boss.start_task_on(&db, &mut workers, run, task, &worker);
                        self.hold(&worker);
                        return Ok(worker);
                    }
                    // A worker waited for that is not back in time no longer is: look again then.
                    None => {
                        let wants = Wants {
                            worker: named.map(str::to_string),
                            labels: labels.to_vec(),
                            held,
                        };
                        queue.insert(waiting.key, wants);
                        let back = workers.values().filter_map(|w| back_by(&w.worker));
                        let wake = back.filter(|&by| by > at);
                        wake.min().map(|by| Duration::from_millis(by - at))
                    }
                }
            };
            let mut cancelled = Some(self.cancelled.clone());
            tokio::select! {
                () = &mut freed => {}
                () = sleep(wake.unwrap_or_default()), if wake.is_some() => {}
                _ = client::cancellation(&mut cancelled) => return Err(Unclaimed::Cancelled),
            }
        }
    }

    /// Holds `worker` until the run is over, unless the run does already: what the run leaves
    /// there, an image an earlier stage built say, a sweep must not remove meanwhile.
    pub(super) fn hold(&self, worker: &str) {
        let worker = worker_key(worker);
        let mut holds = lock(&self.holds);
        if !holds.contains_key(worker) {
            let holding = spawn(hold(self.boss.http.clone(), worker.to_string()));
            holds.insert(worker.to_string(), AbortOnDropHandle::new(holding));
        }
    }

    /// Holds the workers the run's tasks ran on already: those it carried over, or ran before it was
    /// resumed. It may have left there what its later stages need.
    pub(super) fn hold_where_it_ran(&self) {
        match self.boss.db().run_workers(self.run.id) {
            Ok(workers) => workers.iter().for_each(|worker| self.hold(worker)),
            Err(e) => eprintln!("could not read where run {} ran: {e}", self.run.id),
        }
    }
}

/// The workers a run in progress holds, each with the task that keeps its hold. Dropped with the
/// run's last `Running`, once it is over, which ends every hold.
pub(super) type Holds = Arc<Mutex<BTreeMap<String, AbortOnDropHandle<()>>>>;

/// Keeps a hold on the worker at `url` (its /hold stream) until aborted, connecting again when it
/// drops: the worker sweeps only once every hold on it has ended (see worker.rs).
async fn hold(http: reqwest::Client, url: String) {
    let hold = format!("{url}/hold");
    let mut pause = Duration::from_secs(1);
    loop {
        if let Ok(Ok(mut response)) = timeout(client::QUIET, http.get(&hold).send()).await
            && response.status().is_success()
        {
            pause = Duration::from_secs(1);
            // Keep-alives every 15 s; a worker that goes quiet is gone.
            while let Ok(Ok(Some(_))) = timeout(client::QUIET, response.chunk()).await {}
        }
        sleep(pause).await;
        pause = (pause * 2).min(MOST_PATIENT);
    }
}

impl Boss {
    /// Records that task `task` of `run` runs on `worker` now, under the locks the caller holds.
    pub(super) fn start_task_on(
        &self,
        db: &Db,
        workers: &mut BTreeMap<String, Watched>,
        run: &Run,
        task: Uuid,
        worker: &str,
    ) {
        let at = now();
        if let Err(e) = db.start_task(task, worker, at) {
            eprintln!("could not record task {task} as started: {e}");
        }
        self.broadcast(Event::TaskStarted {
            pipeline: run.pipeline.clone(),
            run: run.id,
            task,
            worker: worker.to_string(),
            at,
        });
        let watched = workers.get_mut(worker_key(worker));
        if let (Some(watched), Some((stage, name))) = (watched, run.locate(task)) {
            watched.worker.tasks.push(WorkerTask {
                id: task,
                pipeline: run.pipeline.clone(),
                run: run.id,
                stage: stage.to_string(),
                task: name.to_string(),
            });
            self.broadcast(Event::Worker(Box::new(watched.worker.clone())));
        }
    }

    /// Changes what the boss knows about its workers under the lock `subscribe` takes, and
    /// broadcasts the event `change` returns, if any.
    pub(super) fn change_workers<T, E>(
        &self,
        change: impl FnOnce(&Db, &mut BTreeMap<String, Watched>) -> Result<(Option<Event>, T), E>,
    ) -> Result<T, E> {
        let db = self.db();
        let mut workers = lock(&self.workers);
        let (event, value) = change(&db, &mut workers)?;
        if let Some(event) = event {
            self.broadcast(event);
            self.freed.notify_waiters();
        }
        Ok(value)
    }

    /// Changes worker `url`, if the boss knows it, and tells whoever watches.
    pub(super) fn change_worker(&self, url: &str, change: impl FnOnce(&mut Worker)) {
        let Ok(()) = self.change_workers(|_, workers| {
            let Some(watched) = workers.get_mut(worker_key(url)) else {
                return Ok((None, ()));
            };
            let before = watched.worker.clone();
            change(&mut watched.worker);
            let event =
                (watched.worker != before).then(|| Event::Worker(Box::new(watched.worker.clone())));
            Ok::<_, Infallible>((event, ()))
        });
    }

    pub(super) fn worker_list(&self) -> Vec<Worker> {
        let workers = lock(&self.workers);
        workers.values().map(|w| w.worker.clone()).collect()
    }

    /// From now on, keeps a connection to the worker at `url`, unless it does already.
    pub(super) fn enroll(self: &Arc<Self>, url: &str) {
        let url = worker_key(url);
        let added = self.change_workers(|db, workers| {
            if workers.contains_key(url) {
                return Ok((None, ()));
            }
            db.add_worker(url)?;
            // Down since it was last heard from, as far as the boss knows yet.
            let since = db.last_heartbeat(url)?.unwrap_or_else(now);
            let worker = Worker {
                url: url.to_string(),
                since,
                ..Worker::default()
            };
            let watcher = spawn(watch_worker(self.clone(), url.to_string()));
            let watched = Watched {
                worker: worker.clone(),
                _watcher: Some(AbortOnDropHandle::new(watcher)),
            };
            workers.insert(url.to_string(), watched);
            Ok::<_, rusqlite::Error>((Some(Event::Worker(Box::new(worker))), ()))
        });
        if let Err(e) = added {
            eprintln!("could not add worker {url}: {e}");
        }
    }

    /// Worker `url` is restarting, and takes its tasks and sandboxes with it. Every run with either
    /// there stops, as a cancelled one does, then goes on from where it was (see resume).
    pub(super) fn worker_stopping(&self, url: &str) {
        let reason = format!("{url} is restarting");
        // Gone before its runs stop, or they would go on there: it no longer takes connections.
        let gone = (None, Some(reason.clone()), now());
        self.change_worker(url, |w| (w.info, w.problem, w.since) = gone);
        let runs: BTreeSet<Uuid> = (lock(&self.workers).get(url).into_iter())
            .flat_map(|w| &w.worker.tasks)
            .map(|t| t.run)
            .collect();
        for (id, going) in lock(&self.going).iter_mut() {
            let sandbox_there = lock(&going.spanning)
                .values()
                .any(|up| worker_key(&up.worker) == url);
            if (runs.contains(id) || sandbox_there) && going.cancel.borrow().is_none() {
                going.stop(reason.clone(), true);
            }
        }
    }

    /// Task `id` is over, so whichever worker it ran on no longer runs it.
    pub(super) fn task_ended(&self, id: Uuid) {
        let Ok(()) = self.change_workers(|_, workers| {
            let ran = (workers.values_mut()).find(|w| w.worker.tasks.iter().any(|t| t.id == id));
            let event = ran.map(|watched| {
                watched.worker.tasks.retain(|t| t.id != id);
                Event::Worker(Box::new(watched.worker.clone()))
            });
            Ok::<_, Infallible>((event, ()))
        });
    }
}

/// Why a task got no worker, so never started.
#[derive(Debug, PartialEq)]
pub(super) enum Unclaimed {
    /// Its run was cancelled while it waited: it is skipped, its log as empty as it was.
    Cancelled,
    /// No worker can run it, or its sandbox would not start: why, for its log, as it fails.
    Refused(String),
}

/// What a waiting task needs: the worker it names, or the labels a worker must have. `held` are the
/// workers its run holds, the only ones a worker waiting to sweep takes its tasks from.
pub(super) struct Wants {
    pub(super) worker: Option<String>,
    pub(super) labels: Vec<String>,
    pub(super) held: BTreeSet<String>,
}

/// Keeps task `key` in Boss::waiting until its claim ends, however it ends: then a newer run's
/// task may take the slot it was waiting for.
struct Waiting<'a> {
    boss: &'a Boss,
    key: (i64, Uuid),
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if lock(&self.boss.waiting).remove(&self.key).is_some() {
            self.boss.freed.notify_waiters();
        }
    }
}

/// A worker the boss knows, and the task that keeps a connection to it, which ends with it.
pub(super) struct Watched {
    pub(super) worker: Worker,
    pub(super) _watcher: Option<AbortOnDropHandle<()>>,
}

/// The longest the boss waits before trying a worker it cannot reach again.
const MOST_PATIENT: Duration = Duration::from_secs(30);

/// How the boss names a worker: the url a pipedef gave, or the one it was added with, without
/// spaces around it or a trailing slash.
fn worker_key(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

/// The worker a task (or a stage's sandbox) runs on. `named` is a worker url the pipedef gave, or
/// the worker a sandbox of this run is already on: the task runs there. Otherwise, of the connected
/// workers whose labels are a superset of `labels` and that have a free slot, any one, uniformly at
/// random. None while every one that would do is busy (full, connecting, sweeping or updating):
/// the task waits. Err says why no connected worker matches, for the task's log. A worker the task
/// did not ask for is never returned. `now` is the time, for workers that went away (see back_by).
/// A worker that the tasks of `older` runs are waiting for is theirs first. `held` are the workers
/// the run holds (see `sweeping`).
pub(super) fn pick_worker(
    workers: &BTreeMap<String, Watched>,
    named: Option<&str>,
    labels: &[String],
    now: u64,
    older: &[&Wants],
    held: &BTreeSet<String>,
) -> Result<Option<String>, String> {
    let has = |w: &Worker, labels: &[String]| {
        let info = w.info.as_ref();
        info.is_some_and(|info| labels.iter().all(|l| info.labels.contains(l)))
    };
    let full = |w: &Worker| {
        let capacity = w.info.as_ref().map_or(0, |i| i.capacity as usize);
        // Kept for an older run's task only if it would take that task: waiting to sweep, it takes
        // none of a run that does not hold it, and a run that does would wait for that one forever.
        let wanted = older.iter().any(|wants| {
            let fits = match &wants.worker {
                Some(url) => worker_key(url) == w.url,
                None => has(w, &wants.labels),
            };
            fits && !sweeping(w, &wants.held)
        });
        w.tasks.len() >= capacity || wanted || sweeping(w, held) || w.updating
    };
    // The boss's first try at reaching a worker is still under way (it takes at most QUIET), or the
    // worker went away so recently it may be restarting: until it says how many tasks it takes, or
    // why it cannot be reached, nothing is known.
    let connecting = |w: &Worker| {
        let waited_for = back_by(w).is_some_and(|by| now < by);
        w.info.is_none() && (w.problem.is_none() || waited_for)
    };
    let all = || workers.values().map(|w| &w.worker);
    if let Some(url) = named.map(worker_key) {
        // The pipedef named this worker, or the sandbox is already there. One the boss cannot
        // reach is tried anyway: the task then says what went wrong.
        let busy = (workers.get(url).map(|w| &w.worker))
            .is_some_and(|w| connecting(w) || w.updating || (w.info.is_some() && full(w)));
        return Ok((!busy).then(|| url.to_string()));
    }
    let mut fitting = all().filter(|w| has(w, labels)).peekable();
    if fitting.peek().is_some() {
        let free: Vec<&Worker> = fitting.filter(|w| !full(w)).collect();
        return Ok(fastrand::choice(free).map(|worker| worker.url.clone()));
    }
    // A worker still connecting may be the one: the boss has just started, say.
    if all().any(connecting) {
        return Ok(None);
    }
    let described = |w: &Worker| {
        let info = w.info.as_ref()?;
        Some(format!("{} ({})", w.url, info.labels.join(", ")))
    };
    let up: Vec<String> = all().filter_map(described).collect();
    let up = if up.is_empty() {
        "none".into()
    } else {
        up.join("; ")
    };
    // A label nobody has is most often a typo, of the pipedef's or of a worker's --label.
    let mut similar = vec![];
    for wanted in labels {
        for Worker { url, info, .. } in all() {
            let Some(info) = info.as_ref().filter(|i| !i.labels.contains(wanted)) else {
                continue;
            };
            for label in info.labels.iter().filter(|l| similar_label(wanted, l)) {
                similar.push(format!(" Worker {url} has the similar label {label}."));
            }
        }
    }
    let asked = labels.join(", ");
    Err(format!(
        "no connected worker has labels {asked}.{} Connected workers: {up}. The workers page \
         shows them all.",
        similar.concat()
    ))
}

/// Whether worker `w` is sweeping, for a run that holds the workers `held`: once under way, it
/// starts no task until it is done; while it waits for the runs that hold it to end, it takes only
/// theirs, so the wait ends.
fn sweeping(w: &Worker, held: &BTreeSet<String>) -> bool {
    match w.stats.as_ref().map(|stats| stats.sweep) {
        Some(SweepState::Waiting) => !held.contains(&w.url),
        Some(SweepState::Sweeping) => true,
        _ => false,
    }
}

/// Until when tasks that need a worker that went away wait for it, if it has: it may be restarting
/// (a deploy, say), so for COMEBACK after it was last heard from, the boss waits for it rather than
/// fail them.
pub(super) fn back_by(w: &Worker) -> Option<u64> {
    let gone = w.info.is_none() && w.problem.is_some();
    gone.then(|| w.since.saturating_add(COMEBACK))
}

/// Milliseconds: a worker restarts in a few seconds, its machine in a minute or so.
pub(super) const COMEBACK: u64 = 2 * 60 * 1000;

/// Whether label `b` looks like a typo of `a`: the same but for case, or one or two letters off
/// (one, for labels of three letters or fewer, where two would make most labels alike).
pub(super) fn similar_label(a: &str, b: &str) -> bool {
    let most = 1 + usize::from(a.chars().count().min(b.chars().count()) > 3);
    strsim::levenshtein(&a.to_lowercase(), &b.to_lowercase()) <= most
}

/// Keeps a connection to the worker at `url` (its /events stream) until forgetting the worker
/// aborts it, and records whether it is connected. A lost connection is tried again, soon at
/// first, then less and less often.
async fn watch_worker(boss: Shared, url: String) {
    let mut pause = Duration::from_secs(1);
    loop {
        let started = now();
        let problem = follow_worker(&boss, &url).await;
        // A worker that went quiet was gone from its last word, not from when the boss gave up.
        let last_heard = boss.db().last_heartbeat(&url).ok().flatten();
        boss.change_worker(&url, |w| {
            if w.info.take().is_some() {
                w.since = last_heard.unwrap_or_else(now);
            }
            w.stats = None;
            w.problem = Some(problem);
        });
        // It answered this time, so it was up, and may well be back soon.
        if last_heard.is_some_and(|heard| heard >= started) {
            pause = Duration::from_secs(1);
        }
        sleep(pause).await;
        pause = (pause * 2).min(MOST_PATIENT);
    }
}

/// Follows the worker's /events stream for as long as it lasts, and says why it ended.
pub(super) async fn follow_worker(boss: &Boss, url: &str) -> String {
    let events = format!("{url}/events");
    // A frozen worker can accept the connection and then never answer.
    let Ok(sent) = timeout(client::QUIET, boss.http.get(&events).send()).await else {
        return format!("{url} did not answer");
    };
    let mut response = match client::check(&events, sent).await {
        Ok(response) => response,
        Err(problem) => return problem,
    };
    let mut decoder = client::SseDecoder::default();
    loop {
        let chunk = match timeout(client::QUIET, response.chunk()).await {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => return format!("{url} hung up"),
            Ok(Err(e)) => return format!("lost the connection to {url}: {}", client::why(&e)),
            Err(_) => return format!("{url} went quiet"),
        };
        // Its keep-alives come every 15 seconds: each is a heartbeat.
        if let Err(e) = boss.db().heartbeat(url, now()) {
            eprintln!("could not record a heartbeat of {url}: {e}");
        }
        for client::SseEvent { event, data } in decoder.feed(&chunk) {
            match event.as_str() {
                "stopping" => {
                    // The worker waits for this hang-up before its tasks end.
                    boss.worker_stopping(url);
                    return format!("{url} is restarting");
                }
                "stats" => match serde_json::from_str::<WorkerStats>(&data) {
                    Ok(stats) => boss.change_worker(url, |w| w.stats = Some(stats)),
                    Err(e) => return format!("{url} said something odd about its machine: {e}"),
                },
                "worker" => match serde_json::from_str::<WorkerInfo>(&data) {
                    Ok(info) => boss.change_worker(url, |w| {
                        if w.info.is_none() {
                            w.since = now();
                        }
                        w.info = Some(info);
                        w.problem = None;
                        // Back from the reboot an update ended in, if it went while being updated.
                        w.updating = false;
                    }),
                    Err(e) => return format!("{url} said something odd about itself: {e}"),
                },
                _ => {}
            }
        }
    }
}

pub(super) async fn get_workers(State(boss): State<Shared>) -> Json<Vec<Worker>> {
    Json(boss.worker_list())
}

#[derive(Deserialize)]
pub(super) struct WorkerUrl {
    pub(super) url: String,
}

pub(super) async fn add_worker(
    State(boss): State<Shared>,
    Json(WorkerUrl { url }): Json<WorkerUrl>,
) -> Result<StatusCode, Failure> {
    let valid = reqwest::Url::parse(&url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if !valid {
        let why = format!("{url:?} is not a worker url like http://worker-host:7358");
        return Err(bad_request(why));
    }
    boss.enroll(&url);
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn forget_worker(
    State(boss): State<Shared>,
    Json(WorkerUrl { url }): Json<WorkerUrl>,
) -> Result<StatusCode, Failure> {
    let key = worker_key(&url);
    let forgot = boss.change_workers(|db, workers| {
        if !workers.contains_key(key) {
            return Ok((None, false));
        }
        db.forget_worker(key)?;
        workers.remove(key);
        let event = Event::WorkerForgotten {
            url: key.to_string(),
        };
        Ok::<_, rusqlite::Error>((Some(event), true))
    });
    let gone = forgot.map_err(internal)?.then_some(StatusCode::NO_CONTENT);
    gone.ok_or_else(|| not_found(format!("worker {url}")))
}

/// Has worker `url` sweep (see worker.rs). It answers at once; how the sweep goes comes on its
/// /events stream.
pub(super) async fn sweep_worker(
    State(boss): State<Shared>,
    Json(WorkerUrl { url }): Json<WorkerUrl>,
) -> Result<StatusCode, Failure> {
    let url = worker_key(&url);
    if !lock(&boss.workers).contains_key(url) {
        return Err(not_found(format!("worker {url}")));
    }
    let sweep = format!("{url}/sweep");
    let sent = boss.http.post(&sweep).send().await;
    answered(&sweep, sent).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Passes on what the worker at `url` answered: its 409 as the boss's own, anything else as a 500.
async fn answered(url: &str, sent: reqwest::Result<reqwest::Response>) -> Result<(), Failure> {
    let already = matches!(&sent, Ok(r) if r.status() == StatusCode::CONFLICT);
    match client::check(url, sent).await {
        Ok(_) => Ok(()),
        Err(why) if already => Err(conflict(why)),
        Err(why) => Err(internal(why)),
    }
}

/// Has worker `url` update: the boss sends it the bettertest binary for its architecture, which it
/// installs over its own once the tasks it runs have ended, then reboots its machine. Meanwhile the
/// boss starts no task there. Answers once the worker has installed it; the reboot comes after.
pub(super) async fn update_worker(
    State(boss): State<Shared>,
    Json(WorkerUrl { url }): Json<WorkerUrl>,
) -> Result<StatusCode, Failure> {
    let url = worker_key(&url);
    let arch = boss.change_workers(|_, workers| {
        let watched = workers
            .get_mut(url)
            .ok_or_else(|| not_found(format!("worker {url}")))?;
        let worker = &mut watched.worker;
        let Some(info) = &worker.info else {
            return Err(conflict(format!("{url} is not connected")));
        };
        if worker.updating {
            return Err(conflict(format!("{url} is updating already")));
        }
        let arch = info.arch;
        worker.updating = true;
        Ok((Some(Event::Worker(Box::new(worker.clone()))), arch))
    })?;
    // On a task of its own, so that a caller who hangs up meanwhile leaves no worker updating.
    let url = url.to_string();
    let updated = spawn(async move {
        let updated = send_update(&boss.http, &boss.dl, &url, arch).await;
        // Tasks may go there again: a worker that installed it refuses them until it reboots. One
        // that went meanwhile, its reboot under way, is updating until it is back (see
        // follow_worker).
        boss.change_worker(&url, |w| {
            if w.info.is_some() {
                w.updating = false;
            }
        });
        updated
    });
    updated.await.map_err(internal)?.map(|()| StatusCode::OK)
}

/// Sends worker `url`, of architecture `arch`, the binary it updates to (see update_binary).
async fn send_update(
    http: &reqwest::Client,
    dl: &Path,
    url: &str,
    arch: Arch,
) -> Result<(), Failure> {
    let path = update_binary(dl, arch).map_err(conflict)?;
    let binary = tokio::fs::read(&path)
        .await
        .map_err(|e| internal(format!("could not read {}: {e}", path.display())))?;
    let sha256 = auth::hex(&openssl::sha::sha256(&binary));
    let update = format!("{url}/update");
    let request = http.post(&update).header(client::SHA256_HEADER, sha256);
    let sent = request.body(binary).send().await;
    answered(&update, sent).await
}

/// The bettertest binary a worker of architecture `arch` updates to: `bettertest-<arch>` in `dl`,
/// where deploy puts the ones install.sh serves, or else, for a worker of the boss's own
/// architecture, the boss's own binary.
pub(super) fn update_binary(dl: &Path, arch: Arch) -> Result<PathBuf, String> {
    let name = format!("bettertest-{}", arch.as_str());
    let file = dl.join(&name);
    if file.is_file() {
        return Ok(file);
    }
    if arch == crate::vm::NATIVE {
        return std::env::current_exe().map_err(|e| format!("could not find this binary: {e}"));
    }
    Err(format!(
        "no {name} binary available on this boss: put one in {}",
        dl.display()
    ))
}

#[derive(Deserialize)]
pub(super) struct TerminalOpenParams {
    url: String,
    cols: Option<u16>,
    rows: Option<u16>,
}

#[derive(Deserialize)]
pub(super) struct TerminalSessionParams {
    url: String,
    id: Uuid,
}

fn known_worker(boss: &Boss, url: &str) -> Result<String, Failure> {
    let key = worker_key(url);
    if !lock(&boss.workers).contains_key(key) {
        return Err(not_found(format!("worker {key}")));
    }
    Ok(key.to_string())
}

pub(super) async fn worker_terminal_stream(
    State(boss): State<Shared>,
    axum::extract::Query(params): axum::extract::Query<TerminalOpenParams>,
) -> Result<Response, Failure> {
    let base = known_worker(&boss, &params.url)?;
    let cols = params.cols.unwrap_or(80);
    let rows = params.rows.unwrap_or(24);
    let target = format!("{base}/terminal/stream?cols={cols}&rows={rows}");
    let resp = boss
        .http
        .get(&target)
        .send()
        .await
        .map_err(|e| internal(format!("{target}: {e}")))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("{target}: {status} {body}"),
        ));
    }
    let body = Body::from_stream(resp.bytes_stream());
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(body)
        .map_err(internal)
}

pub(super) async fn worker_terminal_input(
    State(boss): State<Shared>,
    axum::extract::Query(params): axum::extract::Query<TerminalSessionParams>,
    body: axum::body::Bytes,
) -> Result<StatusCode, Failure> {
    let base = known_worker(&boss, &params.url)?;
    let target = format!("{base}/terminal/{}/input", params.id);
    let sent = boss.http.post(&target).body(body).send().await;
    proxy_status(&target, sent).await
}

pub(super) async fn worker_terminal_resize(
    State(boss): State<Shared>,
    axum::extract::Query(params): axum::extract::Query<TerminalSessionParams>,
    Json(size): Json<crate::terminal::Resize>,
) -> Result<StatusCode, Failure> {
    let base = known_worker(&boss, &params.url)?;
    let target = format!("{base}/terminal/{}/resize", params.id);
    let sent = boss.http.post(&target).json(&size).send().await;
    proxy_status(&target, sent).await
}

pub(super) async fn worker_terminal_close(
    State(boss): State<Shared>,
    axum::extract::Query(params): axum::extract::Query<TerminalSessionParams>,
) -> Result<StatusCode, Failure> {
    let base = known_worker(&boss, &params.url)?;
    let target = format!("{base}/terminal/{}/close", params.id);
    let sent = boss.http.post(&target).send().await;
    proxy_status(&target, sent).await
}

async fn proxy_status(
    target: &str,
    sent: reqwest::Result<reqwest::Response>,
) -> Result<StatusCode, Failure> {
    let resp = sent.map_err(|e| (StatusCode::BAD_GATEWAY, format!("{target}: {e}")))?;
    let status = resp.status();
    if status.is_success() {
        Ok(StatusCode::NO_CONTENT)
    } else if status == StatusCode::NOT_FOUND {
        Err(not_found("terminal session"))
    } else {
        let text = resp.text().await.unwrap_or_default();
        Err((
            StatusCode::BAD_GATEWAY,
            format!("{target}: {status} {text}"),
        ))
    }
}
