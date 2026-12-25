// Runs: starting them (by hand, by push, as restarts), running their stages and tasks, cancelling
// them, and what the pages ask about runs and tasks.

use super::*;

pub(super) struct Going {
    pub(super) run: Arc<Run>,
    // Set to the reason to cancel the run.
    pub(super) cancel: watch::Sender<Option<String>>,
    // Cancelled because a worker it uses is restarting: once stopped, it resumes (see resume).
    pub(super) interrupted: bool,
    pub(super) spanning: Spanning,
    // Disabled tasks Play started in this run, still to end. The run is not over while one is.
    pub(super) kicks: usize,
    // Changes whenever one of them ends.
    pub(super) kicked: watch::Sender<usize>,
    // Whether the run's stages are all done, so the last kick ends the run.
    pub(super) stages_done: bool,
}

impl Going {
    pub(super) fn new(run: Arc<Run>) -> Going {
        Going {
            run,
            cancel: watch::channel(None).0,
            interrupted: false,
            spanning: Spanning::default(),
            kicks: 0,
            kicked: watch::channel(0).0,
            stages_done: false,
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
        // Showing it enrolls the workers it names.
        if let Ok(pipeline) = &pipeline {
            for url in pipeline.workers() {
                if let Err(e) = boss.enroll(url, None) {
                    eprintln!("could not add worker {url}: {e}");
                }
            }
        }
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
    begin_run(&boss, &name, loaded, commit, &BTreeMap::new(), link).map(Json)
}

/// Where people see pipeline `name`, as the one who called us reached us.
fn link(boss: &Boss, headers: &HeaderMap, name: &str) -> Option<String> {
    (boss.origin(headers).ok()).map(|origin| format!("{origin}/pipeline/{name}"))
}

/// Starts a run of pipeline `name`, parsed from `source`, at `commit`, carrying over the `carried`
/// tasks of an earlier run. The forge links to the pipeline at `link`, when known.
pub(super) fn begin_run(
    boss: &Shared,
    name: &str,
    (source, pipeline): (String, Pipeline),
    commit: Option<Commit>,
    carried: &BTreeMap<(String, String), TaskRun>,
    link: Option<String>,
) -> Result<Run, Failure> {
    for url in pipeline.workers() {
        if let Err(e) = boss.enroll(url, None) {
            eprintln!("could not add worker {url}: {e}");
        }
    }
    let run = boss
        .record(|db| {
            let run = db.insert_run(name, &pipeline, commit, carried)?;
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
    let running = Running {
        boss: boss.clone(),
        cancelled: this.cancel.subscribe(),
        spanning: this.spanning.clone(),
        run,
        source: source.into(),
        holds: Holds::default(),
    };
    running.hold_where_it_ran();
    spawn(execute_run(running, pipeline, link));
}

/// Goes on with run `id` after `why` (a restart of the boss, or of a worker it uses) cut it
/// short, keeping its id. Every task that has not passed runs again, with those that built up a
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
        // What the restart cut short, and what was still to come, the cancel ends.
        for task in run.tasks() {
            if matches!(task.state, TaskState::Running | TaskState::Pending) {
                boss.set_task_state(&run, task.id, TaskState::Skipped).await;
            }
        }
        return finish(&boss, &run, Some(&reason), false, link.as_deref()).await;
    }
    let (source, pipeline, again) = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            let why = format!("{why}, and the run cannot go on: {e}");
            return end_run(&boss, &run, &why, link.as_deref()).await;
        }
    };
    for (ran, _) in run.tasks().zip(again).filter(|(_, again)| *again) {
        // A task the run leaves out never ran.
        let left_out = ran.disabled && ran.state == TaskState::Skipped;
        if ran.state != TaskState::Pending && !left_out {
            rewind(&boss, &run, ran, &why).await;
        }
    }
    let Some(run) = read() else { return };
    go(&boss, &mut lock(&boss.going), run, pipeline, source, link);
}

/// Whether `run` has the stages and tasks `pipeline` has, in the same order.
fn lines_up(run: &Run, pipeline: &Pipeline) -> bool {
    let same = |(ran, defined): (&StageRun, &Stage)| {
        let names = ran.tasks.iter().map(|t| &t.name);
        ran.name == defined.name && names.eq(defined.tasks.iter().map(|t| &t.name))
    };
    run.stages.len() == pipeline.stages.len() && run.stages.iter().zip(&pipeline.stages).all(same)
}

