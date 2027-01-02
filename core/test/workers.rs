// Tests of boss/workers.rs: the boss's connection to each worker, through stand-in workers' /events
// streams. A child of the boss's tests (see the #[path] in test/boss.rs), so it reaches what the
// boss keeps private.

use super::user_tests::{Caller, add_user, served};
use super::*;
use crate::boss::tests::watched;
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
        updating: false,
        disabled: false,
    };
    let watched = watched(worker);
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
    assert_eq!(follow(&boss, &url).await, format!("{url} hung up"));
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
        played: mpsc::unbounded_channel().0,
    };
    lock(&boss.going).insert(running.run, going);
    lock(&boss.workers)
        .get_mut(&url)
        .unwrap()
        .worker
        .tasks
        .push(running.clone());
    assert_eq!(follow(&boss, &url).await, format!("{url} is restarting"));
    assert_eq!(*cancelled.borrow(), Some(format!("{url} is restarting")));
    assert!(lock(&boss.going)[&running.run].interrupted);
    // Down already, before watch_worker hears follow_worker end: the run going on waits for it to
    // come back, rather than start its task there and fail on a closed port.
    let gone = worker(&boss, &url);
    let restarting = Some(format!("{url} is restarting"));
    assert_eq!((gone.info, gone.problem), (None, restarting));
    let picked = pick_worker(
        &lock(&boss.workers),
        Some(&url),
        &[],
        now(),
        &BTreeSet::new(),
    );
    assert!(matches!(picked, Ok(None)));

    let url = worker_answering(StatusCode::OK, "event: worker\ndata: {\"hostname\":1}\n\n").await;
    known(&boss, &url);
    let odd = follow(&boss, &url).await;
    let prefix = format!("{url} said something odd about itself: ");
    assert!(odd.starts_with(&prefix), "{odd}");
    assert_eq!(worker(&boss, &url).info, None);

    let url = worker_answering(StatusCode::INTERNAL_SERVER_ERROR, "disk full").await;
    known(&boss, &url);
    assert_eq!(
        follow(&boss, &url).await,
        format!("{url}/events said 500 Internal Server Error: disk full")
    );

    // Nobody listening there.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    known(&boss, &url);
    let unreachable = follow(&boss, &url).await;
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
    let add = |url: &str| {
        let key = "key".into();
        add_worker(
            State(boss.clone()),
            Json(NewWorker {
                url: url.into(),
                key,
            }),
        )
    };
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

