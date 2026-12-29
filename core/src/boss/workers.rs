// Workers: the connection the boss keeps to each, and which one a task runs on.

use super::*;
use tokio_util::task::AbortOnDropHandle;

impl Running {
    /// The worker for task `task`: `up_on`, where the Sandbox it runs in is up already, or one whose
    /// labels cover `labels` (see `pick_worker`), once it has a free slot. Only then does the task
    /// start (see start_task_on). While every match is busy it waits, still pending: no worker, no
    /// start time and nothing in its log, since nothing of it has run (its place in Boss::waiting says
    /// it waits). A slot goes to the oldest run waiting that can use it, without head-of-line blocking
    /// later tasks that fit another free worker.
    pub(super) async fn claim(
        &self,
        task: Uuid,
        up_on: Option<&str>,
        labels: &[String],
    ) -> Result<WorkerClient, Unclaimed> {
        let preferred = Prefer::default();
        let claimed = self.claim_among(task, up_on, labels, preferred).await;
        claimed.map(|(worker, _)| worker)
    }

    /// claim, of the workers that also suit what `prefer` says, and which of its alternatives
    /// goes with the worker.
    pub(super) async fn claim_among(
        &self,
        task: Uuid,
        up_on: Option<&str>,
        labels: &[String],
        prefer: Prefer,
    ) -> Result<(WorkerClient, Option<String>), Unclaimed> {
        // A cancelled run starts nothing more, though a slot be free: its cancel freed some.
        if self.is_cancelled() {
            return Err(Unclaimed::Cancelled);
        }
        let (boss, run) = (&*self.boss, &self.run);
        let order = (boss.db().run_order(run.id)).map_err(|e| Unclaimed::Refused(e.to_string()))?;
        let key = (order, task);
        let waiting = Waiting { boss, key };
        let (tx, mut rx) = oneshot::channel();
        let mut wake = {
            let db = boss.db();
            let mut workers = lock(&boss.workers);
            let mut queue = lock(&boss.waiting);
            queue.insert(
                key,
                Waiter {
                    run: run.clone(),
                    worker: up_on.map(str::to_string),
                    labels: labels.to_vec(),
                    prefer,
                    holds: self.holds.clone(),
                    cancelled: self.cancelled.clone(),
                    tx,
                },
            );
            boss.dispatch_waiting_locked(&db, &mut workers, &mut queue);
            if let Ok(result) = rx.try_recv() {
                return result;
            }
            next_comeback(&workers, now())
        };
        let mut cancelled = Some(self.cancelled.clone());
        loop {
            let freed = boss.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            tokio::select! {
                result = &mut rx => {
                    return result.unwrap_or(Err(Unclaimed::Cancelled));
                }
                () = &mut freed => {
                    wake = next_comeback(&lock(&boss.workers), now());
                }
                () = sleep(wake.unwrap_or_default()), if wake.is_some() => {
                    wake = boss.dispatch_and_next_wake();
                }
                _ = client::cancellation(&mut cancelled) => {
                    let removed = lock(&boss.waiting).remove(&waiting.key).is_some();
                    if removed {
                        return Err(Unclaimed::Cancelled);
                    }
                    // dispatch_waiting already popped and assigned this task before cancel arrived.
                    if let Ok(result) = rx.try_recv() {
                        return result;
                    }
                    return Err(Unclaimed::Cancelled);
                }
            }
        }
    }

    /// Holds `worker` until the run is over, unless the run does already: what the run leaves
    /// there, an image an earlier task built say, a sweep must not remove meanwhile.
    pub(super) fn hold(&self, worker: &WorkerClient) {
        if hold_worker(&self.holds, worker) {
            self.boss.dispatch_now();
        }
    }