/// Which tasks of an interrupted run run again, by their place in it: those that have not passed,
/// and what goes with them (see Graph::runs_again). None once a task has failed, or every one has
/// passed: then the run is over.
pub(super) fn resume_from(run: &Run, pipeline: &Pipeline) -> Option<Vec<bool>> {
    if run.tasks().any(|t| t.state == TaskState::Fail) || run.tasks().all(TaskRun::settled) {
        return None;
    }
    let unsettled = run.tasks().map(|ran| !ran.settled()).collect();
    Some(Graph::new(pipeline).runs_again(unsettled))
}

/// Puts `task` of `run` back to pending, to run again: its artifacts go, its log stays and says
/// `why`.
async fn rewind(boss: &Boss, run: &Run, task: &TaskRun, why: &str) {
    // Files first, as retention does: should forgetting them fail, nothing refers to them anyway.
    delete_artifact_files(task.id);
    boss.record_surely(&format!("task {} as pending", task.id), |db| {
        db.rewind_task(task.id)?;
        Ok(Event::TaskState {
            pipeline: run.pipeline.clone(),
            run: run.id,
            task: task.id,
            state: TaskState::Pending,
            at: now(),
        })
    })
    .await;
    // A carried task's start is the earlier run's: here it never ran.
    if task.started.is_some() && task.carried_from.is_none() {
        let line = format!("{why}: running this again");
        boss.log(task.id, line);
    }
}

/// Ends `run`, which will not go on. A task the restart cut short fails, its log saying `why`, so
/// a failed run shows where it failed; the tasks still to come are skipped. The run passed if every
/// task did, or the run left it out.
async fn end_run(boss: &Boss, run: &Run, why: &str, link: Option<&str>) {
    for task in run.tasks() {
        // Started here, and neither passed nor failed: running, or skipped once a worker restarted.
        let cut_short = matches!(task.state, TaskState::Running | TaskState::Skipped)
            && task.started.is_some()
            && task.carried_from.is_none();
        if cut_short {
            boss.log(task.id, why.to_string());
            boss.set_task_state(run, task.id, TaskState::Fail).await;
        } else if task.state == TaskState::Pending {
            boss.set_task_state(run, task.id, TaskState::Skipped).await;
        }
    }
    let passed = run.tasks().all(TaskRun::settled);
    finish(boss, run, None, passed, link).await;
}

