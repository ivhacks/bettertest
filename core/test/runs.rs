// Tests of boss/runs.rs: tasks that share a sandbox, and runs a forge's pushes start, against
// stand-in workers and a stand-in forge. A child of the boss's tests (see the #[path] in test/boss.rs), so it reaches what the boss keeps private.

use super::*;
use axum::extract::Multipart;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use std::{path::Path, process::Command};

#[path = "schedule.rs"]
mod schedule_tests;

type Calls = Arc<Mutex<Vec<String>>>;

/// A stand-in worker for sandboxed tasks. It starts containers c1, c2…, answers each start-task with
/// the next of `exits`, and deleting a container with `stop`. `calls` is what it was asked, in order.
async fn sandbox_worker(exits: Vec<i32>, stop: StatusCode) -> (String, Calls) {
    let calls: Calls = Arc::default();
    let exits = Arc::new(Mutex::new(exits.into_iter()));
    let started = Arc::new(AtomicUsize::new(0));
    let (heard, heard_start, heard_stop) = (calls.clone(), calls.clone(), calls.clone());
    let start_container = move || async move {
        let id = format!("c{}", started.fetch_add(1, Ordering::SeqCst) + 1);
        lock(&heard_start).push(format!("start {id}"));
        Json(json!({ "id": id }))
    };
    let start_task = move |mut form: Multipart| async move {
        let (mut task, mut target) = (String::new(), String::new());
        while let Some(field) = form.next_field().await.unwrap() {
            let name = field.name().unwrap_or_default().to_string();
            let value = field.text().await.unwrap();
            match name.as_str() {
                "task" => task = value,
                "target" => target = value,
                _ => {}
            }
        }
        lock(&heard).push(format!("{task} in {target}"));
        let code = lock(&exits).next().unwrap_or(0);
        let body = format!("event: exit\ndata: {code}\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let delete = move |AxumPath(id): AxumPath<String>| async move {
        lock(&heard_stop).push(format!("stop {id}"));
        (stop, "docker rm failed")
    };
    let app = Router::new()
        .route("/start-container", post(start_container))
        .route("/start-task", post(start_task))
        .route("/container/{id}", axum::routing::delete(delete));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, calls)
}

/// Runs `source`, a pipedef whose tasks ask for label x86, on the worker at `url`, which has it, to
/// its end. The run as the db has it then.
async fn run_to_end(url: &str, source: &str) -> (Shared, Run) {
    run_to_end_on(url, 4, source).await
}

/// run_to_end, on a worker that takes `capacity` tasks at once.
async fn run_to_end_on(url: &str, capacity: u32, source: &str) -> (Shared, Run) {
    let boss = boss(workers(&[(url, &["x86"], 0, capacity)]));
    let run = run_with(&boss, source).await;
    (boss, run)
}

/// run_to_end, by `boss`.
async fn run_with(boss: &Shared, source: &str) -> Run {
    let file = std::env::temp_dir().join(format!("sandboxes-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (source, pipeline) = runs::load_pipeline(boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let mut events = boss.events.subscribe();
    let run = begin_run(
        boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    finished(&mut events, run.id).await;
    fs::remove_file(&file).unwrap();
    boss.db().run(run.id).unwrap().unwrap()
}

fn states(run: &Run) -> Vec<(String, TaskState)> {
    run.tasks
        .iter()
        .map(|t| (t.name.clone(), t.state))
        .collect()
}

fn named(states: &[(&str, TaskState)]) -> Vec<(String, TaskState)> {
    states.iter().map(|(n, s)| (n.to_string(), *s)).collect()
}

const SHARED: &str = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\", independent=True)


@task(sandbox=BOX)
def push():
    pass


@task(sandbox=BOX)
def smoke():
    pass


@task(sandbox=BOX)
def check():
    pass
";

/// An independent sandbox's tasks run one at a time. A failed one fails the run, but the others
/// still run, each ending with its own result.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_sandbox_runs_every_task_after_a_failure() {
    let (url, calls) = sandbox_worker(vec![0, 1, 0], StatusCode::NO_CONTENT).await;
    let (boss, run) = run_to_end(&url, SHARED).await;
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(
        states(&run),
        named(&[("push", Pass), ("smoke", Fail), ("check", Pass)])
    );
    assert_eq!(
        *lock(&calls),
        [
            "start c1",
            "push in container:c1",
            "smoke in container:c1",
            "check in container:c1",
            "stop c1"
        ]
    );
    // Starting the sandbox shows in the first task's log.
    let push = log_text(&boss, run.tasks[0].id);
    assert_eq!(
        push[..2],
        ["starting container debian", "started container c1"]
    );
}

/// The first task failing stops none of the rest either, and the last one passing does not pass
/// the run.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_sandbox_whose_first_task_fails_still_runs_the_rest() {
    let (url, calls) = sandbox_worker(vec![1, 0, 0], StatusCode::NO_CONTENT).await;
    let (_, run) = run_to_end(&url, SHARED).await;
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(
        states(&run),
        named(&[("push", Fail), ("smoke", Pass), ("check", Pass)])
    );
    assert_eq!(
        *lock(&calls),
        [
            "start c1",
            "push in container:c1",
            "smoke in container:c1",
            "check in container:c1",
            "stop c1"
        ]
    );
}

/// A cancel still stops a shared sandbox's tasks: the one running is hung up on, the rest are
/// skipped without starting, and the sandbox is stopped.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_shared_sandbox_s_task_skips_the_rest() {
    let calls: Calls = Arc::default();
    let (heard, heard_stop) = (calls.clone(), calls.clone());
    // Task push prints a line and never ends; the rest pass at once.
    let start_task = move |mut form: Multipart| async move {
        let mut task = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("task") {
                task = field.text().await.unwrap();
            }
        }
        lock(&heard).push(task.clone());
        let line = Ok::<_, Infallible>("event: stdout\ndata: stuck\n\n");
        let body = match task.as_str() {
            "push" => Body::from_stream(tokio_stream::StreamExt::chain(
                tokio_stream::once(line),
                tokio_stream::pending(),
            )),
            _ => Body::from("event: exit\ndata: 0\n\n"),
        };
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let delete = move || async move {
        lock(&heard_stop).push("stop".into());
        StatusCode::NO_CONTENT
    };
    let app = Router::new()
        .route(
            "/start-container",
            post(|| async { Json(json!({ "id": "c1" })) }),
        )
        .route("/start-task", post(start_task))
        .route("/container/{id}", axum::routing::delete(delete));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });

    let file = std::env::temp_dir().join(format!("cancel-shared-{}.py", Uuid::new_v4()));
    fs::write(&file, SHARED).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (source, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let mut events = boss.events.subscribe();
    let run = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    until_logged(&mut events, run.tasks[0].id, "stuck").await;

    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    fs::remove_file(&file).unwrap();
    assert_eq!(*lock(&calls), ["push", "stop"]);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    let started: Vec<_> = (kept.tasks.iter())
        .map(|t| (t.name.as_str(), t.state, t.started.is_some()))
        .collect();
    assert_eq!(
        started,
        [
            ("push", Skipped, true),
            ("smoke", Skipped, false),
            ("check", Skipped, false)
        ]
    );
}

/// A task page asks the boss why its stream failed, since the browser does not say: HEAD answers a
/// task it has, 404 one it has not, and 400 for an id that is none.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_s_stream_says_whether_there_is_such_a_task() {
    let (url, _) = sandbox_worker(vec![0, 0, 0], StatusCode::NO_CONTENT).await;
    let (boss, run) = run_to_end(&url, SHARED).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let service = router(boss).into_make_service_with_connect_info::<tls::Peer>();
    spawn(async move { axum::serve(tls::PlainListener(listener), service).await });
    let client = reqwest::Client::new();
    let mut answers = vec![];
    for id in [
        run.tasks[0].id.to_string(),
        Uuid::nil().to_string(),
        "nonsense".into(),
    ] {
        let url = format!("{base}/api/task/{id}/events");
        answers.push(client.head(url).send().await.unwrap().status());
    }
    assert_eq!(
        answers,
        [
            StatusCode::OK,
            StatusCode::NOT_FOUND,
            StatusCode::BAD_REQUEST
        ]
    );
}

/// A sandbox that does not stop is a leak, not a pass: the last task that ran fails for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_sandbox_that_will_not_stop_fails_its_last_task() {
    let (url, calls) = sandbox_worker(vec![0, 0, 0], StatusCode::INTERNAL_SERVER_ERROR).await;
    let (boss, run) = run_to_end(&url, SHARED).await;
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(
        states(&run),
        named(&[("push", Pass), ("smoke", Pass), ("check", Fail)])
    );
    assert_eq!(lock(&calls).last().map(String::as_str), Some("stop c1"));
    let check = log_text(&boss, run.tasks[2].id);
    let said = format!("{url}/container/c1 said 500 Internal Server Error: docker rm failed");
    assert!(check.contains(&said), "{check:?}");
}

const SPANNING: &str = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

DEBIAN = Sandbox(labels=[Label.x86], image=\"debian\")


@task(sandbox=DEBIAN)
def install():
    pass


@task(sandbox=DEBIAN, depends=[install])
def reboot():
    pass


@task(sandbox=DEBIAN, depends=[reboot])
def check():
    pass
";

/// A pipeline's sandbox is started once, by the first task that uses it, and stopped after the
/// last one.
#[tokio::test(flavor = "multi_thread")]
async fn a_pipeline_sandbox_lives_across_its_tasks() {
    let (url, calls) = sandbox_worker(vec![0, 0, 0], StatusCode::NO_CONTENT).await;
    let (_, run) = run_to_end(&url, SPANNING).await;
    assert_eq!(run.state, RunState::Pass);
    let target = "container:c1";
    assert_eq!(
        *lock(&calls),
        [
            "start c1".to_string(),
            format!("install in {target}"),
            format!("reboot in {target}"),
            format!("check in {target}"),
            "stop c1".to_string()
        ]
    );
}

/// When a task fails, the tasks that depend on it are skipped, and the sandbox they would have used
/// is stopped all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_run_still_stops_a_pipeline_sandbox() {
    let (url, calls) = sandbox_worker(vec![0, 1], StatusCode::NO_CONTENT).await;
    let (_, run) = run_to_end(&url, SPANNING).await;
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(
        states(&run),
        named(&[("install", Pass), ("reboot", Fail), ("check", Skipped)])
    );
    let calls = lock(&calls).clone();
    assert_eq!(calls.first().map(String::as_str), Some("start c1"));
    assert_eq!(calls.last().map(String::as_str), Some("stop c1"));
    assert_eq!(calls.iter().filter(|c| c.starts_with("stop")).count(), 1);
}

const NEEDS: &str = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\")


@task(sandbox=BOX)
def backend():
    pass


@task(sandbox=BOX, depends=[backend])
def fmt():
    pass


@task(labels=[Label.x86], depends=[fmt])
def release():
    pass


@task(labels=[Label.x86], depends=[backend, fmt])
def lint():
    pass
";

/// A task that depends on a failed one is skipped, though the others it depends on passed.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_skipped_if_any_task_it_depends_on_failed() {
    let (url, calls) = sandbox_worker(vec![0, 1], StatusCode::NO_CONTENT).await;
    let (_, run) = run_to_end(&url, NEEDS).await;
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(
        states(&run),
        named(&[
            ("backend", Pass),
            ("fmt", Fail),
            ("release", Skipped),
            ("lint", Skipped)
        ])
    );
    assert_eq!(
        *lock(&calls),
        [
            "start c1",
            "backend in container:c1",
            "fmt in container:c1",
            "stop c1"
        ]
    );
}

/// git in `dir`, as a test commits: with a name of its own, touching nobody's config.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@bettertest.dev",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// A forge in miniature: repo team/app served over git's dumb HTTP, a work tree to commit to it
/// from, and the commit statuses posted to its API.
struct Forge {
    root: PathBuf,
    work: PathBuf,
    url: String,
    statuses: Arc<Mutex<Vec<(String, Value)>>>,
    // Set, it answers git a second late, as a forge with a big repo would.
    slow: Arc<AtomicBool>,
}

impl Forge {
    async fn new() -> Forge {
        let root = std::env::temp_dir().join(format!("forge-{}", Uuid::new_v4().simple()));
        let work = root.join("work");
        fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "--quiet", "--initial-branch=main"]);
        let statuses: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let (files, posted) = (root.clone(), statuses.clone());
        let slow = Arc::new(AtomicBool::new(false));
        let late = slow.clone();
        let serve = move |AxumPath(path): AxumPath<String>| async move {
            if late.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            match fs::read(files.join(&path)) {
                Ok(bytes) => (StatusCode::OK, bytes),
                Err(_) => (StatusCode::NOT_FOUND, vec![]),
            }
        };
        let status = move |AxumPath(sha): AxumPath<String>, Json(body): Json<Value>| async move {
            lock(&posted).push((sha, body));
            StatusCode::CREATED
        };
        let app = Router::new()
            .route("/api/v1/repos/team/app/statuses/{sha}", post(status))
            .route("/{*path}", get(serve));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/team/app.git", listener.local_addr().unwrap());
        spawn(async move { axum::serve(listener, app).await.unwrap() });
        Forge {
            root,
            work,
            url,
            statuses,
            slow,
        }
    }

    /// Commits `files` to main and publishes it. The commit's sha.
    fn commit(&self, files: &[(&str, &str)]) -> String {
        for (path, text) in files {
            let path = self.work.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        git(&self.work, &["add", "."]);
        git(&self.work, &["commit", "--quiet", "-m", "change"]);
        let bare = self.root.join("team/app.git");
        fs::remove_dir_all(&bare).ok();
        let (work, bare_path) = (self.work.to_str().unwrap(), bare.to_str().unwrap());
        git(&self.root, &["clone", "--quiet", "--bare", work, bare_path]);
        git(&bare, &["update-server-info"]);
        git(&self.work, &["rev-parse", "HEAD"])
    }

    /// The statuses posted so far, as (sha, context, state, description).
    fn statuses(&self) -> BTreeSet<(String, String, String, String)> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let posted = lock(&self.statuses);
        (posted.iter())
            .map(|(sha, b)| {
                let fields = (
                    text(&b["context"]),
                    text(&b["state"]),
                    text(&b["description"]),
                );
                (sha.clone(), fields.0, fields.1, fields.2)
            })
            .collect()
    }
}

impl Drop for Forge {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// GitHub's first delivery to a new webhook is a ping, which says what the hook is, but no ref: it
/// is answered, and starts nothing. A push that leaves out what it pushed is still refused.
#[tokio::test]
async fn a_ping_is_answered_and_starts_nothing() {
    let boss = boss(BTreeMap::new());
    let hook = |body: Value| push_hook(State(boss.clone()), HeaderMap::new(), Json(body));
    let ping = json!({"zen": "Design for failure.", "hook_id": 1, "repository": {"full_name": "team/app"}});
    assert!(hook(ping).await.unwrap().0.is_empty());
    let pushed = json!({"ref": "refs/heads/main", "repository": {"full_name": "team/app"}});
    let refused = hook(pushed).await.map(|_| ()).unwrap_err();
    assert_eq!(refused, unprocessable("missing field `after`"));
}

/// The forge hangs up on a webhook it has waited 5 s for (Gitea and Forgejo; GitHub 10), and axum
/// then drops the request. A push whose fetch took longer than that started nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_push_the_forge_hung_up_on_still_runs() {
    let forge = Forge::new().await;
    let app = "from bettertest import Labels, task\n\n\nclass Label(Labels):\n    gpu = \"gpu\"\n\n\n\
               @task(labels=[Label.gpu])\ndef unit():\n    pass\n";
    forge.commit(&[(".bettertest/app.py", app)]);
    let mut owned = Arc::into_inner(boss(BTreeMap::new())).unwrap();
    owned.repos = vec![Arc::new(Repo::new(&forge.url).unwrap())];
    let boss = Arc::new(owned);
    boss.fetch(&boss.repos[0]).await;
    assert_eq!(boss.pipelines(), ["app"]);

