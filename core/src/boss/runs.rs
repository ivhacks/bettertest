// Runs: starting them (by hand, by push, as restarts), running their tasks, cancelling them, and what the pages ask about runs and tasks.

use super::*;

pub(super) struct Going {
    pub(super) run: Arc<Run>,
    // Set to the reason to cancel the run.
    pub(super) cancel: watch::Sender<Option<String>>,
    // Cancelled because a worker it uses is restarting: once stopped, it resumes (see resume), so
    // its tasks that did not end are not recorded as skipped.
    pub(super) interrupted: bool,
    pub(super) spanning: Spanning,
    // To its schedule: the disabled tasks Play starts, by their place in the run. Closed while it
    // has no schedule: before its first, or once that is over.
    pub(super) played: mpsc::UnboundedSender<usize>,
}

impl Going {
    pub(super) fn new(run: Arc<Run>) -> Going {
        Going {
            run,
            cancel: watch::channel(None).0,
            interrupted: false,
            spanning: Spanning::default(),
            played: mpsc::unbounded_channel().0,
        }
    }

    /// Cancels the run for `reason`, and says whether it is `interrupted`.
    pub(super) fn stop(&mut self, reason: String, interrupted: bool) {
        self.interrupted = interrupted;
        self.cancel.send_replace(Some(reason));
    }
}

/// Reads the pipedef fresh every time, so edits show up without restarting the boss, and parses it
/// unless the page shows it already. A pipedef in a repo is read at `commit`, or else from the
/// default branch as of the last fetch. A pipedef file has no history: it is read as it is now.
/// Ok is its source and the pipeline, or why there is none: git could not show the pipedef, or
/// it does not parse.
pub(super) async fn load_pipeline(
    boss: &Boss,
    name: &str,
    commit: Option<&Commit>,
) -> Result<Result<(String, Pipeline), String>, Failure> {
    let source = match load_source(boss, name, commit).await? {
        Ok(source) => source,
        Err(e) => return Ok(Err(e)),
    };
    // One that does not parse is parsed again: python's complaint may be passing.
    if let Some(shown) = lock(&boss.shown).get(name)
        && shown.source == source
        && let Ok(pipeline) = &shown.pipeline
    {
        return Ok(Ok((source, pipeline.clone())));
    }
    Ok(pipedef::parse(&source)
        .await
        .map(|pipeline| (source, pipeline)))
}

/// The pipeline as its page shows it, from memory (see Shown). Only a pipedef file that changed
/// since is read and parsed again, or one the boss forgot: a repo's, just fetched.
pub(super) async fn shown_pipeline(
    boss: &Boss,
    name: &str,
) -> Result<Result<Pipeline, String>, Failure> {
    let stamp = match boss.pipedef(name)? {
        Pipedef::File(path) => {
            (tokio::fs::metadata(path).await.ok()).and_then(|m| Some((m.modified().ok()?, m.len())))
        }
        Pipedef::Repo(_) => None,
    };
    if let Some(shown) = lock(&boss.shown).get(name)
        && shown.stamp == stamp
    {
        return Ok(shown.pipeline.clone());
    }
    let (source, pipeline) = match load_pipeline(boss, name, None).await? {
        Ok((source, pipeline)) => (source, Ok(pipeline)),
        // No source a run's could be the same as: a run reads and parses its own.
        Err(e) => (String::new(), Err(e)),
    };
    let shown = Shown {
        stamp,
        source,
        pipeline: pipeline.clone(),
    };
    lock(&boss.shown).insert(name.to_string(), shown);
    Ok(pipeline)
}

/// The pipedef's source, read as load_pipeline reads it. Err is why git could not show it.
async fn load_source(
    boss: &Boss,
    name: &str,
    commit: Option<&Commit>,
) -> Result<Result<String, String>, Failure> {
    match boss.pipedef(name)? {
        Pipedef::File(path) => (tokio::fs::read_to_string(&path).await.map(Ok))
            .map_err(|e| internal(format!("could not read {}: {e}", path.display()))),
        Pipedef::Repo(repo) => {
            let at = commit.map_or("HEAD", |commit| commit.sha.as_str());
            Ok(repo.show(at, name).await)
        }
    }
}

pub(super) async fn get_pipelines(State(boss): State<Shared>) -> Json<Vec<String>> {
    Json(boss.pipelines())
}

/// A browser tab's one stream (a browser opens six connections to the boss, for all its tabs): the
/// workers, then every pipeline's snapshot, `first`'s first, each a message, then their events.
pub(super) async fn events(
    State(boss): State<Shared>,
    headers: HeaderMap,
    Query(first): Query<First>,
) -> Result<Response, Failure> {
    let pipelines = boss.pipelines();
    let mut parsed = vec![];
    for name in &pipelines {
        // One the boss cannot read shows why in place of its grid, as a broken pipedef does.
        let pipeline = shown_pipeline(&boss, name)
            .await
            .unwrap_or_else(|(_, why)| Err(why));
        parsed.push((name.clone(), pipeline.map(Arc::new)));
    }
    parsed.sort_by_key(|(name, _)| Some(name) != first.first.as_ref());
    let workers = boss.clone();
    // What each pipeline's page starts from: its pipedef as shown, and its newest runs.
    let snapshot = move |db: &Db| {
        let workers = Part::Workers(WorkersSnapshot {
            now: now(),
            workers: workers.worker_list(),
        });
        let pipelines = parsed.iter().map(|(name, pipeline)| {
            Ok(Part::Pipeline(PipelineSnapshot {
                name: name.clone(),
                pipelines: pipelines.clone(),
                pipeline: pipeline.clone(),
                runs: (db.runs(name, RECENT_RUNS)?.into_iter())
                    .map(Arc::new)
                    .collect(),
            }))
        });
        std::iter::once(Ok(workers)).chain(pipelines).collect()
    };
    let wanted = |part: &Part, event: &Event| match part {
        Part::Workers(_) => matches!(event, Event::Worker(_) | Event::WorkerForgotten { .. }),
        Part::Pipeline(_) => event.run().is_some() || *event == Event::PipelinesChanged,
    };
    live(boss, &headers, snapshot, wanted)
}

