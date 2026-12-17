// Tests of boss/workers.rs: the boss's connection to each worker, through stand-in workers' /events
// streams. A child of the boss's tests (see the #[path] in test/boss.rs), so it reaches what the
// boss keeps private.

use super::user_tests::{Caller, add_user, served};
use super::*;
use serde_json::json;

/// A stand-in worker whose /events answers `status` with `body`, then hangs up.
async fn worker_answering(status: StatusCode, body: &'static str) -> String {
    let events = move || async move { (status, body) };
    let app = Router::new().route("/events", get(events));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

const SAYS_WHO: &str = "event: worker\ndata: {\"hostname\":\"rig\",\"arch\":\"x86_64\",\
                        \"version\":\"0.2.1\",\"labels\":[\"x86\",\"gpu\"],\"capacity\":2}\n\n";

fn info() -> WorkerInfo {
    WorkerInfo {
        hostname: "rig".into(),
        arch: Arch::X86_64,
        version: "0.2.1".into(),
        labels: vec!["x86".into(), "gpu".into()],
        capacity: 2,
    }
}

/// The boss knows `url`, and has not reached it yet.
fn known(boss: &Boss, url: &str) {
    let worker = Worker {
        url: url.into(),
        info: None,
        since: 0,
        problem: None,
        tasks: vec![],
        stats: None,
    };
    let watched = Watched {
        worker,
        watcher: None,
    };
    lock(&boss.workers).insert(url.into(), watched);
}

fn worker(boss: &Boss, url: &str) -> Worker {
    lock(&boss.workers)[url].worker.clone()
}

#[tokio::test]
async fn following_a_worker_says_why_it_ended() {
    let boss = boss(BTreeMap::new());
    let start = now();

    let url = worker_answering(StatusCode::OK, SAYS_WHO).await;
    known(&boss, &url);
    assert_eq!(follow_worker(&boss, &url).await, format!("{url} hung up"));
    let up = worker(&boss, &url);
    assert_eq!((up.info, up.problem), (Some(info()), None));
    assert!(up.since >= start);
    // What it said was a heartbeat.
    assert!(boss.db().last_heartbeat(&url).unwrap().unwrap() >= start);

    // A worker about to restart: its runs stop and go on later, and the boss hangs up.
    let stopping = "event: worker\ndata: {\"hostname\":\"rig\",\"arch\":\"x86_64\",\"version\":\
                    \"0.2.1\",\"labels\":[\"x86\"],\"capacity\":1}\n\nevent: stopping\ndata: \
                    stopping\n\n";
    let url = worker_answering(StatusCode::OK, stopping).await;
    known(&boss, &url);
    let (cancel, cancelled) = watch::channel(None);
    let running = WorkerTask {
        id: Uuid::new_v4(),
        pipeline: "app".into(),
        run: Uuid::new_v4(),
        stage: "Build".into(),
        task: "compile".into(),
    };
    let going = Going {
        run: Arc::new(Run {
            id: running.run,
            ..run(&[])
        }),
        cancel,
        interrupted: false,
        spanning: Default::default(),
    };
    lock(&boss.going).insert(running.run, going);
    lock(&boss.workers)
        .get_mut(&url)
        .unwrap()
        .worker
        .tasks
        .push(running.clone());
    assert_eq!(
        follow_worker(&boss, &url).await,
        format!("{url} is restarting")
    );
    assert_eq!(*cancelled.borrow(), Some(format!("{url} is restarting")));
    assert!(lock(&boss.going)[&running.run].interrupted);
    // Down already, before watch_worker hears follow_worker end: the run going on waits for it to
    // come back, rather than start its task there and fail on a closed port.
    let gone = worker(&boss, &url);
    let restarting = Some(format!("{url} is restarting"));
    assert_eq!((gone.info, gone.problem), (None, restarting));
    let picked = pick_worker(&lock(&boss.workers), Some(&url), &[], now(), &[]);
    assert!(matches!(picked, Ok(Pick::Busy(why)) if why == format!("{url} is connecting")));

    let url = worker_answering(StatusCode::OK, "event: worker\ndata: {\"hostname\":1}\n\n").await;
    known(&boss, &url);
    let odd = follow_worker(&boss, &url).await;
    let prefix = format!("{url} said something odd about itself: ");
    assert!(odd.starts_with(&prefix), "{odd}");
    assert_eq!(worker(&boss, &url).info, None);

    let url = worker_answering(StatusCode::INTERNAL_SERVER_ERROR, "disk full").await;
    known(&boss, &url);
    assert_eq!(
        follow_worker(&boss, &url).await,
        format!("{url}/events said 500 Internal Server Error: disk full")
    );

    // Nobody listening there.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let unreachable = follow_worker(&boss, &url).await;
    let prefix = format!("could not reach {url}/events: ");
    assert!(unreachable.starts_with(&prefix), "{unreachable}");
}

/// An enrolled worker is watched: up while its stream lasts, down when it ends, since its last
/// word. Forgetting it stops the watching. Each url is enrolled once, however it is written.
#[tokio::test]
async fn an_enrolled_worker_is_watched_until_forgotten() {
    let boss = boss(BTreeMap::new());
    let url = worker_answering(StatusCode::OK, SAYS_WHO).await;
    let mut events = boss.events.subscribe();
    let add = |url: &str| add_worker(State(boss.clone()), Json(WorkerUrl { url: url.into() }));
    assert_eq!(add(&url).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(add(&format!(" {url}/ ")).await, Ok(StatusCode::NO_CONTENT));
    assert_eq!(boss.db().workers().unwrap(), std::slice::from_ref(&url));
    assert_eq!(boss.worker_list().len(), 1);
    for bad in ["worker-host:7358", "ftp://worker-host", ""] {
        let refused = add(bad).await.unwrap_err();
        let why = format!("{bad:?} is not a worker url like http://worker-host:7358");
        assert_eq!(refused, bad_request(why));
    }

    // Each state it goes through, as the workers page sees it.
    let mut next_state = async || loop {
        if let Ok(Event::Worker(worker)) = events.recv().await {
            return worker;
        }
    };
    let first = timeout(Duration::from_secs(10), next_state())
        .await
        .unwrap();
    assert_eq!((first.info, first.problem), (None, None));
    let up = timeout(Duration::from_secs(10), next_state())
        .await
        .unwrap();
    assert_eq!(up.info, Some(info()));
    let down = timeout(Duration::from_secs(10), next_state())
        .await
        .unwrap();
    assert_eq!(down.info, None);
    assert_eq!(down.problem, Some(format!("{url} hung up")));
    assert_eq!(Some(down.since), boss.db().last_heartbeat(&url).unwrap());

    let forget =
        |url: &str| forget_worker(State(boss.clone()), Json(WorkerUrl { url: url.into() }));
    assert_eq!(forget(&format!("{url}/")).await, Ok(StatusCode::NO_CONTENT));
    assert!(boss.worker_list().is_empty());
    assert!(boss.db().workers().unwrap().is_empty());
    let gone = forget(&url).await.unwrap_err();
    assert_eq!(gone, not_found(format!("worker {url}")));
    // Watching stopped: nothing more about it, though it would answer again in a second.
    let quiet = timeout(Duration::from_secs(3), async {
        loop {
            match events.recv().await {
                Ok(Event::Worker(w)) => return w,
                Ok(_) => continue,
                Err(e) => panic!("{e}"),
            }
        }
    });
    assert!(quiet.await.is_err(), "a forgotten worker is still watched");
}

/// What a worker says of its machine shows on the workers page, and a sweeping worker gets no
/// task until it is done.
#[tokio::test]
async fn a_worker_s_memory_and_disk_reach_the_boss_and_a_sweeping_one_gets_no_task() {
    let boss = boss(BTreeMap::new());
    let stats = "event: stats\ndata: {\"memory_total\":8000,\"memory_available\":3000,\
                 \"disk_total\":100000,\"disk_available\":40000,\"sweeping\":true,\
                 \"swept\":{\"at\":5,\"freed\":700}}\n\n";
    let says = Box::leak(format!("{SAYS_WHO}{stats}").into_boxed_str());
    let url = worker_answering(StatusCode::OK, says).await;
    known(&boss, &url);
    follow_worker(&boss, &url).await;
    let expected = WorkerStats {
        memory_total: 8000,
        memory_available: 3000,
        disk_total: 100000,
        disk_available: 40000,
        sweeping: true,
        swept: Some(Sweep { at: 5, freed: 700 }),
    };
    assert_eq!(worker(&boss, &url).stats, Some(expected));
    let named = pick_worker(&lock(&boss.workers), Some(&url), &[], now(), &[]);
    assert!(matches!(named, Ok(Pick::Busy(why)) if why == format!("{url} is sweeping")));
    let labels = ["x86".to_string()];
    let any = pick_worker(&lock(&boss.workers), None, &labels, now(), &[]);
    assert!(matches!(any, Ok(Pick::Busy(_))));

    let odd = "event: stats\ndata: {\"memory_total\":\"lots\"}\n\n";
    let url = worker_answering(StatusCode::OK, odd).await;
    known(&boss, &url);
    let why = follow_worker(&boss, &url).await;
    let prefix = format!("{url} said something odd about its machine: ");
    assert!(why.starts_with(&prefix), "{why}");
}

/// A stand-in worker whose /sweep answers `status`, counting how often it was asked.
async fn sweeping_worker(status: StatusCode) -> (String, Arc<Mutex<u32>>) {
    let asked: Arc<Mutex<u32>> = Arc::default();
    let count = asked.clone();
    let sweep = move || async move {
        *lock(&count) += 1;
        (status, "this worker is sweeping already")
    };
    let app = Router::new().route("/sweep", post(sweep));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, asked)
}

/// Sweeping is for an admin: logged out on a locked-down boss is told to log in, someone of a lower
/// role is refused, and so is a running task, though logged out be admin.
#[tokio::test]
async fn sweeping_a_worker_is_for_an_admin_only() {
    let (boss, url) = served().await;
    let (worker, asked) = sweeping_worker(StatusCode::ACCEPTED).await;
    known(&boss, &worker);
    let anyone = Caller::anyone(&url);
    let body = json!({ "url": worker });

    lock(&boss.task_tokens).insert(auth::token_hash("task-token"));
    let task = anyone.with_token("task-token");
    let refused = task.post("/api/sweep-worker", body.clone()).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);

    // Logged out is admin on a boss nobody locked down.
    let swept = anyone.post("/api/sweep-worker", body.clone()).await;
    assert_eq!(swept.status, StatusCode::ACCEPTED, "{}", swept.body);
    let unknown = json!({ "url": "http://nowhere:7358" });
    let missing = anyone.post("/api/sweep-worker", unknown).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);

    assert_eq!(
        add_user(&anyone, "root", "admin").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        add_user(&anyone, "dev", "write").await.status,
        StatusCode::CREATED
    );
    let admin = anyone.log_in("root", "correct horse").await;
    let dev = anyone.log_in("dev", "correct horse").await;
    let locked = admin
        .post("/api/set-role", json!({"id": 0, "role": "read"}))
        .await;
    assert_eq!(locked.status, StatusCode::NO_CONTENT, "{}", locked.body);
    let logged_out = anyone.post("/api/sweep-worker", body.clone()).await;
    assert_eq!(
        logged_out.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        logged_out.body
    );
    let writer = dev.post("/api/sweep-worker", body.clone()).await;
    assert_eq!(writer.status, StatusCode::FORBIDDEN, "{}", writer.body);
    let swept = admin.post("/api/sweep-worker", body).await;
    assert_eq!(swept.status, StatusCode::ACCEPTED, "{}", swept.body);
    assert_eq!(*lock(&asked), 2);

    // A worker sweeping already says so.
    let (busy, _) = sweeping_worker(StatusCode::CONFLICT).await;
    known(&boss, &busy);
    let again = admin
        .post("/api/sweep-worker", json!({ "url": busy }))
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    assert!(
        again.body.contains("this worker is sweeping already"),
        "{}",
        again.body
    );
}