    let sha = forge.commit(&[("README", "pushed")]);
    forge.slow.store(true, Ordering::SeqCst);
    let push =
        json!({"ref": "refs/heads/main", "after": sha, "repository": {"full_name": "team/app"}});
    let hook = push_hook(State(boss.clone()), HeaderMap::new(), Json(push));
    let hung_up = timeout(Duration::from_millis(500), hook).await;
    assert!(hung_up.is_err(), "the fetch was too quick to hang up on");
    let started = async {
        while !forge.statuses().iter().any(|(at, ..)| *at == sha) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(Duration::from_secs(30), started)
        .await
        .expect("the pushed commit never ran");
}

/// The next pipeline change on `changes`, skipping a worker event that is not one.
fn pipelines_changed(changes: &mut tokio::sync::broadcast::Receiver<Event>) {
    loop {
        match changes.try_recv() {
            Ok(Event::PipelinesChanged) => return,
            Ok(_) => {}
            Err(e) => panic!("{e}"),
        }
    }
}

/// Pipeline app of a repo: one task, unit, which asks for label x86.
const UNIT: &str = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86])
def unit():
    pass
";

/// A fetch that finds a new pipeline, or a pipedef changed, ends the browser tabs' streams, which
/// open again to a snapshot of the pipelines as they are now. One that changes neither does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_that_changes_the_pipelines_has_the_tabs_start_over() {
    use tokio_stream::StreamExt;
    let forge = Forge::new().await;
    forge.commit(&[(".bettertest/app.py", UNIT)]);
    let mut owned = Arc::into_inner(boss(BTreeMap::new())).unwrap();
    owned.repos = vec![Arc::new(Repo::new(&forge.url).unwrap())];
    let boss = Arc::new(owned);
    boss.fetch(&boss.repos[0]).await;
    assert_eq!(boss.pipelines(), ["app"]);
    let first = Query(First { first: None });
    let tab = events(State(boss.clone()), HeaderMap::new(), first)
        .await
        .unwrap();
    let mut tab = tab.into_body().into_data_stream();
    let mut changes = boss.events.subscribe();

    forge.commit(&[("README", "nothing a page shows")]);
    boss.fetch(&boss.repos[0]).await;
    while let Ok(event) = changes.try_recv() {
        assert_ne!(event, Event::PipelinesChanged);
    }
    forge.commit(&[(".bettertest/docs.py", UNIT)]);
    boss.fetch(&boss.repos[0]).await;
    pipelines_changed(&mut changes);
    assert_eq!(boss.pipelines(), ["app", "docs"]);
    let ended = timeout(Duration::from_secs(5), async {
        while tab.next().await.is_some() {}
    });
    ended.await.expect("the tab's stream ends");
    forge.commit(&[(".bettertest/docs.py", &UNIT.replace("unit", "lint"))]);
    boss.fetch(&boss.repos[0]).await;
    pipelines_changed(&mut changes);
    // Only a comment changed: the page shows the same pipeline.
    let commented = format!("# docs\n{}", UNIT.replace("unit", "lint"));
    forge.commit(&[(".bettertest/docs.py", &commented)]);
    boss.fetch(&boss.repos[0]).await;
    while let Ok(event) = changes.try_recv() {
        assert_ne!(event, Event::PipelinesChanged);
    }
    // A broken pipedef broken another way shows another error: its source alone, "" for every
    // pipedef that does not parse, said nothing changed.
    forge.commit(&[(".bettertest/docs.py", "this is not python(")]);
    boss.fetch(&boss.repos[0]).await;
    pipelines_changed(&mut changes);
    forge.commit(&[(".bettertest/docs.py", "raise ValueError('nor this')")]);
    boss.fetch(&boss.repos[0]).await;
    pipelines_changed(&mut changes);
}

/// A push starts every pipeline the pushed commit has, at that commit, and tells the forge how each
/// does. A newer commit on the branch replaces the run of the older one. Tags, deleted branches and
/// other repos start nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_push_runs_its_commit_and_a_newer_one_replaces_it() {
    let forge = Forge::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let worker = worker_hanging_once(1, calls.clone()).await;
    let first = forge.commit(&[
        (".bettertest/app.py", UNIT),
        (".bettertest/broken.py", "this is not python("),
        ("README", "one"),
    ]);
    let repo = Repo::new(&forge.url).unwrap();
    let mirror = workdir::dir("repos")
        .unwrap()
        .join(crate::worker::cache_key(&repo.public));
    let mut owned = Arc::into_inner(boss(workers(&[(&worker, &["x86"], 0, 4)]))).unwrap();
    owned.repos = vec![Arc::new(repo)];
    let boss = Arc::new(owned);
    boss.fetch(&boss.repos[0]).await;
    assert_eq!(boss.pipelines(), ["app", "broken"]);

    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, "ci.example:7357".parse().unwrap());
    let push = |git_ref: &str, after: &str, repo: &str| {
        let push = serde_json::json!({
            "ref": git_ref,
            "after": after,
            "repository": {"full_name": repo},
        });
        push_hook(State(boss.clone()), headers.clone(), Json(push))
    };
    let nothing = |pushed: Result<Json<Vec<Run>>, Failure>| pushed.unwrap().0.is_empty();
    assert!(nothing(push("refs/tags/v1", &first, "team/app").await));
    assert!(nothing(
        push("refs/heads/main", &"0".repeat(40), "team/app").await
    ));
    let other = push("refs/heads/main", &first, "team/other").await;
    assert_eq!(other.map(|_| ()).unwrap_err(), not_found("repo team/other"));

    let mut events = boss.events.subscribe();
    let Json(runs) = push("refs/heads/main", &first, "Team/App").await.unwrap();
    let [replaced] = &runs[..] else {
        panic!("{runs:?}")
    };
    let commit = |sha: &str| {
        Some(Commit {
            sha: sha.into(),
            branch: "main".into(),
        })
    };
    assert_eq!(
        (replaced.pipeline.as_str(), &replaced.commit),
        ("app", &commit(&first))
    );
    let running = async {
        loop {
            if let Ok(Event::Log { line, .. }) = events.recv().await
                && line.line == "first try"
            {
                return;
            }
        }
    };
    timeout(Duration::from_secs(20), running).await.unwrap();

    let second = forge.commit(&[("README", "two")]);
    let Json(runs) = push("refs/heads/main", &second, "team/app").await.unwrap();
    let [newer] = &runs[..] else {
        panic!("{runs:?}")
    };
    assert_eq!(newer.commit, commit(&second));
    let mut ended = BTreeMap::new();
    let both = async {
        while ended.len() < 2 {
            if let Ok(Event::RunFinished { run, state, .. }) = events.recv().await {
                ended.insert(run, state);
            }
        }
    };
    timeout(Duration::from_secs(20), both).await.unwrap();
    assert_eq!(ended[&replaced.id], RunState::Fail);
    let newer_unit = newer.tasks[0].id;
    assert_eq!(
        ended[&newer.id],
        RunState::Pass,
        "{:?}",
        log_text(&boss, newer_unit)
    );
    let label = format!("main @ {}", &second[..7]);
    let cancelled = format!("cancelled: {label} replaced it");
    let unit = replaced.tasks[0].id;
    let log = log_text(&boss, unit);
    assert!(log.contains(&cancelled), "{log:?}");

    // What the forge heard, once the last report is in.
    let expected = BTreeSet::from(
        [
            (&first, "broken", "failure", "the pipedef is broken"),
            (&first, "app", "pending", "running"),
            (&first, "app", "warning", cancelled.as_str()),
            (&second, "broken", "failure", "the pipedef is broken"),
            (&second, "app", "pending", "running"),
            (&second, "app", "success", "passed"),
        ]
        .map(|(sha, context, state, said)| {
            let context = format!("bettertest/{context}");
            (sha.clone(), context, state.to_string(), said.to_string())
        }),
    );
    let heard = async {
        while forge.statuses().len() < expected.len() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(10), heard).await.unwrap();
    assert_eq!(forge.statuses(), expected);
    let links: BTreeSet<String> = lock(&forge.statuses)
        .iter()
        .map(|(_, body)| body["target_url"].to_string())
        .collect();
    assert_eq!(
        links,
        BTreeSet::from([
            "\"http://ci.example:7357/pipeline/app\"".to_string(),
            "\"http://ci.example:7357/pipeline/broken\"".to_string()
        ])
    );
    fs::remove_dir_all(mirror).unwrap();
}

/// A worker whose every task prints "first try" and then never ends.
async fn worker_hanging() -> String {
    // Reads the form before answering: a worker that hangs up on it first breaks the upload.
    let start_task = |_form: axum::body::Bytes| async {
        let line = Ok::<_, Infallible>("event: stdout\ndata: first try\n\n");
        let body =
            tokio_stream::StreamExt::chain(tokio_stream::once(line), tokio_stream::pending());
        let body = Body::from_stream(body);
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A deleted branch has nothing left to merge: its runs are cancelled, however the forge says so.
/// Forgejo and Gitea send a delete event alone (its ref the whole name, or the short one), GitHub
/// a push to all zeros. Runs of other branches, hand-started ones included, go on, and a deleted
/// tag, or a branch of another repo, cancels nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_branch_s_runs_are_cancelled() {
    let forge = Forge::new().await;
    let worker = worker_hanging().await;
    let sha = forge.commit(&[(".bettertest/app.py", UNIT)]);
    let mut owned = Arc::into_inner(boss(workers(&[(&worker, &["x86"], 0, 8)]))).unwrap();
    owned.repos = vec![Arc::new(Repo::new(&forge.url).unwrap())];
    let boss = Arc::new(owned);
    boss.fetch(&boss.repos[0]).await;
    let mut events = boss.events.subscribe();

    let hook = |event: &str, body: Value| {
        let mut headers = HeaderMap::new();
        headers.insert("x-github-event", event.parse().unwrap());
        push_hook(State(boss.clone()), headers, Json(body))
    };
    let push = |git_ref: &str, after: &str| {
        let body = json!({"ref": git_ref, "after": after, "repository": {"full_name": "team/app"}});
        hook("push", body)
    };
    let delete = |git_ref: &str, ref_type: &str, repo: &str| {
        let body = json!({"ref": git_ref, "ref_type": ref_type, "repository": {"full_name": repo}});
        hook("delete", body)
    };
    let mut runs = BTreeMap::new();
    for branch in ["gitea", "forgejo", "github", "kept"] {
        let Json(started) = push(&format!("refs/heads/{branch}"), &sha).await.unwrap();
        let [run] = &started[..] else {
            panic!("{started:?}")
        };
        runs.insert(branch, run.id);
    }
    let by_hand = start_run(
        State(boss.clone()),
        AxumPath("app".into()),
        HeaderMap::new(),
    );
    runs.insert("main", by_hand.await.unwrap().0.id);
    let mut tried = 0;
    let all_running = async {
        while tried < runs.len() {
            if let Ok(Event::Log { line, .. }) = events.recv().await
                && line.line == "first try"
            {
                tried += 1;
            }
        }
    };
    timeout(Duration::from_secs(20), all_running).await.unwrap();

    let zeros = "0".repeat(40);
    let nothing = |hooked: Result<Json<Vec<Run>>, Failure>| hooked.unwrap().0.is_empty();
    assert!(nothing(push("refs/tags/v1", &zeros).await));
    assert!(nothing(delete("v1", "tag", "team/app").await));
    let other = delete("gitea", "branch", "team/other").await;
    assert_eq!(other.map(|_| ()).unwrap_err(), not_found("repo team/other"));
    assert!(nothing(delete("gitea", "branch", "team/app").await));
    assert!(nothing(
        delete("refs/heads/forgejo", "branch", "Team/App").await
    ));
    assert!(nothing(push("refs/heads/github", &zeros).await));

    let mut ended = BTreeMap::new();
    let three = async {
        while ended.len() < 3 {
            if let Ok(Event::RunFinished { run, state, .. }) = events.recv().await {
                ended.insert(run, state);
            }
        }
    };
    timeout(Duration::from_secs(20), three).await.unwrap();
    let deleted = ["gitea", "forgejo", "github"].map(|branch| (runs[branch], RunState::Fail));
    assert_eq!(ended, BTreeMap::from(deleted));
    let reason = "cancelled: its branch was deleted".to_string();
    for branch in ["gitea", "forgejo", "github"] {
        let run = boss.db().run(runs[branch]).unwrap().unwrap();
        let log = log_text(&boss, run.tasks[0].id);
        assert!(log.contains(&reason), "{log:?}");
    }
    for branch in ["kept", "main"] {
        assert!(lock(&boss.going).contains_key(&runs[branch]), "{branch}");
        let run = boss.db().run(runs[branch]).unwrap().unwrap();
        assert_eq!(run.state, RunState::Running, "{branch}");
    }
}

/// A stand-in worker whose task publishes `published` (`<id>/<name>`, as its artifact event says)
/// and exits 0. It serves the file at /output/<id>/app.deb only.
async fn worker_publishing(published: String) -> String {
    let stream = format!("event: artifact\ndata: {published}\n\nevent: exit\ndata: 0\n\n");
    // Reads the form before answering: a worker that hangs up on it first breaks the upload.
    let start_task = move |_form: axum::body::Bytes| async move {
        ([(header::CONTENT_TYPE, "text/event-stream")], stream)
    };
    let output = |AxumPath((_, name)): AxumPath<(String, String)>| async move {
        match name.as_str() {
            "app.deb" => (StatusCode::OK, "deb!"),
            _ => (StatusCode::NOT_FOUND, "no such file"),
        }
    };
    let app = Router::new()
        .route("/start-task", post(start_task))
        .route("/output/{id}/{name}", get(output));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

const ONE_TASK: &str = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86])
def packages():
    pass
";

/// What a task publishes, the boss downloads from its worker before hanging up, and keeps. A name
/// that could reach outside the task's directory, or a file the worker does not have, fails the task.
#[tokio::test(flavor = "multi_thread")]
async fn the_boss_keeps_what_a_task_publishes() {
    let id = Uuid::new_v4();
    let url = worker_publishing(format!("{id}/app.deb")).await;
    let (boss, run) = run_to_end(&url, ONE_TASK).await;
    assert_eq!(run.state, RunState::Pass);
    let task = run.tasks[0].id;
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 4,
    };
    assert_eq!(boss.db().artifacts(task).unwrap(), [artifact]);
    let dir = task_artifacts_dir(task).unwrap();
    assert_eq!(fs::read_to_string(dir.join("app.deb")).unwrap(), "deb!");
    // Nothing half-written is left beside it.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(
        log_text(&boss, task),
        ["kept artifact app.deb (4 bytes)", "exit code 0"]
    );
    fs::remove_dir_all(dir).unwrap();

    for (published, said) in [
        (
            format!("{id}/../bettertest.db"),
            format!("the worker published a bad artifact \"{id}/../bettertest.db\""),
        ),
        (
            "not-a-uuid/app.deb".to_string(),
            "the worker published a bad artifact \"not-a-uuid/app.deb\"".to_string(),
        ),
    ] {
        let url = worker_publishing(published).await;
        let (boss, run) = run_to_end(&url, ONE_TASK).await;
        assert_eq!(run.state, RunState::Fail);
        let log = log_text(&boss, run.tasks[0].id);
        assert_eq!(log.last(), Some(&said), "{log:?}");
    }

    let url = worker_publishing(format!("{id}/app.rpm")).await;
    let (boss, run) = run_to_end(&url, ONE_TASK).await;
    assert_eq!(run.state, RunState::Fail);
    let task = run.tasks[0].id;
    let log = log_text(&boss, task);
    let said = format!("{url}/output/{id}/app.rpm said 404 Not Found: no such file");
    assert_eq!(log.last(), Some(&said), "{log:?}");
    assert!(boss.db().artifacts(task).unwrap().is_empty());
}

