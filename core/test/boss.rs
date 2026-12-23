// Tests of boss/mod.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicUsize, Ordering},
};

// The tests of the boss's own modules, children of these so they share the helpers below.
#[path = "artifacts.rs"]
mod artifact_tests;
#[path = "runs.rs"]
mod run_tests;
#[path = "secrets.rs"]
mod secret_tests;
#[path = "users.rs"]
mod user_tests;
#[path = "workers.rs"]
mod worker_tests;

fn task(name: &str) -> Task {
    Task {
        name: name.into(),
        worker: None,
        labels: vec!["x86".into()],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled: false,
    }
}

// Build (compile), Test (unit, e2e), Deploy (shared sandbox: push, smoke).
fn pipeline() -> Pipeline {
    let stage = |name: &str, tasks: &[&str]| Stage {
        name: name.into(),
        sandbox: None,
        tasks: tasks.iter().map(|t| task(t)).collect(),
    };
    let mut deploy = stage("Deploy", &["push", "smoke"]);
    deploy.sandbox = Some(Sandbox {
        worker: None,
        labels: vec!["x86".into()],
        image: Some(Image::Name("debian".into())),
        vm: None,
        arch: None,
        parallel: false,
    });
    Pipeline {
        stages: vec![
            stage("Build", &["compile"]),
            stage("Test", &["unit", "e2e"]),
            deploy,
        ],
        sandboxes: Default::default(),
    }
}

fn run(states: &[(&str, &[(&str, TaskState)])]) -> Run {
    Run {
        id: Uuid::from_u128(0xabcdef),
        pipeline: "app".into(),
        state: RunState::Fail,
        stages: states
            .iter()
            .map(|(stage, tasks)| StageRun {
                name: stage.to_string(),
                tasks: tasks
                    .iter()
                    .map(|(name, state)| TaskRun {
                        id: Uuid::new_v4(),
                        name: name.to_string(),
                        state: *state,
                        started: None,
                        ended: None,
                        carried_from: None,
                        tests: None,
                        disabled: false,
                    })
                    .collect(),
            })
            .collect(),
        commit: None,
    }
}

fn names(carried: &BTreeMap<(String, String), TaskRun>) -> Vec<String> {
    carried.keys().map(|(s, t)| format!("{s}.{t}")).collect()
}

use TaskState::{Fail, Pass, Skipped};

#[test]
fn restarting_a_task_carries_over_what_came_before_and_its_siblings() {
    let earlier = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Pass), ("e2e", Fail)]),
        ("Deploy", &[("push", Skipped), ("smoke", Skipped)]),
    ]);
    let carried = carry_over(&earlier, &pipeline(), Some("Test"), Some("e2e"));
    assert_eq!(names(&carried.unwrap()), ["Build.compile", "Test.unit"]);
    // The whole stage, then.
    let carried = carry_over(&earlier, &pipeline(), Some("Test"), None);
    assert_eq!(names(&carried.unwrap()), ["Build.compile"]);
    // And the whole run.
    let carried = carry_over(&earlier, &pipeline(), None, None);
    assert!(carried.unwrap().is_empty());
}

#[test]
fn a_failed_earlier_stage_cannot_be_carried_over() {
    let earlier = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Pass), ("e2e", Fail)]),
        ("Deploy", &[("push", Skipped), ("smoke", Skipped)]),
    ]);
    let refused = carry_over(&earlier, &pipeline(), Some("Deploy"), None);
    assert_eq!(
        refused.unwrap_err(),
        (
            StatusCode::CONFLICT,
            "Test.e2e failed in run 000000, so the stages after it have nothing to build on. \
             Restart Test instead."
                .to_string()
        )
    );
}

#[test]
fn a_task_in_a_shared_sandbox_restarts_its_whole_stage() {
    let earlier = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Pass), ("e2e", Pass)]),
        ("Deploy", &[("push", Pass), ("smoke", Fail)]),
    ]);
    let carried = carry_over(&earlier, &pipeline(), Some("Deploy"), Some("smoke"));
    assert_eq!(
        names(&carried.unwrap()),
        ["Build.compile", "Test.e2e", "Test.unit"]
    );
}

#[test]
fn a_task_in_a_parallel_shared_sandbox_restarts_alone() {
    let earlier = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Pass), ("e2e", Pass)]),
        ("Deploy", &[("push", Pass), ("smoke", Fail)]),
    ]);
    let mut pipeline = pipeline();
    if let Some(sandbox) = &mut pipeline.stages[2].sandbox {
        sandbox.parallel = true;
    }
    let carried = carry_over(&earlier, &pipeline, Some("Deploy"), Some("smoke"));
    assert_eq!(
        names(&carried.unwrap()),
        ["Build.compile", "Deploy.push", "Test.e2e", "Test.unit"]
    );
}

// Build (compile), Install (debian, fedora), Reboot (debian, fedora), Check (web); the debian
// and fedora tasks run in the pipeline's sandboxes DEBIAN and FEDORA.
fn spanning_pipeline() -> Pipeline {
    let in_sandbox = |name: &str, sandbox: &str| Task {
        sandbox: Some(sandbox.into()),
        needs: vec![],
        secrets: vec![],
        labels: vec![],
        ..task(name)
    };
    let stage = |name: &str, tasks: Vec<Task>| Stage {
        name: name.into(),
        sandbox: None,
        tasks,
    };
    let vm = |image: &str| Sandbox {
        worker: None,
        labels: vec!["x86".into()],
        image: None,
        vm: Some(image.into()),
        arch: None,
        parallel: false,
    };
    let both = || {
        vec![
            in_sandbox("debian", "DEBIAN"),
            in_sandbox("fedora", "FEDORA"),
        ]
    };
    Pipeline {
        stages: vec![
            stage("Build", vec![task("compile")]),
            stage("Install", both()),
            stage("Reboot", both()),
            stage("Check", vec![task("web")]),
        ],
        sandboxes: [
            ("DEBIAN".into(), vm("debian")),
            ("FEDORA".into(), vm("fedora")),
        ]
        .into(),
    }
}

#[test]
fn a_sandbox_spanning_stages_stops_after_the_last_one_using_it() {
    use TaskState::Pending;
    let pipeline = spanning_pipeline();
    let mut run = run(&[
        ("Build", &[("compile", Pending)]),
        ("Install", &[("debian", Pending), ("fedora", Pending)]),
        ("Reboot", &[("debian", Pending), ("fedora", Pending)]),
        ("Check", &[("web", Pending)]),
    ]);
    let names = |run: &Run, index| {
        last_used_in(&pipeline, run, index)
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&run, 0), Vec::<String>::new());
    assert_eq!(names(&run, 1), Vec::<String>::new());
    assert_eq!(names(&run, 2), ["DEBIAN", "FEDORA"]);
    assert_eq!(names(&run, 3), Vec::<String>::new());
    // A task the run leaves out does not keep its sandbox up.
    run.stages[2].tasks[0].disabled = true;
    assert_eq!(names(&run, 1), ["DEBIAN"]);
    assert_eq!(names(&run, 2), ["FEDORA"]);
}

#[test]
fn restarting_a_stage_that_uses_a_spanning_sandbox_restarts_from_its_first_stage() {
    let pipeline = spanning_pipeline();
    // Reboot needs DEBIAN and FEDORA as Install left them: Install restarts too.
    assert_eq!(restart_start(&pipeline, 2, None), (1, None));
    assert_eq!(restart_start(&pipeline, 2, Some("debian")), (1, None));
    // Install is where they start, but a task in a sandbox restarts its whole stage.
    assert_eq!(restart_start(&pipeline, 1, Some("debian")), (1, None));
    // Check and Build use no sandbox: as before.
    assert_eq!(restart_start(&pipeline, 3, Some("web")), (3, Some("web")));
    assert_eq!(restart_start(&pipeline, 0, None), (0, None));
    let earlier = run(&[
        ("Build", &[("compile", Pass)]),
        ("Install", &[("debian", Pass), ("fedora", Pass)]),
        ("Reboot", &[("debian", Fail), ("fedora", Pass)]),
        ("Check", &[("web", Skipped)]),
    ]);
    let carried = carry_over(&earlier, &pipeline, Some("Reboot"), Some("debian"));
    assert_eq!(names(&carried.unwrap()), ["Build.compile"]);
}

#[test]
fn an_interrupted_run_goes_on_from_its_first_stage_not_passed() {
    use TaskState::{Pending, Running};
    let interrupted = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Pass), ("e2e", Running)]),
        ("Deploy", &[("push", Pending), ("smoke", Pending)]),
    ]);
    assert_eq!(resume_from(&interrupted, &pipeline()), Some(1));
    // Cut short, its tasks were skipped: the same.
    let interrupted = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Skipped), ("e2e", Skipped)]),
        ("Deploy", &[("push", Skipped), ("smoke", Skipped)]),
    ]);
    assert_eq!(resume_from(&interrupted, &pipeline()), Some(1));
    // A failed task failed the run, restart or not. Every task passed: nothing is left to run.
    let failed = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Fail), ("e2e", Running)]),
        ("Deploy", &[("push", Pending), ("smoke", Pending)]),
    ]);
    assert_eq!(resume_from(&failed, &pipeline()), None);
    let passed = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Pass), ("e2e", Pass)]),
        ("Deploy", &[("push", Pass), ("smoke", Pass)]),
    ]);
    assert_eq!(resume_from(&passed, &pipeline()), None);
    // A task the run left out, and skipped, does not keep the run from being over.
    let mut passed = run(&[
        ("Build", &[("compile", Skipped)]),
        ("Test", &[("unit", Pass), ("e2e", Pass)]),
        ("Deploy", &[("push", Pass), ("smoke", Pass)]),
    ]);
    passed.stages[0].tasks[0].disabled = true;
    assert_eq!(resume_from(&passed, &pipeline()), None);
    // Reboot needs DEBIAN and FEDORA as Install left them, gone with the restart: from Install.
    let interrupted = run(&[
        ("Build", &[("compile", Pass)]),
        ("Install", &[("debian", Pass), ("fedora", Pass)]),
        ("Reboot", &[("debian", Pass), ("fedora", Running)]),
        ("Check", &[("web", Pending)]),
    ]);
    assert_eq!(resume_from(&interrupted, &spanning_pipeline()), Some(1));
}

#[test]
fn tasks_the_pipedef_gained_since_run() {
    // The earlier run predates Test.e2e.
    let earlier = run(&[
        ("Build", &[("compile", Pass)]),
        ("Test", &[("unit", Pass)]),
        ("Deploy", &[("push", Pass), ("smoke", Fail)]),
    ]);
    let carried = carry_over(&earlier, &pipeline(), Some("Deploy"), None);
    assert_eq!(names(&carried.unwrap()), ["Build.compile", "Test.unit"]);
}

#[test]
fn a_skipped_disabled_task_is_carried_over_like_one_that_passed() {
    let pipeline = pipeline();
    let mut earlier = run(&[
        ("Build", &[("compile", Skipped)]),
        ("Test", &[("unit", Pass), ("e2e", Pass)]),
        ("Deploy", &[("push", Pass), ("smoke", Pass)]),
    ]);
    earlier.stages[0].tasks[0].disabled = true;
    let carried = carry_over(&earlier, &pipeline, Some("Test"), None);
    assert_eq!(names(&carried.unwrap()), ["Build.compile"]);
    // Restarting the disabled task itself carries nothing of its stage: it is the one to run.
    let carried = carry_over(&earlier, &pipeline, Some("Build"), Some("compile"));
    assert!(carried.unwrap().is_empty());
}

// Each worker: url, labels, tasks running, tasks it takes.
fn workers(up: &[(&str, &[&str], usize, u32)]) -> BTreeMap<String, Watched> {
    up.iter()
        .map(|(url, labels, busy, capacity)| {
            let task = WorkerTask {
                id: Uuid::nil(),
                pipeline: "app".into(),
                run: Uuid::nil(),
                stage: "Build".into(),
                task: "compile".into(),
            };
            let worker = Worker {
                url: url.to_string(),
                info: Some(WorkerInfo {
                    hostname: "host".into(),
                    arch: Arch::X86_64,
                    version: "0.1.0".into(),
                    labels: labels.iter().map(|l| l.to_string()).collect(),
                    capacity: *capacity,
                }),
                since: 0,
                problem: None,
                tasks: vec![task; *busy],
                stats: None,
                updating: false,
            };
            let watched = watched(worker);
            (url.to_string(), watched)
        })
        .collect()
}

fn picked(up: &BTreeMap<String, Watched>, labels: &[&str]) -> String {
    picked_on(up, None, labels)
}

fn picked_on(up: &BTreeMap<String, Watched>, named: Option<&str>, labels: &[&str]) -> String {
    let labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
    match pick_worker(up, named, &labels, now(), &[], &BTreeSet::new()) {
        Ok(Some(url)) => url,
        Ok(None) => "busy".to_string(),
        Err(why) => format!("none: {why}"),
    }
}

#[test]
fn the_only_matching_worker_is_picked() {
    // The arm machine is idle and the x86 one is busy. The task asked for x86, so it lands there.
    let up = workers(&[
        ("http://arm", &["arm"], 0, 4),
        ("http://x86", &["x86"], 3, 4),
    ]);
    assert_eq!(picked(&up, &["x86"]), "http://x86");
    // A worker with more labels than the task asked for still covers it. One that lacks one does not.
    let up = workers(&[
        ("http://a", &["x86"], 0, 1),
        ("http://b", &["x86", "gpu"], 0, 1),
    ]);
    assert_eq!(picked(&up, &["x86", "gpu"]), "http://b");
}