#[derive(Deserialize)]
pub(super) struct First {
    pub(super) first: Option<String>,
}

/// Starts a run of `name`. A pipeline in a repo runs at the newest commit of the default branch.
pub(super) async fn start_run(
    State(boss): State<Shared>,
    AxumPath(name): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Json<Run>, Failure> {
    let commit = match boss.pipedef(&name) {
        Ok(Pipedef::Repo(repo)) => {
            boss.fetch(&repo).await;
            Some(repo.head().await.map_err(internal)?)
        }
        _ => None,
    };
    let loaded = load_pipeline(&boss, &name, commit.as_ref())
        .await?
        .map_err(unprocessable)?;
    let link = link(&boss, &headers, &name);
    begin_run(&boss, &name, loaded, commit, link).map(Json)
}

/// Where people see pipeline `name`, as the one who called us reached us.
fn link(boss: &Boss, headers: &HeaderMap, name: &str) -> Option<String> {
    (boss.origin(headers).ok()).map(|origin| format!("{origin}/pipeline/{name}"))
}

/// Starts a run of pipeline `name`, parsed from `source`, at `commit`. The forge links to the pipeline at `link`, when known.
pub(super) fn begin_run(
    boss: &Shared,
    name: &str,
    (source, pipeline): (String, Pipeline),
    commit: Option<Commit>,
    link: Option<String>,
) -> Result<Run, Failure> {
    let run = boss
        .record(|db| {
            let run = db.insert_run(name, &pipeline, commit)?;
            Ok((Event::RunStarted(run.clone()), run))
        })
        .map_err(internal)?;
    let mut going = lock(&boss.going);
    // Only the newest commit of a branch is worth finishing: cancel runs of older ones.
    if let Some(new) = &run.commit {
        let older = |old: &Commit| old.branch == new.branch && old.sha != new.sha;
        let replaced = |other: &Run| {
            other.pipeline == run.pipeline && other.commit.as_ref().is_some_and(older)
        };
        let reason = format!("cancelled: {} replaced it", new.label());
        cancel_where(&mut going, replaced, &reason);
    }
    go(boss, &mut going, run.clone(), pipeline, source, link);
    Ok(run)
}

/// Cancels every unfinished run `stale` picks, for `reason`.
fn cancel_where(going: &mut HashMap<Uuid, Going>, stale: impl Fn(&Run) -> bool, reason: &str) {
    for other in going.values_mut().filter(|other| stale(&other.run)) {
        other.stop(reason.to_string(), false);
    }
}

/// Runs `run`, which the db has, from its first pending task on. It is `going` until it is over,
/// and may be already: a run resumed is from before its pipedef loads, and stops at once if it was
/// cancelled since.
fn go(
    boss: &Shared,
    going: &mut HashMap<Uuid, Going>,
    run: Run,
    pipeline: Pipeline,
    source: String,
    link: Option<String>,
) {
    let run = Arc::new(run);
    let this = going
        .entry(run.id)
        .or_insert_with(|| Going::new(run.clone()));
    let (played, plays) = mpsc::unbounded_channel();
    this.played = played;
    let running = Running {
        boss: boss.clone(),
        cancelled: this.cancel.subscribe(),
        spanning: this.spanning.clone(),
        run,
        source: source.into(),
        holds: Holds::default(),
        rebased: Arc::new(Mutex::new(None)),
    };
    running.hold_where_it_ran();
    spawn(execute_run(running, pipeline, plays, link));
}

/// Goes on with run `id` after `why` (a restart of the boss, or of a worker it uses) cut it
/// short, keeping its id. Every task that has not ended runs again, with those that built up a
/// Sandbox they need, gone with the restart, and all that depend on these (see resume_from). The
/// tasks that run again keep their logs, which say why. A run whose pipedef no longer lines up
/// with it cannot go on, and fails. `link` is where people see the pipeline, for the forge, if known.
/// It is `going` while its pipedef loads, so a cancel, or a newer commit, ends it then.
pub(super) async fn resume(boss: Shared, id: Uuid, why: String, link: Option<String>) {
    let read = || {
        let run = boss.db().run(id).unwrap_or_else(|e| {
            eprintln!("could not read run {id} to resume it: {e}");
            None
        });
        if run.is_none() {
            lock(&boss.going).remove(&id);
        }
        run
    };
    let Some(run) = read() else { return };
    (lock(&boss.going).entry(id)).or_insert_with(|| Going::new(Arc::new(run.clone())));
    let loaded = match load_pipeline(&boss, &run.pipeline, run.commit.as_ref()).await {
        Ok(Ok((source, pipeline))) if lines_up(&run, &pipeline) => {
            let again = resume_from(&run, &pipeline).ok_or("a task failed".into());
            again.map(|again| (source, pipeline, again))
        }
        Ok(Ok(_)) => Err("its pipedef no longer has the tasks it had".into()),
        Ok(Err(e)) | Err((_, e)) => Err(e),
    };
    let cancelled = {
        let mut going = lock(&boss.going);
        let cancelled = going.get(&id).and_then(|this| this.cancel.borrow().clone());
        if cancelled.is_some() || loaded.is_err() {
            going.remove(&id);
        }
        cancelled
    };
    if let Some(reason) = cancelled {
        return finish(&boss, &run, Some(&reason), link.as_deref()).await;
    }
    let (source, pipeline, again) = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            // What the restart cut short fails, so a failed run shows where it failed.
            let cut_short = |task: &&TaskRun| task.state == TaskState::Running;
            for task in run.tasks.iter().filter(cut_short) {
                boss.log(task.id, format!("{why}, and the run cannot go on: {e}"));
                boss.set_task_state(&run, task.id, TaskState::Fail).await;
            }
            return finish(&boss, &run, None, link.as_deref()).await;
        }
    };
    for (ran, _) in run.tasks.iter().zip(again).filter(|(_, again)| *again) {
        // A task the run leaves out never ran.
        if ran.state != TaskState::Pending && !ran.left_out() {
            rewind(&boss, &run, ran, &why).await;
        }
    }
    let Some(run) = read() else { return };
    go(&boss, &mut lock(&boss.going), run, pipeline, source, link);
}