/// The same bytes published by two runs take the disk once, soon after the second is kept.
#[tokio::test(flavor = "multi_thread")]
async fn two_runs_that_publish_the_same_bytes_share_one_file() {
    use std::os::unix::fs::MetadataExt;

    let url = worker_publishing(format!("{}/app.deb", Uuid::new_v4())).await;
    let (boss, first) = run_to_end(&url, ONE_TASK).await;
    let second = run_with(&boss, ONE_TASK).await;
    let dirs = [&first, &second].map(|run| task_artifacts_dir(run.tasks[0].id).unwrap());
    let inode = |dir: &PathBuf| fs::metadata(dir.join("app.deb")).unwrap().ino();
    let shared = async {
        while inode(&dirs[0]) != inode(&dirs[1]) {
            sleep(Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(10), shared).await;
    assert!(waited.is_ok(), "two files still");
    for dir in dirs {
        assert_eq!(fs::read_to_string(dir.join("app.deb")).unwrap(), "deb!");
        fs::remove_dir_all(dir).unwrap();
    }
}

/// Lines of `size` hex digits each, as one SSE event of `stream`: what deflate cannot shrink, so
/// they take as much room in the db packed as they do on the wire.
fn noise(stream: &str, lines: usize, size: usize) -> String {
    let line = || (0..size.div_ceil(32)).map(|_| Uuid::new_v4().simple().to_string());
    let data: String = (0..lines)
        .map(|_| format!("data: {}\n", &line().collect::<String>()[..size]))
        .collect();
    format!("event: {stream}\n{data}\n")
}

/// A full disk loses no task's end: the boss waits for room to record it, and the run goes on only
/// then. The task neither stays running nor passes unrecorded, its run with it. Nor does it pass
/// without the lines the boss could not keep: its log says they are gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_ends_on_a_full_disk_is_recorded_once_there_is_room() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let boss = boss(workers(&[(&url, &["x86"], 0, 1)]));
    let full = boss.clone();
    // The disk fills once the task's first lines are kept: the rest, and its end, find no room.
    let start_task = move |_form: axum::body::Bytes| async move {
        let (tx, rx) = mpsc::channel::<Result<String, Infallible>>(4);
        spawn(async move {
            tx.send(Ok(noise("stdout", 100, 1000))).await.unwrap();
            sleep(Duration::from_millis(500)).await;
            db::tests::fill(&full.db(), true);
            let lost = noise("stderr", 10, 1000);
            tx.send(Ok(format!("{lost}event: exit\ndata: 0\n\n")))
                .await
                .unwrap();
            sleep(Duration::from_millis(1500)).await;
            db::tests::fill(&full.db(), false);
        });
        let body = axum::body::Body::from_stream(ReceiverStream::new(rx));
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new().route("/start-task", post(start_task));
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    let started = std::time::Instant::now();
    let run = run_with(&boss, ONE_TASK).await;
    assert!(started.elapsed() >= Duration::from_millis(2000));
    assert_eq!(run.state, RunState::Fail);
    let task = &run.tasks[0];
    assert_eq!(task.state, TaskState::Fail);
    let log = log_text(&boss, task.id);
    assert_eq!(log[0].lines().count(), 100);
    let lost = "the boss could not keep this task's log lines: database or disk is full";
    assert_eq!(log[1..], ["exit code 0", lost], "{log:?}");
}

/// `POST /api/restart/{run}[/{task}]`: never while the run runs, never a task whose dependencies did
/// not pass, and otherwise a new run that carries over what came before.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_restarts_once_over_carrying_over_what_passed() {
    let calls = Arc::new(AtomicUsize::new(0));
    let url = worker_hanging_once(1, calls.clone()).await;
    let (boss, pipeline, source) = two_tasks_on(&url).await;
    let mut events = boss.events.subscribe();
    let first = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    let restart = |path: String| restart(State(boss.clone()), AxumPath(path), HeaderMap::new());
    let running = async {
        loop {
            if let Ok(Event::Log { line, .. }) = events.recv().await
                && line.line == "first try"
            {
                return;
            }
        }
    };
    timeout(Duration::from_secs(20), running).await.unwrap();
    let short = short_id(first.id);
    let refused = restart(first.id.to_string()).await.map(|_| ()).unwrap_err();
    let still = format!("run {short} is still running. Restart it once it is over.");
    assert_eq!(refused, conflict(still));

    lock(&boss.going)[&first.id]
        .cancel
        .send_replace(Some("enough".into()));
    assert_eq!(finished(&mut events, first.id).await, RunState::Fail);
    let refused = restart(format!("{}/twice", first.id)).await;
    let why = format!(
        "once did not run in run {short}, so twice has nothing to build on. Restart once instead."
    );
    assert_eq!(refused.map(|_| ()).unwrap_err(), conflict(why));
    let unknown = restart(format!("{}/thrice", first.id)).await;
    assert_eq!(unknown.map(|_| ()).unwrap_err().1, "no task thrice in app");
    let nonsense = restart("6dfde7".into()).await.map(|_| ()).unwrap_err();
    assert_eq!(nonsense, bad_request("\"6dfde7\" is not a uuid"));

    // The whole run again: every task runs.
    let Json(whole) = restart(first.id.to_string()).await.unwrap();
    assert_eq!(finished(&mut events, whole.id).await, RunState::Pass);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(whole.tasks.iter().all(|t| t.carried_from.is_none()));

    // A path that goes on past the task names none, rather than the whole run.
    let nested = restart(format!("{}/tasks/twice", whole.id)).await;
    let why = not_found("task tasks/twice in app");
    assert_eq!(nested.map(|_| ()).unwrap_err(), why);
    // Only twice: once is carried over, pointing at the task that really ran.
    let Json(second) = restart(format!("{}/twice", whole.id)).await.unwrap();
    assert_eq!(finished(&mut events, second.id).await, RunState::Pass);
    assert_eq!(calls.load(Ordering::SeqCst), 4, "only twice ran");
    let once = &second.tasks[0];
    assert_eq!(once.carried_from, Some(whole.tasks[0].id));
    assert_eq!(once.state, Pass);
    // And a restart of that carries over the same task, not the carried copy.
    let Json(third) = restart(format!("{}/twice", second.id)).await.unwrap();
    assert_eq!(finished(&mut events, third.id).await, RunState::Pass);
    assert_eq!(third.tasks[0].carried_from, Some(whole.tasks[0].id));
}

/// Cancels run `id` as the red X on its page does.
async fn cancel(boss: &Shared, id: Uuid) -> Result<StatusCode, Failure> {
    let peer = ConnectInfo(tls::Peer { certificate: None });
    cancel_run(
        State(boss.clone()),
        AxumPath(id.to_string()),
        peer,
        HeaderMap::new(),
    )
    .await
}

/// Waits up to 20 s for a line of task `task`'s log that starts with `start`, from `events`.
async fn until_logged(events: &mut broadcast::Receiver<Event>, task: Uuid, start: &str) {
    let logged = async {
        loop {
            if let Ok(Event::Log { task: t, line }) = events.recv().await
                && t == task
                && line.line.starts_with(start)
            {
                return;
            }
        }
    };
    timeout(Duration::from_secs(20), logged)
        .await
        .unwrap_or_else(|_| panic!("task {task} never logged {start:?}"));
}

/// A run whose task waits for a full worker can be cancelled: the wait ends, its tasks are skipped,
/// and it holds no place in the queue, so the slot goes to the next run once it frees.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_run_ends_its_wait_for_a_worker() {
    let url = quick_worker().await;
    let (boss, pipeline, source) = two_tasks_on(&url).await;
    // The worker takes one task at a time, and runs one that never ends.
    *lock(&boss.workers) = workers(&[(&url, &["x86"], 1, 1)]);
    let mut events = boss.events.subscribe();
    let start = |source: &str| {
        let (source, pipeline) = (source.to_string(), pipeline.clone());
        begin_run(
            &boss,
            "app",
            (source, pipeline),
            None,
            &BTreeMap::new(),
            None,
        )
        .unwrap()
    };
    let run = start(&source);
    let once = run.tasks[0].id;
    until_waiting(&boss, once).await;
    assert_eq!(lock(&boss.waiting).len(), 1);

    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(
        states(&kept),
        named(&[("once", Skipped), ("twice", Skipped)])
    );
    // It never started, so its log is as empty as a skipped task's.
    assert_eq!(log_text(&boss, once), Vec::<String>::new());
    assert!(lock(&boss.waiting).is_empty());
    assert!(
        lock(&boss.workers)[&url]
            .worker
            .tasks
            .iter()
            .all(|t| t.id == Uuid::nil())
    );

    // The slot frees: the next run gets it, and passes.
    boss.task_ended(Uuid::nil());
    let next = start(&source);
    assert_eq!(finished(&mut events, next.id).await, RunState::Pass);
}

/// A task that waits for a full worker longer than its timeout is still pending meanwhile, with no
/// worker, no start time and nothing in its log, and does not time out. Once a slot frees it
/// starts, and its timeout counts from there: a body that outlasts it is cut short, all of it later.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_s_timeout_counts_only_once_it_has_started() {
    // A worker whose tasks never end: when it started the task, once it has.
    let (started, accepted) = tokio::sync::oneshot::channel();
    let started = Arc::new(Mutex::new(Some(started)));
    let start_task = move |_form: axum::body::Bytes| async move {
        if let Some(started) = lock(&started).take() {
            let _ = started.send(std::time::Instant::now());
        }
        let forever = tokio_stream::pending::<Result<axum::body::Bytes, Infallible>>();
        let body = axum::body::Body::from_stream(forever);
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    // It takes one task at a time, and runs one.
    let boss = boss(workers(&[(&url, &["x86"], 1, 1)]));
    let source = "from bettertest import Labels, task\n\n\nclass Label(Labels):\n    \
                  x86 = \"x86\"\n\n\n@task(labels=[Label.x86], timeout=0.5)\n\
                  def slow():\n    pass\n";
    let file = pipedef_file(&boss, "app", source);
    let mut events = boss.events.subscribe();
    let run = start(&boss, "app").await;
    let slow = run.tasks[0].id;

    until_waiting(&boss, slow).await;
    // Twice its timeout, and more.
    sleep(Duration::from_millis(1200)).await;
    assert_unstarted(&boss, slow);
    assert_eq!(log_text(&boss, slow), Vec::<String>::new());

    let freed = std::time::Instant::now();
    boss.task_ended(Uuid::nil());
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    let ended = std::time::Instant::now();
    fs::remove_file(&file).unwrap();
    let accepted = accepted.await.unwrap();
    assert!(accepted >= freed);
    let ran = ended - accepted;
    assert!(ran >= Duration::from_millis(500), "{ran:?}");
    assert!(ran < Duration::from_millis(1500), "{ran:?}");
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("slow", Fail)]));
    assert_eq!(log_text(&boss, slow), ["timed out after 500ms"]);
    assert!(lock(&boss.waiting).is_empty());
}

/// A stand-in worker whose containers take until `up` is notified to start. `calls` is what it
/// was asked, in order.
async fn slow_sandbox_worker(up: Arc<Notify>) -> (String, Calls) {
    let calls: Calls = Arc::default();
    let (heard_start, heard_task, heard_stop) = (calls.clone(), calls.clone(), calls.clone());
    let start_container = move || async move {
        lock(&heard_start).push("starting c1".to_string());
        up.notified().await;
        Json(json!({ "id": "c1" }))
    };
    // Reads the form before answering: a worker that hangs up on it first breaks the upload.
    let start_task = move |_form: axum::body::Bytes| async move {
        lock(&heard_task).push("start-task".to_string());
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            "event: exit\ndata: 0\n\n",
        )
    };
    let delete = move |AxumPath(id): AxumPath<String>| async move {
        lock(&heard_stop).push(format!("stop {id}"));
        StatusCode::NO_CONTENT
    };
    let app = Router::new()
        .route("/start-container", post(start_container))
        .route("/start-task", post(start_task))
        .route("/container/{id}", axum::routing::delete(delete));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, calls)
}

/// Cancelling a run whose sandbox is still starting (a big image pulling, a vm booting) stops the
/// wait for it at once. The worker finishes starting it, and the boss stops it as soon as it is up,
/// so nothing is left running on the worker.
#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_still_starting_when_its_run_is_cancelled_is_stopped_once_up() {
    let up = Arc::new(Notify::new());
    let (url, calls) = slow_sandbox_worker(up.clone()).await;
    let file = std::env::temp_dir().join(format!("starting-{}.py", Uuid::new_v4()));
    fs::write(&file, SHARED).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (source, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let mut events = boss.events.subscribe();
    let run = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    fs::remove_file(&file).unwrap();
    let push = run.tasks[0].id;
    let asked = async {
        while lock(&calls).is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(20), asked).await.unwrap();

    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    let skipped = [("push", Skipped), ("smoke", Skipped), ("check", Skipped)];
    assert_eq!(states(&kept), named(&skipped));
    let log = log_text(&boss, push);
    assert_eq!(log.last().map(String::as_str), Some("cancelled"), "{log:?}");
    assert_eq!(*lock(&calls), ["starting c1"]);

    // Once up, it goes again, and no task ran in it.
    up.notify_one();
    let stopped = async {
        while lock(&calls).len() < 2 {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(20), stopped).await.unwrap();
    assert_eq!(*lock(&calls), ["starting c1", "stop c1"]);
}

/// Restart and Cancel Run, asked for what cannot be: each says why, and starts or stops nothing.
#[tokio::test(flavor = "multi_thread")]
async fn restarting_or_cancelling_answers_why_not_when_it_cannot() {
    let url = quick_worker().await;
    let (boss, pipeline, _) = two_tasks_on(&url).await;
    let run = boss
        .db()
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    let (once, twice) = (run.tasks[0].id, run.tasks[1].id);
    let restart_at = |path: String| {
        let boss = boss.clone();
        async move {
            let restarted = restart(State(boss), AxumPath(path), HeaderMap::new()).await;
            restarted.map(|Json(run)| run.id).unwrap_err()
        }
    };
    let short = short_id(run.id);
    let running = format!("run {short} is still running. Restart it once it is over.");
    assert_eq!(
        restart_at(run.id.to_string()).await,
        (StatusCode::CONFLICT, running)
    );
    {
        let db = boss.db();
        db.set_task_state(once, Fail, 1).unwrap();
        db.set_task_state(twice, Skipped, 1).unwrap();
        db.set_run_state(run.id, RunState::Fail).unwrap();
    }
    let not_running = format!("run {} is not running", run.id);
    assert_eq!(
        cancel(&boss, run.id).await,
        Err((StatusCode::CONFLICT, not_running))
    );
    let nothing_to_build_on = format!(
        "once failed in run {short}, so twice has nothing to build on. Restart once instead."
    );
    assert_eq!(
        restart_at(format!("{}/twice", run.id)).await,
        (StatusCode::CONFLICT, nothing_to_build_on)
    );
    assert_eq!(
        restart_at(format!("{}/thrice", run.id)).await,
        (StatusCode::NOT_FOUND, "no task thrice in app".to_string())
    );
    assert_eq!(
        restart_at("6dfde7".to_string()).await,
        (
            StatusCode::BAD_REQUEST,
            "\"6dfde7\" is not a uuid".to_string()
        )
    );
    let id = Uuid::new_v4();
    assert_eq!(
        cancel(&boss, id).await,
        Err((StatusCode::CONFLICT, format!("run {id} is not running")))
    );
    assert_eq!(
        boss.db().runs("app", 10).unwrap().len(),
        1,
        "nothing started"
    );
    assert!(lock(&boss.going).is_empty());
}

/// The boss came back without the pipeline a run it left going was of (its pipedef file is no
/// longer among its sources): the run cannot go on, and fails where the restart cut it short.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_whose_pipeline_is_gone_after_a_restart_fails_saying_so() {
    let url = quick_worker().await;
    let (boss, pipeline, _) = two_tasks_on(&url).await;
    let run = boss
        .db()
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    let (once, twice) = (run.tasks[0].id, run.tasks[1].id);
    {
        let db = boss.db();
        db.start_task(once, &url, 1).unwrap();
        db.set_task_state(once, Pass, 2).unwrap();
        db.start_task(twice, &url, 3).unwrap();
    }
    lock(&boss.pipedefs).clear();
    let mut events = boss.events.subscribe();
    spawn(resume(
        boss.clone(),
        run.id,
        "the boss restarted".into(),
        None,
    ));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("once", Pass), ("twice", Fail)]));
    assert_eq!(
        log_text(&boss, twice),
        ["the boss restarted, and the run cannot go on: no pipeline app"]
    );
    assert!(boss.db().running_runs().unwrap().is_empty());
}