/// A stand-in worker whose /events answers only a boss that shows it `key`, the way a worker does.
async fn worker_with_key(key: &'static str) -> String {
    let events = move |headers: axum::http::HeaderMap| async move {
        let shown = headers.get("authorization").and_then(|v| v.to_str().ok());
        match shown == Some(&format!("Bearer {key}")) {
            true => (StatusCode::OK, SAYS_WHO),
            false => (StatusCode::UNAUTHORIZED, "this worker needs its key"),
        }
    };
    let app = Router::new().route("/events", get(events));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A worker the boss has no key for, such as one a db from before keys holds,
/// refuses it, and its row says what to do: give its key with New Worker. A wrong key says the
/// same. Given the right one, it is up at once, and the key shows nowhere.
#[tokio::test]
async fn a_worker_that_refuses_the_boss_says_what_to_do_until_given_its_key() {
    let boss = boss(BTreeMap::new());
    let url = worker_with_key("right").await;
    let mut events = boss.events.subscribe();
    let mut until = async |what: &str, ok: &dyn Fn(&Worker) -> bool| {
        let next = async {
            loop {
                if let Ok(Event::Worker(worker)) = events.recv().await
                    && ok(&worker)
                {
                    return *worker;
                }
            }
        };
        timeout(Duration::from_secs(10), next).await.expect(what)
    };
    let refuses = format!(
        "{url} refuses this boss: it needs the worker's key, the one in \
         /var/tmp/bettertest/worker-key on its machine. Give it with New Worker and this url"
    );
    let refused = |w: &Worker| w.info.is_none() && w.problem.as_ref() == Some(&refuses);
    boss.enroll(&url, None).unwrap();
    until("refused without a key", &refused).await;

    let add = |key: &str| {
        let new = NewWorker {
            url: url.clone(),
            key: key.into(),
        };
        add_worker(State(boss.clone()), Json(new))
    };
    for bad in ["", "  ", "two words", "k\u{e9}y"] {
        let why = "the key is the letters and digits in /var/tmp/bettertest/worker-key on the \
                   worker's machine";
        assert_eq!(add(bad).await, Err(bad_request(why)), "{bad:?}");
    }
    assert_eq!(boss.db().worker_key(&url).unwrap(), None);
    assert_eq!(add("wrong").await, Ok(StatusCode::NO_CONTENT));
    until("refused with the wrong key", &refused).await;
    assert_eq!(add(" right ").await, Ok(StatusCode::NO_CONTENT));
    let up = until("up with its key", &|w| w.info.is_some()).await;
    assert_eq!((up.info, up.problem), (Some(info()), None));
    assert_eq!(boss.db().workers().unwrap(), std::slice::from_ref(&url));
    assert_eq!(
        boss.db().worker_key(&url).unwrap().as_deref(),
        Some("right")
    );
    // What the workers page and the API get of it.
    let listed = serde_json::to_string(&boss.worker_list()).unwrap();
    assert!(!listed.contains("right"), "{listed}");
}

/// What a worker says of its machine shows on the workers page, and a sweeping worker gets no
/// task until it is done.
#[tokio::test]
async fn a_worker_s_memory_and_disk_reach_the_boss_and_a_sweeping_one_gets_no_task() {
    let boss = boss(BTreeMap::new());
    let stats = "event: stats\ndata: {\"memory_total\":8000,\"memory_available\":3000,\
                 \"disk_total\":100000,\"disk_available\":40000,\"sweep\":\"sweeping\",\
                 \"swept\":{\"at\":5,\"freed\":700}}\n\n";
    let says = Box::leak(format!("{SAYS_WHO}{stats}").into_boxed_str());
    let url = worker_answering(StatusCode::OK, says).await;
    known(&boss, &url);
    follow(&boss, &url).await;
    let expected = WorkerStats {
        memory_total: 8000,
        memory_available: 3000,
        disk_total: 100000,
        disk_available: 40000,
        sweep: SweepState::Sweeping,
        swept: Some(Sweep { at: 5, freed: 700 }),
    };
    assert_eq!(worker(&boss, &url).stats, Some(expected));
    let named = pick_worker(
        &lock(&boss.workers),
        Some(&url),
        &[],
        now(),
        &BTreeSet::new(),
    );
    assert!(matches!(named, Ok(None)));
    let labels = ["x86".to_string()];
    let any = pick_worker(&lock(&boss.workers), None, &labels, now(), &BTreeSet::new());
    assert!(matches!(any, Ok(None)));
    // Waiting to sweep, it takes the tasks of the runs that hold it, and no other run's.
    if let Some(Watched { worker, .. }) = lock(&boss.workers).get_mut(&url) {
        worker.stats.as_mut().unwrap().sweep = SweepState::Waiting;
    }
    let holding = BTreeSet::from([url.clone()]);
    let picked = |held| pick_worker(&lock(&boss.workers), None, &labels, now(), held);
    assert!(matches!(picked(&holding), Ok(Some(w)) if w == url));
    assert!(matches!(picked(&BTreeSet::new()), Ok(None)));

    let odd = "event: stats\ndata: {\"memory_total\":\"lots\"}\n\n";
    let url = worker_answering(StatusCode::OK, odd).await;
    known(&boss, &url);
    let why = follow(&boss, &url).await;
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

/// A stand-in worker that counts the holds on it, and answers every start-task with a pass,
/// noting how many holds there were when it came.
async fn holding_worker() -> (String, Arc<Mutex<u32>>, Arc<Mutex<Vec<u32>>>) {
    let holds: Arc<Mutex<u32>> = Arc::default();
    let seen: Arc<Mutex<Vec<u32>>> = Arc::default();
    /// One hold, until the boss hangs up.
    struct Held(Arc<Mutex<u32>>);
    impl tokio_stream::Stream for Held {
        type Item = Result<axum::response::sse::Event, Infallible>;
        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Pending
        }
    }
    impl Drop for Held {
        fn drop(&mut self) {
            *lock(&self.0) -= 1;
        }
    }
    let count = holds.clone();
    let hold = move || async move {
        *lock(&count) += 1;
        axum::response::sse::Sse::new(Held(count))
    };
    let (count, noted) = (holds.clone(), seen.clone());
    let start_task = move || async move {
        lock(&noted).push(*lock(&count));
        (
            [(header::CONTENT_TYPE, "text/event-stream")],
            "event: exit\ndata: 0\n\n",
        )
    };
    let app = Router::new()
        .route("/hold", get(hold))
        .route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, holds, seen)
}