/// Whether `run` has the tasks `pipeline` has, in the same order.
fn lines_up(run: &Run, pipeline: &Pipeline) -> bool {
    let ran = run.tasks.iter().map(|t| &t.name);
    ran.eq(pipeline.tasks.iter().map(|t| &t.name))
}

/// Which tasks of an interrupted run run again, by their place in it: those that have not ended,
/// and what goes with them (see Graph::runs_again). None once a task has failed: so has the run.
pub(super) fn resume_from(run: &Run, pipeline: &Pipeline) -> Option<Vec<bool>> {
    if run.tasks.iter().any(|t| t.state == TaskState::Fail) {
        return None;
    }
    let unended = run.tasks.iter().map(|t| !t.state.is_over()).collect();
    Some(Graph::new(pipeline).runs_again(unended))
}

/// Puts `task` of `run` back to pending, to run again: its artifacts go, its log stays and says
/// `why`.
async fn rewind(boss: &Boss, run: &Run, task: &TaskRun, why: &str) {
    // Files first, as retention does: should forgetting them fail, nothing refers to them anyway.
    delete_artifact_files(task.id);
    boss.record_surely(&format!("task {} as pending", task.id), |db| {
        put_back(db, run, task.id)
    })
    .await;
    // A carried task's start is the earlier run's: here it never ran.
    if task.started.is_some() && task.carried_from.is_none() {
        let line = format!("{why}: running this again");
        boss.log(task.id, line);
    }
}

/// Has the db put task `id` of `run` back to pending. Returns the event that says so.
fn put_back(db: &Db, run: &Run, id: Uuid) -> rusqlite::Result<Event> {
    db.rewind_task(id)?;
    Ok(Event::TaskState {
        pipeline: run.pipeline.clone(),
        run: run.id,
        task: id,
        state: TaskState::Pending,
        at: now(),
    })
}

/// Records that `run` is over, cancelled for `reason` or not, and tells the forge. Its tasks that
/// have not ended never will, and are skipped. It passed if every task did, or the run left it out.
async fn finish(boss: &Boss, run: &Run, reason: Option<&str>, link: Option<&str>) {
    // As the db has them: `run` is as it was when it started.
    let ended = boss.db().run(run.id).ok().flatten();
    for task in ended.iter().flat_map(|run| &run.tasks) {
        if !task.state.is_over() {
            boss.set_task_state(run, task.id, TaskState::Skipped).await;
        }
    }
    let passed = ended.is_some_and(|run| run.tasks.iter().all(TaskRun::settled));
    let (state, status, said) = match reason {
        Some(reason) => (RunState::Fail, "warning", reason),
        None if passed => (RunState::Pass, "success", "passed"),
        None => (RunState::Fail, "failure", "failed"),
    };
    let what = format!("run {} as {}", run.id, state.as_str());
    boss.record_surely(&what, |db| {
        db.set_run_state(run.id, state)?;
        Ok(Event::RunFinished {
            pipeline: run.pipeline.clone(),
            run: run.id,
            state,
        })
    })
    .await;
    let commit = run.commit.as_ref();
    boss.report(&run.pipeline, commit, status, said, link).await;
}

#[derive(Deserialize)]
struct Push {
    #[serde(rename = "ref")]
    git_ref: String,
    after: String,
    repository: PushedRepo,
}

/// A forge's delete event: a branch or a tag went.
#[derive(Deserialize)]
struct Deleted {
    #[serde(rename = "ref")]
    git_ref: String,
    ref_type: String,
    repository: PushedRepo,
}

#[derive(Deserialize)]
struct PushedRepo {
    full_name: String,
}

/// A forge's push webhook (Forgejo, Gitea, GitHub): fetches the repo and starts every pipeline the
/// pushed commit has, at that commit. Returns the runs. A deleted branch cancels its runs.
pub(super) async fn push_hook(
    State(boss): State<Shared>,
    headers: HeaderMap,
    Json(hook): Json<serde_json::Value>,
) -> Result<Json<Vec<Run>>, Failure> {
    // On its own task, so it goes on once the forge hangs up: Gitea and Forgejo wait 5 s for an
    // answer, GitHub 10, and axum then drops the request. A fetch that took longer started nothing.
    let pushed = tokio::spawn(push(boss, headers, hook)).await;
    pushed.map_err(internal)?.map(Json)
}