/// A task a restart carried over shows, as plain text for curl too, the log of the task that really
/// ran, as its page does.
#[tokio::test(flavor = "multi_thread")]
async fn a_carried_over_task_s_plain_log_is_the_one_that_ran() {
    let (url, _) = sandbox_worker(vec![0, 0, 0], StatusCode::NO_CONTENT).await;
    let source = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86])
def compile():
    pass


@task(labels=[Label.x86], depends=[compile])
def unit():
    pass
";
    let file = std::env::temp_dir().join(format!("carried-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let mut events = boss.events.subscribe();
    let (source, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let first = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    assert_eq!(finished(&mut events, first.id).await, RunState::Pass);
    let path = AxumPath(format!("{}/unit", first.id));
    let Json(again) = restart(State(boss.clone()), path, HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(finished(&mut events, again.id).await, RunState::Pass);
    fs::remove_file(&file).unwrap();

    let plain = async |task: Uuid| {
        get_task_log(State(boss.clone()), AxumPath(task.to_string()))
            .await
            .unwrap()
    };
    let compiled = first.tasks[0].id;
    let carried = &again.tasks[0];
    assert_eq!(carried.carried_from, Some(compiled));
    assert_eq!(plain(compiled).await, "exit code 0\n");
    assert_eq!(plain(carried.id).await, "exit code 0\n");
    let nobody = Uuid::new_v4();
    let missing = get_task_log(State(boss.clone()), AxumPath(nobody.to_string())).await;
    assert_eq!(missing, Err(not_found(format!("task {nobody}"))));
}

/// A task waiting for a slot on the only worker with its labels fails once that worker is
/// forgotten, saying no worker has them, rather than wait on for a worker the boss no longer knows.
#[tokio::test(flavor = "multi_thread")]
async fn forgetting_the_worker_a_task_waits_for_fails_the_task() {
    let url = quick_worker().await;
    // The worker takes one task at a time, and runs one that never ends.
    let boss = boss(workers(&[(&url, &["x86"], 1, 1)]));
    let source = "from bettertest import Labels, task\n\n\nclass Label(Labels):\n    \
                  x86 = \"x86\"\n\n\n@task(labels=[Label.x86])\ndef compile():\n    pass\n";
    let file = std::env::temp_dir().join(format!("app-{}.py", Uuid::new_v4()));
    std::fs::write(&file, source).unwrap();
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (source, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    std::fs::remove_file(&file).unwrap();
    let mut events = boss.events.subscribe();
    let run = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    let task = run.tasks[0].id;
    until_waiting(&boss, task).await;
    assert_eq!(log_text(&boss, task), Vec::<String>::new());

    let forget = forget_worker(State(boss.clone()), Json(WorkerUrl { url: url.clone() }));
    assert_eq!(forget.await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("compile", Fail)]));
    let log = log_text(&boss, task);
    let why = "no connected worker has labels x86. Connected workers: none. The workers page \
               shows them all.";
    assert_eq!(log.last().map(String::as_str), Some(why), "{log:?}");
    assert!(lock(&boss.waiting).is_empty());
}

/// The boss died while the sqlite pipeline's scripts ran (all at once in one shared container): one
/// had passed and said its test counts, one had said them but not yet exited, two had not started.
/// The run goes on with those three, in a new container. The one that passed keeps its result, and
/// testfixture is not built again. The one cut short loses the counts of its first try, so the
/// results page adds up only what this try said.
#[tokio::test(flavor = "multi_thread")]
async fn a_boss_restart_mid_parallel_sandbox_runs_only_what_had_not_passed() {
    let (url, calls) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let source = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

SQLITE = Sandbox(labels=[Label.x86], image=\"bettertest-sqlite\", parallel=True)


@task(labels=[Label.x86])
def testfixture():
    pass


@task(sandbox=SQLITE, depends=[testfixture])
def select1():
    pass


@task(sandbox=SQLITE, depends=[testfixture])
def fts5aa():
    pass


@task(sandbox=SQLITE, depends=[testfixture])
def wal3():
    pass


@task(sandbox=SQLITE, depends=[testfixture])
def btree02():
    pass
";
    let file = std::env::temp_dir().join(format!("sqlite-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 8)]));
    lock(&boss.pipedefs).insert("sqlite".into(), Pipedef::File(file.clone()));
    let (_, pipeline) = runs::load_pipeline(&boss, "sqlite", None)
        .await
        .unwrap()
        .unwrap();
    let run = (boss.db())
        .insert_run("sqlite", &pipeline, None, &BTreeMap::new())
        .unwrap();
    let id = |task: usize| run.tasks[task].id;
    {
        let db = boss.db();
        db.start_task(id(0), &url, 1).unwrap();
        db.set_task_state(id(0), Pass, 2).unwrap();
        db.start_task(id(1), &url, 3).unwrap();
        db.set_task_state(id(1), Pass, 4).unwrap();
        db.start_task(id(2), &url, 3).unwrap();
    }
    let mut events = boss.events.subscribe();
    spawn(resume(
        boss.clone(),
        run.id,
        "the boss restarted".into(),
        None,
    ));
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    fs::remove_file(&file).unwrap();

    let mut calls = lock(&calls).clone();
    calls[1..4].sort();
    assert_eq!(
        calls,
        [
            "start c1",
            "btree02 in container:c1",
            "fts5aa in container:c1",
            "wal3 in container:c1",
            "stop c1"
        ]
    );
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(kept.tasks[0], run_task_as(&run, 0, 1, 2));
    let (.., worker) = boss.db().task(run.tasks[0].id).unwrap().unwrap();
    assert_eq!(worker, Some(url.clone()));
    assert_eq!(kept.tasks[1], run_task_as(&run, 1, 3, 4));
    let ran = &kept.tasks[2..];
    assert!(ran.iter().all(|t| t.state == Pass));
    let again = "the boss restarted: running this again";
    for (task, cut_short) in [(2, true), (3, false), (4, false)] {
        let log = log_text(&boss, id(task));
        assert_eq!(
            log.first().map(String::as_str) == Some(again),
            cut_short,
            "{log:?}"
        );
        assert_eq!(
            log.last().map(String::as_str),
            Some("exit code 0"),
            "{log:?}"
        );
    }
}

/// Task `task` of `run`, as it is once it passed from `started` to `ended`.
fn run_task_as(run: &Run, task: usize, started: u64, ended: u64) -> TaskRun {
    TaskRun {
        state: Pass,
        started: Some(started),
        ended: Some(ended),
        ..run.tasks[task].clone()
    }
}

/// The boss died during unit, after the tasks of BOX (taking turns in one container) had passed.
/// The run goes on with unit: what it depends on ran before the resume, so BOX is not started
/// again, and its tasks keep their result.
#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_run_leaves_a_sandbox_whose_tasks_passed_alone() {
    let (url, calls) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let source = format!(
        "{SHARED}

@task(labels=[Label.x86], image=\"debian\", depends=[push, smoke, check])
def unit():
    pass
"
    );
    let file = std::env::temp_dir().join(format!("resume-{}.py", Uuid::new_v4()));
    fs::write(&file, &source).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (_, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let run = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    {
        let db = boss.db();
        for (at, task) in run.tasks[..3].iter().enumerate() {
            let at = at as u64 * 2;
            db.start_task(task.id, &url, at + 1).unwrap();
            db.set_task_state(task.id, Pass, at + 2).unwrap();
        }
        db.start_task(run.tasks[3].id, &url, 7).unwrap();
    }
    let mut events = boss.events.subscribe();
    spawn(resume(
        boss.clone(),
        run.id,
        "the boss restarted".into(),
        None,
    ));
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    fs::remove_file(&file).unwrap();
    assert_eq!(
        *lock(&calls),
        ["start c1", "unit in container:c1", "stop c1"]
    );
    let kept = boss.db().run(run.id).unwrap().unwrap();
    for (task, boxed) in kept.tasks[..3].iter().enumerate() {
        let ended = 2 * task as u64 + 2;
        assert_eq!(*boxed, run_task_as(&run, task, ended - 1, ended));
    }
    assert_eq!(kept.tasks[3].state, Pass);
}

/// Restart Task of a carried over b, which passed in the earlier run. The boss died while a ran, so
/// the run goes on with a, whose log says so. b does not depend on it, and stays carried over.
#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_run_leaves_what_it_carried_over_alone() {
    let (url, _) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let source = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86])
def a():
    pass


@task(labels=[Label.x86])
def b():
    pass
";
    let file = std::env::temp_dir().join(format!("carried-resume-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (_, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let carried = {
        let db = boss.db();
        let earlier = db
            .insert_run("app", &pipeline, None, &BTreeMap::new())
            .unwrap();
        for task in &earlier.tasks {
            db.start_task(task.id, &url, 1).unwrap();
            db.set_task_state(task.id, Pass, 2).unwrap();
        }
        let earlier = db.run(earlier.id).unwrap().unwrap();
        let b = earlier.tasks[1].clone();
        BTreeMap::from([("b".to_string(), b)])
    };
    let run = (boss.db())
        .insert_run("app", &pipeline, None, &carried)
        .unwrap();
    let (a, b) = (run.tasks[0].id, run.tasks[1].id);
    assert!(run.tasks[1].carried_from.is_some());
    boss.db().start_task(a, &url, 3).unwrap();
    let mut events = boss.events.subscribe();
    spawn(resume(
        boss.clone(),
        run.id,
        "the boss restarted".into(),
        None,
    ));
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    fs::remove_file(&file).unwrap();
    let again = "the boss restarted: running this again";
    assert_eq!(log_text(&boss, a), [again, "exit code 0"]);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(kept.tasks[1], run.tasks[1]);
    assert_eq!(kept.tasks[1].id, b);
}

/// The boss died once every task had ended, before it recorded the run as over: compile passed and
/// lint, disabled, was skipped, as a normal run skips it. Going on finds nothing left to run, and
/// the run passed, as it would have: a skipped disabled task fails no run.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_resumed_once_every_task_had_ended_passes_beside_a_disabled_task() {
    let (url, calls) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let source = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86])
def compile():
    pass


@task(labels=[Label.x86], disabled=True)
def lint():
    pass
";
    let file = std::env::temp_dir().join(format!("all-ended-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (_, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let run = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    let (compile, lint) = (run.tasks[0].id, run.tasks[1].id);
    {
        let db = boss.db();
        db.start_task(compile, &url, 1).unwrap();
        db.set_task_state(compile, Pass, 2).unwrap();
        db.set_task_state(lint, Skipped, 2).unwrap();
    }
    let mut events = boss.events.subscribe();
    spawn(resume(
        boss.clone(),
        run.id,
        "the boss restarted".into(),
        None,
    ));
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    fs::remove_file(&file).unwrap();
    assert!(lock(&calls).is_empty());
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(
        states(&kept),
        named(&[("compile", Pass), ("lint", Skipped)])
    );
    assert!(log_text(&boss, compile).is_empty());
}

/// Restarting the one task of a parallel Sandbox that passed, beside a sibling that failed:
/// only that task runs again, in a new container, and the run still fails for the sibling it
/// carried over.
#[tokio::test(flavor = "multi_thread")]
async fn restarting_a_task_beside_a_failed_sibling_in_a_parallel_sandbox_still_fails() {
    let (url, calls) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let source = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\", parallel=True)


@task(sandbox=BOX)
def bad():
    pass


@task(sandbox=BOX)
def good():
    pass
";
    let file = std::env::temp_dir().join(format!("restart-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (_, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let first = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    {
        let db = boss.db();
        let (bad, good) = (first.tasks[0].id, first.tasks[1].id);
        db.start_task(bad, &url, 1).unwrap();
        db.set_task_state(bad, Fail, 2).unwrap();
        db.start_task(good, &url, 1).unwrap();
        db.set_task_state(good, Pass, 2).unwrap();
        db.set_run_state(first.id, RunState::Fail).unwrap();
    }
    let mut events = boss.events.subscribe();
    let path = format!("{}/good", first.id);
    let Json(again) = restart(State(boss.clone()), AxumPath(path), HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(finished(&mut events, again.id).await, RunState::Fail);
    let kept = boss.db().run(again.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("bad", Fail), ("good", Pass)]));
    assert_eq!(kept.tasks[0].carried_from, Some(first.tasks[0].id));
    assert_eq!(kept.tasks[1].carried_from, None);
    fs::remove_file(&file).unwrap();
    assert_eq!(
        *lock(&calls),
        ["start c1", "good in container:c1", "stop c1"]
    );
}

/// Cancelling a run of a parallel Sandbox whose tasks wait for slots (SQLite's 1,520 scripts on a
/// worker that takes 8) starts none of the tasks still to come: each is skipped without ever
/// starting, so the results tell the tasks the cancel cut short from those it skipped. Before, each
/// one waiting took the slot the cancel freed, was recorded as started, and ended at once: a cancel
/// of SQLite's run listed 348 tasks as started that never ran.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_run_starts_no_more_of_its_tasks() {
    let calls: Calls = Arc::default();
    let heard = calls.clone();
    // Task hang prints a line and never ends; the rest pass at once.
    let start_task = move |mut form: Multipart| async move {
        let mut task = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("task") {
                task = field.text().await.unwrap();
            }
        }
        lock(&heard).push(task.clone());
        let line = Ok::<_, Infallible>("event: stdout\ndata: stuck\n\n");
        let body = match task.as_str() {
            "hang" => Body::from_stream(tokio_stream::StreamExt::chain(
                tokio_stream::once(line),
                tokio_stream::pending(),
            )),
            _ => Body::from("event: exit\ndata: 0\n\n"),
        };
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new()
        .route(
            "/start-container",
            post(|| async { Json(json!({ "id": "c1" })) }),
        )
        .route("/start-task", post(start_task))
        .route(
            "/container/{id}",
            axum::routing::delete(|| async { StatusCode::NO_CONTENT }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });

    let tasks = ["hang", "a", "b", "c", "d", "e"];
    let mut source = String::from(
        "from bettertest import Labels, Sandbox, task\n\n\nclass Label(Labels):\n    \
         x86 = \"x86\"\n\n\n\
         BOX = Sandbox(labels=[Label.x86], image=\"debian\", parallel=True)\n",
    );
    for name in tasks {
        source += &format!("\n@task(sandbox=BOX)\ndef {name}():\n    pass\n");
    }
    let file = std::env::temp_dir().join(format!("cancel-{}.py", Uuid::new_v4()));
    fs::write(&file, &source).unwrap();
    let boss = boss(workers(&[(&url, &["x86"], 0, 1)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let (source, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    let mut events = boss.events.subscribe();
    let run = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    until_logged(&mut events, run.tasks[0].id, "stuck").await;
    until_waiting(&boss, run.tasks[1].id).await;

    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    fs::remove_file(&file).unwrap();
    assert_eq!(*lock(&calls), ["hang"]);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    let started: Vec<_> = (kept.tasks.iter())
        .map(|t| (t.name.as_str(), t.state, t.started.is_some()))
        .collect();
    let mut want = vec![("hang", Skipped, true)];
    want.extend(tasks[1..].iter().map(|&name| (name, Skipped, false)));
    assert_eq!(started, want);
    // Those that never started say nothing, the one that waited for the slot included.
    for task in kept.tasks.iter().skip(1) {
        assert_eq!(
            log_text(&boss, task.id),
            Vec::<String>::new(),
            "{}",
            task.name
        );
    }
    assert!(lock(&boss.waiting).is_empty());
}

/// A stand-in worker whose task app_image publishes app.tar, when `publish` says so, and
/// whose other tasks publish nothing. Every start-container request it was sent is in the second.
async fn image_worker(publish: bool) -> (String, Arc<Mutex<Vec<Value>>>) {
    let asked: Arc<Mutex<Vec<Value>>> = Arc::default();
    let heard = asked.clone();
    let start_container = move |Json(request): Json<Value>| async move {
        let mut heard = lock(&heard);
        heard.push(request);
        Json(json!({ "id": format!("c{}", heard.len()) }))
    };
    let start_task = move |mut form: Multipart| async move {
        let mut task = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            let name = field.name().unwrap_or_default().to_string();
            let value = field.text().await.unwrap();
            if name == "task" {
                task = value;
            }
        }
        let mut body = String::new();
        if publish && task == "app_image" {
            body.push_str(&format!(
                "event: artifact\ndata: {}/app.tar\n\n",
                Uuid::nil()
            ));
        }
        body.push_str("event: exit\ndata: 0\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new()
        .route("/start-container", post(start_container))
        .route("/start-task", post(start_task))
        .route("/output/{id}/{name}", get(|| async { "tarball!" }))
        .route("/container/{id}", axum::routing::delete(|| async {}));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, asked)
}

const ARTIFACT_IMAGES: &str = "from bettertest import Artifact, Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86])
def app_image():
    pass


BOX = Sandbox(labels=[Label.x86], image=Artifact(app_image, \"app.tar\"))
TOGETHER = Sandbox(labels=[Label.x86], image=Artifact(app_image, name=\"app.tar\"), parallel=True)


@task(labels=[Label.x86], image=Artifact(app_image, \"app.tar\"))
def own():
    pass


@task(sandbox=BOX)
def boxed():
    pass


@task(sandbox=TOGETHER)
def a():
    pass


@task(sandbox=TOGETHER)
def b():
    pass
";

/// A task's own image and a Sandbox's (its tasks taking turns, or parallel) may each be an artifact
/// of another task, which they then wait for: the worker is told where on the boss it is, what is
/// in it (its sha256), and a token good while the container starts, and no longer.
#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_of_another_task_is_where_containers_start_from() {
    let (url, asked) = image_worker(true).await;
    let (boss, run) = run_to_end(&url, ARTIFACT_IMAGES).await;
    assert_eq!(run.state, RunState::Pass, "{:?}", states(&run));
    let asked = lock(&asked).clone();
    // own, BOX, TOGETHER.
    assert_eq!(asked.len(), 3, "{asked:?}");
    let sha = auth::hex(&openssl::sha::sha256(b"tarball!"));
    let path = format!("/api/run/{}/artifact/app_image/app.tar", run.id);
    let mut tokens = BTreeSet::new();
    for request in &asked {
        assert_eq!(request["image"], path.as_str(), "{request}");
        assert_eq!(request["from_boss"]["sha256"], sha.as_str(), "{request}");
        assert_eq!(request["from_boss"]["port"], boss.port, "{request}");
        assert_eq!(request["from_boss"].get("name"), None, "plain HTTP");
        let token = request["from_boss"]["token"].as_str().unwrap().to_string();
        tokens.insert(auth::token_hash(&token));
    }
    assert_eq!(tokens.len(), 3, "a token for each");
    assert!(lock(&boss.task_tokens).is_disjoint(&tokens.into_iter().collect()));
    let own = run.task("own").unwrap().id;
    assert_eq!(
        log_text(&boss, own).first().map(String::as_str),
        Some("starting container artifact app.tar of app_image")
    );
    let built = run.task("app_image").unwrap().id;
    fs::remove_dir_all(task_artifacts_dir(built).unwrap()).unwrap();
}

/// An artifact image the earlier task did not publish fails the task that needs it, saying what
/// the task published, as depends() would, before the worker is asked anything.
#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_image_that_was_never_published_fails_the_task_saying_why() {
    let (url, asked) = image_worker(false).await;
    let (boss, run) = run_to_end(&url, ARTIFACT_IMAGES).await;
    assert_eq!(run.state, RunState::Fail);
    assert!(lock(&asked).is_empty(), "{:?}", lock(&asked));
    for task in ["own", "boxed"] {
        let id = run.task(task).unwrap().id;
        assert_eq!(
            log_text(&boss, id),
            [
                "starting container artifact app.tar of app_image",
                "app_image published no artifact named 'app.tar'. It published: nothing.",
            ]
        );
    }
}

/// Makes pipeline `name` of `boss` a pipedef file of `source`. Returns the file, for the test to
/// remove.
fn pipedef_file(boss: &Boss, name: &str, source: &str) -> PathBuf {
    let file = std::env::temp_dir().join(format!("{name}-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    lock(&boss.pipedefs).insert(name.into(), Pipedef::File(file.clone()));
    file
}

/// Starts a run of pipeline `name`, as New Run does.
async fn start(boss: &Shared, name: &str) -> Run {
    let (source, pipeline) = runs::load_pipeline(boss, name, None)
        .await
        .unwrap()
        .unwrap();
    begin_run(boss, name, (source, pipeline), None, &BTreeMap::new(), None).unwrap()
}

/// A `parallel` Sandbox holds a slot of its worker until it has stopped, as any other
/// does: a task of another run waiting for that worker (it takes one task at a time) starts only
/// once the sandbox is gone, not while the worker is still removing it.
#[tokio::test(flavor = "multi_thread")]
async fn a_parallel_sandbox_keeps_its_slot_until_it_has_stopped() {
    let calls: Calls = Arc::default();
    let release = Arc::new(Notify::new());
    let (heard, heard_stop, let_go) = (calls.clone(), calls.clone(), release.clone());
    // Task a ends once released; the others at once.
    let start_task = move |mut form: Multipart| async move {
        let mut task = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("task") {
                task = field.text().await.unwrap();
            }
        }
        lock(&heard).push(task.clone());
        if task == "a" {
            let_go.notified().await;
        }
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            "event: exit\ndata: 0\n\n",
        )
    };
    // Removing the container takes a while, as docker rm does.
    let delete = move || async move {
        lock(&heard_stop).push("stopping c1".into());
        sleep(Duration::from_millis(300)).await;
        lock(&heard_stop).push("stopped c1".into());
        StatusCode::NO_CONTENT
    };
    let app = Router::new()
        .route(
            "/start-container",
            post(|| async { Json(json!({ "id": "c1" })) }),
        )
        .route("/start-task", post(start_task))
        .route("/container/{id}", axum::routing::delete(delete));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });

    let boss = boss(workers(&[(&url, &["x86"], 0, 1)]));
    let together = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\", parallel=True)


@task(sandbox=BOX)
def a():
    pass
";
    let alone = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86])
def b():
    pass
";
    let files = [
        pipedef_file(&boss, "app", together),
        pipedef_file(&boss, "other", alone),
    ];
    let (mut events, mut waits) = (boss.events.subscribe(), boss.events.subscribe());
    let first = start(&boss, "app").await;
    until_logged(&mut events, first.tasks[0].id, "started container").await;
    let second = start(&boss, "other").await;
    until_waiting(&boss, second.tasks[0].id).await;
    release.notify_one();
    assert_eq!(finished(&mut events, first.id).await, RunState::Pass);
    assert_eq!(finished(&mut waits, second.id).await, RunState::Pass);
    files.iter().for_each(|file| fs::remove_file(file).unwrap());
    assert_eq!(*lock(&calls), ["a", "stopping c1", "stopped c1", "b"]);
}

/// A task in a Sandbox the pipeline does not have (no pipedef parses so, but the boss does not
/// count on it) fails saying so; the other tasks still run to their
/// end rather than being dropped half way.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_in_a_sandbox_the_pipeline_lacks_fails_without_its_siblings() {
    let url = quick_worker().await;
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    let pipeline = Pipeline {
        tasks: vec![
            task("plain"),
            Task {
                sandbox: Some("gone".into()),
                labels: vec![],
                ..task("boxed")
            },
        ],
        sandboxes: Default::default(),
        groups: Default::default(),
    };
    let run = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run.clone()),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
    };
    assert!(!run_all(&r, &pipeline).await);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("plain", Pass), ("boxed", Fail)]));
    assert_eq!(
        log_text(&boss, run.tasks[1].id),
        ["the pipeline has no sandbox gone"]
    );
}