#[test]
fn any_of_several_matching_workers_can_be_picked() {
    // b is busier than a. Both have the labels and a free slot, so either may run the task.
    // c has the wrong labels and must not.
    let up = workers(&[
        ("http://a", &["x86"], 0, 2),
        ("http://b", &["x86"], 1, 2),
        ("http://c", &["arm"], 0, 2),
    ]);
    let mut seen = BTreeSet::new();
    for _ in 0..200 {
        let got = picked(&up, &["x86"]);
        assert_ne!(got, "http://c", "scheduled on a worker without the labels");
        seen.insert(got);
    }
    assert_eq!(
        seen,
        ["http://a".to_string(), "http://b".to_string()].into()
    );
}

#[test]
fn no_match_is_not_scheduled_on_another_worker() {
    let up = workers(&[
        ("http://arm", &["arm"], 0, 1),
        ("http://gpu", &["x86", "gpu"], 0, 1),
    ]);
    let got = picked(&up, &["arm", "gpu"]);
    assert!(
        got.starts_with("none: no connected worker has labels arm, gpu"),
        "{got}"
    );
    assert!(
        !got.starts_with("http://"),
        "a miss must not invent a worker: {got}"
    );
}

#[test]
fn a_full_worker_gets_no_more_tasks() {
    // a takes one task and runs one; b takes two and runs one.
    let up = workers(&[("http://a", &["x86"], 1, 1), ("http://b", &["x86"], 1, 2)]);
    assert_eq!(picked(&up, &["x86"]), "http://b");
    let up = workers(&[("http://a", &["x86"], 1, 1), ("http://b", &["x86"], 2, 2)]);
    assert_eq!(picked(&up, &["x86"]), "busy");
    // The only free worker has the wrong labels. The task waits; it does not run there.
    let up = workers(&[("http://a", &["x86"], 1, 1), ("http://b", &["arm"], 0, 1)]);
    assert_eq!(picked(&up, &["x86"]), "busy");
    // A worker still connecting may be the one: how many tasks it takes is not known yet.
    // gpu is a label nobody connected has, so the boss waits rather than guessing.
    let mut up = up;
    let connecting = Worker {
        url: "http://d".into(),
        info: None,
        since: 0,
        problem: None,
        tasks: vec![],
        stats: None,
        updating: false,
    };
    let watched = watched(connecting);
    up.insert("http://d".into(), watched);
    assert_eq!(picked(&up, &["gpu"]), "busy");
    // Once that attempt has failed, a label nobody has is an error at once.
    if let Some(d) = up.get_mut("http://d") {
        d.worker.problem = Some("http://d did not answer".into());
    }
    let got = picked(&up, &["gpu"]);
    assert!(
        got.starts_with("none: no connected worker has labels gpu"),
        "{got}"
    );
    assert!(!got.starts_with("http://"), "{got}");
}

#[test]
fn a_worker_that_just_went_away_is_waited_for() {
    // d was last heard from a moment ago and may be restarting: tasks wait for it rather than fail.
    let mut up = workers(&[("http://arm", &["arm"], 0, 1)]);
    let gone = Worker {
        url: "http://d".into(),
        info: None,
        since: now() - 10_000,
        problem: Some("http://d is restarting".into()),
        tasks: vec![],
        stats: None,
        updating: false,
    };
    let watched = watched(gone);
    up.insert("http://d".into(), watched);
    assert_eq!(picked(&up, &["x86"]), "busy");
    assert_eq!(picked_on(&up, Some("http://d"), &[]), "busy");
    // Until COMEBACK after that. Then it is gone for good, as far as tasks are concerned.
    let d = up.get("http://d").expect("d");
    assert_eq!(back_by(&d.worker), Some(d.worker.since + COMEBACK));
    if let Some(d) = up.get_mut("http://d") {
        d.worker.since = now() - COMEBACK;
    }
    let got = picked(&up, &["x86"]);
    assert!(
        got.starts_with("none: no connected worker has labels x86"),
        "{got}"
    );
    assert_eq!(picked_on(&up, Some("http://d"), &[]), "http://d");
}

#[test]
fn a_sandbox_stays_on_the_worker_that_already_has_it() {
    let up = workers(&[("http://a", &["x86"], 0, 1), ("http://b", &["x86"], 0, 1)]);
    assert_eq!(picked_on(&up, Some("http://b"), &[]), "http://b");
    let up = workers(&[("http://a", &["x86"], 1, 1)]);
    assert_eq!(picked_on(&up, Some("http://a"), &[]), "busy");
    // Still connecting: wait, rather than start the next task of the sandbox elsewhere.
    let mut up = workers(&[]);
    up.insert(
        "http://d".into(),
        watched(Worker {
            url: "http://d".into(),
            info: None,
            since: 0,
            problem: None,
            tasks: vec![],
            stats: None,
            updating: false,
        }),
    );
    assert_eq!(picked_on(&up, Some("http://d"), &[]), "busy");
}

#[test]
fn a_named_worker_url_is_the_one_that_runs() {
    // Another x86 worker is free. The pipedef named this url, so the task runs there.
    let up = workers(&[
        ("http://a", &["x86"], 0, 2),
        ("http://pinned", &["arm"], 0, 1),
    ]);
    assert_eq!(picked_on(&up, Some("http://pinned"), &[]), "http://pinned");
    let up = workers(&[("http://pinned", &["x86"], 1, 1)]);
    assert_eq!(picked_on(&up, Some("http://pinned"), &[]), "busy");
}

/// A pipedef may give a worker's url with a slash after it. It is the same worker, and the boss
/// calls it at the url it knows, not at `http://pinned//start-task`.
#[test]
fn a_named_worker_url_with_a_slash_after_it_is_that_worker() {
    let up = workers(&[("http://pinned", &["x86"], 0, 1)]);
    assert_eq!(picked_on(&up, Some("http://pinned/"), &[]), "http://pinned");
    let up = workers(&[("http://pinned", &["x86"], 1, 1)]);
    assert_eq!(picked_on(&up, Some("http://pinned//"), &[]), "busy");
}

#[test]
fn labels_one_typo_away_are_named() {
    assert!(similar_label("gpu", "gpu"));
    assert!(similar_label("pcba-rig", "pcb-rigg"));
    assert!(!similar_label("pcba-rig", "pcb-riggs"));
    assert!(!similar_label("", "arm"));
    assert!(similar_label("GPU", "gpu"));
    assert!(similar_label("gpuu", "gpu"));
    assert!(similar_label("pcba-rig", "pcba_rigs"));
    assert!(!similar_label("arm", "x86"));
    assert!(!similar_label("gpu", "cpu1"));
    // Short labels may be one letter off, longer ones two.
    assert!(similar_label("gpu", "cpu"));
    assert!(!similar_label("gpu", "cpx"));
    assert!(!similar_label("gpus", "cpu"));
    assert!(similar_label("gpus", "cpus1"));
    assert!(similar_label("fixture", "fixtrue"));
    assert!(!similar_label("fixture", "fxtrue1"));
    assert_eq!(
        picked(&BTreeMap::new(), &["gpu"]),
        "none: no connected worker has labels gpu. Connected workers: none. The workers page \
         shows them all."
    );
    let up = workers(&[
        ("http://a", &["x86", "gpu"], 0, 1),
        ("http://b", &["arm"], 0, 1),
    ]);
    assert_eq!(
        picked(&up, &["x86", "gpuu"]),
        "none: no connected worker has labels x86, gpuu. Worker http://a has the similar label \
         gpu. Connected workers: http://a (x86, gpu); http://b (arm). The workers page shows \
         them all."
    );
}

// Stand-ins for frontend/dist and the gzip copies build.rs makes of it. Each says which it is.
#[derive(Embed)]
#[folder = "test/web/"]
struct WebFixture;

/// The headers that matter and the body of serving `path` to a browser that sends `accept`.
async fn serve(path: &str, accept: Option<&str>) -> (StatusCode, BTreeMap<String, String>, String) {
    let mut headers = HeaderMap::new();
    if let Some(accept) = accept {
        headers.insert(header::ACCEPT_ENCODING, accept.parse().unwrap());
    }
    let response = embedded::<WebFixture>(&headers, path);
    let status = response.status();
    let mut seen = BTreeMap::new();
    for name in ["content-type", "content-encoding", "cache-control", "vary"] {
        if let Some(value) = response.headers().get(name) {
            seen.insert(name.to_string(), value.to_str().unwrap().to_string());
        }
    }
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, seen, String::from_utf8(body.to_vec()).unwrap())
}

fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[tokio::test]
async fn shell_files_are_brotli_or_gzip_as_the_browser_takes_them() {
    let forever = "public, max-age=31536000, immutable";
    let js = |encoding: Option<&str>| {
        let mut pairs = vec![
            ("content-type", "text/javascript"),
            ("cache-control", forever),
            ("vary", "accept-encoding"),
        ];
        pairs.extend(encoding.map(|e| ("content-encoding", e)));
        headers(&pairs)
    };
    let ok = StatusCode::OK;
    let br = (ok, js(Some("br")), "app.js in brotli\n".to_string());
    let gzip = (ok, js(Some("gzip")), "app.js in gzip\n".to_string());
    let plain = (ok, js(None), "app.js as it is\n".to_string());
    // Chrome over HTTPS, then over plain HTTP: brotli where the browser takes it, the smaller.
    assert_eq!(serve("app.js", Some("gzip, deflate, br, zstd")).await, br);
    assert_eq!(serve("app.js", Some("gzip, deflate")).await, gzip);
    assert_eq!(serve("app.js", Some("BR, GZip;q=0.5")).await, br);
    assert_eq!(serve("app.js", Some("br;q=0, gzip")).await, gzip);
    assert_eq!(serve("app.js", Some("br, gzip; Q=0")).await, br);
    assert_eq!(serve("app.js", Some("br;q=0, identity")).await, plain);
    assert_eq!(serve("app.js", None).await, plain);

    // No compressed copy to choose from: as it is.
    let svg = headers(&[
        ("content-type", "image/svg+xml"),
        ("cache-control", forever),
        ("vary", "accept-encoding"),
    ]);
    let mark = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>\n".to_string();
    assert_eq!(serve("mark.svg", Some("gzip")).await, (ok, svg, mark));

    // The document names the hashed files, so the browser checks it every time.
    let document = headers(&[
        ("content-type", "text/html"),
        ("content-encoding", "gzip"),
        ("cache-control", "no-cache"),
        ("vary", "accept-encoding"),
    ]);
    let html = "index.html in gzip\n".to_string();
    assert_eq!(
        serve("index.html", Some("gzip")).await,
        (ok, document, html)
    );

    let text = headers(&[("content-type", "text/plain; charset=utf-8")]);
    let missing = serve("app.js.map", Some("gzip")).await;
    assert_eq!(missing, (StatusCode::NOT_FOUND, text, "not found".into()));
}

/// Every page, typed with a slash after its path as people and some links do, is the page without
/// one: the boss sends the browser there, query and all, rather than answering 404.
#[tokio::test]
async fn a_path_with_a_slash_after_it_is_the_page_without() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let service = router(boss(BTreeMap::new())).into_make_service_with_connect_info::<tls::Peer>();
    spawn(async move { axum::serve(tls::PlainListener(listener), service).await });
    let stay = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let moved = [
        ("/login/", "/login"),
        ("/login/?next=/workers", "/login?next=/workers"),
        ("/workers/", "/workers"),
        ("/settings/", "/settings"),
        ("/users/", "/users"),
        ("/pipeline/app/", "/pipeline/app"),
        ("/pipeline/app/?run=0123abcd", "/pipeline/app?run=0123abcd"),
        ("/task/0123abcd/", "/task/0123abcd"),
        ("/api/pipelines/", "/api/pipelines"),
        // Never to another host: `//elsewhere` would be one.
        ("//elsewhere.example/", "/elsewhere.example"),
        ("/login//", "/login"),
    ];
    for (from, to) in moved {
        let answer = stay.get(format!("{url}{from}")).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::PERMANENT_REDIRECT, "{from}");
        assert_eq!(answer.headers()[header::LOCATION], to, "{from}");
    }
    // Followed, as a browser does, each lands on the page.
    let browser = reqwest::Client::new();
    for page in [
        "/login",
        "/workers",
        "/settings",
        "/users",
        "/pipeline/app",
        "/task/0123abcd",
    ] {
        let slashless = browser.get(format!("{url}{page}")).send().await.unwrap();
        let slashed = browser.get(format!("{url}{page}/")).send().await.unwrap();
        assert_eq!(slashed.status(), StatusCode::OK, "{page}/");
        assert_eq!(slashed.url().path(), page);
        assert_eq!(
            slashed.text().await.unwrap(),
            slashless.text().await.unwrap()
        );
    }
    // `/` is the one path that is all slash.
    let home = stay.get(format!("{url}/")).send().await.unwrap();
    assert_ne!(home.status(), StatusCode::PERMANENT_REDIRECT);
}

/// The boss keeps no uploads: images come from their own source, and artifacts from tasks.
#[tokio::test]
async fn nothing_can_be_uploaded_to_the_boss() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = router(boss(BTreeMap::new())).into_make_service_with_connect_info::<tls::Peer>();
    spawn(async move { axum::serve(tls::PlainListener(listener), service).await });
    let url = format!(
        "http://{addr}/artifact/upload-{}.qcow2",
        Uuid::new_v4().simple()
    );
    let http = reqwest::Client::new();
    let put = http.put(&url).body("an image").send().await.unwrap();
    assert_eq!(put.status(), StatusCode::METHOD_NOT_ALLOWED);
    let get = http.get(&url).send().await.unwrap();
    assert_eq!(get.status(), StatusCode::NOT_FOUND);
}