    /// Holds the workers the run's tasks ran on already: those it carried over, or ran before it was
    /// resumed. It may have left there what its later tasks need.
    pub(super) fn hold_where_it_ran(&self) {
        let ran = self.boss.db().run_workers(self.run.id);
        match ran {
            Ok(workers) => {
                let known = workers
                    .iter()
                    .filter_map(|url| self.boss.worker_client(url).ok());
                known.for_each(|worker| self.hold(&worker));
            }
            Err(e) => eprintln!("could not read where run {} ran: {e}", self.run.id),
        }
    }
}

/// The workers a run in progress holds, each with the task that keeps its hold. Dropped with the
/// run's last `Running`, once it is over, which ends every hold.
pub(super) type Holds = Arc<Mutex<BTreeMap<String, AbortOnDropHandle<()>>>>;

/// Holds `worker` in `holds` if not already held; returns true if a new hold was added.
fn hold_worker(holds: &Holds, worker: &WorkerClient) -> bool {
    let mut holds = lock(holds);
    if !holds.contains_key(&worker.url) {
        let holding = spawn(hold(worker.clone()));
        holds.insert(worker.url.clone(), AbortOnDropHandle::new(holding));
        true
    } else {
        false
    }
}

/// Earliest `COMEBACK` expiry among workers that went away recently, relative to `at`.
fn next_comeback(workers: &BTreeMap<String, Watched>, at: u64) -> Option<Duration> {
    let back = workers.values().filter_map(|w| back_by(&w.worker));
    back.filter(|&by| by > at)
        .min()
        .map(|by| Duration::from_millis(by - at))
}