const PARALLEL: &str = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\", parallel=True)


@task(sandbox=BOX)
def push():
    pass


@task(sandbox=BOX)
def smoke():
    pass


@task(sandbox=BOX)
def check():
    pass
";

/// How many of `run`'s tasks are in each state: passed, failed, other.
fn tally(run: &Run) -> (usize, usize, usize) {
    let count = |state| run.tasks.iter().filter(|t| t.state == state).count();
    let (passed, failed) = (count(Pass), count(Fail));
    (passed, failed, run.tasks.len() - passed - failed)
}

/// A parallel Sandbox on a worker that takes one task at a time runs its tasks one after another in
/// its one sandbox, each taking the slot the one before freed, and the last ends once the sandbox
/// has stopped: no task waits for a slot that only the Sandbox's end would free.
#[tokio::test(flavor = "multi_thread")]
async fn a_parallel_sandbox_on_a_worker_of_one_slot_runs_its_tasks_in_turn() {
    let (url, calls) = sandbox_worker(vec![0, 0, 0], StatusCode::NO_CONTENT).await;
    let (_boss, run) = run_to_end_on(&url, 1, PARALLEL).await;
    assert_eq!(run.state, RunState::Pass);
    assert_eq!(tally(&run), (3, 0, 0));
    assert_eq!(
        *lock(&calls),
        [
            "start c1",
            "push in container:c1",
            "smoke in container:c1",
            "check in container:c1",
            "stop c1"
        ]
    );
}

/// A task of a parallel Sandbox fails, but the others still pass, in the one container, stopped once they all have ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_task_of_a_parallel_sandbox_stops_none_of_the_others() {
    let (url, calls) = sandbox_worker(vec![0, 1, 0], StatusCode::NO_CONTENT).await;
    let (_boss, run) = run_to_end(&url, PARALLEL).await;
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(tally(&run), (2, 1, 0));
    let calls = lock(&calls);
    assert_eq!(calls.first().map(String::as_str), Some("start c1"));
    assert_eq!(calls.last().map(String::as_str), Some("stop c1"));
    assert_eq!(calls.len(), 5, "{calls:?}");
}

/// A parallel Sandbox that does not stop fails the task that ended last, whose log says
/// why, and the run with it; the others keep their pass.
#[tokio::test(flavor = "multi_thread")]
async fn a_parallel_sandbox_that_will_not_stop_fails_its_last_task() {
    let (url, _) = sandbox_worker(vec![0, 0, 0], StatusCode::INTERNAL_SERVER_ERROR).await;
    let (boss, run) = run_to_end(&url, PARALLEL).await;
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(tally(&run), (2, 1, 0));
    let failed = run.tasks.iter().find(|t| t.state == Fail).unwrap();
    let said = format!("{url}/container/c1 said 500 Internal Server Error: docker rm failed");
    assert_eq!(log_text(&boss, failed.id).last(), Some(&said));
    // The others ended before it, and say nothing of the sandbox stopping.
    for task in run.tasks.iter().filter(|t| t.state == Pass) {
        assert!(
            failed.ended >= task.ended,
            "{failed:?} ended before {task:?}"
        );
        assert!(!log_text(&boss, task.id).contains(&said));
    }
}

/// A worker that records each start-task's secrets, publishes `app.deb`, and exits 0.
async fn publishing_worker() -> (String, Arc<Mutex<Vec<String>>>) {
    let forms: Arc<Mutex<Vec<String>>> = Arc::default();
    let heard = forms.clone();
    let published = Uuid::from_u128(0xdeb);
    let start_task = move |mut form: Multipart| async move {
        let mut secrets = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("secrets") {
                secrets = field.text().await.unwrap();
            }
        }
        lock(&heard).push(secrets);
        let stream = format!(
            "event: stdout\ndata: ran x86\n\nevent: artifact\ndata: {published}/app.deb\n\nevent: exit\ndata: 0\n\n"
        );
        ([(header::CONTENT_TYPE, "text/event-stream")], stream)
    };
    let output = |AxumPath((_, name)): AxumPath<(String, String)>| async move {
        match name.as_str() {
            "app.deb" => (StatusCode::OK, "deb!"),
            _ => (StatusCode::NOT_FOUND, "no such file"),
        }
    };
    let app = Router::new()
        .route("/start-task", post(start_task))
        .route("/output/{id}/{name}", get(output));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, forms)
}

const ARM_AND_X86: &str = "from bettertest import Labels, task


class Label(Labels):
    arm = \"arm\"
    x86 = \"x86\"


@task(labels=[Label.arm])
def arm():
    pass