/// The redirect of a path with a slash after it never leaves the boss, however the path is
/// spelled: sent raw, since a client library would tidy these up before a browser does.
#[tokio::test]
async fn a_path_with_a_slash_after_it_never_redirects_off_the_boss() {
    use std::io::{Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = router(boss(BTreeMap::new())).into_make_service_with_connect_info::<tls::Peer>();
    spawn(async move { axum::serve(tls::PlainListener(listener), service).await });
    let base = reqwest::Url::parse(&format!("http://{addr}/")).unwrap();
    let cases = [
        ("/%09/evil.example/", "/%09/evil.example"),
        ("//evil.example/", "/evil.example"),
        ("/%2F%2Fevil.example/", "/%2F%2Fevil.example"),
        ("/\\evil.example/", "/evil.example"),
        ("/pipeline/x/?run=0123abcd", "/pipeline/x?run=0123abcd"),
    ];
    for (from, to) in cases {
        let answer = tokio::task::spawn_blocking(move || {
            let mut tcp = std::net::TcpStream::connect(addr).unwrap();
            let request =
                format!("GET {from} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
            tcp.write_all(request.as_bytes()).unwrap();
            let mut answer = String::new();
            tcp.read_to_string(&mut answer).unwrap();
            answer
        })
        .await
        .unwrap();
        assert!(answer.starts_with("HTTP/1.1 308"), "{from}: {answer}");
        let location = answer
            .lines()
            .find_map(|l| l.strip_prefix("location: "))
            .unwrap();
        assert_eq!(location, to, "{from}");
        // As a browser reads it: tabs and backslashes and all.
        let landed = base.join(location).unwrap();
        assert_eq!(landed.origin(), base.origin(), "{from} went to {landed}");
    }
}

/// What the app starts from goes before the frame's header, where the frame's script reads it
/// too, and a name cannot end the script it is in.
#[test]
fn the_document_says_what_the_app_starts_from() {
    let index = b"<!doctype html><title>bettertest</title><header>frame</header>";
    let boot = Boot {
        build: "0123456789abcdef".into(),
        me: Me {
            name: "</script><b>iv".into(),
            role: Role::Admin,
            logged_in: true,
        },
        first: Some("app".into()),
        https: None,
        settings: None,
        artifact_port: ARTIFACT_PORT,
    };
    assert_eq!(
        with_boot(index, &boot),
        "<!doctype html><title>bettertest</title><script id=\"boot\" type=\"application/json\">\
         {\"build\":\"0123456789abcdef\",\"me\":{\"name\":\"\\u003c/script>\\u003cb>iv\",\"role\":\"admin\",\"logged_in\":true},\
         \"first\":\"app\",\"https\":null,\"settings\":null,\"artifact_port\":7359}</script><header>frame</header>"
    );
}

/// Every page is that document, gzipped when the browser takes gzip, checked again on every load
/// and kept by no shared cache, and the same at `/`, whose pipeline is the first. Someone who may
/// read nothing learns no pipeline from it, as /api/pipelines would tell them none. However many
/// users there are, an admin's document is the same: they come from /api/users, so the document
/// stays inside the first burst (2,000 users once made it 27.8 KB gzipped).
#[tokio::test]
async fn every_page_is_the_document_with_what_the_app_starts_from() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let boss = boss(BTreeMap::new());
    lock(&boss.pipedefs).insert("docs".into(), Pipedef::File("docs.py".into()));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File("app.py".into()));
    let service = router(boss.clone()).into_make_service_with_connect_info::<tls::Peer>();
    spawn(async move { axum::serve(tls::PlainListener(listener), service).await });
    // The build: what index.html names, hashed. A page running another loads anew.
    let build = build();
    assert_eq!(build.len(), 16);
    let boot = format!(
        r#"<script id="boot" type="application/json">{{"build":"{build}","me":{{"name":"logged out","role":"admin","logged_in":false}},"first":"app","https":null,"settings":{{"artifact_days":null,"log_days":null}},"artifact_port":7359}}</script><header"#
    );
    // As it comes, so what it says of its encoding shows.
    let client = reqwest::Client::builder().no_gzip().build().unwrap();
    for page in ["/", "/pipeline/docs", "/workers", "/login"] {
        let get = |accept| {
            client
                .get(format!("{url}{page}"))
                .header("accept-encoding", accept)
        };
        let answer = get("gzip, deflate, br").send().await.unwrap();
        let got = |name| answer.headers()[name].to_str().unwrap().to_string();
        assert_eq!(got(header::CONTENT_ENCODING), "gzip", "{page}");
        assert_eq!(got(header::CACHE_CONTROL), "private, no-cache", "{page}");
        assert_eq!(got(header::VARY), "accept-encoding, cookie", "{page}");
        let mut gunzip = flate2::write::GzDecoder::new(vec![]);
        std::io::Write::write_all(&mut gunzip, &answer.bytes().await.unwrap()).unwrap();
        let html = String::from_utf8(gunzip.finish().unwrap()).unwrap();
        assert_eq!(html.matches(&boot).count(), 1, "{page}: {html}");
        let plain = get("identity").send().await.unwrap();
        assert!(plain.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(plain.text().await.unwrap(), html, "{page}");
    }

    let alone = client.get(format!("{url}/users")).send().await.unwrap();
    let alone = alone.text().await.unwrap();
    for n in 0..2000 {
        let name = format!("a user with quite a long name, number {n}");
        boss.db().add_user(&name, Role::Admin, "hash").unwrap();
    }
    let many = client.get(format!("{url}/users")).send().await.unwrap();
    assert_eq!(many.text().await.unwrap(), alone);

    boss.db().set_role(0, Role::None).unwrap();
    let login = client.get(format!("{url}/login")).send().await.unwrap();
    let boot = format!(
        r#"<script id="boot" type="application/json">{{"build":"{build}","me":{{"name":"logged out","role":"none","logged_in":false}},"first":null,"https":null,"settings":null,"artifact_port":7359}}</script><header"#
    );
    assert_eq!(login.text().await.unwrap().matches(&boot).count(), 1);
}

#[test]
fn unknown_stages_and_tasks() {
    let earlier = run(&[("Build", &[("compile", Pass)])]);
    let missing = carry_over(&earlier, &pipeline(), Some("Lint"), None);
    assert_eq!(missing.unwrap_err().1, "no stage Lint in app");
    let missing = carry_over(&earlier, &pipeline(), Some("Build"), Some("unit"));
    assert_eq!(missing.unwrap_err().1, "no task Build.unit in app");
}

/// A boss with an empty db in memory, which knows the workers `up`.
fn boss(up: BTreeMap<String, Watched>) -> Shared {
    let db = db::prepare(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
    Arc::new(Boss {
        pipedefs: Mutex::new(BTreeMap::new()),
        shown: Mutex::new(HashMap::new()),
        repos: vec![],
        going: Mutex::new(HashMap::new()),
        db: Mutex::new(db),
        workers: Mutex::new(up),
        task_tokens: Mutex::default(),
        lost: Mutex::default(),
        ceremonies: Mutex::new(HashMap::new()),
        events: broadcast::channel(4096).0,
        freed: Notify::new(),
        waiting: Mutex::new(BTreeMap::new()),
        http: client::http().unwrap(),
        tls: None,
        port: LISTEN_PORT,
        artifact_port: ARTIFACT_PORT,
        // Made by the tests that put a binary there.
        dl: workdir::dir("")
            .unwrap()
            .join(format!("dl-{}", Uuid::new_v4())),
    })
}

/// A worker that runs every task it is sent in a moment.
async fn quick_worker() -> String {
    worker_saying("event: exit\ndata: 0\n\n").await
}

/// A worker that answers every task it is sent with `stream`, in a moment.
async fn worker_saying(stream: &'static str) -> String {
    // Reads the form before answering: a worker that hangs up on it first breaks the upload.
    let start_task = move |_form: axum::body::Bytes| async move {
        sleep(Duration::from_millis(5)).await;
        ([(header::CONTENT_TYPE, "text/event-stream")], stream)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// Runs a `parallel` stage of tasks t0 to t39 on a worker that takes two at once, restarting task
/// `restart` of `earlier` if given: whether it passed, and the tasks it started, in order.
async fn parallel_stage(restart: Option<(&Run, &str)>) -> (bool, Vec<String>) {
    let url = quick_worker().await;
    let boss = boss(workers(&[(&url, &["x86"], 0, 2)]));
    let mut events = boss.events.subscribe();
    let sandbox = Sandbox {
        worker: Some(url),
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        parallel: true,
    };
    let stage = Stage {
        name: "Test".into(),
        sandbox: Some(sandbox.clone()),
        tasks: (0..40).map(|i| task(&format!("t{i}"))).collect(),
    };
    let pipeline = Pipeline {
        stages: vec![stage.clone()],
        sandboxes: Default::default(),
    };
    let carried = match restart {
        Some((earlier, name)) => carry_over(earlier, &pipeline, Some("Test"), Some(name)).unwrap(),
        None => BTreeMap::new(),
    };
    let run = boss
        .db()
        .insert_run("app", &pipeline, None, &carried)
        .unwrap();
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run.clone()),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
    };
    let passed = run_shared_stage(&r, &stage, &sandbox, &run.stages[0]).await;
    let mut started = vec![];
    while let Ok(event) = events.try_recv() {
        if let Event::TaskStarted { task, .. } = event
            && let Some((_, name)) = run.locate(task)
        {
            started.push(name.to_string());
        }
    }
    (passed, started)
}

/// An earlier run of `parallel_stage` in which t7 failed.
fn t7_failed() -> Run {
    let names: Vec<String> = (0..40).map(|i| format!("t{i}")).collect();
    let tasks: Vec<(&str, TaskState)> = (names.iter())
        .map(|n| (n.as_str(), if n == "t7" { Fail } else { Pass }))
        .collect();
    run(&[("Test", &tasks)])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parallel_stage_starts_its_tasks_in_the_order_the_pipedef_defines_them() {
    let names: Vec<String> = (0..40).map(|i| format!("t{i}")).collect();
    assert_eq!(parallel_stage(None).await, (true, names));
}

#[tokio::test(flavor = "multi_thread")]
async fn restarting_a_task_of_a_parallel_stage_runs_only_that_task() {
    let earlier = t7_failed();
    assert_eq!(
        parallel_stage(Some((&earlier, "t7"))).await,
        (true, vec!["t7".to_string()])
    );
    // Only the task restarted runs. The sibling that failed before still fails the run, which
    // counts carried-over results (see runs::tests::restarting_a_task_beside_a_failed_sibling_*).
    assert_eq!(
        parallel_stage(Some((&earlier, "t8"))).await,
        (true, vec!["t8".to_string()])
    );
}

/// The tasks of one stage in a pipeline Sandbox take turns on one slot of its worker: each takes it
/// over from the one before, which ends only then, so no other task gets the worker in between. The
/// last one ends once the sandbox has stopped, the end of the last stage that uses it.
#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_s_tasks_in_a_stage_hand_their_slot_on() {
    let url = quick_worker().await;
    let boss = boss(workers(&[(&url, &["x86"], 0, 1)]));
    let mut events = boss.events.subscribe();
    let sandbox = Sandbox {
        worker: Some(url),
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        parallel: false,
    };
    let in_box = |name: &str| Task {
        sandbox: Some("box".into()),
        needs: vec![],
        secrets: vec![],
        labels: vec![],
        ..task(name)
    };
    let stage = Stage {
        name: "Test".into(),
        sandbox: None,
        tasks: vec![in_box("a"), in_box("b"), in_box("c")],
    };
    let pipeline = Pipeline {
        stages: vec![stage.clone()],
        sandboxes: [("box".to_string(), sandbox)].into(),
    };
    let run = boss
        .db()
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
    assert!(run_parallel_stage(&r, &pipeline, 0, &stage, &run.stages[0]).await);
    let name = |task| run.locate(task).map(|(_, name)| name.to_string()).unwrap();
    let mut seen = vec![];
    while let Ok(event) = events.try_recv() {
        match event {
            Event::TaskStarted { task, .. } => seen.push(format!("{} starts", name(task))),
            Event::TaskState { task, state, .. } => {
                seen.push(format!("{} {}", name(task), state.as_str()))
            }
            _ => {}
        }
    }
    let expected = [
        "a starts", "b starts", "a pass", "c starts", "b pass", "c pass",
    ];
    assert_eq!(seen, expected);
    assert!(lock(&r.spanning).is_empty(), "the sandbox stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_counts_a_task_reports_are_kept_and_sent_live() {
    let url = worker_saying(concat!(
        "event: tests\ndata: {\"total\": 1234, \"failed\": 2, \"failures\": [\"fts3-1.2\"]}\n\n",
        "event: exit\ndata: 1\n\n",
    ))
    .await;
    let boss = boss(workers(&[(&url, &["x86"], 0, 1)]));
    let mut events = boss.events.subscribe();
    let sandbox = Sandbox {
        worker: Some(url),
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        parallel: true,
    };
    let stage = Stage {
        name: "Test".into(),
        sandbox: Some(sandbox.clone()),
        tasks: vec![task("fts")],
    };
    let pipeline = Pipeline {
        stages: vec![stage.clone()],
        sandboxes: Default::default(),
    };
    let run = boss
        .db()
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
    assert!(!run_shared_stage(&r, &stage, &sandbox, &run.stages[0]).await);
    let tests = Tests {
        total: 1234,
        failed: 2,
    };
    let fts = run.stages[0].tasks[0].id;
    let mut sent = vec![];
    while let Ok(event) = events.try_recv() {
        if let Event::TaskTests {
            task,
            tests,
            failures,
            ..
        } = event
        {
            sent.push((task, tests, failures));
        }
    }
    let failures = vec!["fts3-1.2".to_string()];
    assert_eq!(sent, [(fts, tests, failures.clone())]);
    assert_eq!(boss.db().failures(fts).unwrap(), failures);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    assert_eq!(kept.stages[0].tasks[0].tests, Some(tests));
    assert_eq!(kept.stages[0].tasks[0].state, Fail);
}

/// A worker whose `hang`th start-task (counting from 1) prints "first try" and then never ends.
/// The rest exit 0 at once. `calls` counts them all.
async fn worker_hanging_once(hang: usize, calls: Arc<AtomicUsize>) -> String {
    // Reads the form before answering: a worker that hangs up on it first breaks the upload.
    let start_task = move |_form: axum::body::Bytes| async move {
        let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
        let body = if call == hang {
            let line = Ok::<_, Infallible>("event: stdout\ndata: first try\n\n");
            Body::from_stream(tokio_stream::StreamExt::chain(
                tokio_stream::once(line),
                tokio_stream::pending(),
            ))
        } else {
            Body::from("event: exit\ndata: 0\n\n")
        };
        ([(header::CONTENT_TYPE, "text/event-stream")], body)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A boss that knows the worker at `url`, and pipeline app: stage First (task once), then Second
/// (task twice), both on that worker. With the pipeline, parsed.
async fn two_stages_on(url: &str) -> (Shared, Pipeline, String) {
    let source = format!(
        "from bettertest import Stage, task\n\n\nclass First(Stage):\n    worker = \"{url}\"\n\n    \
         @task()\n    def once():\n        pass\n\n\nclass Second(Stage):\n    worker = \"{url}\"\n\n    \
         @task()\n    def twice():\n        pass\n"
    );
    let file = std::env::temp_dir().join(format!("app-{}.py", Uuid::new_v4()));
    std::fs::write(&file, &source).expect("write pipedef");
    let boss = boss(workers(&[(url, &["x86"], 0, 1)]));
    lock(&boss.pipedefs).insert("app".into(), Pipedef::File(file));
    let (source, pipeline) = runs::load_pipeline(&boss, "app", None)
        .await
        .expect("load")
        .expect("parses");
    (boss, pipeline, source)
}

/// The state run `id` ends in, from `events`.
async fn finished(events: &mut broadcast::Receiver<Event>, id: Uuid) -> RunState {
    let ended = async {
        loop {
            if let Ok(Event::RunFinished { run, state, .. }) = events.recv().await
                && run == id
            {
                return state;
            }
        }
    };
    timeout(Duration::from_secs(20), ended)
        .await
        .expect("the run ends")
}

fn log_text(boss: &Boss, task: Uuid) -> Vec<String> {
    let log = boss.db().log(task).expect("log");
    log.into_iter().map(|line| line.line).collect()
}

/// Waits up to 20 s for task `task` to wait for a worker (its place in Boss::waiting), then checks
/// that it has not started: pending, with no worker and no start time.
async fn until_waiting(boss: &Boss, task: Uuid) {
    let queued = async {
        while !lock(&boss.waiting)
            .keys()
            .any(|&(_, waiting)| waiting == task)
        {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(20), queued)
        .await
        .unwrap_or_else(|_| panic!("task {task} never waited for a worker"));
    assert_unstarted(boss, task);
}

/// Task `task` has not started: pending, with no worker and no start time.
fn assert_unstarted(boss: &Boss, task: Uuid) {
    let db = boss.db();
    let (run, _, worker) = db.task(task).expect("task").expect("there");
    assert_eq!(worker, None);
    let run = db.run(run).expect("run").expect("there");
    let found = run.tasks().find(|t| t.id == task).expect("in its run");
    assert_eq!((found.state, found.started), (TaskState::Pending, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_cut_short_by_a_restarting_worker_goes_on_and_passes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let url = worker_hanging_once(2, calls.clone()).await;
    let (boss, pipeline, source) = two_stages_on(&url).await;
    let mut events = boss.events.subscribe();
    let run = begin_run(
        &boss,
        "app",
        (source, pipeline),
        None,
        &BTreeMap::new(),
        None,
    )
    .expect("run");
    // Second.twice is running when the worker says it is stopping.
    let running = async {
        loop {
            if let Ok(Event::Log { line, .. }) = events.recv().await
                && line.line == "first try"
            {
                return;
            }
        }
    };
    timeout(Duration::from_secs(20), running)
        .await
        .expect("twice runs");
    boss.worker_stopping(&url);
    // The run goes on, and waits for the worker, down since it said so, until it is back: pending
    // again, its log saying only why, since waiting is no part of running.
    let twice = run.stages[1].tasks[0].id;
    until_waiting(&boss, twice).await;
    let restarting = format!("{url} is restarting");
    let before = [
        "first try".to_string(),
        restarting.clone(),
        format!("{restarting}: running this again"),
    ];
    assert_eq!(log_text(&boss, twice), before);
    let info = workers(&[(&url, &["x86"], 0, 1)])[&url].worker.info.clone();
    boss.change_worker(&url, |w| (w.info, w.problem) = (info, None));
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    // First.once ran once. Second.twice was cut short, and ran again.
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let mut after = before.to_vec();
    after.push("exit code 0".to_string());
    assert_eq!(log_text(&boss, twice), after);
    let kept = boss.db().run(run.id).expect("db").expect("run");
    assert_eq!(kept.state, RunState::Pass);
    let states: Vec<TaskState> = kept.stages.iter().map(|s| s.tasks[0].state).collect();
    assert_eq!(states, [Pass, Pass]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_the_previous_boss_left_going_goes_on_and_passes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let url = worker_hanging_once(0, calls.clone()).await;
    let (boss, pipeline, _) = two_stages_on(&url).await;
    // As a boss that stopped while Second.twice ran left it.
    let run = boss
        .db()
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .expect("run");
    let (once, twice) = (run.stages[0].tasks[0].id, run.stages[1].tasks[0].id);
    {
        let db = boss.db();
        db.start_task(once, &url, 1).expect("start");
        db.set_task_state(once, Pass, 2).expect("pass");
        db.start_task(twice, &url, 3).expect("start");
    }
    assert_eq!(boss.db().running_runs().expect("db"), [run.id]);
    let mut events = boss.events.subscribe();
    spawn(resume(
        boss.clone(),
        run.id,
        "the boss restarted".into(),
        None,
    ));
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "only Second.twice ran");
    assert_eq!(
        log_text(&boss, twice),
        ["the boss restarted: running this again", "exit code 0"]
    );
    assert!(boss.db().running_runs().expect("db").is_empty());
}

/// A restart cut Second.twice short, as the boss dying leaves it (running) or as a restarting
/// worker does (skipped once it had started), and the pipedef has changed since, so the run cannot
/// go on. It fails, and so does the task the restart cut short, its log saying why: a failed run
/// shows which task it failed at.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_cannot_go_on_after_a_restart_fails_the_task_it_cut_short() {
    let url = worker_hanging_once(0, Arc::new(AtomicUsize::new(0))).await;
    let (boss, pipeline, source) = two_stages_on(&url).await;
    let Ok(Pipedef::File(file)) = boss.pipedef("app") else {
        panic!("app is a file");
    };
    std::fs::write(&file, source.replace("Second", "Renamed")).expect("edit the pipedef");
    for cut_short in [TaskState::Running, Skipped] {
        let run = boss
            .db()
            .insert_run("app", &pipeline, None, &BTreeMap::new())
            .expect("run");
        let (once, twice) = (run.stages[0].tasks[0].id, run.stages[1].tasks[0].id);
        {
            let db = boss.db();
            db.start_task(once, &url, 1).expect("start");
            db.set_task_state(once, Pass, 2).expect("pass");
            db.start_task(twice, &url, 3).expect("start");
            if cut_short == Skipped {
                db.set_task_state(twice, Skipped, 4).expect("skip");
            }
        }
        let mut events = boss.events.subscribe();
        spawn(resume(
            boss.clone(),
            run.id,
            "the boss restarted".into(),
            None,
        ));
        assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
        let kept = boss.db().run(run.id).expect("db").expect("run");
        let states: Vec<TaskState> = kept.stages.iter().map(|s| s.tasks[0].state).collect();
        assert_eq!(states, [Pass, Fail], "cut short as {cut_short:?}");
        assert_eq!(
            log_text(&boss, twice),
            [
                "the boss restarted, and the run cannot go on: its pipedef no longer has the stages \
              and tasks it had"
            ]
        );
    }
}

/// A pipeline of one stage, Build, with one task, compile, that needs label x86.
fn one_task() -> Pipeline {
    Pipeline {
        stages: vec![Stage {
            name: "Build".into(),
            sandbox: None,
            tasks: vec![task("compile")],
        }],
        sandboxes: Default::default(),
    }
}

/// When the worker's one slot frees, the oldest run waiting for it gets it, even when a newer run
/// asks before that run's task has woken up. Otherwise a run the boss went on with after a restart
/// waits behind every run started since, its tasks pending for hours.
#[tokio::test]
async fn a_freed_slot_goes_to_the_oldest_run_waiting_for_it() {
    // The worker takes one task, and runs one.
    let boss = boss(workers(&[("http://w", &["x86"], 1, 1)]));
    let insert = || {
        let none = BTreeMap::new();
        boss.db()
            .insert_run("app", &one_task(), None, &none)
            .expect("run")
    };
    let (older, newer) = (insert(), insert());
    let compile = |run: &Run| run.stages[0].tasks[0].id;
    let (_cancel, cancelled) = watch::channel(None);
    let running = |run: &Run| Running {
        boss: boss.clone(),
        run: Arc::new(run.clone()),
        source: "".into(),
        cancelled: cancelled.clone(),
        spanning: Spanning::default(),
        holds: Holds::default(),
    };
    let labels = vec!["x86".to_string()];

    let waiting = {
        let (older, labels) = (running(&older), labels.clone());
        spawn(async move { older.claim(compile(&older.run), None, &labels).await })
    };
    until_waiting(&boss, compile(&older)).await;
    assert_eq!(log_text(&boss, compile(&older)), Vec::<String>::new());

    // The slot frees, and the newer run asks for it before the older one's task has run again.
    boss.task_ended(Uuid::nil());
    let newer = running(&newer);
    let asking = newer.claim(compile(&newer.run), None, &labels);
    let got = tokio::select! {
        biased;
        got = asking => Some(got),
        () = std::future::ready(()) => None,
    };
    assert!(got.is_none(), "the newer run waits");
    let got = timeout(Duration::from_secs(5), waiting).await;
    let got = got.expect("in time").expect("joined");
    assert_eq!(got.map(|worker| worker.url), Ok("http://w".into()));
}

/// A file streams with its length. A directory, which opens like a file and fails only once read,
/// halfway through the response, is no file: 404, saying so, as is a file that is not there.
#[tokio::test]
async fn a_file_body_is_a_file_and_nothing_else() {
    let dir = workdir::dir(&format!("file-body-{}", Uuid::new_v4())).expect("dir");
    std::fs::create_dir_all(dir.join("inside")).expect("dir");
    std::fs::write(dir.join("app.deb"), "deb").expect("write");
    let (file, inside, gone) = (dir.join("app.deb"), dir.join("inside"), dir.join("gone"));
    let body = file_body(&file, "app.deb").await;
    let response = body.expect("a file").into_response();
    let length = response.headers().get(header::CONTENT_LENGTH);
    assert_eq!(length.map(|v| v.to_str().unwrap()), Some("3"));
    let failed = |body: Result<_, Failure>| body.map(|_| ()).unwrap_err();
    let directory = file_body(&inside, "inside").await;
    let no_file = (StatusCode::NOT_FOUND, "inside is a directory".to_string());
    assert_eq!(failed(directory), no_file);
    let missing = file_body(&gone, "gone").await;
    assert_eq!(failed(missing), not_found("gone"));
    std::fs::remove_dir_all(dir).expect("clean up");
}

#[tokio::test]
async fn an_html_artifact_shows_sandboxed_and_the_rest_downloads() {
    let dir = artifacts::task_artifacts_dir(Uuid::new_v4()).expect("dir");
    std::fs::create_dir_all(&dir).expect("dir");
    for name in ["report.html", "app.deb"] {
        std::fs::write(dir.join(name), "<script>alert(1)</script>").expect("write");
    }
    let headers = |response: Response| {
        let header = |name| {
            response
                .headers()
                .get(name)
                .map(|v| v.to_str().expect("ascii").to_string())
        };
        (
            header(header::CONTENT_TYPE),
            header(header::CONTENT_SECURITY_POLICY),
        )
    };
    let sandbox = Some("sandbox allow-scripts".to_string());
    let html = artifacts::file_response(&dir.join("report.html"), "report.html").await;
    let html = headers(html.expect("html"));
    assert_eq!(
        html,
        (
            Some("text/html; charset=utf-8".to_string()),
            sandbox.clone()
        )
    );
    let deb = artifacts::file_response(&dir.join("app.deb"), "app.deb").await;
    let deb = headers(deb.expect("deb"));
    assert_eq!(
        deb,
        (
            Some("application/octet-stream".to_string()),
            sandbox.clone()
        )
    );
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// A task's artifact is served with its length, and fetched by pipeline names the run it came from.
#[tokio::test]
async fn an_artifact_names_its_file_and_its_run() {
    let source = big_pipedef(1, 1);
    let file = std::env::temp_dir().join(format!("artifact-{}.py", Uuid::new_v4()));
    std::fs::write(&file, &source).expect("write pipedef");
    let boss = boss(BTreeMap::new());
    let name = format!("artifact-{}", Uuid::new_v4().simple());
    lock(&boss.pipedefs).insert(name.clone(), Pipedef::File(file.clone()));
    let (_, pipeline) = runs::load_pipeline(&boss, &name, None)
        .await
        .expect("load")
        .expect("parses");
    let run = boss
        .db()
        .insert_run(&name, &pipeline, None, &BTreeMap::new())
        .expect("run");
    let task = run.stages[0].tasks[0].id;
    boss.db()
        .set_task_state(task, TaskState::Pass, 1)
        .expect("pass");
    let dir = artifacts::task_artifacts_dir(task).expect("dir");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("app.deb"), "deb").expect("write");
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    boss.db().add_artifact(task, &artifact).expect("artifact");
    let header = |response: &Response, name: &str| {
        let value = response.headers().get(name).map(|v| v.to_str().unwrap());
        value.map(str::to_string)
    };

    let path = AxumPath((task.to_string(), "app.deb".to_string()));
    let peer = ConnectInfo(tls::Peer { certificate: None });
    let uri = Uri::from_static("/task/app.deb");
    let served =
        artifacts::get_artifact_file(State(boss.clone()), peer, HeaderMap::new(), uri, path)
            .await
            .expect("served");
    assert_eq!(header(&served, "content-length").as_deref(), Some("3"));

    let path = [name.as_str(), "latest", "Stage0", "task_0_0", "app.deb"].map(str::to_string);
    let fetched = artifacts::get_pipeline_artifact(State(boss.clone()), AxumPath(path))
        .await
        .expect("fetch");
    let id = run.id.to_string();
    assert_eq!(
        header(&fetched, "bettertest-run").as_deref(),
        Some(id.as_str())
    );
    assert_eq!(header(&fetched, "content-disposition"), None);
    let body = axum::body::to_bytes(fetched.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body, "deb");

    // The same through the router, which fills the handler's path from the url's five parts.
    let router = Router::new()
        .route(
            "/api/pipeline/{name}/run/{run}/artifact/{stage}/{task}/{artifact}",
            get(artifacts::get_pipeline_artifact),
        )
        .with_state(boss.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    spawn(async move { axum::serve(listener, router).await });
    let url =
        format!("http://{address}/api/pipeline/{name}/run/latest/artifact/Stage0/task_0_0/app.deb");
    let served = reqwest::get(&url).await.expect("get");
    assert_eq!(served.status(), StatusCode::OK);
    assert_eq!(
        served.headers()["bettertest-run"].to_str().unwrap(),
        id.as_str()
    );
    assert_eq!(served.text().await.unwrap(), "deb");

    std::fs::remove_dir_all(&dir).expect("clean up");
    std::fs::remove_file(&file).expect("remove pipedef");
}

/// A file of an artifact that is not there is 404, whether nothing is where it would be or a file
/// artifact stands where a directory would.
#[tokio::test]
async fn a_path_under_a_file_artifact_is_not_found() {
    let boss = boss(BTreeMap::new());
    let task = Uuid::new_v4();
    let dir = artifacts::task_artifacts_dir(task).expect("dir");
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("app.deb"), "deb").expect("write");
    for path in [
        "app.deb/index.html",
        "app.deb/",
        "missing/index.html",
        "missing",
    ] {
        let peer = ConnectInfo(tls::Peer { certificate: None });
        let uri: Uri = format!("/{task}/{path}").parse().unwrap();
        let named = AxumPath((task.to_string(), path.to_string()));
        let answer =
            artifacts::get_artifact_file(State(boss.clone()), peer, HeaderMap::new(), uri, named)
                .await;
        let (status, why) = answer.expect_err("refused");
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {why}");
        assert_eq!(why, format!("no {path} in the artifacts of task {task}"));
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// Asked for an artifact a task did not publish, the boss says what it did publish.
#[tokio::test]
async fn a_missing_artifact_lists_what_the_task_published() {
    let pipeline = pipedef::parse(&big_pipedef(1, 1)).await.expect("parses");
    let boss = boss(BTreeMap::new());
    let run = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .expect("run");
    let task = run.stages[0].tasks[0].id;
    boss.db()
        .set_task_state(task, TaskState::Pass, 1)
        .expect("pass");
    let run = boss.db().run(run.id).expect("read").expect("run");
    let missing = || {
        let found = find_artifact(
            &boss.db(),
            &run,
            RunNamed::ThisRun,
            "Stage0",
            "task_0_0",
            "app.rpm",
        );
        found.expect_err("not published")
    };
    assert_eq!(
        missing(),
        "Stage0.task_0_0 published no artifact named 'app.rpm'. It published: nothing."
    );
    for name in ["app.deb", "app.tar"] {
        let artifact = Artifact {
            name: name.into(),
            size: 1,
        };
        boss.db().add_artifact(task, &artifact).expect("artifact");
    }
    assert_eq!(
        missing(),
        "Stage0.task_0_0 published no artifact named 'app.rpm'. It published: app.deb, app.tar."
    );
}

/// A pipedef of `stages` stages of `tasks` tasks each.
fn big_pipedef(stages: usize, tasks: usize) -> String {
    let mut source = String::from(
        "from bettertest import Labels, Stage, task\n\n\nclass Label(Labels):\n    x86 = \"x86\"\n",
    );
    for s in 0..stages {
        source.push_str(&format!(
            "\n\nclass Stage{s}(Stage):\n    labels = (Label.x86,)\n"
        ));
        for t in 0..tasks {
            source.push_str(&format!(
                "\n    @task()\n    def task_{s}_{t}():\n        pass\n"
            ));
        }
    }
    source
}

/// How long this thread has waited for a CPU while it could have run: the second number of its
/// schedstat, in nanoseconds. That time is the machine's load, not the code's.
fn waited_for_cpu() -> Duration {
    let schedstat = std::fs::read_to_string("/proc/thread-self/schedstat").expect("schedstat");
    let waited = schedstat.split(' ').nth(1).expect("time waiting to run");
    Duration::from_nanos(waited.parse().expect("nanoseconds"))
}

/// What a browser waits for before it can draw a pipeline page: its stream's first message, the
/// snapshot. Times `boss` answering for pipeline `name`, as a browser asks (taking gzip), up to
/// that message, and returns it with how many bytes it took on the wire, and its JSON. The time
/// leaves out
/// what this thread spent waiting for a CPU, so other processes' load does not count. A test's
/// runtime has this one thread, which does all of the boss's work here (were some of it on
/// another thread, that thread's waiting would count, which can only make the time longer).
async fn first_snapshot(boss: &Shared, name: &str) -> (Duration, usize, String, PipelineSnapshot) {
    use std::io::Write;
    use tokio_stream::StreamExt;
    let (started, waited) = (std::time::Instant::now(), waited_for_cpu());
    let headers = HeaderMap::from_iter([(
        header::ACCEPT_ENCODING,
        "gzip, deflate, br".parse().unwrap(),
    )]);
    let first = Query(runs::First {
        first: Some(name.to_string()),
    });
    let response = runs::events(State(boss.clone()), headers, first)
        .await
        .expect("events");
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
    let mut body = response.into_body().into_data_stream();
    let (mut wire, mut gunzip) = (0, flate2::write::GzDecoder::new(vec![]));
    // The workers first, then the pipeline.
    let messages = |text: &[u8]| text.windows(2).filter(|end| end == b"\n\n").count();
    while !gunzip.get_ref().ends_with(b"\n\n") || messages(gunzip.get_ref()) < 2 {
        let bytes = body.next().await.expect("a message").expect("bytes");
        wire += bytes.len();
        gunzip.write_all(&bytes).expect("gzip");
        gunzip.flush().expect("gzip");
    }
    let took = started.elapsed() - (waited_for_cpu() - waited);
    let text = String::from_utf8(gunzip.get_ref().clone()).expect("utf-8");
    let pipeline = text.split("\n\n").nth(1).expect("the pipeline's message");
    let data = pipeline
        .strip_prefix(&format!("id: {}\ndata: ", build()))
        .expect("data");
    match serde_json::from_str(data).expect("json") {
        Live::Snapshot(Part::Pipeline(snapshot)) => (took, wire, data.to_string(), snapshot),
        other => panic!("expected the pipeline's snapshot after the workers', got {other:?}"),
    }
}

/// A live stream is gzipped only for a browser that takes gzip, and says so either way it varies.
#[tokio::test]
async fn a_live_stream_is_gzipped_only_when_the_browser_takes_gzip() {
    let boss = boss(BTreeMap::new());
    for (accept, encoding) in [(Some("gzip, br"), Some("gzip")), (None, None)] {
        let mut headers = HeaderMap::new();
        if let Some(accept) = accept {
            headers.insert(header::ACCEPT_ENCODING, accept.parse().unwrap());
        }
        let response = runs::events(
            State(boss.clone()),
            headers,
            Query(runs::First { first: None }),
        )
        .await
        .expect("events");
        let got = |name| response.headers().get(name).map(|v| v.to_str().unwrap());
        assert_eq!(got(header::CONTENT_TYPE), Some("text/event-stream"));
        assert_eq!(got(header::CACHE_CONTROL), Some("no-cache"));
        assert_eq!(got(header::VARY), Some("accept-encoding"));
        assert_eq!(got(header::CONTENT_ENCODING), encoding);
    }
}

/// A page load of a big pipeline (10 stages of 20 tasks) with a long history (300 runs) answers
/// within 100 ms, in under 400 KB (its JSON is 1.4 MB): only the newest RECENT_RUNS runs come out of the db, in three
/// queries; the pipedef, parsed once already as the boss does at startup, is not parsed again; and
/// the 10 000 task runs of the snapshot go gzipped.
#[tokio::test]
async fn a_big_pipeline_with_a_long_history_loads_at_once() {
    let source = big_pipedef(10, 20);
    let file = std::env::temp_dir().join(format!("big-{}.py", Uuid::new_v4()));
    std::fs::write(&file, &source).expect("write pipedef");
    let boss = boss(BTreeMap::new());
    lock(&boss.pipedefs).insert("big".into(), Pipedef::File(file.clone()));
    // What the boss does at startup.
    let (_, pipeline) = runs::load_pipeline(&boss, "big", None)
        .await
        .expect("load")
        .expect("parses");
    let mut newest = vec![];
    for i in 0..300 {
        let db = boss.db();
        let run = db
            .insert_run("big", &pipeline, None, &BTreeMap::new())
            .expect("run");
        for task in run.stages.iter().flat_map(|stage| &stage.tasks) {
            db.start_task(task.id, "http://worker:7358", i)
                .expect("start");
            db.set_task_state(task.id, TaskState::Pass, i + 1)
                .expect("pass");
        }
        db.set_run_state(run.id, RunState::Pass).expect("state");
        newest.insert(0, run.id);
    }
    // The quickest of a few. Idle, it is about 55 ms. With twice as many busy processes as CPUs, it
    // waits for a CPU most of the time (taken out, see first_snapshot), and what remains still
    // takes up to 112 ms: it shares a core, or gets an efficiency core and a cache other processes
    // keep emptying. Hence 150 ms, which still fails replaying history (300 runs here, not 50).
    let mut quickest = Duration::MAX;
    for _ in 0..5 {
        let (took, wire, _, snapshot) = first_snapshot(&boss, "big").await;
        quickest = quickest.min(took);
        assert!(wire < 400_000, "the snapshot took {wire} bytes on the wire");
        let ids: Vec<Uuid> = snapshot.runs.iter().map(|run| run.id).collect();
        assert_eq!(ids, newest[..RECENT_RUNS], "the newest runs, newest first");
        assert!(snapshot.runs.iter().all(|run| run.stages.len() == 10
            && run.stages.iter().all(|stage| stage.tasks.len() == 20
                && stage.tasks.iter().all(|task| task.state == TaskState::Pass))));
    }
    std::fs::remove_file(&file).expect("remove pipedef");
    assert!(
        quickest < Duration::from_millis(150),
        "the snapshot took {quickest:?}"
    );
}

/// The sqlite pipeline's page, 50 runs of its 1521 tasks, each passed and counting its tests, loads
/// from a snapshot of what the page shows: no task says its worker, which only the task's own page
/// shows, and a run's task ids follow one another, so they gzip. That took it from 17.2 MB, 3.6 MB
/// gzipped, to 13.8 MB, 1.9 MB gzipped; its runs in short form (shared's compact), and gzip at its
/// default level rather than its fastest, to 3.8 MB, 0.94 MB gzipped. Sorting the rows, which sqlite no longer has to, and
/// reading each row's ids took it from 213 ms to 127 ms.
///
/// Its time is held against work of the same kind and size done on the same thread just before
/// (`reference`), not against a number of milliseconds: on a busy machine the thread may get an
/// efficiency core, or a cache other processes keep emptying, and a snapshot of 127 ms idle took
/// 306 ms with its waiting for a CPU already taken out. The reference slows the same way.
#[tokio::test]
async fn the_sqlite_pipeline_s_page_loads_from_a_snapshot_of_what_it_shows() {
    let file = std::env::temp_dir().join(format!("sqlite-{}.py", Uuid::new_v4()));
    std::fs::write(&file, include_str!("../../pipedefs/sqlite.py")).expect("write pipedef");
    let boss = boss(BTreeMap::new());
    lock(&boss.pipedefs).insert("sqlite".into(), Pipedef::File(file.clone()));
    let (_, pipeline) = runs::load_pipeline(&boss, "sqlite", None)
        .await
        .expect("load")
        .expect("parses");
    let start = 1_765_400_000_000;
    for i in 0..RECENT_RUNS as u64 {
        let db = boss.db();
        let run = db
            .insert_run("sqlite", &pipeline, None, &BTreeMap::new())
            .expect("run");
        for (t, task) in run.stages.iter().flat_map(|stage| &stage.tasks).enumerate() {
            let at = start + i * 600_000 + t as u64 * 37;
            db.start_task(task.id, "http://worker-17.example.com:7358", at)
                .expect("start");
            let tests = Tests {
                total: 1000 + t as u64,
                failed: 0,
            };
            db.set_tests(task.id, tests, &[]).expect("tests");
            db.set_task_state(task.id, TaskState::Pass, at + 1234 + t as u64)
                .expect("pass");
        }
        db.set_run_state(run.id, RunState::Pass).expect("state");
    }
    let (_, _, first, _) = first_snapshot(&boss, "sqlite").await;
    let (mut quickest, mut quickest_reference) = (Duration::MAX, Duration::MAX);
    for _ in 0..5 {
        let reference = reference(&first);
        let (took, wire, json, snapshot) = first_snapshot(&boss, "sqlite").await;
        eprintln!(
            "{} bytes, {wire} on the wire, in {took:?}, the reference in {reference:?}",
            json.len()
        );
        quickest = quickest.min(took);
        quickest_reference = quickest_reference.min(reference);
        assert!(
            json.len() < 4_000_000,
            "the snapshot is {} bytes",
            json.len()
        );
        assert!(
            wire < 1_000_000,
            "the snapshot took {wire} bytes on the wire"
        );
        // What the page shows of a task: its cell, its tooltip, and its row in the run's results:
        // its id, name, state, started, ended, carried_from and tests, in the snapshot's short
        // form, the id and times as differences (see shared's compact).
        let json: serde_json::Value = serde_json::from_str(&json).expect("json");
        let task = &json["Snapshot"]["Pipeline"]["runs"][0][4][1][1][1];
        let fields = serde_json::json!([1, "sort4", "pass", -1198, 1236, null, [1002, 0]]);
        assert_eq!(*task, fields);
        assert_eq!(snapshot.runs.len(), RECENT_RUNS);
        let task = &snapshot.runs[0].stages[1].tasks[1519];
        assert_eq!(task.runtime(0), Some(1234 + 1520));
        assert_eq!(task.tests.map(|t| t.total), Some(2520));
    }
    std::fs::remove_file(&file).expect("remove pipedef");
    // The quickest of a few against the quickest reference, each taken just before a snapshot, so
    // both had the same machine: 1.2 idle, on a performance or an efficiency core alike (171 ms or
    // 405 ms), and 1.14 to 1.43 with twelve processes copying memory on eight CPUs. A snapshot twice
    // as slow is 2.17 to 2.44 either way. One snapshot against the reference just before it would
    // not do: loaded, the thread moves between kinds of core, and one pair was 0.84, another 2.47.
    let ratio = quickest.as_secs_f64() / quickest_reference.as_secs_f64();
    eprintln!("the snapshot took {quickest:?}, {ratio:.2} times the reference");
    assert!(
        ratio < 1.8,
        "the snapshot took {quickest:?}, {ratio:.2} times the reference's {quickest_reference:?}"
    );
}

/// How long this thread takes, leaving out its waiting for a CPU, to do the kind of work a
/// snapshot is with none of the boss's code: read `json` into values, write them out again, and
/// gzip that at the default level, as a stream does.
fn reference(json: &str) -> Duration {
    use std::io::Write;
    let (started, waited) = (std::time::Instant::now(), waited_for_cpu());
    let value: serde_json::Value = serde_json::from_str(json).expect("json");
    let text = serde_json::to_string(&value).expect("json");
    let mut gzip = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    gzip.write_all(text.as_bytes()).expect("gzip");
    let gzipped = gzip.finish().expect("gzip");
    assert!(!gzipped.is_empty());
    started.elapsed() - (waited_for_cpu() - waited)
}

/// A browser tab loads the workers and every pipeline in one stream (a browser opens at most six
/// connections over HTTP/1.1): the workers, then a snapshot of each pipeline, with its pipedef and
/// runs, the page's own first, each its own message, so the page draws its grid before the others
/// arrive; then the events of every one, and of the workers.
#[tokio::test]
async fn the_workers_and_every_pipeline_load_in_one_stream_with_the_events_of_all() {
    use tokio_stream::StreamExt;
    let boss = boss(BTreeMap::new());
    let mut files = vec![];
    for (name, stages) in [("first", 1), ("second", 2)] {
        let file = std::env::temp_dir().join(format!("{name}-{}.py", Uuid::new_v4()));
        std::fs::write(&file, big_pipedef(stages, 1)).expect("write pipedef");
        lock(&boss.pipedefs).insert(name.into(), Pipedef::File(file.clone()));
        files.push(file);
    }
    let (_, second) = runs::load_pipeline(&boss, "second", None)
        .await
        .expect("load")
        .expect("parses");
    let start = |boss: &Shared| {
        boss.record(|db| {
            let run = db.insert_run("second", &second, None, &BTreeMap::new())?;
            Ok((Event::RunStarted(run.clone()), run))
        })
        .expect("run")
    };
    let old = start(&boss);

    let first = Query(runs::First {
        first: Some("second".into()),
    });
    let response = runs::events(State(boss.clone()), HeaderMap::new(), first)
        .await
        .expect("events");
    let mut body = response.into_body().into_data_stream();
    let mut text = String::new();
    let mut next = async || -> Live<Part> {
        while !text.contains("\n\n") {
            let bytes = body.next().await.expect("a message").expect("bytes");
            text.push_str(std::str::from_utf8(&bytes).expect("utf-8"));
        }
        let (message, rest) = text.split_once("\n\n").expect("a message");
        // Each snapshot names the boss's build: a page running another loads anew.
        let data = message.strip_prefix(&format!("id: {}\ndata: ", build()));
        let data = data
            .or_else(|| message.strip_prefix("data: "))
            .expect("data");
        let live = serde_json::from_str(data).expect("json");
        text = rest.to_string();
        live
    };

    let Live::Snapshot(Part::Workers(workers)) = next().await else {
        panic!("expected the workers first");
    };
    assert_eq!(workers.workers, vec![]);
    let mut snapshots = vec![];
    for _ in 0..2 {
        let Live::Snapshot(Part::Pipeline(snapshot)) = next().await else {
            panic!("expected a snapshot of each pipeline next");
        };
        snapshots.push(snapshot);
    }
    let names: Vec<&str> = snapshots.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["second", "first"]);
    let stages = |s: &PipelineSnapshot| s.pipeline.as_ref().expect("parses").stages.len();
    let runs = |s: &PipelineSnapshot| s.runs.iter().map(|run| run.id).collect::<Vec<_>>();
    let (second_snapshot, first_snapshot) = (&snapshots[0], &snapshots[1]);
    assert_eq!((stages(first_snapshot), runs(first_snapshot)), (1, vec![]));
    assert_eq!(
        (stages(second_snapshot), runs(second_snapshot)),
        (2, vec![old.id])
    );
    assert!(snapshots.iter().all(|s| s.pipelines == ["first", "second"]));

    let new = start(&boss);
    match next().await {
        Live::Event(Event::RunStarted(run)) => {
            assert_eq!((run.pipeline.as_str(), run.id), ("second", new.id))
        }
        other => panic!("expected the second pipeline's new run, got {other:?}"),
    }
    boss.enroll("http://gpu-rig:7358", None).unwrap();
    match next().await {
        Live::Event(Event::Worker(worker)) => assert_eq!(worker.url, "http://gpu-rig:7358"),
        other => panic!("expected the worker added, got {other:?}"),
    }
    for file in files {
        std::fs::remove_file(file).expect("remove pipedef");
    }
}

/// A pipeline page shows the pipeline from memory, and a pipedef file that changed since, as it is
/// now.
#[tokio::test]
async fn an_edited_pipedef_shows_up_on_its_page() {
    let file = std::env::temp_dir().join(format!("edited-{}.py", Uuid::new_v4()));
    std::fs::write(&file, big_pipedef(1, 1)).expect("write pipedef");
    let boss = boss(BTreeMap::new());
    lock(&boss.pipedefs).insert("edited".into(), Pipedef::File(file.clone()));
    let tasks = |pipeline: Pipeline| pipeline.stages.iter().map(|s| s.tasks.len()).sum::<usize>();
    let shown = runs::shown_pipeline(&boss, "edited").await.expect("shown");
    assert_eq!(tasks(shown.expect("parses")), 1);
    std::fs::write(&file, big_pipedef(2, 3)).expect("edit pipedef");
    let shown = runs::shown_pipeline(&boss, "edited").await.expect("shown");
    assert_eq!(tasks(shown.expect("parses")), 6);
    std::fs::remove_file(&file).expect("remove pipedef");
}

#[test]
fn the_web_ui_is_embedded_when_the_frontend_was_built() {
    // Debug reads the files from the build directory; release carries them. `/` is that page.
    let built = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../frontend/dist/index.html"
    ))
    .exists();
    if built {
        assert!(EmbeddedWebAssets::get("index.html").is_some());
    }
}

#[test]
fn the_install_script_names_the_binary_and_the_label() {
    let x86 = install_script("https://real-live.bettertest.dev", "x86_64");
    assert!(x86.starts_with("#!/bin/sh\n"));
    assert!(x86.contains("https://real-live.bettertest.dev/dl/bettertest-x86_64"));
    assert!(x86.contains("Label.x86"));
    assert!(x86.contains("unified \"$HOME/bettertest/hello.py\""));
    assert!(x86.contains("hello, world"));
    let arm = install_script("http://origin:7357", "aarch64");
    assert!(arm.contains("http://origin:7357/dl/bettertest-aarch64"));
    assert!(arm.contains("Label.arm"));
    assert!(!arm.contains("Label.x86"));
}

#[test]
fn the_install_host_is_only_a_host() {
    assert_eq!(
        public_origin(true, "real-live.bettertest.dev")
            .ok()
            .as_deref(),
        Some("https://real-live.bettertest.dev")
    );
    assert_eq!(
        public_origin(false, "origin:7357").ok().as_deref(),
        Some("http://origin:7357")
    );
    assert_eq!(
        public_origin(false, "[::1]:7357").ok().as_deref(),
        Some("http://[::1]:7357")
    );
    // An underscore is common in internal host names, and plain text in the script's quotes.
    let underscored = public_origin(true, "my_host.corp:7357").unwrap();
    assert_eq!(underscored, "https://my_host.corp:7357");
    assert!(crate::passkey::webauthn(&underscored).is_ok());
    assert!(install_script(&underscored, "x86_64").contains("\"https://my_host.corp:7357/dl/"));
    assert!(public_origin(false, "evil.com;rm -rf /").is_err());
    assert!(public_origin(false, "").is_err());
    assert!(public_origin(false, "$(id)").is_err());
}

#[test]
fn install_arch_is_x86_64_or_aarch64() {
    assert_eq!(download_arch(None).unwrap(), "x86_64");
    assert_eq!(download_arch(Some("arch=x86_64")).unwrap(), "x86_64");
    assert_eq!(
        download_arch(Some("foo=1&arch=aarch64")).unwrap(),
        "aarch64"
    );
    assert!(download_arch(Some("arch=arm64")).is_err());
    assert!(download_arch(Some("arch=x86_64&arch=aarch64")).is_err());
    assert!(download_arch(Some("arch=x86_64&arch=x86_64")).is_err());
    assert_eq!(download_arch(Some("")).unwrap(), "x86_64");
    assert_eq!(download_arch(Some("arch&x=1")).unwrap(), "x86_64");
    assert!(download_arch(Some("arch=")).is_err());
    assert!(download_arch(Some("arch=aarch64=x")).is_err());
    let dl = Path::new(DL_DIR);
    assert!(binary_file(dl, "../etc/passwd").is_none());
    assert_eq!(
        binary_file(dl, "bettertest-x86_64"),
        Some(dl.join("bettertest-x86_64"))
    );
}

/// /dl serves the binaries from the boss's dl directory, the one updates send from too, and names
/// what it lacks.
#[tokio::test]
async fn a_binary_downloads_from_the_dl_directory() {
    let boss = boss(BTreeMap::new());
    std::fs::create_dir_all(&boss.dl).expect("dir");
    std::fs::write(boss.dl.join("bettertest-x86_64"), "binary").expect("write");
    let get = |name: &str| download_binary(State(boss.clone()), AxumPath(name.to_string()));
    let response = get("bettertest-x86_64").await.expect("a binary");
    let body = axum::body::to_bytes(response.into_body(), 1 << 10).await;
    assert_eq!(body.expect("body"), "binary");
    let missing = get("bettertest-aarch64").await.unwrap_err();
    let lacks = format!("bettertest-aarch64 in {}", boss.dl.display());
    assert_eq!(missing, not_found(lacks));
    let elsewhere = get("bettertest").await.unwrap_err();
    assert_eq!(elsewhere, not_found("such binary"));
    std::fs::remove_dir_all(&boss.dl).expect("clean up");
}

/// A client too slow to keep up with the events gets a fresh snapshot instead of a gap, and the
/// events after it.
#[tokio::test]
async fn a_client_that_falls_behind_gets_a_fresh_snapshot() {
    let boss = boss(BTreeMap::new());
    let snapshot = |db: &Db| db.settings().map(|settings| vec![settings]);
    // A stream that holds no pipelines, which it would miss a change of (see the next test).
    let wanted = |_: &Settings, event: &Event| *event != Event::PipelinesChanged;
    let response = live(boss.clone(), &HeaderMap::new(), snapshot, wanted).unwrap();
    let mut body = response.into_body().into_data_stream();
    // Nobody reads the stream meanwhile: more events than the broadcast keeps.
    let forgotten = |n: usize| Event::WorkerForgotten {
        url: format!("http://w{n}"),
    };
    for n in 0..5000 {
        boss.events.send(forgotten(n)).unwrap();
    }
    let mut messages: Vec<Live<Settings>> = vec![];
    let mut text = String::new();
    let snapshots = |messages: &[Live<Settings>]| {
        let is_snapshot = |m: &&Live<Settings>| matches!(m, Live::Snapshot(_));
        messages.iter().filter(is_snapshot).count()
    };
    let mut after = None;
    let read = async {
        while let Some(chunk) = body.next().await {
            text.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
            while let Some((message, rest)) = text.split_once("\n\n") {
                let data = message
                    .lines()
                    .find_map(|l| l.strip_prefix("data: "))
                    .unwrap();
                messages.push(serde_json::from_str(data).unwrap());
                text = rest.to_string();
            }
            if snapshots(&messages) == 2 && after.is_none() {
                // Caught up: what happens now arrives.
                after = Some(messages.len());
                boss.events.send(forgotten(9999)).unwrap();
            }
            if after.is_some_and(|after| messages.len() > after) {
                return;
            }
        }
    };
    timeout(Duration::from_secs(10), read).await.unwrap();
    assert!(matches!(messages[0], Live::Snapshot(_)));
    // Fewer events than were sent before the fresh snapshot: the ones it skipped are in it.
    let gap = messages
        .iter()
        .skip(1)
        .position(|m| matches!(m, Live::Snapshot(_)));
    assert!(gap.unwrap() < 5000, "{gap:?}");
    assert_eq!(messages.last(), Some(&Live::Event(forgotten(9999))));
}

/// The pipelines a stream holds are its own, not the db's, so a fresh snapshot would not show a
/// change of them it fell behind past: a stream that wants that change ends instead, and the
/// browser opens it again to the pipelines as they are now.
#[tokio::test]
async fn a_stream_holding_the_pipelines_that_falls_behind_ends() {
    let boss = boss(BTreeMap::new());
    let snapshot = |db: &Db| db.settings().map(|settings| vec![settings]);
    let wanting = |_: &Settings, event: &Event| *event == Event::PipelinesChanged;
    let response = live(boss.clone(), &HeaderMap::new(), snapshot, wanting).unwrap();
    let mut body = response.into_body().into_data_stream();
    // Nobody reads the stream meanwhile, and the change is among what the broadcast forgets.
    boss.events.send(Event::PipelinesChanged).unwrap();
    for n in 0..5000 {
        let url = format!("http://w{n}");
        boss.events.send(Event::WorkerForgotten { url }).unwrap();
    }
    let read = async {
        let mut snapshots = 0;
        while let Some(chunk) = body.next().await {
            snapshots += String::from_utf8(chunk.unwrap().to_vec())
                .unwrap()
                .matches("\"Snapshot\"")
                .count();
        }
        snapshots
    };
    let ended = timeout(Duration::from_secs(5), read).await;
    assert_eq!(ended, Ok(1), "the stream went on past a change it missed");
}

/// Saving the settings applies them at once, a batch of tasks at a time, files and all.
#[tokio::test]
async fn saved_settings_delete_what_they_no_longer_keep() {
    let boss = boss(BTreeMap::new());
    let put = |settings: Settings| put_settings(State(boss.clone()), Json(settings));
    for days in [0, 36501] {
        let settings = Settings {
            artifact_days: Some(days),
            log_days: None,
        };
        let refused = put(settings).await.map(|_| ()).unwrap_err();
        let why = format!("keep things 1 to 36500 days, or forever, not {days} days");
        assert_eq!(refused, bad_request(why));
    }
    // 25 runs of 5 tasks, more than a batch, each ended two days ago with a log and an artifact.
    let day = 24 * 60 * 60 * 1000;
    let ended = now() - 2 * day;
    let mut tasks = vec![];
    for _ in 0..25 {
        let run = (boss.db())
            .insert_run("app", &pipeline(), None, &BTreeMap::new())
            .unwrap();
        tasks.extend(run.stages.iter().flat_map(|s| s.tasks.iter().map(|t| t.id)));
    }
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "built".into(),
    };
    for task in &tasks {
        let db = boss.db();
        db.set_task_state(*task, Pass, ended).unwrap();
        db.append_log(*task, &line).unwrap();
        let artifact = Artifact {
            name: "app.deb".into(),
            size: 3,
        };
        db.add_artifact(*task, &artifact).unwrap();
        let dir = task_artifacts_dir(*task).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("app.deb"), "deb").unwrap();
    }
    let keep = |days| Settings {
        artifact_days: Some(days),
        log_days: Some(days),
    };
    let Json(swept) = put(keep(3)).await.unwrap();
    assert_eq!((swept.logs, swept.artifacts), (0, 0));
    let Json(swept) = put(keep(1)).await.unwrap();
    assert_eq!((swept.logs, swept.artifacts), (125, 125));
    for task in &tasks {
        assert!(!task_artifacts_dir(*task).unwrap().exists());
        let deleted = boss.db().deleted(*task).unwrap();
        assert!(deleted.log.is_some() && deleted.artifacts.is_some());
        assert!(log_text(&boss, *task).is_empty());
    }
    assert_eq!(boss.db().settings().unwrap(), keep(1));
    // Nothing is deleted twice.
    let Json(swept) = put(keep(1)).await.unwrap();
    assert_eq!((swept.logs, swept.artifacts), (0, 0));
}

/// Cancelling a run hangs up on its running task, skips the rest, and the run fails. Once it is
/// over there is nothing to cancel.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_run_skips_what_is_left_and_fails() {
    let calls = Arc::new(AtomicUsize::new(0));
    let url = worker_hanging_once(1, calls.clone()).await;
    let (boss, pipeline, source) = two_stages_on(&url).await;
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
    let once = run.stages[0].tasks[0].id;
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
    let cancel = |id: String| {
        let peer = ConnectInfo(tls::Peer { certificate: None });
        cancel_run(State(boss.clone()), AxumPath(id), peer, HeaderMap::new())
    };
    assert_eq!(cancel(run.id.to_string()).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(finished(&mut events, run.id).await, RunState::Fail);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    let states: Vec<TaskState> = kept.stages.iter().map(|s| s.tasks[0].state).collect();
    assert_eq!(states, [Skipped, Skipped]);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "Second.twice never started"
    );
    let log = log_text(&boss, once);
    assert_eq!(log.first().map(String::as_str), Some("first try"));
    assert!(log.iter().any(|l| l == "cancelled"), "{log:?}");

    let again = cancel(run.id.to_string()).await.unwrap_err();
    assert_eq!(again, conflict(format!("run {} is not running", run.id)));
    let nonsense = cancel("6dfde7".into()).await.unwrap_err();
    assert_eq!(nonsense, not_found("run 6dfde7"));
}

/// A page's stream pings every 15 s however busy the boss is with what the page does not show (a
/// task page while another pipeline logs): hearing nothing for 60 s, the page says the boss is lost.
#[tokio::test]
async fn a_live_stream_pings_while_every_event_is_for_someone_else() {
    let boss = boss(BTreeMap::new());
    let snapshot = |db: &Db| db.settings().map(|settings| vec![settings]);
    let response = live(boss.clone(), &HeaderMap::new(), snapshot, |_, _| false).unwrap();
    let mut body = response.into_body().into_data_stream();
    let busy = boss.clone();
    let elsewhere = spawn(async move {
        loop {
            sleep(Duration::from_secs(2)).await;
            let event = Event::WorkerForgotten {
                url: "http://elsewhere".into(),
            };
            busy.events.send(event).unwrap();
        }
    });
    let mut text = String::new();
    let pinged = async {
        while !text.contains("event: ping") {
            let chunk = body.next().await.unwrap().unwrap();
            text.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    };
    let heard = timeout(PING + Duration::from_secs(5), pinged).await;
    elsewhere.abort();
    assert!(heard.is_ok(), "no ping in {}s: {text}", PING.as_secs() + 5);
}

/// A browser that leaves a page lets go of everything its stream held: a boss up for years sees
/// millions of page loads, and each stream left behind would hold a receiver of every event.
#[tokio::test]
async fn a_live_stream_lets_go_once_the_browser_leaves() {
    let boss = boss(BTreeMap::new());
    for accept in [None, Some("gzip")] {
        let mut headers = HeaderMap::new();
        if let Some(accept) = accept {
            headers.insert(header::ACCEPT_ENCODING, accept.parse().unwrap());
        }
        let snapshot = |db: &Db| db.settings().map(|settings| vec![settings]);
        let response = live(boss.clone(), &headers, snapshot, |_, _| true).unwrap();
        let mut body = response.into_body().into_data_stream();
        assert!(body.next().await.unwrap().is_ok(), "the snapshot");
        assert_eq!(boss.events.receiver_count(), 1);
        drop(body);
        // It notices at once, not at the next event or ping.
        let gone = async {
            while boss.events.receiver_count() > 0 {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(2), gone).await.expect("let go");
    }
}

/// A run of a pipedef that names its worker with a slash after the url passes on that worker, which
/// shows on the workers page as the one url, with no second row for the slash.
#[tokio::test(flavor = "multi_thread")]
async fn a_pipedef_naming_its_worker_with_a_slash_after_it_runs_there() {
    let url = quick_worker().await;
    let (boss, pipeline, source) = two_stages_on(&format!("{url}/")).await;
    // The boss knows the worker by its url without the slash, as enrolling it leaves it.
    *lock(&boss.workers) = workers(&[(&url, &["x86"], 0, 1)]);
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
    assert_eq!(finished(&mut events, run.id).await, RunState::Pass);
    let kept = boss.db().run(run.id).unwrap().unwrap();
    for stage in &kept.stages {
        let (.., worker) = boss.db().task(stage.tasks[0].id).unwrap().unwrap();
        assert_eq!(worker, Some(url.clone()));
    }
    let urls: Vec<String> = boss.worker_list().into_iter().map(|w| w.url).collect();
    assert_eq!(urls, [url]);
}

/// The settings page warns from 30 days before the certificate runs out, by the days it has left
/// when the page asks: a boss runs for years on one certificate, and those days go by meanwhile.
#[tokio::test]
async fn a_certificate_s_days_left_count_down_while_the_boss_runs() {
    use openssl::{
        asn1::Asn1Time,
        ec::{EcGroup, EcKey},
        hash::MessageDigest,
        nid::Nid,
        pkey::PKey,
        x509::{X509, X509NameBuilder},
    };
    // 30 days and a few seconds: no warning yet, until those seconds are up.
    let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let expires = started.as_secs() as i64 + 30 * 24 * 3600 + 5;
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_nid(Nid::COMMONNAME, "ci.site.example")
        .unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::from_unix(expires).unwrap())
        .unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    let dir = workdir::dir(&format!("tls-{}", Uuid::new_v4())).unwrap();
    let (cert_path, key_path) = (dir.join("boss.crt"), dir.join("boss.key"));
    fs::write(&cert_path, cert.build().to_pem().unwrap()).unwrap();
    fs::write(&key_path, key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    let mut on = Arc::try_unwrap(boss(BTreeMap::new())).ok().unwrap();
    on.tls = Some(tls::load(&cert_path, &key_path).unwrap());
    let boss = Arc::new(on);
    fs::remove_dir_all(&dir).unwrap();

    // What every page the boss serves tells the settings page.
    let days_left = || {
        boss.tls
            .as_ref()
            .and_then(tls::Tls::https)
            .unwrap()
            .days_left
    };
    assert_eq!(days_left(), 30);
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(days_left(), 29);
}

/// A browser takes an encoding it names, whatever the case or spacing, unless its weight is zero
/// (or no weight at all, which a negative or NaN one is). A weight that is no number says nothing,
/// so the name stands. Only names count: a wildcard, or a name that merely starts the same, is not
/// gzip.
#[test]
fn an_encoding_is_taken_by_name_unless_its_weight_is_zero() {
    let taking = |accept: &str, encoding: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_ENCODING, accept.parse().unwrap());
        accepts(&headers, encoding)
    };
    for accept in [
        "gzip",
        "GZip",
        "deflate, gzip",
        "  gzip  ;q=0.5",
        "gzip; Q = 1",
        "gzip;q=0.001",
        "gzip;q=abc",
        "gzip;level=9",
        "br;q=0, gzip",
    ] {
        assert!(taking(accept, "gzip"), "{accept:?}");
    }
    for accept in [
        "gzip;q=0",
        "gzip; q=0.000",
        "gzip;Q=0",
        "gzip;q=-1",
        "gzip;q=NaN",
        "gzip;level=9;q=0",
        "x-gzip",
        "gzip2",
        "*",
        "br, deflate",
        "",
    ] {
        assert!(!taking(accept, "gzip"), "{accept:?}");
    }
    assert!(taking("br;q=1, gzip;q=0", "br"));
    assert!(!accepts(&HeaderMap::new(), "gzip"));
}

/// A header that is not text, as a browser could send, reads as none rather than failing.
#[test]
fn a_header_that_is_not_text_reads_as_none() {
    let mut headers = HeaderMap::new();
    let opaque = header::HeaderValue::from_bytes(b"caf\xe9").unwrap();
    headers.insert(header::USER_AGENT, opaque);
    assert_eq!(text_header(&headers, header::USER_AGENT), "");
    assert_eq!(text_header(&headers, header::HOST), "");
    headers.insert(header::HOST, "ci:7357".parse().unwrap());
    assert_eq!(text_header(&headers, header::HOST), "ci:7357");
}

/// A pipeline's name goes into urls as it is: letters, digits, '-' and '_', and at least one.
#[test]
fn a_pipeline_name_is_plain_enough_for_a_url() {
    for name in ["a", "app", "app-2", "my_app", "A1", "_", "-"] {
        assert!(valid_pipeline_name(name), "{name:?}");
    }
    for name in [
        "", "a.b", "a b", "é", "a/b", "..", "a?b", "a#b", "a%20b", "app\n",
    ] {
        assert!(!valid_pipeline_name(name), "{name:?}");
    }
}

/// One SSE message is one `data:` line, however many line breaks the value holds, ended by a blank
/// line: a line break of its own would end the message halfway.
#[test]
fn an_sse_message_is_one_data_line() {
    let message = sse_message(&serde_json::json!({"line": "one\ntwo\r\nthree"}));
    assert_eq!(
        String::from_utf8(message).unwrap(),
        "data: {\"line\":\"one\\ntwo\\r\\nthree\"}\n\n"
    );
}

/// Only the document's first header gets the boot: the frame's, which comes before the app's own.
#[test]
fn the_boot_goes_before_the_first_header_only() {
    let boot = Boot {
        build: "b".into(),
        me: Me {
            name: "logged out".into(),
            role: Role::Read,
            logged_in: false,
        },
        first: None,
        https: None,
        settings: None,
        artifact_port: 1,
    };
    let html = with_boot(b"<header>a</header><header>b</header>", &boot);
    assert_eq!(html.matches("<script id=\"boot\"").count(), 1);
    assert!(html.starts_with("<script id=\"boot\""), "{html}");
    assert!(html.ends_with("</script><header>a</header><header>b</header>"));
}

/// Gzipped, each message comes out whole as soon as it is sent, not when the next pushes it out:
/// what has arrived decodes to every message so far. Once the browser is gone, sending says so.
#[tokio::test]
async fn a_gzipped_message_is_whole_on_the_wire_at_once() {
    let (tx, mut rx) = mpsc::channel(8);
    let mut gzip = Some(GzEncoder::new(vec![], Compression::default()));
    let mut gunzip = flate2::write::GzDecoder::new(vec![]);
    let mut sent = String::new();
    for message in [
        "data: one\n\n",
        "event: ping\ndata: ping\n\n",
        "data: three\n\n",
    ] {
        assert!(send(&tx, &mut gzip, message.as_bytes().to_vec()).await);
        let chunk = rx.recv().await.unwrap();
        assert!(!chunk.is_empty());
        gunzip.write_all(&chunk).unwrap();
        gunzip.flush().unwrap();
        sent.push_str(message);
        assert_eq!(std::str::from_utf8(gunzip.get_ref()).unwrap(), sent);
    }
    let mut plain = None;
    assert!(send(&tx, &mut plain, b"data: as it is\n\n".to_vec()).await);
    assert_eq!(rx.recv().await.unwrap(), b"data: as it is\n\n".to_vec());
    drop(rx);
    assert!(!send(&tx, &mut gzip, b"data: nobody\n\n".to_vec()).await);
    assert!(!send(&tx, &mut plain, b"data: nobody\n\n".to_vec()).await);
}

/// A stream of nothing, such as a task the boss has no record of, is a 404 rather than a stream
/// that never says anything.
#[tokio::test]
async fn a_live_stream_of_nothing_is_not_found() {
    let boss = boss(BTreeMap::new());
    let nothing = |_: &Db| Ok(Vec::<Settings>::new());
    let refused = live(boss.clone(), &HeaderMap::new(), nothing, |_, _| true).unwrap_err();
    assert_eq!(refused, (StatusCode::NOT_FOUND, "not found".into()));
    assert_eq!(boss.events.receiver_count(), 0);
}

/// Once the pipelines changed, a stream that holds them ends, so the browser opens it again to a
/// snapshot of them as they are now; a stream that does not want it hears nothing of it.
#[tokio::test]
async fn a_live_stream_ends_once_the_pipelines_changed() {
    let boss = boss(BTreeMap::new());
    let snapshot = |db: &Db| db.settings().map(|settings| vec![settings]);
    let wanting = |_: &Settings, event: &Event| *event == Event::PipelinesChanged;
    let response = live(boss.clone(), &HeaderMap::new(), snapshot, wanting).unwrap();
    let mut wants = response.into_body().into_data_stream();
    let response = live(boss.clone(), &HeaderMap::new(), snapshot, |_, _| false).unwrap();
    let mut ignores = response.into_body().into_data_stream();
    for body in [&mut wants, &mut ignores] {
        let first = body.next().await.unwrap().unwrap();
        let first = String::from_utf8(first.to_vec()).unwrap();
        assert!(
            first.starts_with(&format!("id: {}\ndata: ", build())),
            "{first}"
        );
    }
    boss.record(|_| Ok((Event::PipelinesChanged, ()))).unwrap();
    let ended = timeout(Duration::from_secs(5), wants.next()).await;
    assert!(ended.unwrap().is_none(), "the stream went on");
    let quiet = timeout(Duration::from_millis(300), ignores.next()).await;
    assert!(quiet.is_err(), "a stream that wants none of it heard it");
}

/// install.sh names where it was reached: bettertest.dev when that proxied it (X-Forwarded-Host,
/// over https), the boss's own Host otherwise. A host that is not plain is refused, rather than
/// written into a script strangers run, and so is an arch there is no binary for.
#[tokio::test]
async fn the_install_script_names_the_host_it_was_reached_at() {
    let boss = boss(BTreeMap::new());
    let script = |pairs: &[(&str, &str)], uri: &str| {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            let name = header::HeaderName::from_bytes(name.as_bytes()).unwrap();
            headers.insert(name, value.parse().unwrap());
        }
        install_sh(State(boss.clone()), headers, uri.parse().unwrap())
    };
    let text = |response: Response| async move {
        let headers = response.headers().clone();
        assert_eq!(headers[header::CONTENT_TYPE], "text/plain; charset=utf-8");
        assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
        let body = axum::body::to_bytes(response.into_body(), 1 << 16).await;
        String::from_utf8(body.unwrap().to_vec()).unwrap()
    };
    let proxied = script(
        &[
            ("host", "real-live:7357"),
            ("x-forwarded-host", "bettertest.dev"),
        ],
        "/install.sh?arch=aarch64",
    );
    let proxied = text(proxied.await.unwrap()).await;
    assert_eq!(proxied, install_script("https://bettertest.dev", "aarch64"));
    let direct = script(&[("host", "ci.corp:7357")], "/install.sh");
    let direct = text(direct.await.unwrap()).await;
    assert_eq!(direct, install_script("http://ci.corp:7357", "x86_64"));

    let plain = bad_request("need a plain Host header");
    for pairs in [
        &[][..],
        &[("host", "ci;reboot")][..],
        &[("host", "ci"), ("x-forwarded-host", "a, b")][..],
        &[("host", "ci"), ("x-forwarded-host", "$(id)")][..],
    ] {
        let refused = script(pairs, "/install.sh").await.unwrap_err();
        assert_eq!(refused, plain, "{pairs:?}");
    }
    let arch = script(&[("host", "ci")], "/install.sh?arch=riscv64").await;
    assert_eq!(arch.unwrap_err(), bad_request("arch is x86_64 or aarch64"));
}

/// A boss whose ports another process holds stops before anything else: it fetches no repo (this
/// one never answers, which held the boss up for good) and goes on with none of the runs the db
/// has running, which are the other boss's.
#[tokio::test]
async fn a_boss_whose_port_is_taken_stops_before_it_does_anything() {
    let taken = TcpListener::bind(("::", 0)).await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let forge = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let repo = format!("http://{}/team/app.git", forge.local_addr().unwrap());
    let silent = spawn(async move {
        let mut held = vec![];
        while let Ok((connection, _)) = forge.accept().await {
            held.push(connection);
        }
    });
    let started = entry(vec![repo], None, port, port, None);
    let stopped = timeout(Duration::from_secs(10), started).await;
    silent.abort();
    let error = stopped
        .expect("the boss fetched the repo first")
        .unwrap_err();
    let io = error.downcast_ref::<std::io::Error>().expect("an io error");
    assert_eq!(io.kind(), ErrorKind::AddrInUse, "{error}");
}

/// A boss on other ports than the one running here, like a scratch `unified --boss-port 17357`,
/// stops before it opens the db: it would go on with the running boss's runs, and enroll its own
/// worker, which the running boss then lists as unreachable once the scratch one stopped.
#[tokio::test]
async fn a_second_boss_on_other_ports_stops_before_it_opens_the_db() {
    use std::os::unix::fs::OpenOptionsExt;
    let path = workdir::dir("").unwrap().join("boss.lock");
    let first = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o666)
        .open(&path)
        .unwrap();
    first.try_lock().unwrap();
    let mut ports = vec![];
    for _ in 0..2 {
        let free = TcpListener::bind(("::", 0)).await.unwrap();
        ports.push(free.local_addr().unwrap().port());
    }
    let started = entry(
        vec![],
        None,
        ports[0],
        ports[1],
        Some(("http://[::1]:17358", "key")),
    );
    let stopped = timeout(Duration::from_secs(10), started).await;
    let error = stopped
        .expect("the second boss started beside the first")
        .unwrap_err();
    assert!(error.to_string().contains("another boss"), "{error}");
    let enrolled = db::open().unwrap().workers().unwrap();
    assert!(
        !enrolled.iter().any(|url| url == "http://[::1]:17358"),
        "{enrolled:?}"
    );
}

/// Retention keeps a day at least and a hundred years at most, or forever, and says so when asked
/// for anything else.
#[tokio::test]
async fn retention_is_a_day_to_a_hundred_years_or_forever() {
    let boss = boss(BTreeMap::new());
    let put = |artifact_days, log_days| {
        let settings = Settings {
            artifact_days,
            log_days,
        };
        put_settings(State(boss.clone()), Json(settings))
    };
    for (artifact_days, log_days) in [(Some(1), Some(36500)), (None, None), (None, Some(7))] {
        let swept = put(artifact_days, log_days).await.unwrap();
        assert_eq!((swept.logs, swept.artifacts), (0, 0));
        let kept = boss.db().settings().unwrap();
        assert_eq!(
            (kept.artifact_days, kept.log_days),
            (artifact_days, log_days)
        );
    }
    for (artifact_days, log_days, days) in [(Some(0), None, 0), (Some(3), Some(36501), 36501)] {
        let refused = put(artifact_days, log_days).await.err().unwrap();
        let why = format!("keep things 1 to 36500 days, or forever, not {days} days");
        assert_eq!(refused, bad_request(why));
        let kept = boss.db().settings().unwrap();
        assert_eq!((kept.artifact_days, kept.log_days), (None, Some(7)));
    }
}

/// A session that expired goes with the hourly sweep, though nobody logged out: otherwise every
/// login of five years stays in the db.
#[test]
fn expired_sessions_go_without_anyone_logging_out() {
    let boss = boss(BTreeMap::new());
    let then = now();
    (boss.db().add_session("stale", 0, then - 1)).unwrap();
    (boss.db().add_session("good", 0, then + 60_000)).unwrap();
    boss.sweep(&Settings::default()).unwrap();
    // As of 1970 every session is unexpired: whichever is found is still in the db.
    assert_eq!(boss.db().session("stale", 0).unwrap(), None);
    assert!(boss.db().session("good", 0).unwrap().is_some());
}

/// A task whose artifacts' files will not go holds up no other task's: the sweep stopped at the
/// first such task, and every sweep after it stopped there too, so retention deleted nothing more
/// for good.
#[test]
fn retention_goes_on_past_files_that_will_not_go() {
    let boss = boss(BTreeMap::new());
    let run = boss
        .db()
        .insert_run("app", &pipeline(), None, &BTreeMap::new())
        .unwrap();
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    let tasks: Vec<Uuid> = run.tasks().map(|task| task.id).collect();
    for &task in &tasks {
        let db = boss.db();
        db.start_task(task, "http://worker:7358", 0).unwrap();
        db.add_artifact(task, &artifact).unwrap();
        db.set_task_state(task, TaskState::Pass, 1).unwrap();
        let dir = task_artifacts_dir(task).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("app.deb"), "deb").unwrap();
    }
    // A file where the first task's directory would be, which removing a directory never takes.
    let stuck = task_artifacts_dir(tasks[0]).unwrap();
    fs::remove_dir_all(&stuck).unwrap();
    fs::write(&stuck, "stuck").unwrap();
    let settings = Settings {
        artifact_days: Some(1),
        log_days: None,
    };
    let swept = boss.sweep(&settings).unwrap();
    assert_eq!((swept.logs, swept.artifacts), (0, tasks.len()));
    for &task in &tasks {
        assert_eq!(boss.db().artifacts(task).unwrap(), []);
        assert!(boss.db().deleted(task).unwrap().artifacts.is_some());
    }
    for &task in &tasks[1..] {
        assert!(!task_artifacts_dir(task).unwrap().exists());
    }
    assert_eq!(boss.sweep(&settings).unwrap().artifacts, 0);
    fs::remove_file(stuck).unwrap();
}

