// Tests of boss/schedule.rs: when the tasks of a run start and end, against the stand-in workers of
// test/runs.rs. A child of its tests, for its helpers.

use super::*;

/// What happened to the tasks of `run`, in order: "a starts", "a pass".
fn seen(events: &mut broadcast::Receiver<Event>, run: &Run) -> Vec<String> {
    let name = |task| {
        (run.tasks.iter().find(|t| t.id == task))
            .map(|t| t.name.clone())
            .unwrap()
    };
    let mut seen = vec![];
    while let Ok(event) = events.try_recv() {
        match event {
            Event::TaskStarted { task, .. } => seen.push(format!("{} starts", name(task))),
            Event::TaskState { task, state, .. } => {
                seen.push(format!("{} {}", name(task), state.as_str()));
            }
            _ => {}
        }
    }
    seen
}

fn at(seen: &[String], what: &str) -> usize {
    let found = seen.iter().position(|s| s == what);
    found.unwrap_or_else(|| panic!("no {what:?} in {seen:?}"))
}

/// A stand-in worker whose tasks each take as many milliseconds as the last part of their name
/// says, and fail if it starts with "bad": `build_100`, `bad_10`.
async fn timed_worker() -> String {
    let start_task = |mut form: Multipart| async move {
        let (mut task, mut chose) = (String::new(), String::new());
        while let Some(field) = form.next_field().await.unwrap() {
            match field.name() {
                Some("task") => task = field.text().await.unwrap(),
                Some("chose") => {
                    chose = format!("event: stdout\ndata: {}\n\n", field.text().await.unwrap());
                }
                _ => {}
            }
        }
        let ms = task.rsplit('_').next().and_then(|ms| ms.parse().ok());
        sleep(Duration::from_millis(ms.unwrap_or(0))).await;
        let code = i32::from(task.starts_with("bad"));
        let body = format!("{chose}event: exit\ndata: {code}\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// Runs `source` on a timed worker of `slots`: the run, and what happened in it, in order.
async fn timed(slots: u32, source: &str) -> (Run, Vec<String>) {
    let url = timed_worker().await;
    let boss = boss(workers(&[(&url, &["x86"], 0, slots)]));
    let mut events = boss.events.subscribe();
    let run = run_with(&boss, source).await;
    let seen = seen(&mut events, &run);
    (run, seen)
}

/// Two builds, one slow, and a slow test of the quick one: it starts while the slow one still
/// builds, which no fixed order allows without holding something else up.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_starts_as_soon_as_what_it_depends_on_has_passed() {
    let source = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"

on = dict(labels=[Label.x86])

@task(**on)
def hello_500(): pass

@task(**on)
def world_100(): pass

@task(**on, depends=[hello_500])
def test_hello_100(): pass

@task(**on, depends=[world_100])
def test_world_500(): pass

@task(**on, depends=[hello_500, world_100])
def together_100(): pass
";
    let (run, seen) = timed(4, source).await;
    assert_eq!(run.state, RunState::Pass);
    assert!(
        at(&seen, "test_world_500 starts") < at(&seen, "hello_500 pass"),
        "it waited for a build it does not depend on: {seen:?}"
    );
    for (after, before) in [
        ("test_world_500 starts", "world_100 pass"),
        ("test_hello_100 starts", "hello_500 pass"),
        ("together_100 starts", "hello_500 pass"),
        ("together_100 starts", "world_100 pass"),
    ] {
        assert!(at(&seen, before) < at(&seen, after), "{seen:?}");
    }
}

/// A failure skips what depends on it, however far down, and nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_skips_only_what_depends_on_it() {
    let source = "from bettertest import Labels, task


class Label(Labels):
    x86 = \"x86\"

on = dict(labels=[Label.x86])

@task(**on)
def bad_10(): pass

@task(**on)
def good_100(): pass

@task(**on, depends=[bad_10])
def child(): pass

@task(**on, depends=[child, good_100])
def grandchild(): pass

@task(**on, depends=[good_100])
def other(): pass
";
    let (run, seen) = timed(4, source).await;
    assert_eq!(run.state, RunState::Fail);
    let states: Vec<TaskState> = run.tasks.iter().map(|t| t.state).collect();
    assert_eq!(states, [Fail, Pass, Skipped, Skipped, Pass]);
    // Doomed already, it says so without waiting for good_100.
    assert!(at(&seen, "grandchild skipped") < at(&seen, "good_100 pass"));
}

const IN_LINE: &str = "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

VM = Sandbox(labels=[Label.x86], image=\"debian\")

@task(labels=[Label.x86])
def package(): pass

@task(sandbox=VM)
def boot(): pass

@task(sandbox=VM, depends=[boot, package])
def install(): pass

@task(sandbox=VM, depends=[install])
def check(): pass

@task(labels=[Label.x86], depends=[check])
def report(): pass
";

/// One container for the tasks of a Sandbox, in the order they depend on each other, stopped once
/// the last has run, before what depends on that one starts.
#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_lives_from_its_first_task_to_its_last() {
    let (url, calls) = sandbox_worker(vec![], StatusCode::OK).await;
    let (_, run) = run_to_end(&url, IN_LINE).await;
    assert_eq!(run.state, RunState::Pass);
    let calls = lock(&calls).clone();
    let place = |what: &str| {
        let found = calls.iter().position(|call| call.starts_with(what));
        found.unwrap_or_else(|| panic!("no {what} in {calls:?}"))
    };
    let starts = calls.iter().filter(|call| call.starts_with("start "));
    assert_eq!(starts.count(), 1, "{calls:?}");
    let line = ["start c1", "boot", "install", "check", "stop c1", "report"].map(place);
    assert!(line.is_sorted(), "{calls:?}");
    assert!(calls[place("install")].contains("c1"), "{calls:?}");
}

/// When the tasks that were to use it are skipped, a Sandbox that waits for them stops.
#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_nothing_will_use_any_more_stops() {
    // boot passes and package fails, whichever is first: the worker tells them apart by name.
    let source = IN_LINE.replace("package", "bad_200");
    let stopped = Arc::new(AtomicUsize::new(0));
    let url = {
        let stopped = stopped.clone();
        let tasks = timed_worker().await;
        let forward = move |request: axum::extract::Request| async move {
            let client = reqwest::Client::new();
            let kind = request.headers()[header::CONTENT_TYPE].clone();
            let body = axum::body::to_bytes(request.into_body(), usize::MAX).await;
            let sent = client.post(format!("{tasks}/start-task"));
            let sent = sent.header("content-type", kind).body(body.unwrap());
            let answer = sent.send().await.unwrap().text().await.unwrap();
            ([(header::CONTENT_TYPE, "text/event-stream")], answer)
        };
        let delete = move || async move {
            stopped.fetch_add(1, Ordering::SeqCst);
            StatusCode::OK
        };
        let app = Router::new()
            .route(
                "/start-container",
                post(|| async { Json(json!({ "id": "c1" })) }),
            )
            .route("/start-task", post(forward))
            .route("/container/{id}", axum::routing::delete(delete));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    };
    let (boss, run) = run_to_end(&url, &source).await;
    let states: Vec<TaskState> = run.tasks.iter().map(|t| t.state).collect();
    assert_eq!(states, [Fail, Pass, Skipped, Skipped, Skipped]);
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
    assert!(lock(&boss.going).is_empty());
}