@task(labels=[Label.x86], disabled=True, secrets=[\"ghcr_token\"])
def x86():
    pass


@task(labels=[Label.arm], depends=[arm])
def ok():
    pass
";

/// A disabled task whose worker is not connected is skipped, the run passes, and the others run.
/// Restart Task then runs it on a matching worker, with its secret, log and artifact.
#[tokio::test(flavor = "multi_thread")]
async fn a_disabled_task_is_skipped_until_restart_task_runs_it() {
    let arm = quick_worker().await;
    let (x86, forms) = publishing_worker().await;
    let file = std::env::temp_dir().join(format!("disabled-{}.py", Uuid::new_v4()));
    fs::write(&file, ARM_AND_X86).unwrap();
    let boss = boss(workers(&[(&arm, &["arm"], 0, 2)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    boss.db().set_secret("ghcr_token", "ghp_secret").unwrap();
    let mut events = boss.events.subscribe();
    let first = start(&boss, "app").await;
    assert_eq!(finished(&mut events, first.id).await, RunState::Pass);
    let first = boss.db().run(first.id).unwrap().unwrap();
    assert_eq!(
        states(&first),
        named(&[("arm", Pass), ("x86", Skipped), ("ok", Pass)])
    );
    assert!(lock(&forms).is_empty(), "the disabled task never ran");

    lock(&boss.workers).extend(workers(&[(&x86, &["x86"], 0, 2)]));
    let path = format!("{}/x86", first.id);
    let Json(second) = restart(State(boss.clone()), AxumPath(path), HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(finished(&mut events, second.id).await, RunState::Pass);
    let second = boss.db().run(second.id).unwrap().unwrap();
    assert_eq!(
        states(&second),
        named(&[("arm", Pass), ("x86", Pass), ("ok", Pass)])
    );
    assert_eq!(second.tasks[0].carried_from, Some(first.tasks[0].id));
    let ran = second.tasks[1].id;
    assert_eq!(
        *lock(&forms),
        [json!({"ghcr_token": "ghp_secret"}).to_string()]
    );
    let log = log_text(&boss, ran);
    assert!(log.iter().any(|line| line.contains("ran x86")), "{log:?}");
    assert!(
        log.iter().all(|line| !line.contains("ghp_secret")),
        "{log:?}"
    );
    assert_eq!(
        boss.db().artifacts(ran).unwrap(),
        [Artifact {
            name: "app.deb".into(),
            size: 4
        }]
    );
    let dir = task_artifacts_dir(ran).unwrap();
    assert_eq!(fs::read_to_string(dir.join("app.deb")).unwrap(), "deb!");
    fs::remove_dir_all(dir).unwrap();

    // Restarting the run that ran it leaves it out again: nobody asked for it this time.
    let whole = second.id.to_string();
    let Json(third) = restart(State(boss.clone()), AxumPath(whole), HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(finished(&mut events, third.id).await, RunState::Pass);
    let third = boss.db().run(third.id).unwrap().unwrap();
    assert_eq!(
        states(&third),
        named(&[("arm", Pass), ("x86", Skipped), ("ok", Pass)])
    );
    // Restarting another task carries it over as it ran.
    let path = format!("{}/arm", second.id);
    let Json(fourth) = restart(State(boss.clone()), AxumPath(path), HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(finished(&mut events, fourth.id).await, RunState::Pass);
    let fourth = boss.db().run(fourth.id).unwrap().unwrap();
    assert_eq!(
        states(&fourth),
        named(&[("arm", Pass), ("x86", Pass), ("ok", Pass)])
    );
    assert_eq!(fourth.tasks[1].carried_from, Some(ran));
    assert_eq!(lock(&forms).len(), 1, "x86 ran once, when it was asked for");
    fs::remove_file(&file).unwrap();
}

/// A boss restart in the middle of a disabled task Restart Task started runs it again: that run
/// does not leave it out. One a normal run has not reached yet the run still leaves out.
#[tokio::test(flavor = "multi_thread")]
async fn a_boss_restart_runs_a_started_disabled_task_again() {
    let (url, calls) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let source = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86], disabled=True)
def off():
    pass
";
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    let file = pipedef_file(&boss, "app", source);
    let (_, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .unwrap()
        .unwrap();
    // As Restart Task inserts the run that runs it, and the boss restarted once it started.
    let mut asked = pipeline.clone();
    asked.tasks[0].disabled = false;
    let kicked = (boss.db())
        .insert_run("app", &asked, None, &BTreeMap::new())
        .unwrap();
    let off = kicked.tasks[0].id;
    boss.db().start_task(off, &url, 1).unwrap();
    let mut events = boss.events.subscribe();
    let why = "the boss restarted";
    spawn(resume(boss.clone(), kicked.id, why.into(), None));
    assert_eq!(finished(&mut events, kicked.id).await, RunState::Pass);
    let again = "the boss restarted: running this again";
    assert_eq!(log_text(&boss, off), [again, "exit code 0"]);
    assert_eq!(lock(&calls).len(), 1);

    // As New Run inserts it, the boss restarted before it reached the task.
    let normal = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    spawn(resume(boss.clone(), normal.id, why.into(), None));
    assert_eq!(finished(&mut events, normal.id).await, RunState::Pass);
    let normal = boss.db().run(normal.id).unwrap().unwrap();
    assert_eq!(states(&normal), named(&[("off", Skipped)]));
    assert_eq!(lock(&calls).len(), 1, "nobody asked for it");
    fs::remove_file(&file).unwrap();
}

/// A disabled task Restart Task started, then cancelled: its run did not leave it out, so it is
/// cancelled like any task, and Restart Task of it starts it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_started_disabled_task_that_was_cancelled_starts_again() {
    let url = worker_hanging().await;
    let source = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"


@task(labels=[Label.x86], disabled=True)
def off():
    pass
";
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    let file = pipedef_file(&boss, "app", source);
    let mut events = boss.events.subscribe();
    let first = start(&boss, "app").await;
    assert_eq!(finished(&mut events, first.id).await, RunState::Pass);
    let restart_at = |path: String| {
        let boss = boss.clone();
        async move { restart(State(boss), AxumPath(path), HeaderMap::new()).await }
    };
    let Json(second) = restart_at(format!("{}/off", first.id)).await.unwrap();
    let off = second.tasks[0].id;
    until_logged(&mut events, off, "first try").await;
    assert_eq!(cancel(&boss, second.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, second.id).await, RunState::Fail);
    let cancelled = boss.db().run(second.id).unwrap().unwrap();
    let ran = &cancelled.tasks[0];
    assert_eq!((ran.state, ran.disabled), (Skipped, false));
    assert!(ran.started.is_some());

    let Json(third) = restart_at(format!("{}/off", second.id)).await.unwrap();
    let again = third.tasks[0].id;
    assert!(!third.tasks[0].disabled);
    until_logged(&mut events, again, "first try").await;
    assert_eq!(cancel(&boss, third.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, third.id).await, RunState::Fail);
    fs::remove_file(&file).unwrap();
}

/// Play on a skipped disabled task's page is Restart Task, even while another task is still
/// running: waiting for the run to end would leave that page with nothing to press. Restarting
/// the run itself still waits until it is over.
#[tokio::test(flavor = "multi_thread")]
async fn a_skipped_disabled_task_can_be_kicked_while_its_run_is_still_going() {
    let start_task = |mut form: Multipart| async move {
        let mut task = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("task") {
                task = field.text().await.unwrap();
            }
        }
        if task == "hold" {
            let forever =
                tokio_stream::pending::<Result<axum::body::Bytes, std::convert::Infallible>>();
            let body = axum::body::Body::from_stream(forever);
            return ([(header::CONTENT_TYPE, "text/event-stream")], body);
        }
        let body =
            axum::body::Body::from("event: stdout\ndata: ran off\n\nevent: exit\ndata: 0\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });

    let source = r#"
from bettertest import Labels, task

class Label(Labels):
    x86 = "x86"


@task(labels=[Label.x86], disabled=True)
def off():
    pass


@task(labels=[Label.x86])
def hold():
    pass
"#;
    // A slot for hold of each run, and one for off.
    let boss = boss(workers(&[(&url, &["x86"], 0, 3)]));
    let file = pipedef_file(&boss, "app", source);
    let mut events = boss.events.subscribe();
    let first = start(&boss, "app").await;
    let off = first.tasks[0].id;
    assert_eq!(until_ended(&mut events, off).await, Skipped);
    assert_eq!(
        boss.db().run(first.id).unwrap().unwrap().state,
        RunState::Running
    );

    let restart_at = |path: String| {
        let boss = boss.clone();
        async move { restart(State(boss), AxumPath(path), HeaderMap::new()).await }
    };
    let short = short_id(first.id);
    let running = format!("run {short} is still running. Restart it once it is over.");
    assert_eq!(
        restart_at(first.id.to_string()).await.unwrap_err(),
        (StatusCode::CONFLICT, running.clone())
    );
    assert_eq!(
        restart_at(format!("{}/hold", first.id)).await.unwrap_err(),
        (StatusCode::CONFLICT, running)
    );

    let Json(second) = restart_at(format!("{}/off", first.id)).await.unwrap();
    let kicked = second.tasks[0].id;
    let ended = until_ended(&mut events, kicked).await;
    assert_eq!(ended, Pass, "{:?}", log_text(&boss, kicked));
    assert!(
        log_text(&boss, kicked)
            .iter()
            .any(|line| line.contains("ran off")),
        "{:?}",
        log_text(&boss, kicked)
    );
    assert_eq!(
        boss.db().run(first.id).unwrap().unwrap().state,
        RunState::Running
    );
    fs::remove_file(&file).unwrap();
}

/// Play on a skipped disabled task starts it in place, in its own run, while another task of that
/// run is still going: no new run, the same task runs and passes, and its run goes on.
#[tokio::test(flavor = "multi_thread")]
async fn play_starts_a_skipped_disabled_task_in_its_own_run() {
    let start_task = |mut form: Multipart| async move {
        let mut task = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("task") {
                task = field.text().await.unwrap();
            }
        }
        if task == "hold" {
            let forever =
                tokio_stream::pending::<Result<axum::body::Bytes, std::convert::Infallible>>();
            let body = axum::body::Body::from_stream(forever);
            return ([(header::CONTENT_TYPE, "text/event-stream")], body);
        }
        let body =
            axum::body::Body::from("event: stdout\ndata: ran off\n\nevent: exit\ndata: 0\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });

    let source = r#"
from bettertest import Labels, task

class Label(Labels):
    x86 = "x86"


@task(labels=[Label.x86], disabled=True)
def off():
    pass


@task(labels=[Label.x86])
def hold():
    pass
"#;
    let boss = boss(workers(&[(&url, &["x86"], 0, 2)]));
    let file = pipedef_file(&boss, "app", source);
    let mut events = boss.events.subscribe();
    let first = start(&boss, "app").await;
    let off = first.tasks[0].id;
    assert_eq!(until_ended(&mut events, off).await, Skipped);

    let Json(run) = start_disabled(
        State(boss.clone()),
        AxumPath(off.to_string()),
        HeaderMap::new(),
    )
    .await
    .unwrap();
    assert_eq!(run.id, first.id, "Play started another run");
    let ended = loop {
        let state = until_ended(&mut events, off).await;
        if state != TaskState::Pending {
            break state;
        }
    };
    assert_eq!(ended, Pass);
    assert!(
        log_text(&boss, off)
            .iter()
            .any(|line| line.contains("ran off")),
        "{:?}",
        log_text(&boss, off)
    );
    let runs = boss.db().runs("app", 10).unwrap();
    assert_eq!(runs.len(), 1, "Play made {} runs", runs.len());
    let run = boss.db().run(first.id).unwrap().unwrap();
    assert_eq!(run.state, RunState::Running, "the run stopped going");
    assert!(!run.tasks[0].disabled);

    assert_eq!(cancel(&boss, first.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, first.id).await, RunState::Fail);
    fs::remove_file(&file).unwrap();
}

/// Two tasks nobody disabled, one of them in a Sandbox, and three that are: off, in the same Sandbox,
/// base, and child, which depends on base.
const PLAYABLE: &str = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\", parallel=True)


@task(labels=[Label.x86])
def ok(): pass

@task(sandbox=BOX)
def hold(): pass

@task(sandbox=BOX, disabled=True)
def off(): pass

@task(labels=[Label.x86], disabled=True)
def base(): pass

@task(labels=[Label.x86], disabled=True, depends=[base])
def child(): pass
";
// Their places in it.
const HOLD: usize = 1;
const OFF: usize = 2;
const BASE: usize = 3;
const CHILD: usize = 4;

/// A run of PLAYABLE, on a stand-in worker whose tasks named in `held` print "started" and end only
/// once they are out of it. The others pass at once.
struct Playing {
    boss: Shared,
    url: String,
    held: Arc<Mutex<BTreeSet<&'static str>>>,
    // What the worker was asked, in order.
    calls: Calls,
    events: broadcast::Receiver<Event>,
    run: Run,
    file: PathBuf,
}

impl Playing {
    /// The run has started, and has skipped its disabled tasks. It is over, unless `held` has one of
    /// its tasks.
    async fn new(held: &[&'static str]) -> Playing {
        let held = Arc::new(Mutex::new(held.iter().copied().collect::<BTreeSet<_>>()));
        let calls = Calls::default();
        let url = holding_worker(held.clone(), calls.clone()).await;
        let boss = boss(workers(&[(&url, &["x86"], 0, 8)]));
        let file = pipedef_file(&boss, "app", PLAYABLE);
        let mut events = boss.events.subscribe();
        let run = start(&boss, "app").await;
        if lock(&held).contains("hold") {
            assert_eq!(until_ended(&mut events, run.tasks[0].id).await, Pass);
            let asked = || lock(&calls).iter().any(|call| call.starts_with("hold"));
            wait_until("hold to run", asked).await;
        } else {
            assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
        }
        Playing {
            boss,
            url,
            held,
            calls,
            events,
            run,
            file,
        }
    }

    async fn play(&self, task: usize) -> Result<Run, Failure> {
        let id = AxumPath(self.run.tasks[task].id.to_string());
        let started = start_disabled(State(self.boss.clone()), id, HeaderMap::new()).await;
        started.map(|Json(run)| run)
    }

    /// Plays `task`, which `held` has, and waits until it runs.
    async fn play_held(&mut self, task: usize) {
        let run = self.play(task).await.unwrap();
        assert_eq!(run.id, self.run.id, "Play started another run");
        until_logged(&mut self.events, self.run.tasks[task].id, "started").await;
    }

    fn release(&self, task: &str) {
        assert!(lock(&self.held).remove(task));
    }

    /// The worker, which said it was stopping, is up again.
    fn worker_comes_back(&self) {
        let known = workers(&[(&self.url, &["x86"], 0, 8)]);
        let info = known[&self.url].worker.info.clone();
        self.boss
            .change_worker(&self.url, |w| (w.info, w.problem) = (info, None));
    }

    /// Another boss has the db, and goes on with the run. The one before says nothing more to it.
    fn boss_restarts(&mut self) {
        let next = boss(workers(&[(&self.url, &["x86"], 0, 8)]));
        std::mem::swap(&mut *next.db(), &mut *self.boss.db());
        lock(&next.pipedefs).insert("app".into(), Pipedef::File(self.file.clone()));
        self.boss = next;
        self.events = self.boss.events.subscribe();
        assert_eq!(self.boss.db().running_runs().unwrap(), [self.run.id]);
        let why = "the boss restarted".to_string();
        spawn(resume(self.boss.clone(), self.run.id, why, None));
    }

    async fn ends(&mut self) -> RunState {
        finished(&mut self.events, self.run.id).await
    }

    /// The run as the db has it: its state, and its tasks'.
    fn now(&self) -> (RunState, Vec<TaskState>) {
        let run = self.boss.db().run(self.run.id).unwrap().unwrap();
        (run.state, run.tasks.iter().map(|t| t.state).collect())
    }

    /// How often the worker was asked to run `task`.
    fn ran(&self, task: &str) -> usize {
        let calls = lock(&self.calls);
        calls.iter().filter(|call| call.starts_with(task)).count()
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}

async fn holding_worker(held: Arc<Mutex<BTreeSet<&'static str>>>, calls: Calls) -> String {
    let (starts, stops) = (calls.clone(), calls.clone());
    let started = Arc::new(AtomicUsize::new(0));
    let start_container = move || async move {
        let id = format!("c{}", started.fetch_add(1, Ordering::SeqCst) + 1);
        lock(&starts).push(format!("start {id}"));
        Json(json!({ "id": id }))
    };
    let start_task = move |mut form: Multipart| async move {
        let (mut task, mut target) = (String::new(), String::new());
        while let Some(field) = form.next_field().await.unwrap() {
            match field.name() {
                Some("task") => task = field.text().await.unwrap(),
                Some("target") => target = field.text().await.unwrap(),
                _ => {}
            }
        }
        lock(&calls).push(format!("{task} in {target}"));
        let line = Ok::<_, Infallible>("event: stdout\ndata: started\n\n");
        let exit = tokio_stream::StreamExt::then(tokio_stream::once(()), move |()| {
            let (held, task) = (held.clone(), task.clone());
            async move {
                while lock(&held).contains(task.as_str()) {
                    sleep(Duration::from_millis(5)).await;
                }
                Ok("event: exit\ndata: 0\n\n")
            }
        });
        let body = tokio_stream::StreamExt::chain(tokio_stream::once(line), exit);
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            Body::from_stream(body),
        )
    };
    let stop = move |AxumPath(id): AxumPath<String>| async move {
        lock(&stops).push(format!("stop {id}"));
        StatusCode::NO_CONTENT
    };
    let app = Router::new()
        .route("/start-container", post(start_container))
        .route("/start-task", post(start_task))
        .route("/container/{id}", axum::routing::delete(stop));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// The worker restarts while a task Play started in a finished run is on it: the run goes on, and
/// runs that task again, and nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn a_played_task_runs_again_after_its_worker_restarted() {
    let mut p = Playing::new(&["base"]).await;
    p.play_held(BASE).await;
    p.boss.worker_stopping(&p.url);
    until_waiting(&p.boss, p.run.tasks[BASE].id).await;
    p.release("base");
    p.worker_comes_back();
    assert_eq!(p.ends().await, RunState::Pass);
    assert_eq!(p.now().1, [Pass, Pass, Skipped, Pass, Skipped]);
    assert_eq!((p.ran("ok"), p.ran("hold"), p.ran("base")), (1, 1, 2));
}

/// The same, with the rest of the run still going: what the restart cut short all runs again.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_played_beside_its_run_runs_again_after_its_worker_restarted() {
    let mut p = Playing::new(&["hold", "base"]).await;
    p.play_held(BASE).await;
    p.boss.worker_stopping(&p.url);
    until_waiting(&p.boss, p.run.tasks[BASE].id).await;
    until_waiting(&p.boss, p.run.tasks[HOLD].id).await;
    p.release("base");
    p.release("hold");
    p.worker_comes_back();
    assert_eq!(p.ends().await, RunState::Pass);
    assert_eq!(p.now().1, [Pass, Pass, Skipped, Pass, Skipped]);
    assert_eq!((p.ran("ok"), p.ran("hold"), p.ran("base")), (1, 2, 2));
}

/// The boss restarts while a task Play started in a finished run is running: the next boss goes on
/// with that run, and runs that task again, and nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn a_played_task_runs_again_after_the_boss_restarted() {
    let mut p = Playing::new(&["base"]).await;
    p.play_held(BASE).await;
    p.boss_restarts();
    p.release("base");
    assert_eq!(p.ends().await, RunState::Pass);
    assert_eq!(p.now().1, [Pass, Pass, Skipped, Pass, Skipped]);
    assert_eq!((p.ran("ok"), p.ran("hold"), p.ran("base")), (1, 1, 2));
}

/// The worker, or the boss, restarts while a task Play started in a cancelled run is running: that
/// task runs again, and what the cancel ended stays as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_runs_nothing_again_that_a_cancel_ended() {
    for restarting in ["worker", "boss"] {
        let mut p = Playing::new(&["hold", "base"]).await;
        assert_eq!(cancel(&p.boss, p.run.id).await, Ok(StatusCode::NO_CONTENT));
        assert_eq!(p.ends().await, RunState::Fail);
        p.play_held(BASE).await;
        if restarting == "worker" {
            p.boss.worker_stopping(&p.url);
            p.worker_comes_back();
        } else {
            p.boss_restarts();
        }
        p.release("base");
        p.release("hold");
        assert_eq!(p.ends().await, RunState::Fail);
        let ran = (p.ran("ok"), p.ran("hold"), p.ran("base"));
        assert_eq!(ran, (1, 1, 2), "the {restarting} restarted");
        assert_eq!(p.now().1, [Pass, Skipped, Skipped, Pass, Skipped]);
    }
}

/// The same in a run one of whose tasks failed: the run has failed, so it does not go on, and the
/// played task fails, its log saying why. Restart Task runs it.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_fails_the_task_played_in_a_failed_run() {
    for restarting in ["worker", "boss"] {
        let mut p = Playing::new(&["base"]).await;
        {
            let db = p.boss.db();
            db.set_task_state(p.run.tasks[HOLD].id, Fail, 1).unwrap();
            db.set_run_state(p.run.id, RunState::Fail).unwrap();
        }
        p.play_held(BASE).await;
        let who = if restarting == "worker" {
            p.boss.worker_stopping(&p.url);
            format!("{} is restarting", p.url)
        } else {
            p.boss_restarts();
            "the boss restarted".to_string()
        };
        assert_eq!(p.ends().await, RunState::Fail);
        assert_eq!(p.now().1, [Pass, Fail, Skipped, Fail, Skipped]);
        let why = format!("{who}, and the run cannot go on: a task failed");
        let log = log_text(&p.boss, p.run.tasks[BASE].id);
        assert_eq!(log.last(), Some(&why));
        p.worker_comes_back();
        p.release("base");
        let again = AxumPath(format!("{}/base", p.run.id));
        let again = restart(State(p.boss.clone()), again, HeaderMap::new()).await;
        let Json(again) = again.unwrap();
        // It carries over the task that failed.
        assert_eq!(finished(&mut p.events, again.id).await, RunState::Fail);
        let again = p.boss.db().run(again.id).unwrap().unwrap();
        assert_eq!(again.tasks[BASE].state, Pass);
    }
}

/// A run cancelled while it goes on after a worker's restart ends with nothing left under way: what
/// the restart cut short is cancelled too.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_cancelled_as_its_worker_restarts_leaves_no_task_running() {
    let mut p = Playing::new(&["hold"]).await;
    p.boss.worker_stopping(&p.url);
    assert_eq!(cancel(&p.boss, p.run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(p.ends().await, RunState::Fail);
    assert_eq!(p.now().1, [Pass, Skipped, Skipped, Skipped, Skipped]);
    assert_eq!(p.ran("hold"), 1);
}

/// Cancelling a finished run Play started a task in cuts that task short, and the run failed. It is
/// a cancelled task like any other: Play does not start it, Restart Task does.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_run_ends_the_task_play_started_in_it() {
    let mut p = Playing::new(&["base"]).await;
    // A page open since before Play.
    let mut shown = p.boss.db().run(p.run.id).unwrap().unwrap();
    let mut heard = p.events.resubscribe();
    p.play_held(BASE).await;
    assert_eq!(cancel(&p.boss, p.run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(p.ends().await, RunState::Fail);
    while let Ok(event) = heard.try_recv() {
        shown.apply(&event);
    }
    let kept = p.boss.db().run(p.run.id).unwrap().unwrap();
    assert_eq!(shown, kept, "the page shows what the db has");
    assert_eq!(p.now().1, [Pass, Pass, Skipped, Skipped, Skipped]);
    let refused = conflict("base is not a skipped disabled task");
    assert_eq!(p.play(BASE).await.unwrap_err(), refused);
    p.release("base");
    let again = AxumPath(format!("{}/base", p.run.id));
    let Json(again) = restart(State(p.boss.clone()), again, HeaderMap::new())
        .await
        .unwrap();
    assert_eq!(finished(&mut p.events, again.id).await, RunState::Pass);
}

/// Two tasks played in one finished run run at the same time, and the run ends with the last of
/// them. Each is played once.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_ends_with_the_last_task_played_in_it() {
    let mut p = Playing::new(&["base", "off"]).await;
    p.play_held(BASE).await;
    let refused = conflict("base is not a skipped disabled task");
    assert_eq!(p.play(BASE).await.unwrap_err(), refused);
    p.play_held(OFF).await;
    p.release("base");
    assert_eq!(until_ended(&mut p.events, p.run.tasks[BASE].id).await, Pass);
    assert_eq!(p.now().0, RunState::Running);
    p.release("off");
    assert_eq!(p.ends().await, RunState::Pass);
    assert_eq!(p.now().1, [Pass, Pass, Pass, Pass, Skipped]);
    assert!(lock(&p.boss.going).is_empty());
}

/// A task played while the Sandbox it shares is up runs in it, and the Sandbox stops once both its
/// tasks have ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_played_task_shares_the_sandbox_that_is_up() {
    let mut p = Playing::new(&["hold", "off"]).await;
    p.play_held(OFF).await;
    p.release("hold");
    let hold = until_ended(&mut p.events, p.run.tasks[HOLD].id).await;
    assert_eq!(hold, Pass);
    p.release("off");
    assert_eq!(p.ends().await, RunState::Pass);
    let calls = lock(&p.calls).clone();
    let of_the_box = calls
        .iter()
        .filter(|call| call.contains("c1") || call.contains("c2"));
    assert_eq!(
        of_the_box.collect::<Vec<_>>(),
        [
            "start c1",
            "hold in container:c1",
            "off in container:c1",
            "stop c1"
        ]
    );
}

/// A task that depends on one Play started stays left out, and does not fail the run. Play starts it
/// once the one it depends on has passed.
#[tokio::test(flavor = "multi_thread")]
async fn what_depends_on_a_played_task_waits_for_its_own_play() {
    let mut p = Playing::new(&["base"]).await;
    let not_yet = conflict("child depends on base, which has not passed");
    assert_eq!(p.play(CHILD).await.unwrap_err(), not_yet);
    p.play_held(BASE).await;
    assert_eq!(p.play(CHILD).await.unwrap_err(), not_yet);
    p.release("base");
    assert_eq!(p.ends().await, RunState::Pass);
    assert_eq!(p.now().1, [Pass, Pass, Skipped, Pass, Skipped]);
    lock(&p.held).insert("child");
    p.play_held(CHILD).await;
    p.release("child");
    assert_eq!(p.ends().await, RunState::Pass);
    assert_eq!(p.now().1, [Pass, Pass, Skipped, Pass, Pass]);
}

/// Disabled tasks, one depending on the other, are skipped, and fail no run.
#[tokio::test(flavor = "multi_thread")]
async fn disabled_tasks_that_depend_on_each_other_do_not_fail_the_run() {
    let arm = quick_worker().await;
    let source = r#"
from bettertest import Labels, task

class Label(Labels):
    arm = "arm"
    x86 = "x86"

@task(labels=[Label.x86], disabled=True)
def gone():
    pass

@task(labels=[Label.x86], disabled=True, depends=[gone])
def too():
    pass

@task(labels=[Label.arm])
def ok():
    pass
"#;
    let file = std::env::temp_dir().join(format!("disabled-{}.py", Uuid::new_v4()));
    fs::write(&file, source).unwrap();
    let boss = boss(workers(&[(&arm, &["arm"], 0, 1)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file.clone()));
    let mut events = boss.events.subscribe();
    let run = start(&boss, "app").await;
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    let run = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(
        states(&run),
        named(&[("gone", Skipped), ("too", Skipped), ("ok", Pass)])
    );
    fs::remove_file(&file).unwrap();
}

/// Play cannot start a disabled task before what it depends on has passed, nor one that builds on
/// what another task did in the Sandbox they share, which stopped with it: it says why.
#[tokio::test(flavor = "multi_thread")]
async fn play_refuses_a_task_that_would_lack_what_it_depends_on() {
    let (url, _) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let source = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\")


@task(sandbox=BOX)
def install():
    pass


@task(sandbox=BOX, depends=[install], disabled=True)
def inspect():
    pass


@task(labels=[Label.x86], depends=[inspect], disabled=True)
def report():
    pass
";
    let (boss, run) = run_to_end(&url, source).await;
    // run_to_end removed the pipedef, which Play reads again.
    let file = pipedef_file(&boss, "app", source);
    assert_eq!(run.state, RunState::Pass);
    let play = |task: usize| {
        let id = run.tasks[task].id.to_string();
        let started = start_disabled(State(boss.clone()), AxumPath(id), HeaderMap::new());
        async { started.await.map(|_| ()).unwrap_err() }
    };
    let builds_on = "inspect builds on what other tasks did in its Sandbox: Restart Task runs them \
                     all";
    assert_eq!(play(1).await, conflict(builds_on));
    let not_yet = "report depends on inspect, which has not passed";
    assert_eq!(play(2).await, conflict(not_yet));
    fs::remove_file(&file).unwrap();
}

/// A disabled task in a shared sandbox is skipped without starting for it, and its siblings run.
#[tokio::test(flavor = "multi_thread")]
async fn a_disabled_task_in_a_shared_sandbox_is_skipped_and_its_siblings_run() {
    let (url, calls) = sandbox_worker(vec![0, 0], StatusCode::NO_CONTENT).await;
    let source = SHARED.replace(
        "@task(sandbox=BOX)\ndef smoke()",
        "@task(sandbox=BOX, disabled=True)\ndef smoke()",
    );
    let (_, run) = run_to_end(&url, &source).await;
    assert_eq!(run.state, RunState::Pass);
    assert_eq!(
        states(&run),
        named(&[("push", Pass), ("smoke", Skipped), ("check", Pass)])
    );
    assert_eq!(
        *lock(&calls),
        [
            "start c1",
            "push in container:c1",
            "check in container:c1",
            "stop c1"
        ]
    );
}

/// A pipeline sandbox whose first user is disabled starts at the next enabled task that needs it.
#[tokio::test(flavor = "multi_thread")]
async fn a_disabled_task_does_not_start_a_pipeline_sandbox() {
    let (url, calls) = sandbox_worker(vec![0], StatusCode::NO_CONTENT).await;
    let source = r#"
from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = "x86"

BOX = Sandbox(labels=[Label.x86], image="debian", independent=True)

@task(sandbox=BOX, disabled=True)
def prepare():
    pass

@task(sandbox=BOX)
def ok():
    pass
"#;
    let (_, run) = run_to_end(&url, source).await;
    assert_eq!(run.state, RunState::Pass);
    assert_eq!(states(&run), named(&[("prepare", Skipped), ("ok", Pass)]));
    assert_eq!(*lock(&calls), ["start c1", "ok in container:c1", "stop c1"]);
}

/// A stand-in worker whose task `hold` ends once `release` is notified, and its others at once,
/// all passing. Its container c1 will not stop.
async fn worker_holding(hold: &'static str, release: Arc<Notify>) -> String {
    let start_task = move |mut form: Multipart| async move {
        let mut task = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("task") {
                task = field.text().await.unwrap();
            }
        }
        if task == hold {
            release.notified().await;
        }
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            "event: exit\ndata: 0\n\n",
        )
    };
    let app = Router::new()
        .route(
            "/start-container",
            post(|| async { Json(json!({ "id": "c1" })) }),
        )
        .route("/start-task", post(start_task))
        .route(
            "/container/{id}",
            axum::routing::delete(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "stuck") }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// Waits up to 20 s for task `task` to end, from `events`: the state it ended in.
async fn until_ended(events: &mut broadcast::Receiver<Event>, task: Uuid) -> TaskState {
    let ended = async {
        loop {
            if let Ok(Event::TaskState { task: t, state, .. }) = events.recv().await
                && t == task
            {
                return state;
            }
        }
    };
    timeout(Duration::from_secs(20), ended)
        .await
        .unwrap_or_else(|_| panic!("task {task} never ended"))
}

/// Keeps worker `url` from taking any task, as an update does, so a task waiting for it waits on.
fn updating(boss: &Boss, url: &str) {
    let mut workers = lock(&boss.workers);
    workers.get_mut(url).unwrap().worker.updating = true;
}

/// In a parallel sandbox, task a ran and ended while b still waited for a slot; then the run was
/// cancelled, so b never got one. The sandbox will not stop: that shows in the log of a, the last
/// to use it, which keeps the pass it ended with.
#[tokio::test(flavor = "multi_thread")]
async fn a_parallel_sandbox_whose_last_task_never_started_leaves_the_others_as_they_ended() {
    let release = Arc::new(Notify::new());
    let url = worker_holding("a", release.clone()).await;
    let boss = boss(workers(&[(&url, &["x86"], 0, 1)]));
    let source = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"debian\", parallel=True)


@task(sandbox=BOX)
def a():
    pass


@task(sandbox=BOX)
def b():
    pass
";
    let file = pipedef_file(&boss, "app", source);
    let mut events = boss.events.subscribe();
    let run = start(&boss, "app").await;
    let (a, b) = (run.tasks[0].id, run.tasks[1].id);
    until_waiting(&boss, b).await;
    updating(&boss, &url);
    release.notify_one();
    assert_eq!(until_ended(&mut events, a).await, Pass);
    until_waiting(&boss, b).await;

    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    fs::remove_file(&file).unwrap();
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("a", Pass), ("b", Skipped)]));
    let said = format!("{url}/container/c1 said 500 Internal Server Error: stuck");
    assert_eq!(log_text(&boss, a).last(), Some(&said));
    assert_eq!(log_text(&boss, b), Vec::<String>::new());
}

/// A pipeline's sandbox, idle until a task elsewhere is done, is stopped all the same when the run is
/// cancelled meanwhile. It will not stop: the task that used it last says so in its log, but keeps
/// the pass it ended with.
#[tokio::test(flavor = "multi_thread")]
async fn a_pipeline_sandbox_that_will_not_stop_leaves_its_last_task_as_it_ended() {
    let release = Arc::new(Notify::new());
    let url = worker_holding("setup", release.clone()).await;
    let boss = boss(workers(&[(&url, &["x86"], 0, 1)]));
    let source = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

DEBIAN = Sandbox(labels=[Label.x86], image=\"debian\")


@task(sandbox=DEBIAN)
def setup():
    pass


@task(labels=[Label.x86], depends=[setup])
def between():
    pass


@task(sandbox=DEBIAN, depends=[between])
def verify():
    pass
";
    let file = pipedef_file(&boss, "app", source);
    let mut events = boss.events.subscribe();
    let run = start(&boss, "app").await;
    let [setup, between, verify] = [0, 1, 2].map(|task| run.tasks[task].id);
    until_logged(&mut events, setup, "started container").await;
    updating(&boss, &url);
    release.notify_one();
    until_waiting(&boss, between).await;

    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    fs::remove_file(&file).unwrap();
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(
        states(&kept),
        named(&[("setup", Pass), ("between", Skipped), ("verify", Skipped)])
    );
    let said = format!("{url}/container/c1 said 500 Internal Server Error: stuck");
    assert_eq!(log_text(&boss, setup).last(), Some(&said));
    assert_eq!(log_text(&boss, verify), Vec::<String>::new());
}

/// Starting a task of a big run costs it the same however many siblings it has: each copies its
/// own task, never the whole run (2,000 tasks each copying 2,000 was 4 million copies).
/// One thread does all of it, so its time leaves out its waiting for a CPU: the machine's load,
/// such as the vms other tests boot, does not count.
#[tokio::test]
async fn a_big_run_starts_its_tasks_without_copying_them_all_for_each() {
    let boss = boss(BTreeMap::new());
    let pipeline = Pipeline {
        tasks: (0..2000).map(|i| task(&format!("t{i}"))).collect(),
        sandboxes: Default::default(),
        groups: Default::default(),
    };
    let run = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run.clone()),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
    };
    let (started, waited) = (std::time::Instant::now(), waited_for_cpu());
    // No worker has the label: every task fails at once, saying so.
    assert!(!run_all(&r, &pipeline).await);
    let took = started.elapsed().saturating_sub(waited_for_cpu() - waited);
    println!("2000 tasks refused in {took:?}");
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert!(kept.tasks.iter().all(|t| t.state == Fail));
    assert!(took < Duration::from_millis(750), "took {took:?}");
}

/// A task that failed is a failure, though its run is cancelled before its end is recorded: a
/// shared sandbox's last task is recorded once the sandbox has stopped. Skipped, it would hide where
/// the run failed, and a run interrupted by a worker's restart would go on and run it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_failed_stays_failed_when_its_run_is_cancelled_while_its_sandbox_stops() {
    let calls: Calls = Arc::default();
    let release = Arc::new(Notify::new());
    let (heard, heard_stop, released) = (calls.clone(), calls.clone(), release.clone());
    let exits = Arc::new(Mutex::new([0, 0, 1].into_iter()));
    let start_task = move |_form: axum::body::Bytes| async move {
        lock(&heard).push("start-task".to_string());
        let code = lock(&exits).next().unwrap_or(0);
        let body = format!("event: exit\ndata: {code}\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let stop = move || async move {
        lock(&heard_stop).push("stopping c1".to_string());
        released.notified().await;
        StatusCode::NO_CONTENT
    };
    let app = Router::new()
        .route(
            "/start-container",
            post(|| async { Json(json!({ "id": "c1" })) }),
        )
        .route("/start-task", post(start_task))
        .route("/container/{id}", axum::routing::delete(stop));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    let boss = boss(workers(&[(&url, &["x86"], 0, 4)]));
    let file = pipedef_file(&boss, "app", SHARED);
    let mut events = boss.events.subscribe();
    let run = start(&boss, "app").await;
    let stopping = async {
        while !lock(&calls).iter().any(|call| call == "stopping c1") {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(20), stopping).await.unwrap();

    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    release.notify_one();
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    fs::remove_file(&file).unwrap();
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(
        states(&kept),
        named(&[("push", Pass), ("smoke", Pass), ("check", Fail)])
    );
}

/// A boss going on with run app, cut short by its restart at Second.twice, on commit main @ aaa…,
/// and still loading its pipedef, whose top level takes seconds. With the run, and the pipedef's
/// source and pipeline as they were before it slowed down.
async fn resuming_slowly() -> (Shared, Run, (String, Pipeline)) {
    let url = quick_worker().await;
    let (boss, pipeline, source) = two_tasks_on(&url).await;
    let Ok(Pipedef::File(file)) = boss.pipedef("app") else {
        panic!("app is a pipedef file")
    };
    fs::write(&file, format!("import time\n\ntime.sleep(4)\n{source}")).unwrap();
    let commit = Commit {
        sha: "a".repeat(40),
        branch: "main".into(),
    };
    let run = (boss.db())
        .insert_run("app", &pipeline, Some(commit), &BTreeMap::new())
        .unwrap();
    {
        let db = boss.db();
        db.start_task(run.tasks[0].id, &url, 1).unwrap();
        db.set_task_state(run.tasks[0].id, Pass, 2).unwrap();
        db.start_task(run.tasks[1].id, &url, 3).unwrap();
    }
    spawn(resume(
        boss.clone(),
        run.id,
        "the boss restarted".into(),
        None,
    ));
    sleep(Duration::from_millis(500)).await;
    (boss, run, (source, pipeline))
}

/// A run the boss is going on with can be cancelled while its pipedef loads: it ends, cancelled,
/// with nothing more started.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_resuming_can_be_cancelled_while_its_pipedef_loads() {
    let (boss, run, _) = resuming_slowly().await;
    let mut events = boss.events.subscribe();
    assert_eq!(cancel(&boss, run.id).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("once", Pass), ("twice", Skipped)]));
    assert!(lock(&boss.going).is_empty());
    assert!(boss.db().running_runs().unwrap().is_empty());
}