async fn push(
    boss: Shared,
    headers: HeaderMap,
    hook: serde_json::Value,
) -> Result<Vec<Run>, Failure> {
    // Not a push: GitHub's ping, sent when the webhook is made, says only that it works.
    if hook.get("ref").is_none() {
        return Ok(vec![]);
    }
    // Forgejo and Gitea tell of a deleted branch with a delete event alone, its ref the branch's
    // whole name (Forgejo) or its short one (Gitea); GitHub with a push to all zeros, and a delete
    // event too where the webhook asks for one. All three name the event in this header.
    let event = header::HeaderName::from_static("x-github-event");
    if text_header(&headers, event) == "delete" {
        let deleted: Deleted = serde_json::from_value(hook).map_err(unprocessable)?;
        if deleted.ref_type == "branch" {
            let git_ref = &deleted.git_ref;
            let branch = git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref);
            branch_deleted(
                &boss,
                pushed_repo(&boss, &deleted.repository.full_name)?,
                branch,
            );
        }
        return Ok(vec![]);
    }
    let push: Push = serde_json::from_value(hook).map_err(unprocessable)?;
    // A tag has nothing to run.
    let Some(branch) = push.git_ref.strip_prefix("refs/heads/") else {
        return Ok(vec![]);
    };
    let repo = pushed_repo(&boss, &push.repository.full_name)?;
    if push.after.chars().all(|c| c == '0') {
        branch_deleted(&boss, repo, branch);
        return Ok(vec![]);
    }
    boss.fetch(repo).await;

    let commit = Commit {
        sha: push.after,
        branch: branch.to_string(),
    };
    let mut runs = vec![];
    let found = repo.pipelines(&commit.sha).await.map_err(internal)?;
    for name in found {
        // Only pipelines this repo owns: another source may have claimed the name.
        if !boss.pipedef(&name).is_ok_and(|pipedef| pipedef.is_in(repo)) {
            continue;
        }
        let link = link(&boss, &headers, &name);
        let loaded = match load_pipeline(&boss, &name, Some(&commit)).await? {
            Ok(loaded) => loaded,
            Err(e) => {
                eprintln!("{name} at {}: the pipedef is broken: {e}", commit.label());
                let broken = "the pipedef is broken";
                boss.report(&name, Some(&commit), "failure", broken, link.as_deref())
                    .await;
                continue;
            }
        };
        let at = Some(commit.clone());
        let run = begin_run(&boss, &name, loaded, at, link)?;
        runs.push(run);
    }
    Ok(runs)
}

/// The boss's repo named `name` (`owner/repo`, as a webhook gives it).
fn pushed_repo<'a>(boss: &'a Boss, name: &str) -> Result<&'a Arc<Repo>, Failure> {
    let found = (boss.repos.iter()).find(|repo| repo.full_name.eq_ignore_ascii_case(name));
    found.ok_or_else(|| not_found(format!("repo {name}")))
}

/// Cancels the unfinished runs of `repo`'s pipelines on `branch`, which is gone: nothing of it is
/// left to merge.
fn branch_deleted(boss: &Boss, repo: &Arc<Repo>, branch: &str) {
    let ours = |name: &str| boss.pipedef(name).is_ok_and(|pipedef| pipedef.is_in(repo));
    let on_branch = |run: &Run| {
        run.commit
            .as_ref()
            .is_some_and(|commit| commit.branch == branch)
            && ours(&run.pipeline)
    };
    cancel_where(
        &mut lock(&boss.going),
        on_branch,
        "cancelled: its branch was deleted",
    );
}

/// Cancels a running run, all of it: its running tasks are hung up on (which kills them on their
/// workers), sandboxes still starting are stopped once up, and every task still to come is skipped.
/// The same as when a newer commit replaces a run, just asked for by a person.
pub(super) async fn cancel_run(
    State(boss): State<Shared>,
    AxumPath(run): AxumPath<String>,
    ConnectInfo(peer): ConnectInfo<tls::Peer>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let id = Uuid::parse_str(&run).map_err(|_| not_found(format!("run {run}")))?;
    let (me, _) = who(&boss, &headers, &peer)?;
    let reason = if me.logged_in {
        format!("cancelled by {}", me.name)
    } else {
        "cancelled".to_string()
    };
    match lock(&boss.going).get_mut(&id) {
        Some(going) => {
            going.stop(reason, false);
            Ok(StatusCode::NO_CONTENT)
        }
        None => Err(conflict(format!("run {run} is not running"))),
    }
}