/// Waits until the stand-in counts `n` holds.
async fn until_holds(holds: &Mutex<u32>, n: u32) {
    let counted = async {
        while *lock(holds) != n {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(5), counted)
        .await
        .expect("the holds in time");
}

/// A run holds every worker it used until it is over, so a sweep cannot remove what an earlier task
/// left there, an image it built, before a later one uses it. It holds them from its start too
/// where its tasks ran before, as for a run resumed or carried over.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_holds_the_workers_it_used_until_it_is_over() {
    let (url, holds, seen) = holding_worker().await;
    let boss = boss(BTreeMap::new());
    connected(&boss, &url);
    let pipeline = Pipeline {
        tasks: vec![task("prepare"), task_after("build", &["prepare"])],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = (boss.db()).insert_run("app", &pipeline, None).unwrap();
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run.clone()),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
        rebased: Default::default(),
    };
    assert!(run_all(&r, &pipeline).await);
    until_holds(&holds, 1).await;
    // One hold, from the first task on, however many use the worker.
    assert_eq!(lock(&seen).last(), Some(&1));
    drop(r);
    until_holds(&holds, 0).await;

    // Going on with the run, the boss holds the worker its tasks ran on before any task starts.
    assert_eq!(boss.db().run_workers(run.id).unwrap(), [url.as_str()]);
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
        rebased: Default::default(),
    };
    r.hold_where_it_ran();
    until_holds(&holds, 1).await;
    drop(r);
    until_holds(&holds, 0).await;
}

/// The boss knows `url`, connected, as an x86_64 worker.
fn connected(boss: &Boss, url: &str) {
    known(boss, url);
    lock(&boss.workers).get_mut(url).unwrap().worker.info = Some(info());
}

/// What a stand-in worker's /update was sent: its sha256 header and its body.
type Sent = Arc<Mutex<Vec<(Option<String>, Vec<u8>)>>>;

/// A stand-in worker whose /update notes what it was sent, waits for `go` (if any), then answers
/// `status`.
async fn updated_worker(status: StatusCode, go: Option<Arc<Notify>>) -> (String, Sent) {
    let sent: Sent = Arc::default();
    let noted = sent.clone();
    let update = move |headers: HeaderMap, body: axum::body::Bytes| async move {
        let sha256 = headers
            .get(client::SHA256_HEADER)
            .map(|v| v.to_str().unwrap().to_string());
        lock(&noted).push((sha256, body.to_vec()));
        if let Some(go) = go {
            go.notified().await;
        }
        (status, "this worker is updating already")
    };
    let app = Router::new().route("/update", post(update));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, sent)
}

/// A worker updates to `bettertest-<its arch>` of the boss's download directory, or, of the boss's
/// own architecture, to the boss's own binary. No other.
#[test]
fn a_worker_updates_to_the_binary_for_its_architecture() {
    let dl = workdir::dir(&format!("dl-{}", Uuid::new_v4())).unwrap();
    let (native, other) = match crate::vm::NATIVE {
        Arch::X86_64 => (Arch::X86_64, Arch::Aarch64),
        Arch::Aarch64 => (Arch::Aarch64, Arch::X86_64),
    };
    let own = std::env::current_exe().unwrap();
    assert_eq!(update_binary(&dl, native), Ok(own));
    let missing = update_binary(&dl, other).unwrap_err();
    let name = format!("bettertest-{}", other.as_str());
    assert_eq!(
        missing,
        format!(
            "no {name} binary available on this boss: put one in {}",
            dl.display()
        )
    );
    for arch in [native, other] {
        let file = dl.join(format!("bettertest-{}", arch.as_str()));
        fs::write(&file, "binary").unwrap();
        assert_eq!(update_binary(&dl, arch), Ok(file));
    }
    fs::remove_dir_all(dl).unwrap();
}

/// Updating is for an admin, as sweeping is: logged out on a locked-down boss is told to log in,
/// someone of a lower role is refused, and so is a running task, though logged out be admin.
#[tokio::test]
async fn updating_a_worker_is_for_an_admin_only() {
    let (boss, url) = served().await;
    fs::create_dir_all(&boss.dl).unwrap();
    fs::write(boss.dl.join("bettertest-x86_64"), "new binary").unwrap();
    let (worker, sent) = updated_worker(StatusCode::OK, None).await;
    connected(&boss, &worker);
    let anyone = Caller::anyone(&url);
    let body = json!({ "url": worker });

    lock(&boss.task_tokens).insert(auth::token_hash("task-token"));
    let task = anyone.with_token("task-token");
    let refused = task.post("/api/update-worker", body.clone()).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);

    // Logged out is admin on a boss nobody locked down.
    let updated = anyone.post("/api/update-worker", body.clone()).await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.body);
    let unknown = json!({ "url": "http://nowhere:7358" });
    let missing = anyone.post("/api/update-worker", unknown).await;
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
    let logged_out = anyone.post("/api/update-worker", body.clone()).await;
    assert_eq!(
        logged_out.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        logged_out.body
    );
    let writer = dev.post("/api/update-worker", body.clone()).await;
    assert_eq!(writer.status, StatusCode::FORBIDDEN, "{}", writer.body);
    let updated = admin.post("/api/update-worker", body).await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.body);

    // Each time the binary, and its sha256 to check it by.
    let sha256 = auth::hex(&openssl::sha::sha256(b"new binary"));
    let expected = (Some(sha256), b"new binary".to_vec());
    assert_eq!(*lock(&sent), vec![expected.clone(), expected]);
    fs::remove_dir_all(&boss.dl).unwrap();
}