/// A newer commit of its branch replaces a run the boss is going on with, even while its pipedef
/// loads.
#[tokio::test(flavor = "multi_thread")]
async fn a_newer_commit_replaces_a_run_resuming() {
    let (boss, run, loaded) = resuming_slowly().await;
    let mut events = boss.events.subscribe();
    let newer = Commit {
        sha: "b".repeat(40),
        branch: "main".into(),
    };
    let replacing = begin_run(&boss, "app", loaded, Some(newer), &BTreeMap::new(), None);
    let replacing = replacing.unwrap();
    // Either may end first.
    let mut ended = BTreeMap::new();
    let both = async {
        while ended.len() < 2 {
            if let Ok(Event::RunFinished { run, state, .. }) = events.recv().await {
                ended.insert(run, state);
            }
        }
    };
    timeout(Duration::from_secs(20), both).await.unwrap();
    assert_eq!(ended[&run.id], RunState::Fail);
    assert_eq!(ended[&replacing.id], RunState::Pass);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(states(&kept), named(&[("once", Pass), ("twice", Skipped)]));
}

/// The tasks a stand-in worker runs now, each with the sender that lets it finish.
type Gates = Arc<Mutex<Vec<(String, oneshot::Sender<()>)>>>;

/// A stand-in worker where each task holds its slot until released through the channel, tracking
/// live concurrency so tests can assert every slot stays saturated.
struct GatedWorker {
    url: String,
    active: Arc<AtomicUsize>,
    started: Gates,
}