/// `/api/restart/{run}`: Restart Run, a new run of the whole pipeline at the commit `run` ran.
/// Returns the new run.
pub(super) async fn restart(
    State(boss): State<Shared>,
    AxumPath(run): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Json<Run>, Failure> {
    let earlier = find_run(&boss.db(), &run)?;
    let name = &earlier.pipeline;
    let (source, pipeline) = load_pipeline(&boss, name, earlier.commit.as_ref())
        .await?
        .map_err(unprocessable)?;
    if earlier.state == RunState::Running {
        let short = short_id(earlier.id);
        let why = format!("run {short} is still running. Restart it once it is over.");
        return Err(conflict(why));
    }
    let link = link(&boss, &headers, name);
    begin_run(&boss, name, (source, pipeline), earlier.commit, link).map(Json)
}

/// Play on a skipped disabled task's page, POST /api/start-task/{task}: starts that task in place,
/// in its own run, instead of starting a new run. It goes to the run's schedule, or, once the run is
/// over, to one the run gets again, as a resumed run does. Returns the run.
pub(super) async fn start_disabled(
    State(boss): State<Shared>,
    AxumPath(task): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Json<Run>, Failure> {
    let id = parse_id(&task)?;
    let find = || {
        let db = boss.db();
        let found = db.task(id).map_err(internal)?;
        let (run, _) = found.ok_or_else(|| not_found(format!("task {task}")))?;
        find_run(&db, &run.to_string())
    };
    let run = find()?;
    let (source, pipeline) = load_pipeline(&boss, &run.pipeline, run.commit.as_ref())
        .await?
        .map_err(unprocessable)?;
    let link = link(&boss, &headers, &run.pipeline);
    let mut going = lock(&boss.going);
    // As it is now: it may have changed while its pipedef loaded.
    let mut run = find()?;
    let at = playable(&run, &pipeline, id)?;
    let played = going.get(&run.id).map(|this| this.played.clone());
    if run.state == RunState::Running && played.as_ref().is_none_or(|played| played.is_closed()) {
        let short = short_id(run.id);
        let why = format!("run {short} is ending or restarting: try again in a moment");
        return Err(conflict(why));
    }
    let run = boss
        .record(|db| {
            let event = put_back(db, &run, id)?;
            run.apply(&event);
            Ok((event, run))
        })
        .map_err(internal)?;
    match played {
        // Open, and so it stays while `going` is locked.
        Some(played) => _ = played.send(at),
        None => go(&boss, &mut going, run.clone(), pipeline, source, link),
    }
    Ok(Json(run))
}

/// The place in `run` of task `id`, which Play can start there, or why it cannot.
fn playable(run: &Run, pipeline: &Pipeline, id: Uuid) -> Result<usize, Failure> {
    let mut tasks = run.tasks.iter().enumerate();
    let Some((at, task)) = tasks.find(|(_, task)| task.id == id) else {
        return Err(not_found(format!("task {id}")));
    };
    let name = &task.name;
    if !task.left_out() {
        return Err(conflict(format!("{name} is not a skipped disabled task")));
    }
    if !lines_up(run, pipeline) {
        let why = "its pipedef no longer has the tasks it had";
        return Err(unprocessable(why));
    }
    let graph = Graph::new(pipeline);
    let needs = graph.needs.get(at).into_iter().flatten();
    let either = graph.either.get(at).map_or(&[][..], Vec::as_slice);
    let one = (either.iter().filter_map(|&n| run.tasks.get(n))).any(|t| t.state == TaskState::Pass);
    let mut needed =
        (needs.filter(|n| !one || !either.contains(n))).filter_map(|&n| run.tasks.get(n));
    if let Some(missing) = needed.find(|t| t.state != TaskState::Pass) {
        let missing = &missing.name;
        let why = format!("{name} depends on {missing}, which has not passed");
        return Err(conflict(why));
    }
    // A Sandbox started for it would lack what they did to the one they ran in.
    if !graph.built_on(at).is_empty() {
        let why = format!("{name} builds on what other tasks did in its Sandbox, which is gone");
        return Err(conflict(why));
    }
    Ok(at)
}

/// Runs the run's tasks (see Schedule), but for the ones a restart carried over, or that ran before
/// the run was resumed: they keep their result, and it counts. Then ends the run.
async fn execute_run(
    r: Running,
    pipeline: Pipeline,
    played: mpsc::UnboundedReceiver<usize>,
    link: Option<String>,
) {
    let (name, commit) = (&r.run.pipeline, r.run.commit.as_ref());
    r.boss
        .report(name, commit, "pending", "running", link.as_deref())
        .await;
    // AUTO_REBASE: the commit rebased onto the default branch before any task runs. A rebase that
    // conflicts fails the run here, and no task runs.
    let refused = match auto_rebase(&r, &pipeline).await {
        Ok(()) => false,
        Err(why) => {
            for task in &r.run.tasks {
                r.boss.log(task.id, why.clone());
                r.boss
                    .set_task_state(&r.run, task.id, TaskState::Skipped)
                    .await;
            }
            true
        }
    };
    if !refused {
        Schedule::new(&r, &pipeline, played).run().await;
    }
    let (boss, run) = (&r.boss, &*r.run);
    let interrupted = {
        let mut going = lock(&boss.going);
        let interrupted = going.remove(&run.id).is_some_and(|going| going.interrupted);
        // Going still while it resumes, so it can be cancelled or replaced meanwhile.
        if interrupted {
            going.insert(run.id, Going::new(r.run.clone()));
        }
        interrupted
    };
    let reason = r.cancelled.borrow().clone();
    if interrupted {
        spawn(resume(
            boss.clone(),
            run.id,
            reason.unwrap_or_default(),
            link,
        ));
        return;
    }
    finish(boss, run, reason.as_deref(), link.as_deref()).await;
}

/// AUTO_REBASE: rebases the run's commit onto the repo's default branch, unless that was done
/// already (a resumed run), and has every task run on the rebased commit, put on the forge for the tasks to fetch.
/// Err is why the run fails before any task runs: the rebase conflicts, or could not be done.
async fn auto_rebase(r: &Running, pipeline: &Pipeline) -> Result<(), String> {
    if !pipeline.constants.auto_rebase {
        return Ok(());
    }
    let (Ok(Pipedef::Repo(repo)), Some(commit)) =
        (r.boss.pipedef(&r.run.pipeline), r.run.commit.as_ref())
    else {
        return Err("AUTO_REBASE is on, but this pipeline is not in a git repo".into());
    };
    let rebased = match repo.rebased_for(r.run.id).await {
        Some(rebased) => rebased,
        None => match repo.rebase(&commit.sha).await? {
            crate::repo::Rebased::Commit(rebased) => {
                repo.keep_rebased_for(r.run.id, &rebased).await?;
                rebased
            }
            crate::repo::Rebased::Conflicts(files) => {
                return Err(format!(
                    "AUTO_REBASE: rebasing {} onto {} conflicts in {}; no task ran",
                    commit.label(),
                    repo.head()
                        .await
                        .map(|head| head.branch)
                        .unwrap_or("the default branch".into()),
                    files.join(", ")
                ));
            }
        },
    };
    // On the forge, where the tasks' clone fetches it from the repo url, as it fetches any commit.
    if rebased != commit.sha {
        repo.publish_rebased(&rebased).await.map_err(|e| {
            format!(
                "AUTO_REBASE: could not put the rebased commit on {}: {e}; no task ran",
                repo.public
            )
        })?;
    }
    *lock(&r.rebased) = Some(rebased);
    Ok(())
}

/// What every task of a run needs to run: the boss, the run, the pipedef's source, the run's
/// cancel, and the pipeline's sandboxes that are up. Cloned into each task, cheaply.
#[derive(Clone)]
pub(super) struct Running {
    pub(super) boss: Shared,
    pub(super) run: Arc<Run>,
    // AUTO_REBASE: the rebased commit every task runs on. None until rebased, and for a run that
    // is not rebased.
    pub(super) rebased: Arc<Mutex<Option<String>>>,
    pub(super) source: Arc<str>,
    pub(super) cancelled: watch::Receiver<Option<String>>,
    pub(super) spanning: Spanning,
    pub(super) holds: Holds,
}

impl Running {
    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.borrow().is_some()
    }

    /// How a task that has just ended, and `passed` or not, ended: one cut short because its run was
    /// cancelled did not fail, and is skipped, like the tasks that never started. Taken as it ends,
    /// though it may be recorded later: a cancel then does not make a task that failed skipped.
    pub(super) fn outcome(&self, passed: bool) -> TaskState {
        match passed {
            true => TaskState::Pass,
            false if self.is_cancelled() => TaskState::Skipped,
            false => TaskState::Fail,
        }
    }

    /// Whether the db kept all of task `id`: one it could not keep some of does not pass.
    fn kept(&self, id: Uuid) -> bool {
        !lock(&self.boss.lost).contains_key(&id)
    }

    pub(super) async fn end(&self, id: Uuid, state: TaskState) {
        self.boss.set_task_state(&self.run, id, state).await;
    }

    pub(super) async fn skip(&self, id: Uuid) {
        self.end(id, TaskState::Skipped).await;
    }

    /// Ends task `id`, which got no worker, and returns as what: skipped without a word if the run
    /// was cancelled while it waited, since it never started; else failed, saying why.
    pub(super) async fn unclaimed(&self, id: Uuid, why: Unclaimed) -> TaskState {
        match why {
            Unclaimed::Cancelled => {
                self.skip(id).await;
                TaskState::Skipped
            }
            Unclaimed::Refused(why) => {
                let state = self.outcome(false);
                self.boss.log(id, why);
                self.end(id, state).await;
                state
            }
        }
    }

    /// Runs task `id`, which shares no Sandbox, in one of its own if it asks for one, and returns
    /// how it ended.
    pub(super) async fn run_alone(
        &self,
        id: Uuid,
        task: &Task,
        choices: Option<Arc<Mutex<Choices>>>,
    ) -> TaskState {
        let home = (task.cached)
            .then(|| {
                self.boss
                    .db()
                    .last_passed_on(&self.run.pipeline, &task.name)
            })
            .and_then(|home| home.ok().flatten());
        let claimed = self.claim_among(id, None, &task.labels, Prefer { home, choices });
        let (worker, chosen) = match claimed.await {
            Ok(claimed) => claimed,
            Err(why) => return self.unclaimed(id, why).await,
        };
        let narrowed = chosen.map(|chosen| Task {
            either: vec![chosen],
            ..task.clone()
        });
        let mut io = BossTask::new(self, id);
        let task = narrowed.as_ref().unwrap_or(task);
        let ran = client::execute_task(&worker, &self.source, None, task, &mut io);
        let passed = ran.await && self.kept(id);
        drop(io);
        let state = self.outcome(passed);
        self.end(id, state).await;
        state
    }

    /// Sandbox `name` for task `id`, on a slot of the worker it is up on, or of one with its labels,
    /// where it is started (that shows in the task's log).
    pub(super) async fn bring_up(
        &self,
        id: Uuid,
        name: &str,
        sandbox: &Sandbox,
    ) -> Result<Up, Unclaimed> {
        let up = lock(&self.spanning).get(name).cloned();
        if let Some(mut up) = up {
            up.worker = self.claim(id, Some(&up.worker.url), &[]).await?;
            return Ok(up);
        }
        let worker = self.claim(id, None, &sandbox.labels).await?;
        // The token lets the worker fetch an image that is an artifact of the run.
        let io = &mut BossTask::new(self, id);
        let started = client::start_sandbox(&worker, sandbox, io).await;
        let up = Up {
            target: started.map_err(Unclaimed::Refused)?,
            worker,
            last: id,
        };
        lock(&self.spanning).insert(name.to_string(), up.clone());
        Ok(up)
    }

    /// Stops sandbox `up`, and returns whether it did. Its last task's log says why it did not.
    pub(super) async fn stop_sandbox(&self, up: &Up) -> bool {
        let stopped = client::stop_sandbox(&up.worker, &up.target).await;
        stopped.map_err(|e| self.boss.log(up.last, e)).is_ok()
    }

    /// Stops sandbox `up`, then ends its last task as it `ended`, so no other task gets that task's
    /// slot while the sandbox still stops. Returns how that task ended. A sandbox that will not stop
    /// is leaking worker resources, so the task fails if it passed. In a cancelled run it is skipped
    /// instead, like the rest: a worker that is restarting cannot stop anything, and takes its
    /// sandboxes with it.
    pub(super) async fn end_last(&self, up: &Up, ended: TaskState) -> TaskState {
        let stopped = self.stop_sandbox(up).await;
        let state = match ended {
            TaskState::Pass => self.outcome(stopped),
            ended => ended,
        };
        self.end(up.last, state).await;
        state
    }

    /// Runs task `id`'s body on `worker` in `target`. Its outcome, for the caller to record.
    pub(super) async fn run_task(
        &self,
        id: Uuid,
        worker: &WorkerClient,
        task: &Task,
        target: &client::Target,
    ) -> TaskState {
        let mut io = BossTask::new(self, id);
        let passed = client::run_task(worker, &self.source, task, target, &mut io).await;
        self.outcome(passed && self.kept(id))
    }
}

/// A task of a run, as the client sees it: its log, its artifacts, and the artifacts of the rest
/// of its run.
struct BossTask<'a> {
    r: &'a Running,
    id: Uuid,
    // What the task shows the boss when it fetches artifacts. Good for as long
    // as this lives, which is as long as the task runs.
    token: Option<String>,
    // What its log must not show: the secrets it was given (see hidden()).
    hidden: Vec<String>,
    // The url of the repo the run's pipeline is in, credentials included.
    repo: Option<String>,
    // The rebased commit the task runs on, when AUTO_REBASE rebased the run.
    commit: Option<String>,
}