/// Records that `run` is over, cancelled for `reason` or else passed or failed, and tells the forge.
async fn finish(boss: &Boss, run: &Run, reason: Option<&str>, passed: bool, link: Option<&str>) {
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
        let run = begin_run(&boss, &name, loaded, at, &BTreeMap::new(), link)?;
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

/// `/api/restart/{run}[/{stage}/{task}]`: starts a new run of the pipeline at the commit `run`
/// tested, which runs `task` and every task that depends on it again, and carries over the results
/// of the rest (see `carry_over`). No task restarts all of it. Returns the new run.
pub(super) async fn restart(
    State(boss): State<Shared>,
    AxumPath(restart): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Json<Run>, Failure> {
    let mut parts = restart.split('/');
    let earlier = find_run(&boss.db(), parts.next().unwrap_or_default())?;
    let asked = match (parts.next(), parts.next()) {
        (None, _) => None,
        (Some(stage), Some(task)) => Some((stage, task)),
        (Some(stage), None) => return Err(not_found(format!("task in {stage} to restart"))),
    };
    let name = &earlier.pipeline;
    let (source, mut pipeline) = load_pipeline(&boss, name, earlier.commit.as_ref())
        .await?
        .map_err(unprocessable)?;
    // Restart Task of a task the run left out is how it is run, even while the rest of the run is
    // still going: its page offers Play then, and waiting for the run to end would leave it with
    // nothing to press. Any other restart still waits until the run is over.
    let left_out = asked.and_then(|(stage, task)| earlier.task(stage, task));
    let kicking = left_out.is_some_and(|ran| ran.disabled && ran.state == TaskState::Skipped);
    if earlier.state == RunState::Running && !kicking {
        let short = short_id(earlier.id);
        let why = format!("run {short} is still running. Restart it once it is over.");
        return Err(conflict(why));
    }
    let carried = carry_over(&earlier, &pipeline, asked)?;
    // The task Restart Task asks for, disabled or not, the new run does not leave out.
    if let Some(asked) = asked.and_then(|(stage, task)| pipeline.task_mut(stage, task)) {
        asked.disabled = false;
    }
    let link = link(&boss, &headers, name);
    begin_run(
        &boss,
        name,
        (source, pipeline),
        earlier.commit,
        &carried,
        link,
    )
    .map(Json)
}

/// Play on a skipped disabled task's page, POST /api/start-task/{task}: starts that task in place,
/// in its own run, whether or not the run is still going, instead of starting a new run. Returns
/// the run.
pub(super) async fn start_disabled(
    State(boss): State<Shared>,
    AxumPath(task): AxumPath<String>,
) -> Result<Json<Run>, Failure> {
    let id = parse_id(&task)?;
    let (run_id, stage, _) = boss
        .db()
        .task(id)
        .map_err(internal)?
        .ok_or_else(|| not_found(format!("task {task}")))?;
    let run = find_run(&boss.db(), &run_id.to_string())?;
    let ran = run
        .tasks()
        .find(|t| t.id == id)
        .cloned()
        .ok_or_else(|| not_found(format!("task {task}")))?;
    if !(ran.disabled && ran.state == TaskState::Skipped) {
        let name = task_label(&stage, &ran.name);
        return Err(conflict(format!("{name} is not a skipped disabled task")));
    }
    let (source, pipeline) = load_pipeline(&boss, &run.pipeline, run.commit.as_ref())
        .await?
        .map_err(unprocessable)?;
    if !lines_up(&run, &pipeline) {
        let why = "its pipedef no longer has the tasks it had";
        return Err(unprocessable(why));
    }
    {
        let graph = Graph::new(&pipeline);
        let tasks: Vec<&TaskRun> = run.tasks().collect();
        let at = tasks.iter().position(|t| t.id == id).unwrap_or_default();
        let needs = graph.needs.get(at).into_iter().flatten();
        let mut needed = needs.filter_map(|&n| tasks.get(n));
        if let Some(missing) = needed.find(|t| t.state != TaskState::Pass) {
            return Err(conflict(format!(
                "{} depends on {}, which has not passed",
                ran.name, missing.name
            )));
        }
        // Its own sandbox would lack what they did to the one they ran in.
        if !graph.built_on(at).is_empty() {
            return Err(conflict(format!(
                "{} builds on what other tasks did in its Sandbox: Restart Task runs them all",
                ran.name
            )));
        }
    }
    let reopened = run.state != RunState::Running;
    {
        let mut going = lock(&boss.going);
        if !reopened && !going.contains_key(&run.id) {
            return Err(conflict(format!("run {} is ending", short_id(run.id))));
        }
        let this = going
            .entry(run.id)
            .or_insert_with(|| Going::new(Arc::new(run.clone())));
        this.kicks += 1;
        this.stages_done |= reopened;
    }
    if reopened {
        // Running again, as a run the boss restarted is until it goes on.
        boss.record_surely(&format!("run {} as running", run.id), |db| {
            db.set_run_state(run.id, RunState::Running)?;
            Ok(Event::RunFinished {
                pipeline: run.pipeline.clone(),
                run: run.id,
                state: RunState::Running,
            })
        })
        .await;
    }
    // Pending, and no longer left out: a boss restart meanwhile runs it, as one it started.
    boss.record_surely(&format!("task {id} as pending"), |db| {
        db.rewind_task(id)?;
        db.set_task_disabled(id, false)?;
        Ok(Event::TaskState {
            pipeline: run.pipeline.clone(),
            run: run.id,
            task: id,
            state: TaskState::Pending,
            at: now(),
        })
    })
    .await;
    let run = find_run(&boss.db(), &run_id.to_string())?;
    spawn(run_kicked(boss.clone(), run.clone(), pipeline, source, id));
    Ok(Json(run))
}

/// Runs task `id`, which Play started in `run`, then notes it ended: once the run's other tasks
/// are done and no other such task is left, the run ends. It runs as it would have in the run, but
/// for a Sandbox, of which it gets one of its own.
async fn run_kicked(boss: Shared, run: Run, pipeline: Pipeline, source: String, id: Uuid) {
    let (cancelled, spanning) = {
        let going = lock(&boss.going);
        let this = going.get(&run.id);
        (
            this.map(|g| g.cancel.subscribe()),
            this.map(|g| g.spanning.clone()).unwrap_or_default(),
        )
    };
    let r = Running {
        boss: boss.clone(),
        cancelled: cancelled.unwrap_or_else(|| watch::channel(None).1),
        spanning,
        run: Arc::new(run.clone()),
        source: source.into(),
        holds: Holds::default(),
    };
    // The run's other tasks are not this schedule's to start.
    let states = run.tasks().map(|task| match task.state {
        TaskState::Pending if task.id != id => TaskState::Skipped,
        state => state,
    });
    let prefix = format!("play {id} ");
    Schedule::new(&r, &pipeline, states.collect(), prefix)
        .run()
        .await;

    let (done, interrupted) = {
        let mut going = lock(&boss.going);
        let Some(this) = going.get_mut(&run.id) else {
            return;
        };
        this.kicks -= 1;
        this.kicked.send_modify(|n| *n += 1);
        let done = this.stages_done && this.kicks == 0;
        let interrupted = this.interrupted;
        if done && !interrupted {
            going.remove(&run.id);
        }
        (done, interrupted)
    };
    if !done {
        return;
    }
    let reason = r.cancelled.borrow().clone();
    if interrupted {
        spawn(resume(
            boss.clone(),
            run.id,
            reason.unwrap_or_default(),
            None,
        ));
        return;
    }
    let Some(run) = boss.db().run(run.id).ok().flatten() else {
        return;
    };
    let passed = run.tasks().all(TaskRun::settled);
    finish(&boss, &run, reason.as_deref(), passed, None).await;
}

/// The tasks of `earlier` a restart of only task `asked`, by (stage, task), carries over instead of
/// running again: all but the ones that run again with it (see Graph::runs_again). What it depends
/// on must have passed. A task the pipedef has gained since runs. Without `asked`, nothing is
/// carried over.
pub(super) fn carry_over(
    earlier: &Run,
    pipeline: &Pipeline,
    asked: Option<(&str, &str)>,
) -> Result<BTreeMap<(String, String), TaskRun>, Failure> {
    let mut carried = BTreeMap::new();
    let Some((stage, task)) = asked else {
        return Ok(carried);
    };
    let graph = Graph::new(pipeline);
    let named: Vec<(&str, &str)> = (pipeline.stages.iter())
        .flat_map(|s| s.tasks.iter().map(|t| (s.name.as_str(), t.name.as_str())))
        .collect();
    if !named.contains(&(stage, task)) {
        let what = task_label(stage, task);
        return Err(not_found(format!("task {what} in {}", earlier.pipeline)));
    }
    let asked: Vec<bool> = named.iter().map(|name| *name == (stage, task)).collect();
    let behind = graph.behind(&asked);
    let again = graph.runs_again(asked);
    for ((stage, name), (again, behind)) in named.iter().zip(again.iter().zip(behind)) {
        let Some(was) = earlier.task(stage, name).filter(|_| !again) else {
            continue;
        };
        if behind && was.state != TaskState::Pass {
            let what = match was.state {
                TaskState::Fail => "failed",
                _ => "did not run",
            };
            let (label, run) = (task_label(stage, name), short_id(earlier.id));
            let why = format!(
                "{label} {what} in run {run}, so {task} has nothing to build on. Restart {label} \
                 instead."
            );
            return Err(conflict(why));
        }
        if was.state.is_over() {
            carried.insert((stage.to_string(), name.to_string()), was.clone());
        }
    }
    Ok(carried)
}

/// Runs the run's tasks (see Schedule), but for the ones a restart carried over, or that ran before
/// the run was resumed: they keep their result, and it counts. Then ends the run.
async fn execute_run(r: Running, pipeline: Pipeline, link: Option<String>) {
    let (name, commit) = (&r.run.pipeline, r.run.commit.as_ref());
    r.boss
        .report(name, commit, "pending", "running", link.as_deref())
        .await;
    let mut states = vec![];
    for task in r.run.tasks() {
        // Tasks the run leaves out are skipped at once, no worker, no failure.
        let left_out = task.disabled && task.state == TaskState::Pending;
        if left_out {
            r.skip(task.id).await;
        }
        states.push(match left_out {
            true => TaskState::Skipped,
            false => task.state,
        });
    }
    let ended = Schedule::new(&r, &pipeline, states, String::new())
        .run()
        .await;
    let settled = |(task, state): (&TaskRun, TaskState)| {
        state == TaskState::Pass || (task.disabled && state == TaskState::Skipped)
    };
    let mut failed = !r.run.tasks().zip(ended).all(settled);
    let (boss, run) = (&r.boss, &*r.run);
    // A disabled task Play started in this run may still be going: the run ends with it.
    let mut kicked = lock(&boss.going)
        .get(&run.id)
        .map(|this| this.kicked.subscribe());
    while let Some(ends) = &mut kicked {
        {
            let mut going = lock(&boss.going);
            match going.get_mut(&run.id) {
                Some(this) if this.kicks > 0 && !this.interrupted => this.stages_done = true,
                _ => break,
            }
        }
        if ends.changed().await.is_err() {
            break;
        }
    }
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
    // A disabled task Play started here counts, once it has ended, as any task that ran.
    if let Some(run) = boss.db().run(run.id).ok().flatten() {
        failed |= !run.tasks().all(TaskRun::settled);
    }
    finish(boss, run, reason.as_deref(), !failed, link.as_deref()).await;
}

/// What every task of a run needs to run: the boss, the run, the pipedef's source, the run's
/// cancel, and the pipeline's sandboxes that are up. Cloned into each task, cheaply.
#[derive(Clone)]
pub(super) struct Running {
    pub(super) boss: Shared,
    pub(super) run: Arc<Run>,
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

    /// Ends task `id`, which could not run, saying why in its log.
    pub(super) async fn refuse(&self, id: Uuid, why: String) {
        self.boss.log(id, why);
        self.end(id, self.outcome(false)).await;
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
    pub(super) async fn run_alone(&self, id: Uuid, stage: &str, task: &Task) -> TaskState {
        let worker = match self.claim(id, task.worker.as_deref(), &task.labels).await {
            Ok(worker) => worker,
            Err(why) => return self.unclaimed(id, why).await,
        };
        let mut io = BossTask::new(self, id);
        let ran = client::execute_task(&worker, &self.source, stage, None, task, &mut io);
        let passed = ran.await && self.kept(id);
        drop(io);
        let state = self.outcome(passed);
        self.end(id, state).await;
        state
    }

    /// Sandbox `name` for task `id`, on a slot of the worker it is up on, or of one `sandbox` names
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
        let named = sandbox.worker.as_deref();
        let worker = self.claim(id, named, &sandbox.labels).await?;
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

    /// Stops sandbox `up`, then ends its last task as it `ended` (None: it is recorded already, and
    /// stays as it ended), so no other task gets that task's slot while the sandbox still stops.
    /// Returns how that task ended. A sandbox that will not stop is leaking worker resources, so the
    /// task, whose log says why, fails if it passed. In a cancelled run it is skipped instead, like
    /// the rest: a worker that is restarting cannot stop anything, and takes its sandboxes with it.
    pub(super) async fn stop_sandbox(
        &self,
        up: &Up,
        ended: Option<TaskState>,
    ) -> Option<TaskState> {
        let stopped = match client::stop_sandbox(&up.worker, &up.target).await {
            Ok(()) => true,
            Err(e) => {
                self.boss.log(up.last, e);
                false
            }
        };
        let state = match ended? {
            TaskState::Pass if !stopped => self.outcome(false),
            ended => ended,
        };
        self.end(up.last, state).await;
        Some(state)
    }

    /// Runs task `id`'s body on `worker` in `target`. Its outcome, for the caller to record.
    pub(super) async fn run_task(
        &self,
        id: Uuid,
        worker: &WorkerClient,
        stage: &str,
        task: &Task,
        target: &client::Target,
    ) -> TaskState {
        let mut io = BossTask::new(self, id);
        let passed = client::run_task(worker, &self.source, stage, task, target, &mut io).await;
        self.outcome(passed && self.kept(id))
    }
}

/// A task of a run, as the client sees it: its log, its artifacts, and the artifacts of the rest
/// of its run.
struct BossTask<'a> {
    r: &'a Running,
    id: Uuid,
    // What the task shows the boss when it fetches its checkout and artifacts. Good for as long
    // as this lives, which is as long as the task runs.
    token: Option<String>,
    // What its log must not show: the secrets it was given (see hidden()).
    hidden: Vec<String>,
}

impl<'a> BossTask<'a> {
    fn new(r: &'a Running, id: Uuid) -> Self {
        // Without a token (no randomness to be had) the task acts as logged out.
        let token = auth::new_token().ok().map(|auth::Token { token, hash }| {
            lock(&r.boss.task_tokens).insert(hash);
            token
        });
        BossTask {
            r,
            id,
            token,
            hidden: vec![],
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

    fn tests(&mut self, tests: Tests, failures: Vec<String>) {
        self.r.boss.record_or_log(self.id, "test counts", |db| {
            db.set_tests(self.id, tests, &failures)?;
            Ok(Event::TaskTests {
                pipeline: self.r.run.pipeline.clone(),
                run: self.r.run.id,
                task: self.id,
                tests,
                failures,
            })
        });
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
        let ArtifactImage { stage, task, name } = image;
        find_artifact(&db, &run, RunNamed::ThisRun, stage, task, name)
    }

    fn outputs(&self) -> Result<PathBuf, String> {
        task_artifacts_dir(self.id).map_err(text)
    }

    fn saved(&mut self, artifact: Artifact) {
        let task = self.id;
        self.r.boss.record_or_log(task, "artifacts", |db| {
            db.add_artifact(task, &artifact)?;
            Ok(Event::Artifact { task, artifact })
        });
    }

    fn boss(&self) -> Option<client::FromBoss<'_>> {
        Some(client::FromBoss {
            run: &self.r.run,
            name: self.r.boss.tls.as_ref().map(|tls| tls.name.as_str()),
            port: self.r.boss.port,
            token: self.token.as_deref(),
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
/// JSON for the results page. 422 when the pipedef does not get that far.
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

/// The files of the commit run `id` tests, as a tar stream, for its tasks to run in.
pub(super) async fn get_source(
    State(boss): State<Shared>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, Failure> {
    let id = parse_id(&id)?;
    let source = boss.db().run_source(id).map_err(internal)?;
    let (pipeline, commit) = source.ok_or_else(|| not_found(format!("run {id}")))?;
    let commit = commit.ok_or_else(|| not_found(format!("commit: run {id} tests none")))?;
    let Ok(Pipedef::Repo(repo)) = boss.pipedef(&pipeline) else {
        return Err(not_found(format!("repo: pipeline {pipeline} is in none")));
    };
    tar_response(&mut repo.archive(&commit.sha).map_err(internal)?)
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
        let Some((run, stage, worker)) = db.task(id)? else {
            return Ok(vec![]);
        };
        let Some(run) = db.run(run)? else {
            return Ok(vec![]);
        };
        let Some(task) = run.tasks().find(|t| t.id == id).cloned() else {
            return Ok(vec![]);
        };
        // A task a restart carried over shows the log and artifacts of the run that ran it.
        let ran = task.carried_from.unwrap_or(id);
        let earlier = task.carried_from.map(|from| db.task(from)).transpose()?;
        let carried_from = earlier.flatten().map(|(run, ..)| run);
        let deleted = db.deleted(ran)?;
        Ok(vec![TaskSnapshot {
            now: now(),
            run,
            carried_from,
            log_deleted: deleted.log,
            artifacts_deleted: deleted.artifacts,
            stage,
            task,
            worker,
            lines: db.log(ran)?,
            artifacts: db.artifacts(ran)?,
            failures: db.failures(ran)?,
            playwright_trace: db.playwright_trace(ran)?,
        }])
    };
    let wanted = |snapshot: &TaskSnapshot, event: &Event| match event {
        Event::RunFinished { run, .. } => *run == snapshot.run.id,
        _ => event.task() == Some(snapshot.task.id),
    };
    live(boss, &headers, snapshot, wanted)
}