impl GatedWorker {
    async fn start() -> GatedWorker {
        let active = Arc::new(AtomicUsize::new(0));
        let started: Gates = Arc::new(Mutex::new(Vec::new()));
        let (a, s) = (active.clone(), started.clone());
        let start_task = move |mut form: Multipart| {
            let (active, started) = (a.clone(), s.clone());
            async move {
                let mut task = String::new();
                while let Some(field) = form.next_field().await.unwrap() {
                    if field.name() == Some("task") {
                        task = field.text().await.unwrap();
                    }
                }
                active.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = oneshot::channel();
                lock(&started).push((task, tx));
                let _ = rx.await;
                active.fetch_sub(1, Ordering::SeqCst);
                let body = "event: exit\ndata: 0\n\n";
                ([(header::CONTENT_TYPE, "text/event-stream")], body)
            }
        };
        let app = Router::new()
            .route("/start-task", post(start_task))
            .route("/hold", get(|| async { StatusCode::OK }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        spawn(async move { axum::serve(listener, app).await.unwrap() });
        GatedWorker {
            url,
            active,
            started,
        }
    }

    fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    /// Releases one currently running task on this worker, returning its name.
    fn release_one(&self) -> Option<String> {
        let mut started = lock(&self.started);
        if started.is_empty() {
            return None;
        }
        let (name, tx) = started.remove(0);
        let _ = tx.send(());
        Some(name)
    }

    /// Releases all currently running tasks on this worker.
    fn release_all(&self) {
        let tasks: Vec<_> = lock(&self.started).drain(..).collect();
        for (_, tx) in tasks {
            let _ = tx.send(());
        }
    }
}

async fn wait_until(desc: &str, mut cond: impl FnMut() -> bool) {
    timeout(Duration::from_secs(10), async {
        while !cond() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for: {desc}"));
}

/// With three workers of capacities 1, 2, and 4 (7 total slots) and 21 ready tasks, all three
/// workers saturate immediately and stay at 100% slot utilization as tasks finish until the queue
/// drains.
#[tokio::test(flavor = "multi_thread")]
async fn saturates_all_workers_across_different_capacities() {
    let w1 = GatedWorker::start().await;
    let w2 = GatedWorker::start().await;
    let w3 = GatedWorker::start().await;
    let boss = boss(workers(&[
        (&w1.url, &["ci"], 0, 1),
        (&w2.url, &["ci"], 0, 2),
        (&w3.url, &["ci"], 0, 4),
    ]));
    let mut source = String::from(
        "from bettertest import Labels, task\n\nclass L(Labels):\n    ci = \"ci\"\n\n",
    );
    for i in 0..21 {
        source.push_str(&format!("@task(labels=[L.ci])\ndef t{i}(): pass\n\n"));
    }
    let pipeline = pipedef::parse(&source).await.unwrap();
    let mut events = boss.events.subscribe();
    let run = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();

    // Immediately saturates all 7 slots across all 3 workers (1 + 2 + 4).
    wait_until("all 3 workers saturated (1, 2, 4)", || {
        w1.active() == 1 && w2.active() == 2 && w3.active() == 4
    })
    .await;
    assert_eq!(lock(&boss.waiting).len(), 14);

    // Release tasks one at a time across each worker and verify every freed slot refills
    // immediately while queued tasks remain.
    for remaining_after in (0..14).rev() {
        let worker = match remaining_after % 3 {
            0 => &w1,
            1 => &w2,
            _ => &w3,
        };
        assert!(worker.release_one().is_some());
        wait_until("freed slot immediately refilled", || {
            w1.active() == 1
                && w2.active() == 2
                && w3.active() == 4
                && lock(&boss.waiting).len() == remaining_after
        })
        .await;
    }

    // Drain the final 7 active tasks.
    w1.release_all();
    w2.release_all();
    w3.release_all();
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    assert!(lock(&boss.waiting).is_empty());
}

/// Older queued tasks waiting on the one worker with their label, which is full, must not head-of-line block newer tasks that
/// can run on other free workers with matching labels.
#[tokio::test(flavor = "multi_thread")]
async fn no_head_of_line_blocking_across_heterogeneous_labels() {
    let arm_a = GatedWorker::start().await;
    let arm_b = GatedWorker::start().await;
    let x86 = GatedWorker::start().await;
    let boss = boss(workers(&[
        (&arm_a.url, &["arm", "rig"], 0, 2),
        (&arm_b.url, &["arm"], 0, 1),
        (&x86.url, &["x86"], 0, 4),
    ]));

    // Run 1 (older): 4 tasks that only arm_a (capacity 2) has the label for, leaving 2 queued.
    let mut src1 = String::from(
        "from bettertest import Labels, task\n\nclass L(Labels):\n    rig = \"rig\"\n\n",
    );
    for i in 0..4 {
        src1.push_str(&format!("@task(labels=[L.rig])\ndef rig_{i}(): pass\n\n"));
    }
    let pipe1 = pipedef::parse(&src1).await.unwrap();
    let mut events = boss.events.subscribe();
    let run1 = begin_run(&boss, "r1", (src1, pipe1), None, &BTreeMap::new(), None).unwrap();

    wait_until("run1 fills arm_a and queues 2", || {
        arm_a.active() == 2 && lock(&boss.waiting).len() == 2
    })
    .await;

    // Run 2 (newer): 2 arm tasks + 5 x86 tasks. Even while run1's 2 older tasks wait for arm_a,
    // run2 must immediately saturate arm_b (1/1) and x86 (4/4).
    let mut src2 = String::from(
        "from bettertest import Labels, task\n\nclass L(Labels):\n    arm = \"arm\"\n    x86 = \"x86\"\n\n",
    );
    for i in 0..2 {
        src2.push_str(&format!("@task(labels=[L.arm])\ndef arm_{i}(): pass\n\n"));
    }
    for i in 0..5 {
        src2.push_str(&format!("@task(labels=[L.x86])\ndef x86_{i}(): pass\n\n"));
    }
    let pipe2 = pipedef::parse(&src2).await.unwrap();
    let run2 = begin_run(&boss, "r2", (src2, pipe2), None, &BTreeMap::new(), None).unwrap();

    wait_until("all 7 slots saturated across arm_a, arm_b, and x86", || {
        arm_a.active() == 2 && arm_b.active() == 1 && x86.active() == 4
    })
    .await;
    // 2 rig + 1 arm + 1 x86 still queued.
    assert_eq!(lock(&boss.waiting).len(), 4);

    // Release everything in waves until both runs complete.
    let mut done = BTreeSet::new();
    let drain = async {
        while done.len() < 2 {
            arm_a.release_all();
            arm_b.release_all();
            x86.release_all();
            while let Ok(ev) = events.try_recv() {
                if let Event::RunFinished { run, state, .. } = ev {
                    assert_eq!(state, RunState::Pass);
                    done.insert(run);
                }
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(15), drain).await.unwrap();
    assert!(done.contains(&run1.id) && done.contains(&run2.id));
    assert!(lock(&boss.waiting).is_empty());
}

/// A DAG fan-out from a single build task immediately saturates every slot across all workers.
#[tokio::test(flavor = "multi_thread")]
async fn dag_fan_out_saturates_all_worker_slots() {
    let w1 = GatedWorker::start().await;
    let w2 = GatedWorker::start().await;
    let w3 = GatedWorker::start().await;
    let boss = boss(workers(&[
        (&w1.url, &["ci"], 0, 1),
        (&w2.url, &["ci"], 0, 2),
        (&w3.url, &["ci"], 0, 4),
    ]));
    let mut source = String::from(
        "from bettertest import Labels, task\n\nclass L(Labels):\n    ci = \"ci\"\n\n@task(labels=[L.ci])\ndef build(): pass\n\n",
    );
    let mut deps = Vec::new();
    for i in 0..14 {
        source.push_str(&format!(
            "@task(labels=[L.ci], depends=[build])\ndef check_{i}(): pass\n\n"
        ));
        deps.push(format!("check_{i}"));
    }
    source.push_str(&format!(
        "@task(labels=[L.ci], depends=[{}])\ndef summary(): pass\n",
        deps.join(", ")
    ));
    let pipeline = pipedef::parse(&source).await.unwrap();
    let mut events = boss.events.subscribe();
    let run = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .unwrap();

    // Wait for build to start on one worker, then release it.
    wait_until("build starts", || {
        w1.active() + w2.active() + w3.active() == 1
    })
    .await;
    w1.release_all();
    w2.release_all();
    w3.release_all();

    // Fan-out of 14 checks must immediately saturate all 7 slots (1 + 2 + 4).
    wait_until("fan-out saturates all 7 slots", || {
        w1.active() == 1 && w2.active() == 2 && w3.active() == 4
    })
    .await;
    assert_eq!(lock(&boss.waiting).len(), 7);

    // Release first wave of 7 checks -> second wave of 7 checks immediately saturates all 7 slots.
    w1.release_all();
    w2.release_all();
    w3.release_all();
    wait_until("second wave of 7 checks saturates all 7 slots", || {
        w1.active() == 1 && w2.active() == 2 && w3.active() == 4 && lock(&boss.waiting).is_empty()
    })
    .await;

    // Release second wave -> summary runs -> release summary -> run passes.
    w1.release_all();
    w2.release_all();
    w3.release_all();
    wait_until("summary starts", || {
        w1.active() + w2.active() + w3.active() == 1
    })
    .await;
    w1.release_all();
    w2.release_all();
    w3.release_all();
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    assert!(lock(&boss.waiting).is_empty());
}

/// Multiple concurrent runs saturate all eligible worker slots while still giving freed slots to
/// the oldest run first.
#[tokio::test(flavor = "multi_thread")]
async fn multiple_runs_saturate_all_workers_in_priority_order() {
    let w1 = GatedWorker::start().await;
    let w2 = GatedWorker::start().await;
    let boss = boss(workers(&[
        (&w1.url, &["ci"], 0, 2),
        (&w2.url, &["ci"], 0, 3),
    ]));

    let make_src = |prefix: &str, count: usize| {
        let mut s = String::from(
            "from bettertest import Labels, task\n\nclass L(Labels):\n    ci = \"ci\"\n\n",
        );
        for i in 0..count {
            s.push_str(&format!(
                "@task(labels=[L.ci])\ndef {prefix}_{i}(): pass\n\n"
            ));
        }
        s
    };

    let src1 = make_src("old", 3);
    let pipe1 = pipedef::parse(&src1).await.unwrap();
    let src2 = make_src("new", 5);
    let pipe2 = pipedef::parse(&src2).await.unwrap();

    let mut events = boss.events.subscribe();
    let run1 = begin_run(&boss, "r1", (src1, pipe1), None, &BTreeMap::new(), None).unwrap();
    let run2 = begin_run(&boss, "r2", (src2, pipe2), None, &BTreeMap::new(), None).unwrap();

    // All 5 slots (2 + 3) must saturate immediately: 3 from run1 + 2 from run2, 3 from run2 queued.
    wait_until("both workers saturated across two runs", || {
        w1.active() == 2 && w2.active() == 3 && lock(&boss.waiting).len() == 3
    })
    .await;

    let mut done = BTreeSet::new();
    let drain = async {
        while done.len() < 2 {
            w1.release_all();
            w2.release_all();
            while let Ok(ev) = events.try_recv() {
                if let Event::RunFinished { run, state, .. } = ev {
                    assert_eq!(state, RunState::Pass);
                    done.insert(run);
                }
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(15), drain).await.unwrap();
    assert!(done.contains(&run1.id) && done.contains(&run2.id));
    assert!(lock(&boss.waiting).is_empty());
}