impl<'a> BossTask<'a> {
    fn new(r: &'a Running, id: Uuid) -> Self {
        // Without a token (no randomness to be had) the task acts as logged out.
        let token = auth::new_token().ok().map(|auth::Token { token, hash }| {
            lock(&r.boss.task_tokens).insert(hash);
            token
        });
        let repo = match r.boss.pipedef(&r.run.pipeline) {
            Ok(Pipedef::Repo(repo)) => Some(repo.url().to_string()),
            _ => None,
        };
        let commit = lock(&r.rebased).clone();
        BossTask {
            r,
            id,
            token,
            hidden: vec![],
            repo,
            commit,
        }
    }
}

impl Drop for BossTask<'_> {
    fn drop(&mut self) {
        if let Some(token) = &self.token {
            lock(&self.r.boss.task_tokens).remove(&auth::token_hash(token));
        }
    }
}

impl client::TaskIo for BossTask<'_> {
    fn log_line(&mut self, mut line: LogLine) {
        line.line = mask(line.line, &self.hidden);
        self.r.boss.log_line(self.id, line);
    }

    fn secrets(&mut self, names: &[String]) -> Result<BTreeMap<String, String>, String> {
        let found = self.r.boss.db().secrets_named(names).map_err(text)?;
        let missing: Vec<&str> = (names.iter())
            .filter(|name| !found.contains_key(*name))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "the boss has no secret {}: add it on the Secrets page",
                missing.join(", ")
            ));
        }
        self.hidden = hidden(found.values());
        Ok(found)
    }

    fn playwright_trace(&mut self, trace: String) {
        let task = self.id;
        self.r.boss.record_or_log(task, "Playwright trace", |db| {
            db.set_playwright_trace(task, &trace)?;
            Ok(Event::PlaywrightTrace { task, trace })
        });
    }

    fn artifact(&self, image: &ArtifactImage) -> Result<PathBuf, String> {
        // As the db has it now: the tasks that published it ran after this run started.
        let db = self.r.boss.db();
        let run = db.run(self.r.run.id).map_err(text)?;
        let run = run.ok_or_else(|| format!("run {} vanished", self.r.run.id))?;
        let ArtifactImage { task, name } = image;
        find_artifact(&db, &run, RunNamed::ThisRun, task, name)
    }

    fn outputs(&self) -> Result<PathBuf, String> {
        task_artifacts_dir(self.id).map_err(text)
    }

    fn saved(&mut self, artifact: Artifact) {
        let (task, boss) = (self.id, self.r.boss.clone());
        boss.record_or_log(task, "artifacts", |db| {
            db.add_artifact(task, &artifact)?;
            let artifact = artifact.clone();
            Ok(Event::Artifact { task, artifact })
        });
        // Reading gigabytes takes seconds, which the task does not wait for.
        tokio::task::spawn_blocking(move || boss.share_artifact(task, &artifact));
    }

    fn boss(&self) -> Option<client::FromBoss<'_>> {
        Some(client::FromBoss {
            run: &self.r.run,
            name: self.r.boss.tls.as_ref().map(|tls| tls.name.as_str()),
            port: self.r.boss.port,
            token: self.token.as_deref(),
            repo: self.repo.as_deref(),
            commit: self.commit.as_deref(),
            cancelled: self.r.cancelled.clone(),
        })
    }
}