/// While a worker updates, the workers page says so and it gets no task; once the update is
/// answered, it may get tasks again. A worker not connected, one updating already, and one of an
/// architecture the boss has no binary for are refused, and a failed update says why.
#[tokio::test(flavor = "multi_thread")]
async fn an_updating_worker_gets_no_task() {
    let (boss, url) = served().await;
    fs::create_dir_all(&boss.dl).unwrap();
    fs::write(boss.dl.join("bettertest-x86_64"), "new binary").unwrap();
    let go = Arc::new(Notify::new());
    let (rig, sent) = updated_worker(StatusCode::OK, Some(go.clone())).await;
    connected(&boss, &rig);
    let anyone = Caller::anyone(&url);
    let body = json!({ "url": rig });
    let mut events = boss.events.subscribe();

    let updating = spawn({
        let anyone = anyone.clone();
        let body = body.clone();
        async move { anyone.post("/api/update-worker", body).await }
    });
    let said = timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(Event::Worker(w)) = events.recv().await
                && w.url == rig
            {
                return w;
            }
        }
    });
    assert!(said.await.unwrap().updating);
    while lock(&sent).is_empty() {
        sleep(Duration::from_millis(10)).await;
    }
    let pick = |up_on: Option<&str>| {
        let labels = ["x86".to_string()];
        let labels: &[String] = if up_on.is_some() { &[] } else { &labels };
        pick_worker(&lock(&boss.workers), up_on, labels, now(), &BTreeSet::new())
    };
    assert!(matches!(pick(Some(&rig)), Ok(None)));
    assert!(matches!(pick(None), Ok(None)));
    let again = anyone.post("/api/update-worker", body.clone()).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    assert!(again.body.contains("is updating already"), "{}", again.body);

    go.notify_one();
    let updated = updating.await.unwrap();
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.body);
    assert!(!worker(&boss, &rig).updating);
    assert!(matches!(pick(None), Ok(Some(w)) if w == rig));

    // A worker that refuses says why, and is not left updating.
    let (failing, _) = updated_worker(StatusCode::CONFLICT, None).await;
    connected(&boss, &failing);
    let refused = anyone
        .post("/api/update-worker", json!({ "url": failing }))
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert!(
        refused.body.contains("this worker is updating already"),
        "{}",
        refused.body
    );
    assert!(!worker(&boss, &failing).updating);

    // Down, a worker cannot take an update.
    known(&boss, "http://down:7358");
    let down = anyone
        .post("/api/update-worker", json!({ "url": "http://down:7358" }))
        .await;
    assert_eq!(down.status, StatusCode::CONFLICT, "{}", down.body);
    assert!(down.body.contains("is not connected"), "{}", down.body);

    // Nor one of an architecture the boss has no binary for.
    let (arm, arm_sent) = updated_worker(StatusCode::OK, None).await;
    connected(&boss, &arm);
    let other = match crate::vm::NATIVE {
        Arch::X86_64 => Arch::Aarch64,
        Arch::Aarch64 => Arch::X86_64,
    };
    fs::remove_file(boss.dl.join("bettertest-x86_64")).unwrap();
    lock(&boss.workers)
        .get_mut(&arm)
        .unwrap()
        .worker
        .info
        .as_mut()
        .unwrap()
        .arch = other;
    let none = anyone
        .post("/api/update-worker", json!({ "url": arm }))
        .await;
    assert_eq!(none.status, StatusCode::CONFLICT, "{}", none.body);
    let name = format!(
        "no bettertest-{} binary available on this boss",
        other.as_str()
    );
    assert!(none.body.contains(&name), "{}", none.body);
    assert!(lock(&arm_sent).is_empty());
    assert!(!worker(&boss, &arm).updating);
    fs::remove_dir_all(&boss.dl).unwrap();
}