/// Its container would not start: the task that asked for it fails, and the rest of the Sandbox's,
/// which could not run either, are skipped.
#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_that_will_not_start_skips_its_other_tasks() {
    let app = Router::new().route(
        "/start-container",
        post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "no such image") }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    for how in ["independent=True", "parallel=True"] {
        let source = format!(
            "from bettertest import Labels, Sandbox, task


class Label(Labels):
    x86 = \"x86\"

BOX = Sandbox(labels=[Label.x86], image=\"nope\", {how})

@task(sandbox=BOX)
def a(): pass

@task(sandbox=BOX)
def b(): pass
"
        );
        let (_, run) = run_to_end(&url, &source).await;
        let states: Vec<TaskState> = run.tasks.iter().map(|t| t.state).collect();
        assert_eq!(states, [Fail, Skipped], "{how}");
    }
}

fn choosing(x86: &str, arm: &str) -> String {
    format!(
        "from bettertest import Labels, depends, either, task

class Label(Labels):
    x86 = 'x86'
    arm = 'arm'

@task(labels=[Label.x86])
def {x86}(): pass

@task(labels=[Label.arm])
def {arm}(): pass

def add(name):
    def body(app=either(depends({x86}), depends({arm}))): pass
    globals()[name] = task()(body)

add('one_2400')
add('two_2400')
"
    )
}