/// Saving a shorter retention is the way out of a full disk, so it deletes the artifacts' files
/// before it writes anything: their room is what the db needs to save the settings.
#[tokio::test]
async fn a_shorter_retention_deletes_artifacts_on_a_disk_too_full_to_save_it() {
    let boss = boss(BTreeMap::new());
    let run = boss
        .db()
        .insert_run("app", &pipeline(), None, &BTreeMap::new())
        .unwrap();
    let task = run.stages[0].tasks[0].id;
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    boss.db().add_artifact(task, &artifact).unwrap();
    boss.db().set_task_state(task, TaskState::Pass, 1).unwrap();
    let dir = task_artifacts_dir(task).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("app.deb"), "deb").unwrap();
    let settings = Settings {
        artifact_days: Some(1),
        log_days: Some(1),
    };
    db::tests::refuse_writes(&boss.db(), true);
    let refused = put_settings(State(boss.clone()), Json(settings.clone())).await;
    assert_eq!(refused.err().unwrap().0, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!dir.exists());
    // With the room that made, saving them works.
    db::tests::refuse_writes(&boss.db(), false);
    let swept = put_settings(State(boss.clone()), Json(settings.clone())).await;
    assert_eq!(
        (swept.unwrap().0.logs, boss.db().settings().unwrap()),
        (1, settings)
    );
    assert!(boss.db().deleted(task).unwrap().artifacts.is_some());
}

/// What the boss keeps of `worker`, which it shows a key the tests' stand-ins take.
pub(super) fn watched(worker: Worker) -> Watched {
    let client = WorkerClient::new(&worker.url, Some("key")).unwrap();
    Watched {
        worker,
        client,
        _watcher: None,
    }
}