/// A caller who hangs up on an update leaves the worker updating only until the worker answers:
/// then it may get tasks again, as if the caller had waited.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_whose_caller_hung_up_still_ends() {
    let boss = boss(BTreeMap::new());
    fs::create_dir_all(&boss.dl).unwrap();
    fs::write(boss.dl.join("bettertest-x86_64"), "new binary").unwrap();
    let go = Arc::new(Notify::new());
    let (rig, sent) = updated_worker(StatusCode::OK, Some(go.clone())).await;
    connected(&boss, &rig);
    let url = WorkerUrl { url: rig.clone() };
    let updating = spawn(update_worker(State(boss.clone()), Json(url)));
    while lock(&sent).is_empty() {
        sleep(Duration::from_millis(10)).await;
    }
    assert!(worker(&boss, &rig).updating);
    updating.abort();
    let _ = updating.await;
    go.notify_one();
    timeout(Duration::from_secs(10), async {
        while worker(&boss, &rig).updating {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    fs::remove_dir_all(&boss.dl).unwrap();
}

/// A task waiting for a worker that waits to sweep takes it once its run holds it, as when a
/// another task of it started there meanwhile: the sweep waits for that run, which waits for
/// the task.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_takes_a_worker_its_run_held_while_it_waited() {
    let boss = boss(BTreeMap::new());
    let url = "http://rig:7358";
    connected(&boss, url);
    let stats = WorkerStats {
        sweep: SweepState::Waiting,
        ..WorkerStats::default()
    };
    lock(&boss.workers).get_mut(url).unwrap().worker.stats = Some(stats);
    let pipeline = Pipeline {
        tasks: vec![task("t")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = (boss.db()).insert_run("app", &pipeline, None).unwrap();
    let id = run.tasks[0].id;
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
        rebased: Default::default(),
    };
    let labels = ["x86".to_string()];
    let held_meanwhile = async {
        while lock(&boss.waiting).is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
        r.hold(&boss.worker_client(url).unwrap());
        boss.freed.notify_waiters();
    };
    let both = async { tokio::join!(r.claim(id, None, &labels), held_meanwhile) };
    let (claimed, ()) = timeout(Duration::from_secs(5), both).await.unwrap();
    assert_eq!(claimed.map(|worker| worker.url), Ok(url.to_string()));
}

/// A worker is forgotten however its url is written, as it is added: with spaces around it, or a
/// slash after it.
#[tokio::test]
async fn a_worker_is_forgotten_however_its_url_is_written() {
    let boss = boss(BTreeMap::new());
    let url = "http://rig:7358";
    let written = || {
        Json(WorkerUrl {
            url: format!(" {url}/ "),
        })
    };
    let new = Json(NewWorker {
        url: format!(" {url}/ "),
        key: "key".into(),
    });
    let added = add_worker(State(boss.clone()), new).await;
    assert_eq!(added, Ok(StatusCode::NO_CONTENT));
    assert_eq!(boss.db().workers().unwrap(), [url]);
    let forgot = forget_worker(State(boss.clone()), written()).await;
    assert_eq!(forgot, Ok(StatusCode::NO_CONTENT));
    assert!(boss.worker_list().is_empty());
}

/// Follows worker `url`, which the boss knows, as watch_worker does.
async fn follow(boss: &Boss, url: &str) -> String {
    follow_worker(boss, &boss.worker_client(url).unwrap()).await
}

/// What a stand-in worker's task publishes.
const PUBLISHED: &str = "6dfde700-0000-4000-8000-000000000000/a.txt";

/// A stand-in worker that runs a task in container c1, publishing artifact a.txt, and sweeps and
/// updates when asked. A call whose path starts with one of `slow` takes longer than QUIET before
/// it answers, as a big image or artifact, a long stop or an update waiting for tasks
/// does, while keep-alives go on on /events: a worker of any version says nothing on such a call
/// until it is done. `frozen`, the first such call is never answered, nor anything after it, and
/// /events says nothing more, as a worker stopped with SIGSTOP right then.
async fn worker_slow_at(slow: &'static [&'static str], frozen: bool) -> String {
    let froze = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let events = {
        let froze = froze.clone();
        move || async move {
            let who = r#"{"hostname":"rig","arch":"x86_64","version":"0.2.0","labels":["x86"],"capacity":1}"#;
            let (said, hears) = tokio::sync::mpsc::channel(1);
            let who = axum::response::sse::Event::default()
                .event("worker")
                .data(who);
            let _ = said.send(who).await;
            spawn(async move {
                while !said.is_closed() {
                    sleep(client::KEEP_ALIVE).await;
                    // Frozen, it says nothing, though the connection stays open.
                    if !froze.load(Ordering::SeqCst) {
                        let _ = said
                            .send(axum::response::sse::Event::default().comment(""))
                            .await;
                    }
                }
            });
            let hears = tokio_stream::wrappers::ReceiverStream::new(hears);
            axum::response::sse::Sse::new(hears.map(Ok::<_, Infallible>))
        }
    };
    let stall = move |request: axum::extract::Request, next: axum::middleware::Next| {
        let froze = froze.clone();
        async move {
            // Frozen, it answers nothing at all, a new /events stream included.
            if froze.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            if slow
                .iter()
                .any(|path| request.uri().path().starts_with(path))
            {
                if frozen {
                    froze.store(true, Ordering::SeqCst);
                    std::future::pending::<()>().await;
                }
                sleep(client::QUIET + client::KEEP_ALIVE).await;
            }
            next.run(request).await
        }
    };
    let start_task = || async {
        let sse = [(header::CONTENT_TYPE, "text/event-stream")];
        (
            sse,
            format!("event: artifact\ndata: {PUBLISHED}\n\nevent: exit\ndata: 0\n\n"),
        )
    };
    let app = Router::new()
        .route("/events", get(events))
        .route(
            "/start-container",
            post(|| async { Json(json!({ "id": "c1" })) }),
        )
        .route("/start-task", post(start_task))
        .route("/output/{id}/{name}", get(|| async { "hello" }))
        .route("/container/{id}", axum::routing::delete(|| async {}))
        .route("/sweep", post(|| async { StatusCode::ACCEPTED }))
        .route("/update", post(|| async {}))
        .layer(axum::middleware::from_fn(stall));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// A boss that follows the worker at `url`, as it would any enrolled one, once it is connected.
async fn following(url: &str) -> Shared {
    let boss = boss(BTreeMap::new());
    boss.enroll(url, Some("key")).unwrap();
    while worker(&boss, url).info.is_none() {
        sleep(Duration::from_millis(10)).await;
    }
    boss
}

/// Runs a task on the worker `boss` follows, in a container of `image` if any, and says whether it
/// passed, what its log says, and how long it took. Never more than three times QUIET: a run that
/// waits on a frozen worker forever fails the test instead.
async fn set_up_on(boss: &Shared, image: Option<&str>) -> (bool, Vec<String>, Duration) {
    let pipeline = Pipeline {
        tasks: vec![Task {
            image: image.map(|image| Image::Name(image.into())),
            ..task("t")
        }],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = (boss.db()).insert_run("app", &pipeline, None).unwrap();
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run.clone()),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
        rebased: Default::default(),
    };
    let started = std::time::Instant::now();
    let ran = run_all(&r, &pipeline);
    let passed = timeout(client::QUIET * 3, ran)
        .await
        .expect("the task ended");
    let log = boss.db().log(run.tasks[0].id).unwrap();
    (
        passed,
        log.into_iter().map(|l| l.line).collect(),
        started.elapsed(),
    )
}

/// What a task's log, or a call, says of worker `url` gone quiet.
fn lost(url: &str) -> String {
    let quiet = client::QUIET.as_secs();
    format!("lost {url}: it has said nothing for {quiet}s, not even a keep-alive")
}

/// A worker that freezes while it starts a task's container is lost once it has said nothing for
/// QUIET, and the task fails saying so, as a running task's would.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_frozen_while_it_starts_a_sandbox_is_lost() {
    let url = worker_slow_at(&["/start-container"], true).await;
    let (passed, log, _) = set_up_on(&following(&url).await, Some("debian:trixie")).await;
    assert!(!passed);
    assert_eq!(
        log,
        ["starting container debian:trixie".to_string(), lost(&url)]
    );
}

