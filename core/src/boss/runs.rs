// Runs: starting them (by hand, by push, as restarts), running their stages and tasks, cancelling
// them, and what the pages ask about runs and tasks.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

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
/// short, keeping its id. It starts again from its first stage that has not passed, or from an
/// earlier one that starts a sandbox the rest need, gone with the restart (see resume_from). The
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
            let from = resume_from(&run, &pipeline).ok_or("a task failed".into());
            from.map(|from| (source, pipeline, from))
        }
        Ok(Ok(_)) => Err("its pipedef no longer has the stages and tasks it had".into()),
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
    let (source, pipeline, from) = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            let why = format!("{why}, and the run cannot go on: {e}");
            return end_run(&boss, &run, &why, link.as_deref()).await;
        }
    };
    for stage in run.stages.iter().skip(from) {
        for ran in &stage.tasks {
            // The stage runs again whole, but a task the run leaves out never ran.
            let left_out = ran.disabled && ran.state == TaskState::Skipped;
            if ran.state != TaskState::Pending && !left_out {
                rewind(&boss, &run, ran, &why).await;
            }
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

/// The stage an interrupted run goes on from: its first stage that has not passed, or an earlier
/// one that starts a sandbox of the pipeline's it needs (see restart_start). None once a task has
/// failed, or every one has passed: then the run is over.
pub(super) fn resume_from(run: &Run, pipeline: &Pipeline) -> Option<usize> {
    if run.tasks().any(|t| t.state == TaskState::Fail) {
        return None;
    }
    let not_passed = |stage: &StageRun| stage.tasks.iter().any(|ran| !ran.settled());
    let at = run.stages.iter().position(not_passed)?;
    Some(restart_start(pipeline, at, None).0)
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

/// `/api/restart/{run}[/{stage}[/{task}]]`: starts a new run of the pipeline at the commit `run`
/// tested, which runs `stage` (or only its `task`) and every stage after it again, and carries over
/// the results of the rest (see `carry_over`). No stage restarts all of it. Returns the new run.
pub(super) async fn restart(
    State(boss): State<Shared>,
    AxumPath(restart): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Json<Run>, Failure> {
    let mut parts = restart.split('/');
    let earlier = find_run(&boss.db(), parts.next().unwrap_or_default())?;
    let (stage, task) = (parts.next(), parts.next());
    let name = &earlier.pipeline;
    let (source, mut pipeline) = load_pipeline(&boss, name, earlier.commit.as_ref())
        .await?
        .map_err(unprocessable)?;
    // Restart Task of a task the run left out is how it is run, even while the rest of the run is
    // still going: its page offers Play then, and waiting for the run to end would leave it with
    // nothing to press. Any other restart still waits until the run is over.
    let left_out = stage
        .zip(task)
        .and_then(|(stage, task)| earlier.task(stage, task));
    let kicking = left_out.is_some_and(|ran| ran.disabled && ran.state == TaskState::Skipped);
    if earlier.state == RunState::Running && !kicking {
        let short = short_id(earlier.id);
        let why = format!("run {short} is still running. Restart it once it is over.");
        return Err(conflict(why));
    }
    let carried = carry_over(&earlier, &pipeline, stage, task)?;
    // The task Restart Task asks for, disabled or not, the new run does not leave out.
    if let Some(asked) = stage
        .zip(task)
        .and_then(|(stage, task)| pipeline.task_mut(stage, task))
    {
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
        let name = &ran.name;
        return Err(conflict(format!(
            "{stage}.{name} is not a skipped disabled task"
        )));
    }
    let before = run.stages.iter().take_while(|s| s.name != stage);
    if !before.flat_map(|s| &s.tasks).all(TaskRun::settled) {
        return Err(conflict(format!("a stage before {stage} did not pass")));
    }
    let (source, pipeline) = load_pipeline(&boss, &run.pipeline, run.commit.as_ref())
        .await?
        .map_err(unprocessable)?;
    if !lines_up(&run, &pipeline) {
        let why = "its pipedef no longer has the stages and tasks it had";
        return Err(unprocessable(why));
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
    let index = pipeline
        .stages
        .iter()
        .position(|s| s.name == stage)
        .unwrap();
    spawn(run_kicked(
        boss.clone(),
        run.clone(),
        pipeline,
        source,
        index,
        id,
    ));
    Ok(Json(run))
}

/// Runs task `id`, of stage `index`, which Play started in `run`, then notes it ended: once the
/// run's stages are done and no other such task is left, the run ends. Its stage runs again with
/// only it pending, so it runs as it would have in its stage, sandboxes included.
async fn run_kicked(
    boss: Shared,
    run: Run,
    pipeline: Pipeline,
    source: String,
    index: usize,
    id: Uuid,
) {
    let stage = &pipeline.stages[index];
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
    let mut stage_run = run.stages[index].clone();
    for task in &mut stage_run.tasks {
        if task.id != id && task.state == TaskState::Pending {
            task.state = TaskState::Skipped;
        }
    }
    match &stage.sandbox {
        Some(sandbox) => run_shared_stage(&r, stage, sandbox, &stage_run).await,
        None => run_parallel_stage(&r, &pipeline, index, stage, &stage_run).await,
    };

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
    // Its run is over: a sandbox of the pipeline's it left up stops now.
    let left = std::mem::take(&mut *lock(&r.spanning));
    for (_, up) in left {
        r.stop_sandbox(&up, None).await;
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

/// Where a restart from stage `at` (or of only its `task`) really starts. A sandbox of the
/// pipeline's lives only as long as its run, so whatever restarts needs every one of its sandboxes
/// built up again from the first stage that uses it: restarting from there, whole stages.
pub(super) fn restart_start<'a>(
    pipeline: &Pipeline,
    at: usize,
    task: Option<&'a str>,
) -> (usize, Option<&'a str>) {
    let first_use = |name: &str| {
        let uses = |s: &Stage| s.tasks.iter().any(|t| t.sandbox.as_deref() == Some(name));
        pipeline.stages.iter().position(uses)
    };
    let mut start = at;
    loop {
        // What restarts: from `start` on, but of stage `at` only `task`, while `start` is `at`.
        let mut needed = BTreeSet::new();
        for (index, stage) in pipeline.stages.iter().enumerate().skip(start) {
            let only = task.filter(|_| index == at && start == at);
            needed.extend(sandboxes(stage, only));
        }
        match needed.iter().filter_map(|n| first_use(n)).min() {
            Some(earliest) if earliest < start => start = earliest,
            _ => break,
        }
    }
    // A task that runs in a sandbox builds on the tasks before it there: they restart with it.
    let stage = pipeline.stages.get(at);
    let in_sandbox = stage.is_some_and(|s| !sandboxes(s, task).is_empty());
    match start == at && !(task.is_some() && in_sandbox) {
        true => (at, task),
        false => (start, None),
    }
}

/// The tasks of `earlier` a restart of `stage` (or of only its `task`) carries over instead of running
/// again, by (stage, task). Every stage before `stage` is carried over, so each of its tasks must
/// have passed: the stages after it ran on that result. So are the other tasks of `stage` when only
/// `task` restarts, unless the stage shares a sandbox, where each task builds on the one before and
/// the whole stage restarts. A task the pipedef has gained since runs, and so does the rest of a
/// shared stage it is in. No `stage` carries nothing over.
pub(super) fn carry_over(
    earlier: &Run,
    pipeline: &Pipeline,
    stage: Option<&str>,
    task: Option<&str>,
) -> Result<BTreeMap<(String, String), TaskRun>, Failure> {
    let mut carried = BTreeMap::new();
    let Some(stage) = stage else {
        return Ok(carried);
    };
    let pipeline_name = &earlier.pipeline;
    let Some(at) = pipeline.stages.iter().position(|s| s.name == stage) else {
        return Err(not_found(format!("stage {stage} in {pipeline_name}")));
    };
    if let Some(task) = task
        && pipeline.task(stage, task).is_none()
    {
        return Err(not_found(format!("task {stage}.{task} in {pipeline_name}")));
    }
    let (at, task) = restart_start(pipeline, at, task);
    for (index, this) in pipeline.stages.iter().enumerate().take(at + 1) {
        let mut carried_here = vec![];
        for t in &this.tasks {
            let Some(was) = earlier.task(&this.name, &t.name) else {
                continue;
            };
            if index == at {
                if task.is_some_and(|task| task != t.name) && was.state.is_over() {
                    carried_here.push(was);
                }
                continue;
            }
            if !was.settled() {
                let what = match was.state {
                    TaskState::Fail => "failed",
                    _ => "did not run",
                };
                let (stage_name, task_name, run) = (&this.name, &t.name, short_id(earlier.id));
                let why = format!(
                    "{stage_name}.{task_name} {what} in run {run}, so the stages after it have \
                     nothing to build on. Restart {stage_name} instead."
                );
                return Err(conflict(why));
            }
            carried_here.push(was);
        }
        // In a stage whose tasks build on each other in one sandbox, restarting one restarts them all.
        let all = carried_here.len() == this.tasks.len();
        let sequential = this.sandbox.as_ref().is_some_and(|s| !s.parallel);
        if sequential && !all {
            continue;
        }
        for was in carried_here {
            carried.insert((this.name.clone(), was.name.clone()), was.clone());
        }
    }
    Ok(carried)
}

/// Stages run one at a time, in the order the pipedef defines them. Once one fails, the rest are
/// skipped, but for the tasks whose needs all passed.
async fn execute_run(r: Running, pipeline: Pipeline, link: Option<String>) {
    let (name, commit) = (&r.run.pipeline, r.run.commit.as_ref());
    r.boss
        .report(name, commit, "pending", "running", link.as_deref())
        .await;
    let mut failed = false;
    // The run was created from this pipeline, so its stages and tasks line up one to one.
    for (index, (stage, stage_run)) in pipeline.stages.iter().zip(&r.run.stages).enumerate() {
        let tasks = || stage.tasks.iter().zip(&stage_run.tasks);
        // Tasks a restart carried over, or that ran before the run was resumed, keep their result,
        // and it counts.
        let held =
            (stage_run.tasks.iter()).all(|ran| ran.state == TaskState::Pending || ran.settled());
        if r.is_cancelled() {
            for (_, task_run) in tasks().filter(|(_, t)| t.state == TaskState::Pending) {
                r.skip(task_run.id).await;
            }
            continue;
        }
        // Read now: the run's tasks so far have ended since it began.
        let so_far = if failed {
            r.boss.db().run(r.run.id).ok().flatten()
        } else {
            None
        };
        let mut stage_run = stage_run.clone();
        for (task, task_run) in stage.tasks.iter().zip(&mut stage_run.tasks) {
            // Once a stage has failed, only the tasks whose needs all passed still run.
            let blocked = failed && !so_far.as_ref().is_some_and(|run| needs_passed(task, run));
            // Tasks the run leaves out are skipped at once, no worker, no failure.
            if task_run.state == TaskState::Pending && (blocked || task_run.disabled) {
                r.skip(task_run.id).await;
                task_run.state = TaskState::Skipped;
            }
        }
        let passed = match &stage.sandbox {
            Some(sandbox) => run_shared_stage(&r, stage, sandbox, &stage_run).await,
            None => run_parallel_stage(&r, &pipeline, index, stage, &stage_run).await,
        };
        failed |= !passed || !held;
    }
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
    // A failed or cancelled run leaves sandboxes up that later stages would have used, and so
    // may a disabled task Play started here.
    let left = std::mem::take(&mut *lock(&r.spanning));
    for (_, up) in left {
        r.stop_sandbox(&up, None).await;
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

/// Whether `task` needs tasks, and every one of them passed in `run`.
fn needs_passed(task: &Task, run: &Run) -> bool {
    let passed = |(stage, name): &(String, String)| {
        (run.task(stage, name)).is_some_and(|t| t.state == TaskState::Pass)
    };
    !task.needs.is_empty() && task.needs.iter().all(passed)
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
    fn is_cancelled(&self) -> bool {
        self.cancelled.borrow().is_some()
    }

    /// How a task that has just ended, and `passed` or not, ended: one cut short because its run was
    /// cancelled did not fail, and is skipped, like the tasks that never started. Taken as it ends,
    /// though it may be recorded later: a cancel then does not make a task that failed skipped.
    fn outcome(&self, passed: bool) -> TaskState {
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

    async fn end(&self, id: Uuid, state: TaskState) {
        self.boss.set_task_state(&self.run, id, state).await;
    }

    async fn skip(&self, id: Uuid) {
        self.end(id, TaskState::Skipped).await;
    }

    /// Ends task `id`, which could not run, saying why in its log.
    async fn refuse(&self, id: Uuid, why: String) {
        self.boss.log(id, why);
        self.end(id, self.outcome(false)).await;
    }

    /// Ends task `id`, which got no worker: skipped without a word if the run was cancelled while it
    /// waited, since it never started; else failed, saying why.
    async fn unclaimed(&self, id: Uuid, why: Unclaimed) {
        match why {
            Unclaimed::Cancelled => self.skip(id).await,
            Unclaimed::Refused(why) => self.refuse(id, why).await,
        }
    }

    /// Sandbox `name` for task `id`, on a slot of the worker it is up on, or of one `sandbox` names
    /// where it is started (that shows in the task's log).
    async fn bring_up(&self, id: Uuid, name: &str, sandbox: &Sandbox) -> Result<Up, Unclaimed> {
        let up_on = lock(&self.spanning)
            .get(name)
            .map(|up| up.worker.url.clone());
        let (named, labels) = match &up_on {
            Some(worker) => (Some(worker.as_str()), &[][..]),
            None => (sandbox.worker.as_deref(), &sandbox.labels[..]),
        };
        let worker = self.claim(id, named, labels).await?;
        let up = lock(&self.spanning).remove(name);
        let target = match up {
            Some(up) => up.target,
            None => {
                // The token lets the worker fetch an image that is an artifact of the run.
                let io = &mut BossTask::new(self, id);
                let started = client::start_sandbox(&worker, sandbox, io).await;
                started.map_err(Unclaimed::Refused)?
            }
        };
        Ok(Up {
            worker,
            target,
            last: id,
        })
    }

    /// Stops sandbox `up`, then ends its last task as it `ended` (None: it is recorded already, and
    /// stays as it ended), so no other task gets that task's slot while the sandbox still stops.
    /// Returns whether it stopped: one that will not is leaking worker resources, so the last task,
    /// whose log says why, fails, and its stage with it, if it passed. In a cancelled run it is
    /// skipped instead, like the rest: a worker that is restarting cannot stop anything, and takes
    /// its sandboxes with it.
    async fn stop_sandbox(&self, up: &Up, ended: Option<TaskState>) -> bool {
        let stopped = match client::stop_sandbox(&up.worker, &up.target).await {
            Ok(()) => true,
            Err(e) => {
                self.boss.log(up.last, e);
                false
            }
        };
        if let Some(ended) = ended {
            let state = match ended {
                TaskState::Pass if !stopped => self.outcome(false),
                ended => ended,
            };
            self.end(up.last, state).await;
        }
        stopped
    }

    /// Runs task `id`'s body on `worker` in `target`. Its outcome, for the caller to record.
    async fn run_task(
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

/// Every task gets a sandbox of its own, and they all run at the same time, but for the tasks of
/// each of the pipeline's sandboxes, which take turns in it (see run_in_sandbox). Those that ended
/// already (a restart carried them over, or they ran before the run was resumed) do not run again.
pub(super) async fn run_parallel_stage(
    r: &Running,
    pipeline: &Pipeline,
    index: usize,
    stage: &Stage,
    stage_run: &StageRun,
) -> bool {
    let mut tasks = JoinSet::new();
    // The tasks of each of the pipeline's sandboxes, in the order the stage defines them.
    let mut groups: BTreeMap<String, Vec<(Task, Uuid)>> = BTreeMap::new();
    for (task, task_run) in stage.tasks.iter().zip(&stage_run.tasks) {
        if task_run.state != TaskState::Pending {
            continue;
        }
        if let Some(name) = &task.sandbox {
            groups
                .entry(name.clone())
                .or_default()
                .push((task.clone(), task_run.id));
            continue;
        }
        let (r, stage, task, id) = (r.clone(), stage.name.clone(), task.clone(), task_run.id);
        tasks.spawn(async move {
            let worker = match r.claim(id, task.worker.as_deref(), &task.labels).await {
                Ok(worker) => worker,
                Err(e) => {
                    r.unclaimed(id, e).await;
                    return false;
                }
            };
            let mut io = BossTask::new(&r, id);
            let ran = client::execute_task(&worker, &r.source, &stage, None, &task, &mut io);
            let passed = ran.await && r.kept(id);
            drop(io);
            r.end(id, r.outcome(passed)).await;
            passed
        });
    }
    let ends_here = last_used_in(pipeline, &r.run, index);
    let mut passed = true;
    for (name, group) in groups {
        // Not returning: dropping `tasks` would abort the tasks started already.
        let Some(sandbox) = pipeline.sandboxes.get(&name).cloned() else {
            for (_, id) in group {
                r.refuse(id, format!("the pipeline has no sandbox {name}"))
                    .await;
            }
            passed = false;
            continue;
        };
        let last = ends_here.contains(&name);
        let (r, stage) = (r.clone(), stage.name.clone());
        tasks.spawn(async move { run_in_sandbox(&r, &stage, &name, &sandbox, &group, last).await });
    }
    while let Some(joined) = tasks.join_next().await {
        passed &= matches!(joined, Ok(true));
    }
    passed
}

/// The pipeline's sandboxes that are up, by name: tasks of several stages share them.
pub(super) type Spanning = Arc<Mutex<BTreeMap<String, Up>>>;

/// A sandbox of the pipeline's that is up: where, and the last task that used it, whose log shows
/// it stopping when a failed run has to.
pub(super) struct Up {
    pub(super) worker: WorkerClient,
    target: client::Target,
    last: Uuid,
}

/// The pipeline's sandboxes that no stage of `run` after stage `index` uses: they stop once it is
/// over. A task the run leaves out does not keep its sandbox up.
pub(super) fn last_used_in(pipeline: &Pipeline, run: &Run, index: usize) -> BTreeSet<String> {
    let used = |(stage, ran): (&Stage, &StageRun)| -> BTreeSet<String> {
        let runs = (stage.tasks.iter().zip(&ran.tasks)).filter(|(_, ran)| !ran.disabled);
        runs.filter_map(|(t, _)| t.sandbox.clone()).collect()
    };
    let mut stages = pipeline.stages.iter().zip(&run.stages).skip(index);
    let here = stages.next().map(used).unwrap_or_default();
    let later: BTreeSet<String> = stages.flat_map(used).collect();
    here.difference(&later).cloned().collect()
}

/// The pipeline's sandboxes the tasks of `stage` run in, or only its task `only`.
fn sandboxes(stage: &Stage, only: Option<&str>) -> BTreeSet<String> {
    let wanted = |t: &&Task| only.is_none_or(|only| t.name == only);
    let tasks = stage.tasks.iter().filter(wanted);
    tasks.filter_map(|t| t.sandbox.clone()).collect()
}

/// The tasks of one stage that run in sandbox `name` of the pipeline, one at a time, in order:
/// each builds on what the ones before it did, in this stage or an earlier one. Starts the sandbox
/// if no stage has yet (that shows in the log of the task that needs it first), and stops it when
/// this is the `last` stage to use it (that shows in the log of the last task that ran). One that
/// fails fails the stage, but the rest still run; one that cannot get the sandbox, or a cancel,
/// skips the rest. The tasks hold one slot of the worker: each takes it over from the one before,
/// whose end is recorded only then, or once the sandbox has stopped, so no other task gets the
/// worker in between.
async fn run_in_sandbox(
    r: &Running,
    stage: &str,
    name: &str,
    sandbox: &Sandbox,
    group: &[(Task, Uuid)],
    last: bool,
) -> bool {
    let mut passed = true;
    // Whether the sandbox would not come up: then none of the rest can run either.
    let mut down = false;
    // The sandbox, once a task here has run in it, and how that task ended. A failed task stops
    // none after it: they still run, in what it left.
    let mut ran: Option<(Up, TaskState)> = None;
    for (task, id) in group {
        let id = *id;
        if down || r.is_cancelled() {
            r.skip(id).await;
            continue;
        }
        let up = match ran.take() {
            Some((before, before_ended)) => {
                // Under the locks start_task_on needs, which ending the task before takes again.
                {
                    let (db, mut workers) = (r.boss.db(), lock(&r.boss.workers));
                    (r.boss).start_task_on(&db, &mut workers, &r.run, id, &before.worker.url);
                }
                r.end(before.last, before_ended).await;
                Ok(before)
            }
            None => r.bring_up(id, name, sandbox).await,
        };
        let mut up = match up {
            Ok(up) => up,
            Err(e) => {
                r.unclaimed(id, e).await;
                passed = false;
                down = true;
                continue;
            }
        };
        let ended = r.run_task(id, &up.worker, stage, task, &up.target).await;
        passed &= ended == TaskState::Pass;
        up.last = id;
        ran = Some((up, ended));
    }
    let Some((up, ended)) = ran else {
        // No task here ran in it, but an earlier stage may have started it.
        let up = last.then(|| lock(&r.spanning).remove(name)).flatten();
        let stopped = match up {
            Some(up) => r.stop_sandbox(&up, None).await,
            None => true,
        };
        return passed && stopped;
    };
    if last {
        return r.stop_sandbox(&up, Some(ended)).await && passed;
    }
    // A later stage takes it over.
    let id = up.last;
    lock(&r.spanning).insert(name.to_string(), up);
    r.end(id, ended).await;
    passed
}

/// The tasks share one sandbox. They run one at a time, in order, each building on the one before,
/// and a failed one fails the stage but stops none after it (see run_in_sandbox); or, in a
/// `parallel` stage, all at once. Tasks that ended already (see run_parallel_stage) do not run
/// again.
pub(super) async fn run_shared_stage(
    r: &Running,
    stage: &Stage,
    sandbox: &Sandbox,
    stage_run: &StageRun,
) -> bool {
    let fresh: Vec<(Task, Uuid)> = (stage.tasks.iter())
        .zip(&stage_run.tasks)
        .filter(|(_, task_run)| task_run.state == TaskState::Pending)
        .map(|(task, task_run)| (task.clone(), task_run.id))
        .collect();
    // No Sandbox of the pipeline's has a name with a space in it.
    let name = format!("stage {}", stage.name);
    if !sandbox.parallel {
        return run_in_sandbox(r, &stage.name, &name, sandbox, &fresh, true).await;
    }
    let Some(&(_, first)) = fresh.first() else {
        return true;
    };
    match r.bring_up(first, &name, sandbox).await {
        Ok(up) => run_together(r, &stage.name, &fresh, up).await,
        // Nothing can run when the sandbox cannot: the first task says why, and the rest are skipped.
        Err(e) => {
            r.unclaimed(first, e).await;
            for (_, id) in fresh.iter().skip(1) {
                r.skip(*id).await;
            }
            false
        }
    }
}

/// The tasks of a `parallel` stage, all at once in its sandbox, which is `up` already. Each holds a
/// slot of its worker while it runs (the first has one: it started the sandbox), so a
/// worker that takes fewer tasks at once runs them a few at a time, in the order the pipedef
/// defines them. A failed task fails the stage but stops none of the others. The last to end keeps
/// its slot until the sandbox has stopped, so no other task gets the worker while it still stops.
async fn run_together(r: &Running, stage: &str, tasks_here: &[(Task, Uuid)], mut up: Up) -> bool {
    let first = up.last;
    // The tasks that have yet to end. The last one ends once the sandbox has stopped.
    let left = Arc::new(AtomicUsize::new(tasks_here.len()));
    let mut tasks = JoinSet::new();
    let mut passed = true;
    for (task, id) in tasks_here {
        let id = *id;
        // One claim at a time, so slots go to the tasks in order, and a freed slot wakes one
        // waiting task rather than all of them.
        if id != first
            && let Err(e) = r.claim(id, Some(&up.worker.url), &[]).await
        {
            r.unclaimed(id, e).await;
            // The rest have ended: the stop shows in this one's log.
            if left.fetch_sub(1, Ordering::SeqCst) == 1 {
                up.last = id;
            }
            passed = false;
            continue;
        }
        let (r, stage, task, left) = (r.clone(), stage.to_string(), task.clone(), left.clone());
        let (worker, target) = (up.worker.clone(), up.target.clone());
        tasks.spawn(async move {
            let ended = r.run_task(id, &worker, &stage, &task, &target).await;
            let last = left.fetch_sub(1, Ordering::SeqCst) == 1;
            if !last {
                r.end(id, ended).await;
            }
            (id, ended, last)
        });
    }
    // Its stop shows in the log of the last task to end, or to fail to start.
    let mut last_ended = None;
    while let Some(joined) = tasks.join_next().await {
        let Ok((id, ended, is_last)) = joined else {
            passed = false;
            continue;
        };
        passed &= ended == TaskState::Pass;
        if is_last {
            up.last = id;
            last_ended = Some(ended);
        }
    }
    r.stop_sandbox(&up, last_ended).await && passed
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