/// What a log must not show of secrets with `values`: each value, and each line of one that has
/// several, since a task's output reaches the log a line at a time. Not lines too short to give
/// anything away, which would hide every brace of a log. Longest first, so a value inside another
/// leaves none of the longer one.
pub(super) fn hidden<'a>(values: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut hidden = vec![];
    for value in values {
        if !value.is_empty() {
            hidden.push(value.clone());
        }
        let lines = value.split(['\n', '\r']).map(str::trim);
        let worth = lines.filter(|line| line.chars().count() >= 4);
        hidden.extend(worth.map(str::to_string));
    }
    hidden.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    hidden.dedup();
    hidden
}

/// `text` with everything of `hidden` in it replaced by ***.
pub(super) fn mask(mut text: String, hidden: &[String]) -> String {
    for secret in hidden {
        text = text.replace(secret.as_str(), "***");
    }
    text
}

pub(super) async fn get_run(
    State(boss): State<Shared>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Run>, Failure> {
    find_run(&boss.db(), &id).map(Json)
}

/// Run `id`, which has to be a uuid the db knows.
pub(super) fn find_run(db: &Db, id: &str) -> Result<Run, Failure> {
    let id = parse_id(id)?;
    let run = db.run(id).map_err(internal)?;
    run.ok_or_else(|| not_found(format!("run {id}")))
}

/// What the views of run `id` show of it, drawn now, with the pipedef as the run's commit has it:
/// JSON for the results page: none for a pipedef that no longer loads. 422 when its source cannot
/// be read, or python does not answer.
pub(super) async fn get_views(
    State(boss): State<Shared>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, Failure> {
    let run = find_run(&boss.db(), &id)?;
    let source = load_source(&boss, &run.pipeline, run.commit.as_ref()).await?;
    let log = |task| boss.db().log(task).map(log_text).map_err(text);
    let views = pipedef::ask("views", &source.map_err(unprocessable)?, Some(&run), log).await;
    let headers = [(header::CONTENT_TYPE, "application/json")];
    Ok((headers, views.map_err(unprocessable)?).into_response())
}

fn log_text(lines: Vec<LogLine>) -> String {
    lines.into_iter().map(|l| l.line + "\n").collect()
}

pub(super) async fn run_events(
    State(boss): State<Shared>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, Failure> {
    let id = parse_id(&id)?;
    let snapshot = move |db: &Db| db.run(id).map(Vec::from_iter);
    let wanted = |run: &Run, event: &Event| event.run().is_some_and(|(_, id)| id == run.id);
    live(boss, &headers, snapshot, wanted)
}

/// A run of a pipeline and the one before it, to compare it with, for the results of a run older
/// than the newest ones `events` sends.
pub(super) async fn pipeline_run_events(
    State(boss): State<Shared>,
    headers: HeaderMap,
    AxumPath((pipeline, id)): AxumPath<(String, String)>,
) -> Result<Response, Failure> {
    let id = parse_id(&id)?;
    let snapshot = move |db: &Db| {
        let runs = db.run_and_before(&pipeline, id)?;
        Ok(Vec::from_iter((!runs.is_empty()).then_some(runs)))
    };
    let wanted = |runs: &Vec<Run>, event: &Event| {
        (event.run()).is_some_and(|(_, id)| runs.iter().any(|run| run.id == id))
    };
    live(boss, &headers, snapshot, wanted)
}

#[derive(Deserialize)]
pub(super) struct Before {
    // A task run of the history: the page of the ones older than it.
    before: Option<Uuid>,
}

/// A page of a task's history: every run of `pipeline` that had a task called `task`, RECENT_RUNS at
/// a time. One that never ran has an empty one if the pipedef has it, and is a 404 if not.
pub(super) async fn task_history_events(
    State(boss): State<Shared>,
    headers: HeaderMap,
    AxumPath((pipeline, task)): AxumPath<(String, String)>,
    Query(Before { before }): Query<Before>,
) -> Result<Response, Failure> {
    let shown = shown_pipeline(&boss, &pipeline).await;
    let defined = matches!(shown, Ok(Ok(shown)) if shown.task(&task).is_some());
    let snapshot = move |db: &Db| {
        let mut runs = db.task_history(&pipeline, &task, before, RECENT_RUNS + 1)?;
        if runs.is_empty() && !defined {
            return Ok(vec![]);
        }
        let older = runs.len() > RECENT_RUNS;
        runs.truncate(RECENT_RUNS);
        Ok(vec![HistorySnapshot {
            now: now(),
            pipeline: pipeline.clone(),
            task: task.clone(),
            newest: before.is_none(),
            runs,
            older,
        }])
    };
    let wanted = |history: &HistorySnapshot, event: &Event| {
        (event.run()).is_some_and(|(pipeline, _)| pipeline == history.pipeline)
    };
    live(boss, &headers, snapshot, wanted)
}

/// A task's whole log as plain text, for curl.
pub(super) async fn get_task_log(
    State(boss): State<Shared>,
    AxumPath(id): AxumPath<String>,
) -> Result<String, Failure> {
    let id = parse_id(&id)?;
    let db = boss.db();
    if db.task(id).map_err(internal)?.is_none() {
        return Err(not_found(format!("task {id}")));
    }
    db.log(id).map(log_text).map_err(internal)
}

pub(super) async fn task_events(
    State(boss): State<Shared>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, Failure> {
    let id = parse_id(&id)?;
    let snapshot = move |db: &Db| {
        let Some((run, worker)) = db.task(id)? else {
            return Ok(vec![]);
        };
        let Some(run) = db.run(run)? else {
            return Ok(vec![]);
        };
        let task = run.tasks.iter().find(|t| t.id == id);
        // A task a restart carried over shows the log and artifacts of the run that ran it.
        let carried = task.and_then(|t| t.carried_from);
        let ran = carried.unwrap_or(id);
        let earlier = carried.map(|from| db.task(from)).transpose()?;
        let carried_from = earlier.flatten().map(|(run, ..)| run);
        let deleted = db.deleted(ran)?;
        Ok(vec![TaskSnapshot {
            now: now(),
            run,
            carried_from,
            log_deleted: deleted.log,
            artifacts_deleted: deleted.artifacts,
            task: id,
            worker,
            lines: db.log(ran)?,
            artifacts: db.artifacts(ran)?,
            playwright_trace: db.playwright_trace(ran)?,
        }])
    };
    let wanted = |snapshot: &TaskSnapshot, event: &Event| match event {
        // Its run ends, or goes on: a task of it is put back to pending.
        Event::RunFinished { run, .. }
        | Event::TaskState {
            run,
            state: TaskState::Pending,
            ..
        } => *run == snapshot.run.id,
        _ => event.task() == Some(snapshot.task),
    };
    live(boss, &headers, snapshot, wanted)
}