/// So is one that freezes while it starts a task, before it answers start-task.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_frozen_while_it_starts_a_task_is_lost() {
    let url = worker_slow_at(&["/start-task"], true).await;
    let (passed, log, _) = set_up_on(&following(&url).await, None).await;
    assert!(!passed);
    assert_eq!(log, [lost(&url)]);
}

/// So is one that freezes while it hands over an artifact the task published.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_frozen_while_it_hands_over_an_artifact_is_lost() {
    let url = worker_slow_at(&["/output"], true).await;
    let (passed, log, _) = set_up_on(&following(&url).await, None).await;
    assert!(!passed);
    assert_eq!(log, [lost(&url)]);
}

/// A worker that freezes while it stops a task's sandbox is lost too. The task passed, but a
/// sandbox that does not stop fails it, as one the worker refuses to stop always has.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_frozen_while_it_stops_a_sandbox_is_lost() {
    let url = worker_slow_at(&["/container"], true).await;
    let (passed, log, _) = set_up_on(&following(&url).await, Some("debian:trixie")).await;
    assert!(!passed);
    let said = [
        "starting container debian:trixie".to_string(),
        "started container c1".to_string(),
        "kept artifact a.txt (5 bytes)".to_string(),
        "exit code 0".to_string(),
        lost(&url),
    ];
    assert_eq!(log, said);
}