/// Keeps a hold on `worker` (its /hold stream) until aborted, connecting again when it drops: the
/// worker sweeps only once every hold on it has ended (see worker.rs).
async fn hold(worker: WorkerClient) {
    let hold = format!("{}/hold", worker.url);
    let mut pause = Duration::from_secs(1);
    loop {
        if let Ok(Ok(mut response)) = timeout(client::QUIET, worker.http.get(&hold).send()).await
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
        let watched = workers.get_mut(worker);
        let ran = run.tasks.iter().find(|t| t.id == task);
        if let (Some(watched), Some(ran)) = (watched, ran) {
            watched.worker.tasks.push(WorkerTask {
                id: task,
                pipeline: run.pipeline.clone(),
                run: run.id,
                task: ran.name.clone(),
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
            let mut queue = lock(&self.waiting);
            self.dispatch_waiting_locked(&db, &mut workers, &mut queue);
            drop(queue);
            self.freed.notify_waiters();
        }
        Ok(value)
    }

    /// Assigns every waiting task that fits a currently free worker, in run-order priority without
    /// head-of-line blocking, saturating all eligible workers before releasing the locks.
    pub(super) fn dispatch_waiting_locked(
        &self,
        db: &Db,
        workers: &mut BTreeMap<String, Watched>,
        queue: &mut BTreeMap<(i64, Uuid), Waiter>,
    ) {
        loop {
            let at = now();
            let keys: Vec<(i64, Uuid)> = queue.keys().copied().collect();
            let mut held_added = false;
            for key in keys {
                let Some(waiter) = queue.get(&key) else {
                    continue;
                };
                if waiter.cancelled.borrow().is_some() {
                    if let Some(waiter) = queue.remove(&key) {
                        let _ = waiter.tx.send(Err(Unclaimed::Cancelled));
                    }
                    continue;
                }
                let held: BTreeSet<String> = lock(&waiter.holds).keys().cloned().collect();
                match waiter.pick(workers, at, &held) {
                    Ok(Some((url, chosen))) => {
                        let Some(waiter) = queue.remove(&key) else {
                            continue;
                        };
                        let Some(worker) = workers.get(&url).map(|w| w.client.clone()) else {
                            let why =
                                format!("{url} is no worker of this boss's: it was forgotten");
                            let _ = waiter.tx.send(Err(Unclaimed::Refused(why)));
                            continue;
                        };
                        self.start_task_on(db, workers, &waiter.run, key.1, &url);
                        held_added |= hold_worker(&waiter.holds, &worker);
                        let _ = waiter.tx.send(Ok((worker, chosen)));
                    }
                    Ok(None) => {}
                    Err(why) => {
                        if let Some(waiter) = queue.remove(&key) {
                            let _ = waiter.tx.send(Err(Unclaimed::Refused(why)));
                        }
                    }
                }
            }
            if !held_added {
                break;
            }
        }
    }

    pub(super) fn dispatch_now(&self) {
        let db = self.db();
        let mut workers = lock(&self.workers);
        let mut queue = lock(&self.waiting);
        self.dispatch_waiting_locked(&db, &mut workers, &mut queue);
    }

    pub(super) fn dispatch_and_next_wake(&self) -> Option<Duration> {
        let db = self.db();
        let mut workers = lock(&self.workers);
        let mut queue = lock(&self.waiting);
        self.dispatch_waiting_locked(&db, &mut workers, &mut queue);
        next_comeback(&workers, now())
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

    /// From now on, keeps a connection to the worker at `url`, unless it does already, showing it
    /// `key` (see worker.rs), or the key the db has for it when None. A new key connects again.
    pub(super) fn enroll(self: &Arc<Self>, url: &str, key: Option<&str>) -> Result<(), String> {
        let url = worker_key(url);
        self.change_workers(|db, workers| {
            db.add_worker(url).map_err(text)?;
            let rekeyed = match key {
                Some(key) => db.set_worker_key(url, key).map_err(text)?,
                None => false,
            };
            if workers.contains_key(url) && !rekeyed {
                return Ok((None, ()));
            }
            let mut client = WorkerClient::new(url, db.worker_key(url).map_err(text)?.as_deref())?;
            // Calls made with an old key, still under way, hear of it going quiet.
            if let Some(known) = workers.get(url) {
                client.quiet = known.client.quiet.clone();
            }
            // Down since it was last heard from, as far as the boss knows yet.
            let since = db.last_heartbeat(url).map_err(text)?.unwrap_or_else(now);
            let disabled = db.worker_disabled(url).map_err(text)?;
            let watcher = spawn(watch_worker(self.clone(), client.clone()));
            let watcher = Some(AbortOnDropHandle::new(watcher));
            // A worker given a new key keeps what the boss knows of it: the tasks it runs.
            let watched = workers.entry(url.to_string()).or_insert_with(|| Watched {
                worker: Worker {
                    url: url.to_string(),
                    since,
                    disabled,
                    ..Worker::default()
                },
                client: client.clone(),
                _watcher: None,
            });
            (watched.client, watched._watcher) = (client, watcher);
            Ok((Some(Event::Worker(Box::new(watched.worker.clone()))), ()))
        })
    }

    /// How the boss calls worker `url`, if it knows it: a request for one it does not goes on to no
    /// other host.
    pub(super) fn worker_client(&self, url: &str) -> Result<WorkerClient, Failure> {
        let url = worker_key(url);
        let worker = lock(&self.workers).get(url).map(|w| w.client.clone());
        worker.ok_or_else(|| not_found(format!("worker {url}")))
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
                .any(|up| up.worker.url == url);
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

/// What a task waiting in Boss::waiting for a matching worker with a free slot needs.
pub(super) struct Waiter {
    run: Arc<Run>,
    worker: Option<String>,
    labels: Vec<String>,
    prefer: Prefer,
    holds: Holds,
    cancelled: watch::Receiver<Option<String>>,
    tx: oneshot::Sender<Result<(WorkerClient, Option<String>), Unclaimed>>,
}

/// What else than labels says where a waiting task goes.
#[derive(Default)]
pub(super) struct Prefer {
    // The worker it would rather have, when that one is free.
    pub(super) home: Option<String>,
    // The tasks of which it takes one (either()), as far as they have come.
    pub(super) choices: Option<Arc<Mutex<Choices>>>,
}

/// How the alternatives of an either() stand.
#[derive(Default)]
pub(super) struct Choices {
    // The names and labels of those that have passed.
    pub(super) passed: Vec<(String, Vec<String>)>,
    // Others may still pass.
    pub(super) coming: bool,
}

impl Waiter {
    /// pick_worker for this task, and the alternative that goes with the worker picked.
    fn pick(
        &self,
        workers: &BTreeMap<String, Watched>,
        at: u64,
        held: &BTreeSet<String>,
    ) -> Result<Option<(String, Option<String>)>, String> {
        let home = self.prefer.home.as_deref();
        let Some(choices) = &self.prefer.choices else {
            let picked = pick_any(
                workers,
                self.worker.as_deref(),
                std::slice::from_ref(&self.labels),
                home,
                at,
                held,
            );
            return picked.map(|url| url.map(|url| (url, None)));
        };
        let choices = lock(choices);
        let with = |more: &Vec<String>| [self.labels.as_slice(), more].concat();
        let among: Vec<Vec<String>> = choices.passed.iter().map(|(_, more)| with(more)).collect();
        match pick_any(workers, None, &among, home, at, held) {
            Ok(Some(url)) => {
                let info = workers.get(&url).and_then(|w| w.worker.info.as_ref());
                let fits = |labels: &Vec<String>| {
                    info.is_some_and(|info| labels.iter().all(|l| info.labels.contains(l)))
                };
                let chosen = choices.passed.iter().find(|(_, more)| fits(more));
                Ok(Some((url, chosen.map(|(name, _)| name.clone()))))
            }
            // An alternative still to come may suit a worker there is.
            Err(_) if choices.coming => Ok(None),
            picked => picked.map(|_| None),
        }
    }
}

/// Keeps task `key` in Boss::waiting until its claim ends, however it ends.
struct Waiting<'a> {
    boss: &'a Boss,
    key: (i64, Uuid),
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        lock(&self.boss.waiting).remove(&self.key);
    }
}

/// A worker the boss knows, how the boss calls it, and the task that keeps a connection to it,
/// which ends with it.
pub(super) struct Watched {
    pub(super) worker: Worker,
    pub(super) client: WorkerClient,
    pub(super) _watcher: Option<AbortOnDropHandle<()>>,
}

/// The longest the boss waits before trying a worker it cannot reach again.
const MOST_PATIENT: Duration = Duration::from_secs(30);

/// How the boss names a worker: the url it was added with, without spaces around it or a trailing
/// slash.
fn worker_key(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

/// The worker a task runs on: `up_on`, where the Sandbox it runs in is up already, if it is.
/// Otherwise, of the connected workers whose labels are a superset of `labels` and that have a free
/// slot, any one, uniformly at random. None while every one that would do is busy (full, connecting,
/// sweeping or updating): the task waits. Err says why no connected worker matches, for the task's
/// log. A worker the task did not ask for is never returned. `now` is the time, for workers that
/// went away (see back_by). `held` are the workers the run holds (see `sweeping`). A worker that
/// has every label of any one set of `among` will do, and `home` is taken when it is free.
pub(super) fn pick_any(
    workers: &BTreeMap<String, Watched>,
    up_on: Option<&str>,
    among: &[Vec<String>],
    home: Option<&str>,
    now: u64,
    held: &BTreeSet<String>,
) -> Result<Option<String>, String> {
    let fits = |w: &Worker| {
        (w.info.as_ref()).is_some_and(|info| {
            (among.iter()).any(|labels| labels.iter().all(|l| info.labels.contains(l)))
        })
    };
    let full = |w: &Worker| {
        let capacity = w.info.as_ref().map_or(0, |i| i.capacity as usize);
        w.tasks.len() >= capacity || sweeping(w, held) || w.updating || w.disabled
    };
    // The boss's first try at reaching a worker is still under way (it takes at most QUIET), or the
    // worker went away so recently it may be restarting: until it says how many tasks it takes, or
    // why it cannot be reached, nothing is known.
    let connecting = |w: &Worker| {
        let waited_for = back_by(w).is_some_and(|by| now < by);
        w.info.is_none() && (w.problem.is_none() || waited_for)
    };
    let all = || workers.values().map(|w| &w.worker);
    if let Some(url) = up_on {
        // One the boss cannot reach is tried anyway: the task then says what went wrong.
        let busy = (workers.get(url).map(|w| &w.worker)).is_some_and(|w| {
            connecting(w) || w.updating || w.disabled || (w.info.is_some() && full(w))
        });
        return Ok((!busy).then(|| url.to_string()));
    }
    let mut fitting = all().filter(|w| fits(w)).peekable();
    if fitting.peek().is_some() {
        let free: Vec<&Worker> = fitting.filter(|w| !full(w)).collect();
        let at_home = free.iter().find(|w| Some(w.url.as_str()) == home).copied();
        return Ok(at_home
            .or_else(|| fastrand::choice(free))
            .map(|worker| worker.url.clone()));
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
    for wanted in among.iter().flatten() {
        for Worker { url, info, .. } in all() {
            let Some(info) = info.as_ref().filter(|i| !i.labels.contains(wanted)) else {
                continue;
            };
            for label in info.labels.iter().filter(|l| similar_label(wanted, l)) {
                similar.push(format!(" Worker {url} has the similar label {label}."));
            }
        }
    }
    let among: Vec<String> = among.iter().map(|labels| labels.join(", ")).collect();
    let missing = if among.iter().any(String::is_empty) {
        "no worker is connected".to_string()
    } else {
        format!("no connected worker has labels {}", among.join(" or "))
    };
    Err(format!(
        "{missing}.{} Connected workers: {up}. The workers page \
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
async fn watch_worker(boss: Shared, worker: WorkerClient) {
    let url = &worker.url;
    let mut pause = Duration::from_secs(1);
    loop {
        let started = now();
        let problem = follow_worker(&boss, &worker).await;
        // A worker that went quiet was gone from its last word, not from when the boss gave up.
        let last_heard = boss.db().last_heartbeat(url).ok().flatten();
        boss.change_worker(url, |w| {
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
pub(super) async fn follow_worker(boss: &Boss, worker: &WorkerClient) -> String {
    let url = worker.url.as_str();
    let events = format!("{url}/events");
    // A frozen worker can accept the connection and then never answer.
    let Ok(sent) = timeout(client::QUIET, worker.http.get(&events).send()).await else {
        // Quiet still: so is every call made since it went quiet.
        worker.quiet.notify_waiters();
        return format!("{url} did not answer");
    };
    if matches!(&sent, Ok(r) if r.status() == StatusCode::UNAUTHORIZED) {
        return format!(
            "{url} refuses this boss: it needs the worker's key, the one in \
             /var/tmp/bettertest/worker-key on its machine. Give it with New Worker and this url"
        );
    }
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
            Err(_) => {
                worker.quiet.notify_waiters();
                return format!("{url} went quiet");
            }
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

#[derive(Deserialize)]
pub(super) struct WorkerDisabled {
    pub(super) url: String,
    pub(super) disabled: bool,
}

/// A worker to add, and its key. Adding one the boss knows gives it that key.
#[derive(Deserialize)]
pub(super) struct NewWorker {
    pub(super) url: String,
    pub(super) key: String,
}

pub(super) async fn add_worker(
    State(boss): State<Shared>,
    Json(NewWorker { url, key }): Json<NewWorker>,
) -> Result<StatusCode, Failure> {
    let valid = reqwest::Url::parse(&url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if !valid {
        let why = format!("{url:?} is not a worker url like http://worker-host:7358");
        return Err(bad_request(why));
    }
    let key = key.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(bad_request(
            "the key is the letters and digits in /var/tmp/bettertest/worker-key on the worker's \
             machine",
        ));
    }
    boss.enroll(&url, Some(key)).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn set_worker_disabled(
    State(boss): State<Shared>,
    Json(WorkerDisabled { url, disabled }): Json<WorkerDisabled>,
) -> Result<StatusCode, Failure> {
    let key = worker_key(&url);
    let updated = boss.change_workers(|db, workers| {
        let Some(watched) = workers.get_mut(key) else {
            return Ok((None, false));
        };
        db.set_worker_disabled(key, disabled)?;
        let event = (watched.worker.disabled != disabled).then(|| {
            watched.worker.disabled = disabled;
            Event::Worker(Box::new(watched.worker.clone()))
        });
        Ok::<_, rusqlite::Error>((event, true))
    });
    let found = updated.map_err(internal)?.then_some(StatusCode::NO_CONTENT);
    found.ok_or_else(|| not_found(format!("worker {url}")))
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
    let worker = boss.worker_client(&url)?;
    let sweep = format!("{}/sweep", worker.url);
    let sent = worker.unless_lost(worker.http.post(&sweep).send()).await;
    answered(&sweep, sent.map_err(internal)?).await?;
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
    let (arch, client) = boss.change_workers(|_, workers| {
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
        let event = Event::Worker(Box::new(worker.clone()));
        Ok((Some(event), (arch, watched.client.clone())))
    })?;
    // On a task of its own, so that a caller who hangs up meanwhile leaves no worker updating.
    let url = url.to_string();
    let updated = spawn(async move {
        let updated = send_update(&client, &boss.dl, arch).await;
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

/// Sends `worker`, of architecture `arch`, the binary it updates to (see update_binary).
async fn send_update(worker: &WorkerClient, dl: &Path, arch: Arch) -> Result<(), Failure> {
    let path = update_binary(dl, arch).map_err(conflict)?;
    let binary = tokio::fs::read(&path)
        .await
        .map_err(|e| internal(format!("could not read {}: {e}", path.display())))?;
    let sha256 = auth::hex(&openssl::sha::sha256(&binary));
    let update = format!("{}/update", worker.url);
    let request = worker
        .http
        .post(&update)
        .header(client::SHA256_HEADER, sha256);
    let sent = worker.unless_lost(request.body(binary).send()).await;
    answered(&update, sent.map_err(internal)?).await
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
pub(super) struct TerminalOpen {
    url: String,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
pub(super) struct TerminalAt {
    url: String,
    id: Uuid,
}

/// A new terminal on the worker: its stream, passed on as it comes.
pub(super) async fn worker_terminal_stream(
    State(boss): State<Shared>,
    Query(TerminalOpen { url, cols, rows }): Query<TerminalOpen>,
) -> Result<Response, Failure> {
    let worker = boss.worker_client(&url)?;
    let target = format!("{}/terminal/stream?cols={cols}&rows={rows}", worker.url);
    passed_on(&target, worker.http.get(&target)).await
}

/// Keys (`input`), a `resize` or the `close` of terminal `id` on the worker.
pub(super) async fn worker_terminal_post(
    State(boss): State<Shared>,
    AxumPath(action): AxumPath<String>,
    Query(TerminalAt { url, id }): Query<TerminalAt>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Failure> {
    if !["input", "resize", "close"].contains(&action.as_str()) {
        return Err(not_found(format!("terminal action {action}")));
    }
    let worker = boss.worker_client(&url)?;
    let target = format!("{}/terminal/{id}/{action}", worker.url);
    let mut post = worker.http.post(&target).body(body);
    if let Some(kind) = headers.get(header::CONTENT_TYPE) {
        post = post.header(header::CONTENT_TYPE, kind);
    }
    passed_on(&target, post).await
}

/// The worker's answer to `request`, as it comes: its status, type and body.
async fn passed_on(target: &str, request: reqwest::RequestBuilder) -> Result<Response, Failure> {
    let answer = request.send().await;
    let answer = answer.map_err(|e| (StatusCode::BAD_GATEWAY, format!("{target}: {e}")))?;
    let mut response = Response::builder().status(answer.status());
    if let Some(kind) = answer.headers().get(header::CONTENT_TYPE) {
        response = response.header(header::CONTENT_TYPE, kind);
    }
    let body = Body::from_stream(answer.bytes_stream());
    response.body(body).map_err(internal)
}