/// Tasks that take either arch's build start when the first passes, on a worker of its arch and
/// told which they got. One still waiting takes the other arch's once that passes.
#[tokio::test(flavor = "multi_thread")]
async fn tasks_of_either_build_spread_as_the_builds_pass() {
    let (x86, arm) = (timed_worker().await, timed_worker().await);
    let boss = boss(workers(&[(&x86, &["x86"], 0, 1), (&arm, &["arm"], 0, 1)]));
    let mut events = boss.events.subscribe();
    let run = run_with(&boss, &choosing("quick_10", "slow_800")).await;
    let seen = seen(&mut events, &run);
    assert_eq!(run.state, RunState::Pass, "{seen:?}");
    let (first, then) = if run.tasks[2].worker.as_ref() == Some(&x86) {
        (2, 3)
    } else {
        (3, 2)
    };
    let (first, then) = (&run.tasks[first], &run.tasks[then]);
    let started = at(&seen, &format!("{} starts", first.name));
    assert!(started < at(&seen, "slow_800 pass"), "{seen:?}");
    assert_eq!(log_text(&boss, first.id)[0], "quick_10");
    assert_eq!(then.worker.as_ref(), Some(&arm));
    assert_eq!(log_text(&boss, then.id)[0], "slow_800");
}

/// One build failing stops nothing that could take the other; both failing skips them.
#[tokio::test(flavor = "multi_thread")]
async fn tasks_of_either_build_are_skipped_only_without_both() {
    let (x86, arm) = (timed_worker().await, timed_worker().await);
    let boss = boss(workers(&[(&x86, &["x86"], 0, 2), (&arm, &["arm"], 0, 2)]));
    let run = run_with(&boss, &choosing("bad_10", "good_100")).await;
    let (one, two) = (TaskState::Pass, TaskState::Pass);
    assert_eq!(
        states(&run),
        named(&[
            ("bad_10", TaskState::Fail),
            ("good_100", TaskState::Pass),
            ("one_2400", one),
            ("two_2400", two)
        ])
    );
    assert_eq!(run.state, RunState::Fail);
    let run = run_with(&boss, &choosing("bad_10", "bad_50")).await;
    assert!(run.tasks[2..].iter().all(|t| t.state == TaskState::Skipped));
}

/// A cached task goes back to the worker it passed on.
#[tokio::test(flavor = "multi_thread")]
async fn a_cached_task_returns_to_its_worker() {
    let source = "from bettertest import cache, task

@task(image='debian')
@cache(keep=['target'])
def build(source='source.tar'): pass
";
    let (a, _) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let (b, _) = sandbox_worker(vec![], StatusCode::NO_CONTENT).await;
    let boss = boss(workers(&[(&a, &["x86"], 0, 1), (&b, &["x86"], 0, 1)]));
    assert_eq!(boss.db().last_passed_on("app", "build").unwrap(), None);
    let first = run_with(&boss, source).await.tasks[0].worker.clone();
    assert!(first.is_some());
    for _ in 0..6 {
        let run = run_with(&boss, source).await;
        assert_eq!(run.tasks[0].worker, first);
    }
}