/// A sandbox on a worker that was lost while it ran the task is let go too: asked to stop it once
/// the worker has gone quiet, the boss gives up when its next try to reach the worker finds it
/// quiet still.
#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_on_a_lost_worker_is_let_go() {
    let url = worker_slow_at(&["/start-task"], true).await;
    let (passed, log, _) = set_up_on(&following(&url).await, Some("debian:trixie")).await;
    assert!(!passed);
    let said = [
        "starting container debian:trixie".to_string(),
        "started container c1".to_string(),
        lost(&url),
        lost(&url),
    ];
    assert_eq!(log, said);
}

/// A frozen worker answers no sweep or update: each gives up once it is lost, rather than keep the
/// workers page waiting, or an update holding its binary, for good.
#[tokio::test(flavor = "multi_thread")]
async fn a_frozen_worker_is_asked_nothing_for_good() {
    let url = worker_slow_at(&["/sweep", "/update"], true).await;
    let boss = following(&url).await;
    fs::create_dir_all(&boss.dl).unwrap();
    fs::write(boss.dl.join("bettertest-x86_64"), "new binary").unwrap();
    let asked = || Json(WorkerUrl { url: url.clone() });
    let (swept, updated) = timeout(client::QUIET * 3, async {
        tokio::join!(
            sweep_worker(State(boss.clone()), asked()),
            update_worker(State(boss.clone()), asked()),
        )
    })
    .await
    .expect("both calls ended");
    assert_eq!(swept, Err(internal(lost(&url))));
    assert_eq!(updated, Err(internal(lost(&url))));
    fs::remove_dir_all(&boss.dl).unwrap();
}

/// A worker given a new key while a call to it is under way is still judged by what it says: the
/// call goes on while it lives, and gives up once it freezes.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_under_way_hears_of_its_worker_after_a_new_key() {
    let slow = ["/start-container"].as_slice();
    let (alive, frozen) = (
        worker_slow_at(slow, false).await,
        worker_slow_at(slow, true).await,
    );
    let set_up_rekeyed = |url: String| async move {
        let boss = following(&url).await;
        let rekey = {
            let (boss, url) = (boss.clone(), url.clone());
            spawn(async move {
                sleep(client::KEEP_ALIVE).await;
                boss.enroll(&url, Some("new key")).unwrap();
            })
        };
        let set_up = set_up_on(&boss, Some("debian:trixie")).await;
        rekey.await.unwrap();
        set_up
    };
    let ((passed, log, took), (frozen_passed, frozen_log, _)) =
        tokio::join!(set_up_rekeyed(alive), set_up_rekeyed(frozen.clone()));
    assert!(passed, "{log:?}");
    assert!(took > client::QUIET, "{took:?}");
    assert!(!frozen_passed);
    assert_eq!(
        frozen_log,
        [
            "starting container debian:trixie".to_string(),
            lost(&frozen)
        ]
    );
}

/// Calls that take longer than QUIET (setup, an artifact, a stop, a sweep, an update) are not cut
/// off while their worker is alive, though they say nothing all that time, as an older worker's do.
#[tokio::test(flavor = "multi_thread")]
async fn slow_calls_on_a_living_worker_are_never_cut_off() {
    let task = |slow: &'static [&'static str]| async move {
        let url = worker_slow_at(slow, false).await;
        set_up_on(&following(&url).await, Some("debian:trixie")).await
    };
    let admin = async {
        let url = worker_slow_at(&["/sweep", "/update"], false).await;
        let boss = following(&url).await;
        fs::create_dir_all(&boss.dl).unwrap();
        fs::write(boss.dl.join("bettertest-x86_64"), "new binary").unwrap();
        let asked = || Json(WorkerUrl { url: url.clone() });
        let started = std::time::Instant::now();
        let asked = tokio::join!(
            sweep_worker(State(boss.clone()), asked()),
            update_worker(State(boss.clone()), asked()),
        );
        fs::remove_dir_all(&boss.dl).unwrap();
        (asked, started.elapsed())
    };
    let (setup, output, stop, ((swept, updated), took)) = tokio::join!(
        task(&["/start-container", "/start-task"]),
        task(&["/output"]),
        task(&["/container"]),
        admin,
    );
    let said = [
        "starting container debian:trixie",
        "started container c1",
        "kept artifact a.txt (5 bytes)",
        "exit code 0",
    ];
    for (passed, log, took) in [setup, output, stop] {
        assert!(passed, "{log:?}");
        assert_eq!(log, said);
        assert!(took > client::QUIET, "{took:?}");
    }
    assert_eq!(swept, Ok(StatusCode::ACCEPTED));
    assert_eq!(updated, Ok(StatusCode::OK));
    assert!(took > client::QUIET, "{took:?}");
}

/// Disabling a worker persists to SQLite, broadcasts the change over SSE, keeps the worker in the
/// pool, skips it when assigning tasks (picking another enabled worker or waiting when none are
/// enabled), and immediately dispatches waiting tasks when re-enabled.
#[tokio::test(flavor = "multi_thread")]
async fn a_disabled_worker_gets_no_task_until_re_enabled() {
    let (boss, url) = served().await;
    let worker_a = "http://worker-a:7358";
    let worker_b = "http://worker-b:7358";
    boss.db().add_worker(worker_a).unwrap();
    boss.db().add_worker(worker_b).unwrap();
    connected(&boss, worker_a);
    connected(&boss, worker_b);

    let anyone = Caller::anyone(&url);
    let mut events = boss.events.subscribe();

    // Unknown worker returns 404.
    let missing = anyone
        .post(
            "/api/set-worker-disabled",
            json!({ "url": "http://unknown:7358", "disabled": true }),
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);

    // Disable worker_a via API.
    let res = anyone
        .post(
            "/api/set-worker-disabled",
            json!({ "url": worker_a, "disabled": true }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.body);
    assert!(worker(&boss, worker_a).disabled);
    assert!(boss.db().worker_disabled(worker_a).unwrap());

    let ev = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Event::Worker(w)) = events.recv().await
                && w.url == worker_a
            {
                return w;
            }
        }
    })
    .await
    .unwrap();
    assert!(ev.disabled);

    // Scheduler skips disabled worker_a and picks enabled worker_b.
    let pick = |up_on: Option<&str>| {
        let labels = ["x86".to_string()];
        let labels: &[String] = if up_on.is_some() { &[] } else { &labels };
        pick_worker(&lock(&boss.workers), up_on, labels, now(), &BTreeSet::new())
    };
    for _ in 0..10 {
        assert_eq!(pick(None).unwrap().as_deref(), Some(worker_b));
    }
    assert_eq!(pick(Some(worker_a)).unwrap(), None);

    // Disable worker_b too: now no enabled worker is available, so pick returns Ok(None) (wait).
    let res = anyone
        .post(
            "/api/set-worker-disabled",
            json!({ "url": worker_b, "disabled": true }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.body);
    assert_eq!(pick(None).unwrap(), None);

    // A pending task waits while both workers are disabled, then is immediately dispatched when
    // worker_a is re-enabled.
    let pipeline = Pipeline {
        tasks: vec![task("build")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = Arc::new(boss.db().insert_run("app", &pipeline, None).unwrap());
    let task_id = run.tasks[0].id;
    let (_, cancelled) = watch::channel(None);
    let running = Arc::new(Running {
        boss: boss.clone(),
        run: run.clone(),
        source: "".into(),
        cancelled,
        spanning: Spanning::default(),
        holds: Holds::default(),
        rebased: Default::default(),
    });
    let claiming = spawn({
        let running = running.clone();
        async move { running.claim(task_id, None, &["x86".into()]).await }
    });
    // Wait until the task is queued in boss.waiting.
    timeout(Duration::from_secs(5), async {
        while lock(&boss.waiting).is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!claiming.is_finished());

    // Re-enable worker_a: claiming completes immediately and assigns worker_a.
    let res = anyone
        .post(
            "/api/set-worker-disabled",
            json!({ "url": worker_a, "disabled": false }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.body);
    assert!(!worker(&boss, worker_a).disabled);
    assert!(!boss.db().worker_disabled(worker_a).unwrap());

    let claimed = timeout(Duration::from_secs(5), claiming)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(claimed.url, worker_a);

    // Simulating boss restart: enrolling worker_b from DB restores disabled = true.
    lock(&boss.workers).remove(worker_b);
    boss.enroll(worker_b, None).unwrap();
    assert!(worker(&boss, worker_b).disabled);
}
