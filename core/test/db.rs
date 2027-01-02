// Tests of db.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;

const DAY: u64 = 24 * 60 * 60 * 1000;
// Some day in 2026. Retention only ever compares times, so any will do.
const START: u64 = 20_400 * DAY;

fn db() -> Db {
    prepare(Connection::open_in_memory().unwrap()).unwrap()
}

/// Makes `db` as full as a full disk makes it, or no longer: a write that needs more room fails,
/// "database or disk is full".
pub(crate) fn fill(db: &Db, full: bool) {
    if !full {
        return db
            .conn
            .pragma_update(None, "max_page_count", 1 << 30)
            .unwrap();
    }
    db.conn
        .execute("CREATE TABLE IF NOT EXISTS filler (b BLOB)", [])
        .unwrap();
    // No more pages, and none of the room left in those it has.
    db.conn.pragma_update(None, "max_page_count", 1).unwrap();
    for size in [4096, 512, 64, 8, 1] {
        let sql = "INSERT INTO filler VALUES (zeroblob(?1))";
        while db.conn.execute(sql, [size]).is_ok() {}
    }
}

/// Makes `db` refuse every write, or no longer: a disk with no room even for what fits in place.
pub(crate) fn refuse_writes(db: &Db, refuse: bool) {
    db.conn.pragma_update(None, "query_only", refuse).unwrap();
}

/// When retention deleted a task's log and its artifacts.
fn deleted(log: Option<u64>, artifacts: Option<u64>) -> Deleted {
    Deleted { log, artifacts }
}

fn task(name: &str) -> Task {
    Task {
        name: name.into(),
        labels: vec!["x86".into()],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled: false,
        group: None,
        either: vec![],
        cached: false,
    }
}

/// A task's history goes by its name: however its code, its image or the tasks around it changed,
/// its runs stay, newest first, a page at a time. Another pipeline's task of that name has its own.
#[test]
fn a_task_s_history_outlives_changes_to_its_code() {
    let db = db();
    let start = |name: &str, tasks: Vec<Task>, sha: &str| {
        let pipeline = Pipeline {
            tasks,
            sandboxes: Default::default(),
            groups: Default::default(),
            constants: Default::default(),
        };
        let commit = Commit {
            sha: sha.into(),
            branch: "main".into(),
        };
        db.insert_run(name, &pipeline, Some(commit)).unwrap()
    };
    let first = start("app", vec![task("lint"), task("unit")], "aaaaaaa");
    let id = first.tasks[1].id;
    db.start_task(id, "http://worker:7358", START).unwrap();
    db.set_task_state(id, TaskState::Fail, START + 5).unwrap();
    start("docs", vec![task("unit")], "bbbbbbb");
    start("app", vec![task("lint")], "ccccccc");
    let changed = Task {
        image: Some(Image::Name("rust:alpine".into())),
        needs: vec!["build".into()],
        timeout: Some(9.0),
        ..task("unit")
    };
    let second = start("app", vec![task("build"), changed], "ddddddd");

    let history = db.task_history("app", "unit", None, 50).unwrap();
    let ids: Vec<Uuid> = history.iter().map(|run| run.id).collect();
    assert_eq!(ids, [second.id, first.id]);
    assert!(history.iter().all(|run| run.tasks.len() == 1));
    assert_eq!(history[1].commit, first.commit);
    let ran = &history[1].tasks[0];
    assert_eq!((ran.id, ran.state), (id, TaskState::Fail));
    assert_eq!(ran.worker.as_deref(), Some("http://worker:7358"));
    assert_eq!((ran.started, ran.ended), (Some(START), Some(START + 5)));

    // A page at a time.
    let newest = db.task_history("app", "unit", None, 1).unwrap();
    assert_eq!(newest, history[..1]);
    let before = Some(newest[0].tasks[0].id);
    let older = db.task_history("app", "unit", before, 1).unwrap();
    assert_eq!(older, history[1..]);
    assert_eq!(db.task_history("app", "unit", Some(id), 1).unwrap(), []);

    for (pipeline, task) in [("app", "gone"), ("gone", "unit")] {
        assert_eq!(db.task_history(pipeline, task, None, 50).unwrap(), []);
    }
}

#[test]
fn a_rewound_task_is_pending_again_and_keeps_only_its_log() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("cut_short")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    let id = run.tasks[0].id;
    db.start_task(id, "http://worker:7358", START).unwrap();
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 7,
    };
    db.add_artifact(id, &artifact).unwrap();
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "half way".into(),
    };
    db.append_log(id, &line).unwrap();
    assert_eq!(db.running_runs().unwrap(), [run.id]);

    db.rewind_task(id).unwrap();
    let task = &db.run(run.id).unwrap().unwrap().tasks[0];
    let fresh = TaskRun {
        id,
        name: "cut_short".into(),
        state: TaskState::Pending,
        started: None,
        ended: None,
        carried_from: None,
        worker: None,
        disabled: false,
    };
    assert_eq!(*task, fresh);
    assert_eq!(
        db.task(id).unwrap().unwrap().1,
        None,
        "it forgets its worker"
    );
    // Running again, it may publish app.deb again.
    assert_eq!(db.artifacts(id).unwrap(), []);
    db.add_artifact(id, &artifact).unwrap();
    assert_eq!(db.log(id).unwrap(), [line]);
    assert_eq!(db.running_runs().unwrap(), [run.id]);
    db.set_run_state(run.id, RunState::Pass).unwrap();
    assert!(db.running_runs().unwrap().is_empty());
}

#[test]
fn a_run_comes_with_the_newest_older_run_of_its_pipeline_that_is_over() {
    let db = db();
    let add = |pipeline: &str, state: RunState| {
        let empty = Pipeline {
            tasks: vec![],
            sandboxes: Default::default(),
            groups: Default::default(),
            constants: Default::default(),
        };
        let run = db.insert_run(pipeline, &empty, None);
        let id = run.unwrap().id;
        db.set_run_state(id, state).unwrap();
        id
    };
    let first = add("app", RunState::Running);
    let second = add("app", RunState::Fail);
    let other = add("docs", RunState::Pass);
    let third = add("app", RunState::Running);
    let fourth = add("app", RunState::Running);
    let ids = |pipeline: &str, id: Uuid| -> Vec<Uuid> {
        let runs = db.run_and_before(pipeline, id).unwrap();
        runs.iter().map(|run| run.id).collect()
    };
    assert_eq!(ids("app", fourth), [fourth, second]);
    assert_eq!(ids("app", third), [third, second]);
    // The one older than it is still going: none to compare with.
    assert_eq!(ids("app", second), [second]);
    assert_eq!(ids("app", first), [first]);
    assert!(ids("app", other).is_empty());
    assert!(ids("app", Uuid::nil()).is_empty());
}

#[test]
fn a_carried_task_s_log_is_the_one_of_the_task_that_ran() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("unit")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let ran = db.insert_run("app", &pipeline, None).unwrap();
    let task = ran.tasks[0].clone();
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "ok".into(),
    };
    db.append_log(task.id, &line).unwrap();
    let mut restart = db.insert_run("app", &pipeline, None).unwrap();
    db.carry(restart.tasks[0].id, &task).unwrap();
    restart = db.run(restart.id).unwrap().unwrap();
    let again = &restart.tasks[0];
    assert_eq!(again.carried_from, Some(task.id));
    assert_eq!(db.log(again.id).unwrap(), std::slice::from_ref(&line));
    // Carried once more, it still points at the task that ran.
    let third = db.insert_run("app", &pipeline, None).unwrap();
    db.carry(third.tasks[0].id, again).unwrap();
    assert_eq!(db.log(third.tasks[0].id).unwrap(), [line]);
}

#[test]
fn a_run_keeps_whether_each_task_was_disabled() {
    let db = db();
    let mut off = task("off");
    off.disabled = true;
    let pipeline = Pipeline {
        tasks: vec![task("on"), off],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    assert!(!run.tasks[0].disabled);
    assert!(run.tasks[1].disabled);
    let stored = db.run(run.id).unwrap().unwrap();
    assert!(!stored.tasks[0].disabled);
    assert!(stored.tasks[1].disabled);
}

/// A run of two tasks: `old` ended on day 0, `newer` on day 20.
fn two_tasks(db: &Db) -> (Uuid, Uuid) {
    let pipeline = Pipeline {
        tasks: vec![task("old"), task("newer")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    let ids: Vec<Uuid> = run.tasks.iter().map(|t| t.id).collect();
    for (id, ended) in [(ids[0], START), (ids[1], START + 20 * DAY)] {
        db.start_task(id, "http://worker:7358", ended - 1000)
            .unwrap();
        let line = LogLine {
            stream: LogStream::Stdout,
            line: "hello".into(),
        };
        db.append_log(id, &line).unwrap();
        let artifact = Artifact {
            name: "app.deb".into(),
            size: 3,
        };
        db.add_artifact(id, &artifact).unwrap();
        db.set_task_state(id, TaskState::Pass, ended).unwrap();
    }
    (ids[0], ids[1])
}

#[test]
fn logs_go_once_their_days_are_up() {
    let db = db();
    let (old, newer) = two_tasks(&db);
    let keep = 30 * DAY;

    // Day 29: nothing is 30 days old yet.
    let now = START + 29 * DAY;
    assert_eq!(db.expire_logs(now - keep, now).unwrap(), 0);
    assert_eq!(db.log(old).unwrap().len(), 1);

    // Day 31: the task that ended on day 0 loses its log, the one from day 20 keeps it.
    let now = START + 31 * DAY;
    assert_eq!(db.expire_logs(now - keep, now).unwrap(), 1);
    assert!(db.log(old).unwrap().is_empty());
    assert_eq!(db.log(newer).unwrap().len(), 1);
    assert_eq!(db.deleted(old).unwrap(), deleted(Some(now), None));
    assert_eq!(db.deleted(newer).unwrap(), deleted(None, None));

    // Done once: the next sweep has nothing left to do for it.
    assert_eq!(db.expire_logs(now - keep, now).unwrap(), 0);

    // Day 51: the other one goes too.
    let now = START + 51 * DAY;
    assert_eq!(db.expire_logs(now - keep, now).unwrap(), 1);
    assert!(db.log(newer).unwrap().is_empty());
}

/// Retention deals with 100 tasks at a time, so running tasks can log in between batches.
#[test]
fn retention_takes_a_hundred_tasks_at_a_time() {
    let db = db();
    let pipeline = Pipeline {
        tasks: (0..101).map(|i| task(&format!("t{i}"))).collect(),
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "hello".into(),
    };
    for task in &run.tasks {
        db.start_task(task.id, "http://worker:7358", START).unwrap();
        db.append_log(task.id, &line).unwrap();
        db.add_artifact(task.id, &artifact).unwrap();
        db.set_task_state(task.id, TaskState::Pass, START).unwrap();
    }
    let now = START + DAY;
    assert_eq!(db.expiring_artifacts(now).unwrap().len(), 100);
    // Exactly the tasks a batch marks deleted lose their lines: no more, no fewer.
    let lost = |db: &Db| {
        let tasks = run.tasks.iter();
        let both = |t: &&TaskRun| {
            db.log(t.id).unwrap().is_empty() && db.deleted(t.id).unwrap().log == Some(now)
        };
        let marked = tasks
            .clone()
            .filter(|t| db.deleted(t.id).unwrap().log.is_some())
            .count();
        (marked, tasks.filter(both).count())
    };
    assert_eq!(db.expire_logs(now, now).unwrap(), 100);
    assert_eq!(lost(&db), (100, 100));
    assert_eq!(db.expire_logs(now, now).unwrap(), 1);
    assert_eq!(lost(&db), (101, 101));
}

#[test]
fn artifacts_go_once_their_days_are_up() {
    let db = db();
    let (old, newer) = two_tasks(&db);
    let keep = 7 * DAY;

    let now = START + 6 * DAY;
    assert!(db.expiring_artifacts(now - keep).unwrap().is_empty());

    let now = START + 8 * DAY;
    let expiring = db.expiring_artifacts(now - keep).unwrap();
    assert_eq!(expiring, [old]);
    db.forget_artifacts(&expiring, now).unwrap();
    assert!(db.artifacts(old).unwrap().is_empty());
    assert_eq!(db.artifacts(newer).unwrap().len(), 1);
    assert_eq!(db.deleted(old).unwrap(), deleted(None, Some(now)));
    // Gone means gone for good: nothing is left to find.
    assert!(db.expiring_artifacts(now - keep).unwrap().is_empty());
    let latest = db.latest_run_with_artifact("app", "old", "app.deb");
    assert_eq!(latest.unwrap(), None);
}

#[test]
fn running_tasks_are_never_expired() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("forever")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    let id = run.tasks[0].id;
    db.start_task(id, "http://worker:7358", START).unwrap();
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "still going".into(),
    };
    db.append_log(id, &line).unwrap();
    let now = START + 1000 * DAY;
    assert_eq!(db.expire_logs(now - DAY, now).unwrap(), 0);
    assert_eq!(db.log(id).unwrap().len(), 1);
}

#[test]
fn settings_default_to_keeping_everything() {
    let db = db();
    assert_eq!(db.settings().unwrap(), Settings::default());
    let settings = Settings {
        artifact_days: Some(30),
        log_days: None,
    };
    db.set_settings(&settings).unwrap();
    assert_eq!(db.settings().unwrap(), settings);
    db.set_settings(&Settings::default()).unwrap();
    assert_eq!(db.settings().unwrap(), Settings::default());
}

#[test]
fn each_user_comes_with_their_own_certificates_and_passkeys() {
    let db = db();
    let ada = db.add_user("ada", Role::Admin, "hash").unwrap();
    let bob = db.add_user("bob", Role::Read, "hash").unwrap();
    let cert = |label, fingerprint, expires| serde_json::json!({ "label": label, "fingerprint": fingerprint, "expires": expires });
    db.add_credential(ada, "certificate", &cert("ada 1", "aa", "2028-01-01"))
        .unwrap();
    db.add_credential(ada, "certificate", &cert("ada 2", "ab", "2028-02-01"))
        .unwrap();
    let passkey = serde_json::json!({ "label": "bob 1", "credential": "cred", "passkey": {} });
    db.add_credential(bob, "passkey", &passkey).unwrap();
    let users = db.users().unwrap();
    let names: Vec<&str> = users.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["logged out", "ada", "bob"]);
    let certs = |u: &User| -> Vec<String> { u.certs.iter().map(|c| c.label.clone()).collect() };
    let keys = |u: &User| -> Vec<String> { u.keys.iter().map(|k| k.label.clone()).collect() };
    assert_eq!(certs(&users[1]), ["ada 1", "ada 2"]);
    assert_eq!(users[1].certs[1].expires, "2028-02-01");
    assert!(keys(&users[1]).is_empty());
    assert!(certs(&users[2]).is_empty());
    assert_eq!(keys(&users[2]), ["bob 1"]);
    assert!(users[0].certs.is_empty() && users[0].keys.is_empty());
}

/// A user is added with their password, both or neither: a password the db refuses to write
/// leaves no user behind, who could never log in and would hold the name.
#[test]
fn a_user_is_added_with_their_password_or_not_at_all() {
    let db = db();
    let ada = db.add_user("ada", Role::Admin, "ada's hash").unwrap();
    assert_eq!(
        db.password("ada").unwrap(),
        Some((ada, "ada's hash".into()))
    );
    let users = db.users().unwrap();
    assert_eq!(users.iter().find(|u| u.id == ada).unwrap().passwords, 1);

    // Writing the password fails, as a full disk would make it.
    db.conn
        .execute_batch(
            "CREATE TRIGGER no_passwords BEFORE INSERT ON credentials
             WHEN NEW.kind = 'password' BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    let failed = db.add_user("bob", Role::Read, "bob's hash").unwrap_err();
    assert!(failed.to_string().contains("disk full"), "{failed}");
    let names: Vec<String> = db.users().unwrap().into_iter().map(|u| u.name).collect();
    assert_eq!(names, ["logged out", "ada"]);
    assert_eq!(db.password("bob").unwrap(), None);
    // Nor does a failed new password take the old one away.
    db.set_password(ada, "new hash").unwrap_err();
    assert_eq!(
        db.password("ada").unwrap(),
        Some((ada, "ada's hash".into()))
    );

    // Once it can be written, the name is free to take.
    db.conn.execute_batch("DROP TRIGGER no_passwords").unwrap();
    let bob = db.add_user("bob", Role::Read, "bob's hash").unwrap();
    assert_eq!(
        db.password("bob").unwrap(),
        Some((bob, "bob's hash".into()))
    );
    // A name taken is refused whole too, its password with it.
    db.add_user("bob", Role::Admin, "another hash").unwrap_err();
    assert_eq!(
        db.password("bob").unwrap(),
        Some((bob, "bob's hash".into()))
    );
    assert_eq!(db.users().unwrap().len(), 3);
}

/// A snapshot is one query, a row per task joined to its run: a run with no tasks is a row with
/// nothing joined, and still reads back in its place.
#[test]
fn runs_without_tasks_read_back_in_place() {
    let db = db();
    let insert = |tasks: &[&str]| {
        let pipeline = Pipeline {
            tasks: tasks.iter().map(|name| task(name)).collect(),
            sandboxes: BTreeMap::new(),
            groups: Default::default(),
            constants: Default::default(),
        };
        db.insert_run("app", &pipeline, None).unwrap()
    };
    let first = insert(&["compile", "unit", "e2e"]);
    let bare = insert(&[]);
    let third = insert(&["compile", "unit"]);
    assert_eq!(db.run(bare.id).unwrap().as_ref(), Some(&bare));
    assert_eq!(db.runs("app", 1).unwrap(), std::slice::from_ref(&third));
    assert_eq!(db.runs("app", 10).unwrap(), [third, bare, first]);
}

/// Retention dealt with a task, then a resumed run put it back to pending and ran it again. What
/// it publishes and logs now is new: no page says retention deleted it, and retention deletes the
/// new log in its time, rather than keeping it forever.
#[test]
fn a_task_run_again_is_retention_s_to_deal_with_again() {
    let db = db();
    let (old, _) = two_tasks(&db);
    let now = START + 31 * DAY;
    let cutoff = now - 30 * DAY;
    assert_eq!(db.expire_logs(cutoff, now).unwrap(), 1);
    db.forget_artifacts(&[old], now).unwrap();
    assert_eq!(db.deleted(old).unwrap(), deleted(Some(now), Some(now)));

    db.rewind_task(old).unwrap();
    assert_eq!(db.deleted(old).unwrap(), deleted(None, None));
    db.start_task(old, "http://worker:7358", now).unwrap();
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "again".into(),
    };
    db.append_log(old, &line).unwrap();
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 5,
    };
    db.add_artifact(old, &artifact).unwrap();
    db.set_task_state(old, TaskState::Pass, now + 1).unwrap();
    assert_eq!(db.artifacts(old).unwrap(), [artifact]);

    // A month on, it goes again, with the other task's, which ended on day 20.
    let later = now + 31 * DAY;
    assert_eq!(db.expire_logs(later - 30 * DAY, later).unwrap(), 2);
    assert!(db.log(old).unwrap().is_empty());
    assert_eq!(db.deleted(old).unwrap(), deleted(Some(later), None));
}

#[test]
fn a_db_the_0_2_0_release_made_opens_with_its_runs() {
    // The 0.2.0 packages keep their db in /var/tmp/bettertest through an upgrade, made with the
    // schema that release shipped.
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("schema-0.2.0.sql"))
        .unwrap();
    conn.execute_batch(
        "INSERT INTO pl_runs (id, pipeline, state) VALUES
             ('00000000-0000-0000-0000-000000000001', 'sqlite', 'pass');
         INSERT INTO stage_runs (id, pl_run_id, name) VALUES
             ('00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000001', 'Test');
         INSERT INTO task_runs (id, stage_run_id, name, state, started_at, ended_at) VALUES
             ('00000000-0000-0000-0000-000000000003', '00000000-0000-0000-0000-000000000002',
              'select1', 'pass', 1000, 2000);
         INSERT INTO heartbeats (who, at) VALUES ('boss', 2000);
         INSERT INTO workers (url) VALUES ('http://rig:7358');",
    )
    .unwrap();
    let db = prepare(conn).unwrap();
    // Its workers were never given a key: the boss shows them none until they are.
    assert_eq!(db.workers().unwrap(), ["http://rig:7358"]);
    assert_eq!(db.worker_key("http://rig:7358").unwrap(), None);
    assert!(db.set_worker_key("http://rig:7358", "k3y").unwrap());
    assert!(!db.set_worker_key("http://rig:7358", "k3y").unwrap());
    assert_eq!(
        db.worker_key("http://rig:7358").unwrap().as_deref(),
        Some("k3y")
    );

    let old = db.runs("sqlite", 50).unwrap();
    assert_eq!(old.len(), 1);
    assert_eq!(db.task_history("sqlite", "select1", None, 50).unwrap(), old);
    let select1 = &old[0].tasks[0];
    assert_eq!(
        (select1.name.as_str(), select1.state),
        ("select1", TaskState::Pass)
    );

    let pipeline = Pipeline {
        tasks: vec![task("select1")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("sqlite", &pipeline, None).unwrap();
    let id = run.tasks[0].id;
    let runs = db.runs("sqlite", 50).unwrap();
    assert_eq!(runs.len(), 2);
    // It packs the logs of tasks that end, a table 0.2.0 had not.
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "0 errors out of 1234 tests".into(),
    };
    db.append_log(id, &line).unwrap();
    db.set_task_state(id, TaskState::Pass, 3000).unwrap();
    assert_eq!(db.log(id).unwrap(), [line]);
    // And keeps the trace its Playwright report opens, another.
    db.set_playwright_trace(id, "data/b2.zip").unwrap();
    assert_eq!(
        db.playwright_trace(id).unwrap().as_deref(),
        Some("data/b2.zip")
    );
    // And the secrets, a third, with logged out still the user 0.2.0 made.
    db.set_secret("API_KEY", "k3y").unwrap();
    assert_eq!(db.secret_names().unwrap(), ["API_KEY"]);
    assert_eq!(db.logged_out().unwrap(), Role::Admin);
}

/// Runs from when their tasks were in stages keep their tasks, logs and artifacts, and the ids that
/// links and restarts know them by. A name several stages of a run had keeps its stage's in front;
/// every other task is called what it was.
#[test]
fn tasks_of_a_db_with_stages_move_into_their_runs() {
    let id = |n: u32| format!("00000000-0000-0000-0000-{n:012}");
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("schema-0.2.0.sql"))
        .unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    // Run 1 built debian and fedora and tested both, under the same names. Run 2 restarted its
    // Test.fedora, which failed, and carried over the rest. Run 3 has the one stage of a graph, and
    // is still going. Run 4 has no tasks, and run 5 not even a stage.
    for (run, state) in [
        (1, "fail"),
        (2, "pass"),
        (3, "running"),
        (4, "pass"),
        (5, "pass"),
    ] {
        let sql = "INSERT INTO pl_runs (id, pipeline, state) VALUES (?1, 'app', ?2)";
        conn.execute(sql, (id(run), state)).unwrap();
    }
    for (stage, run, name) in [
        (11, 1, "Prepare"),
        (12, 1, "Build"),
        (13, 1, "Test"),
        (21, 2, "Prepare"),
        (22, 2, "Build"),
        (23, 2, "Test"),
        (31, 3, "tasks"),
        (41, 4, "tasks"),
    ] {
        let sql = "INSERT INTO stage_runs (id, pl_run_id, name) VALUES (?1, ?2, ?3)";
        conn.execute(sql, (id(stage), id(run), name)).unwrap();
    }
    for (task, stage, name, state, carried_from) in [
        (101, 11, "image", "pass", None),
        (102, 12, "debian", "pass", None),
        (103, 12, "fedora", "pass", None),
        (104, 13, "debian", "pass", None),
        (105, 13, "fedora", "fail", None),
        (201, 21, "image", "pass", Some(101)),
        (202, 22, "debian", "pass", Some(102)),
        (203, 22, "fedora", "pass", Some(103)),
        (204, 23, "debian", "pass", Some(104)),
        (205, 23, "fedora", "pass", None),
        (301, 31, "debian", "pass", None),
        (302, 31, "unit", "running", None),
    ] {
        conn.execute(
            "INSERT INTO task_runs (id, stage_run_id, name, state, carried_from, worker, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'http://rig:7358', ?6)",
            (id(task), id(stage), name, state, carried_from.map(id), task),
        )
        .unwrap();
        let sql = "INSERT INTO log_lines (task_run_id, stream, line) VALUES (?1, 'stdout', ?2)";
        conn.execute(sql, (id(task), format!("line of {task}")))
            .unwrap();
    }
    for (task, name) in [(102, "app.deb"), (104, "report.html"), (205, "report.html")] {
        let sql = "INSERT INTO task_artifacts (task_run_id, name, size) VALUES (?1, ?2, 5)";
        conn.execute(sql, (id(task), name)).unwrap();
    }

    let uuid = |n: u32| Uuid::parse_str(&id(n)).unwrap();
    let check = |db: &Db| {
        let tasks = |run: u32| -> Vec<(String, u32)> {
            let run = db.run(uuid(run)).unwrap().unwrap();
            let number = |task: &TaskRun| task.id.simple().to_string().parse().unwrap();
            (run.tasks.iter())
                .map(|t| (t.name.clone(), number(t)))
                .collect()
        };
        let named = |tasks: &[(&str, u32)]| -> Vec<(String, u32)> {
            tasks
                .iter()
                .map(|(name, n)| (name.to_string(), *n))
                .collect()
        };
        let first = [
            ("image", 101),
            ("Build.debian", 102),
            ("Build.fedora", 103),
            ("Test.debian", 104),
            ("Test.fedora", 105),
        ];
        assert_eq!(tasks(1), named(&first));
        assert_eq!(tasks(2), named(&first.map(|(name, n)| (name, n + 100))));
        assert_eq!(tasks(3), named(&[("debian", 301), ("unit", 302)]));
        assert_eq!((tasks(4), tasks(5)), (vec![], vec![]));
        let newest: Vec<Uuid> = (db.runs("app", 50).unwrap().iter()).map(|r| r.id).collect();
        assert_eq!(newest, [5, 4, 3, 2, 1].map(uuid));

        // A task's page: its run, its worker, how it went, and its log, a carried one's from the
        // task that ran.
        let rig = Some("http://rig:7358".to_string());
        assert_eq!(db.task(uuid(105)).unwrap(), Some((uuid(1), rig)));
        assert_eq!(db.run_workers(uuid(2)).unwrap(), ["http://rig:7358"]);
        let again = db.run(uuid(2)).unwrap().unwrap();
        let built = again.task("Build.debian").unwrap();
        assert_eq!(
            (built.state, built.started, built.carried_from),
            (TaskState::Pass, Some(202), Some(uuid(102)))
        );
        assert_eq!(db.log(uuid(202)).unwrap()[0].line, "line of 102");
        assert_eq!(db.log(uuid(105)).unwrap()[0].line, "line of 105");

        // Artifacts, by the run's id or as the newest there is, a carried one's too.
        assert_eq!(db.artifacts(uuid(102)).unwrap()[0].name, "app.deb");
        let latest = |task, name| db.latest_run_with_artifact("app", task, name).unwrap();
        assert_eq!(latest("Build.debian", "app.deb"), Some(uuid(2)));
        assert_eq!(latest("Test.debian", "report.html"), Some(uuid(2)));
        assert_eq!(latest("Test.fedora", "report.html"), Some(uuid(2)));
        assert_eq!(latest("debian", "app.deb"), None);
    };
    let db = prepare(conn).unwrap();
    check(&db);
    // Opened again, it is left as it is.
    let db = prepare(db.conn).unwrap();
    check(&db);
    // A run that goes, goes with its tasks, as in a new db.
    db.conn
        .execute("DELETE FROM pl_runs WHERE id = ?1", [id(1)])
        .unwrap();
    assert_eq!(db.task(uuid(105)).unwrap(), None);
    assert!(db.log(uuid(105)).unwrap().is_empty());
}

#[test]
fn a_db_with_legacy_test_columns_opens_and_runs_cleanly() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch(
        "ALTER TABLE task_runs ADD tests INTEGER;
         ALTER TABLE task_runs ADD tests_failed INTEGER;
         ALTER TABLE task_runs ADD failures TEXT;",
    )
    .unwrap();
    let db = prepare(conn).unwrap();
    let pipeline = Pipeline {
        tasks: vec![task("lint")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    let id = run.tasks[0].id;
    db.set_task_state(id, TaskState::Pass, 1000).unwrap();
    db.rewind_task(id).unwrap();
    let loaded = db.run(run.id).unwrap().unwrap();
    assert_eq!(loaded.tasks[0].state, TaskState::Pending);
}

/// The trace a task's page opens in its Playwright report goes with its artifacts: when retention
/// deletes those, and when the task is rewound to run again.
#[test]
fn a_playwright_trace_goes_with_the_artifacts() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("e2e"), task("unit")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    let [e2e, unit] = [0, 1].map(|i| run.tasks[i].id);
    db.set_playwright_trace(e2e, "data/b2.zip").unwrap();
    db.set_playwright_trace(unit, "data/c3.zip").unwrap();
    assert_eq!(
        db.playwright_trace(e2e).unwrap().as_deref(),
        Some("data/b2.zip")
    );
    db.forget_artifacts(&[e2e], START).unwrap();
    assert_eq!(db.playwright_trace(e2e).unwrap(), None);
    assert_eq!(
        db.playwright_trace(unit).unwrap().as_deref(),
        Some("data/c3.zip")
    );
    db.rewind_task(unit).unwrap();
    assert_eq!(db.playwright_trace(unit).unwrap(), None);
}

/// A task that kept only a Playwright report, and no artifact, has its report deleted by retention
/// all the same, once its days are up.
#[test]
fn a_playwright_report_alone_goes_once_its_days_are_up() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("e2e")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("app", &pipeline, None).unwrap();
    let e2e = run.tasks[0].id;
    db.set_playwright_trace(e2e, "").unwrap();
    db.set_task_state(e2e, TaskState::Fail, START).unwrap();
    assert!(db.expiring_artifacts(START).unwrap().is_empty());

    let now = START + 8 * DAY;
    let expiring = db.expiring_artifacts(now - 7 * DAY).unwrap();
    assert_eq!(expiring, [e2e]);
    db.forget_artifacts(&expiring, now).unwrap();
    assert_eq!(db.playwright_trace(e2e).unwrap(), None);
    assert_eq!(db.deleted(e2e).unwrap(), deleted(None, Some(now)));
    assert!(db.expiring_artifacts(now).unwrap().is_empty());
}

/// A db with today's schema opens again as it is, its packed logs and its lines since kept.
#[test]
fn a_db_opens_again_as_it_is() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("select1")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("sqlite", &pipeline, None).unwrap();
    let id = run.tasks[0].id;
    let line = |line: &str| LogLine {
        stream: LogStream::Stdout,
        line: line.into(),
    };
    db.append_log(id, &line("packed")).unwrap();
    db.set_task_state(id, TaskState::Pass, START).unwrap();
    db.append_log(id, &line("after")).unwrap();
    db.set_role(0, Role::None).unwrap();
    db.set_secret("API_KEY", "k3y").unwrap();

    let db = prepare(db.conn).unwrap();
    // The schema again leaves what the db holds as it was: a locked-down boss stays locked down.
    assert_eq!(db.logged_out().unwrap(), Role::None);
    assert_eq!(db.secret_names().unwrap(), ["API_KEY"]);
    let task = &db.run(run.id).unwrap().unwrap().tasks[0];
    assert_eq!((task.id, task.state), (id, TaskState::Pass));
    assert_eq!(db.log(id).unwrap(), [line("packed"), line("after")]);
}

/// A run's tasks take consecutive ids, from a random one, the tasks a restart carries over
/// included: the pipeline page's snapshot is its runs' task ids over and over, and
/// random ones were half of it gzipped. Two runs share none.
#[test]
fn a_run_s_tasks_take_consecutive_ids() {
    let db = db();
    let pipeline = Pipeline {
        tasks: ["one", "a", "b", "c"].map(task).into(),
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let ids = |run: &Run| -> Vec<u128> {
        let tasks = run.tasks.iter();
        tasks.map(|t| t.id.as_u128()).collect()
    };
    let first = db.insert_run("app", &pipeline, None).unwrap();
    let built = first.tasks[0].clone();
    let again = db.insert_run("app", &pipeline, None).unwrap();
    db.carry(again.tasks[0].id, &built).unwrap();
    let again = db.run(again.id).unwrap().unwrap();
    assert_eq!(again.tasks[0].carried_from, Some(first.tasks[0].id));
    for run in [&first, &again] {
        let got = ids(run);
        assert_eq!(got, (got[0]..got[0] + 4).collect::<Vec<_>>());
        assert_eq!(got, ids(&db.run(run.id).unwrap().unwrap()));
    }
    assert!(ids(&first).iter().all(|id| !ids(&again).contains(id)));
}

/// A task that ends has its log packed into one row of logs, its lines gone from log_lines: a run
/// of SQLite's tests logs a million lines, 142 MB as rows and 5 MB packed. Read back,
/// the log is the same, and lines logged after the end (a sandbox stopping) come after it. Run
/// again, a rewound task packs its new lines in with the old.
#[test]
fn an_ended_task_s_log_is_packed_into_a_fraction_of_the_room() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("round1")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let run = db.insert_run("sqlite", &pipeline, None).unwrap();
    let id = run.tasks[0].id;
    let line = |stream, line: String| LogLine { stream, line };
    let test = |i| format!("round1-{i}/4/{}=>{}... Ok", i * 7, i * 7);
    let mut lines: Vec<LogLine> = (0..10_000)
        .map(|i| line(LogStream::Stdout, test(i)))
        .collect();
    let quoted = "a line with \"quotes\"\tand a tab";
    lines.push(line(LogStream::Stderr, quoted.into()));
    db.start_task(id, "http://worker:7358", START).unwrap();
    for line in &lines {
        db.append_log(id, line).unwrap();
    }
    let text: i64 = lines.iter().map(|l| l.line.len() as i64).sum();
    db.set_task_state(id, TaskState::Pass, START + 1).unwrap();

    let count = |db: &Db, table: &str| -> i64 {
        let sql = format!("SELECT count(*) FROM {table}");
        db.conn.query_row(&sql, [], |row| row.get(0)).unwrap()
    };
    assert_eq!((count(&db, "log_lines"), count(&db, "logs")), (0, 1));
    let sql = "SELECT length(packed) FROM logs";
    let packed: i64 = db.conn.query_row(sql, [], |row| row.get(0)).unwrap();
    // Lines of numbers that do not repeat pack worst, worse than a run of SQLite's tests, whose
    // 142 MB as rows pack to 5 MB.
    assert!(packed * 3 < text, "{packed} bytes packed of {text}");
    assert_eq!(db.log(id).unwrap(), lines);

    let stopped = line(LogStream::Bettertest, "stopped container".into());
    db.append_log(id, &stopped).unwrap();
    lines.push(stopped);
    assert_eq!(db.log(id).unwrap(), lines);

    db.rewind_task(id).unwrap();
    let again = line(LogStream::Stdout, "round1-0/4/0=>0... Ok".into());
    db.append_log(id, &again).unwrap();
    db.set_task_state(id, TaskState::Fail, START + 2).unwrap();
    lines.push(again);
    assert_eq!((count(&db, "log_lines"), count(&db, "logs")), (0, 1));
    assert_eq!(db.log(id).unwrap(), lines);
}

#[test]
fn a_packed_log_unpacks_to_its_lines_and_garbage_is_an_error() {
    let lines = vec![
        LogLine {
            stream: LogStream::Stdout,
            line: "ok 1 \"quoted\"".into(),
        },
        LogLine {
            stream: LogStream::Bettertest,
            line: "exit code 0".into(),
        },
    ];
    assert_eq!(unpack(&pack(&lines).unwrap()).unwrap(), lines);
    assert_eq!(unpack(&pack(&[]).unwrap()).unwrap(), vec![]);
    assert!(unpack(b"not deflate").is_err());
}

/// A session is good until the moment it expires, not at it. Ending one ends it alone, and
/// expiring them takes every one that has expired by then, but no session still good.
#[test]
fn a_session_lasts_until_it_expires_and_expiring_them_takes_the_expired() {
    let db = db();
    let ada = db.add_user("ada", Role::Write, "hash").unwrap();
    db.add_session("good", ada, START + DAY).unwrap();
    db.add_session("stale", ada, START).unwrap();
    db.add_session("mine", ada, START + DAY).unwrap();
    let found = db.session("good", START + DAY - 1).unwrap();
    assert_eq!(found, Some((ada, "ada".into(), Role::Write, START + DAY)));
    assert_eq!(db.session("good", START + DAY).unwrap(), None);
    assert_eq!(db.session("nobody's", START).unwrap(), None);

    db.extend_session("good", START + 2 * DAY).unwrap();
    let extended = db.session("good", START + DAY).unwrap();
    assert_eq!(extended.map(|(.., expires)| expires), Some(START + 2 * DAY));

    db.end_session("mine").unwrap();
    let left: Vec<String> = (db.all(
        "SELECT token_hash FROM sessions ORDER BY token_hash",
        [],
        |row| row.get(0),
    ))
    .unwrap();
    assert_eq!(left, ["good", "stale"]);
    db.expire_sessions(START).unwrap();
    let left: Vec<String> =
        (db.all("SELECT token_hash FROM sessions", [], |row| row.get(0))).unwrap();
    assert_eq!(left, ["good"]);
}

/// Removing a user takes their every way in with them: password, certificate, passkey, session
/// and API token. Logged out is never removed, and revoking never touches a password, which is
/// replaced instead.
#[test]
fn a_removed_user_takes_every_way_in_along_and_logged_out_stays() {
    let db = db();
    let ada = db.add_user("ada", Role::Admin, "hash").unwrap();
    let bob = db.add_user("bob", Role::Read, "hash").unwrap();
    for user in [ada, bob] {
        db.set_password(user, "first").unwrap();
        db.set_password(user, "second").unwrap();
        let cert = serde_json::json!({ "label": "1", "fingerprint": format!("fp{user}"), "expires": "2028-01-01" });
        db.add_credential(user, "certificate", &cert).unwrap();
        db.add_session(&format!("session{user}"), user, START)
            .unwrap();
        db.add_api_token(&format!("token{user}"), user).unwrap();
    }
    // One password a user, the newest.
    assert_eq!(db.password("ada").unwrap(), Some((ada, "second".into())));
    let rows = |db: &Db, user: i64| {
        let sql = "SELECT (SELECT count(*) FROM credentials WHERE user_id = ?1)
                        + (SELECT count(*) FROM sessions WHERE user_id = ?1)
                        + (SELECT count(*) FROM api_tokens WHERE user_id = ?1)";
        db.one(sql, [user], |row| row.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(rows(&db, ada), Some(4));

    let password: i64 = (db.one(
        "SELECT id FROM credentials WHERE user_id = ?1 AND kind = 'password'",
        [ada],
        |row| row.get(0),
    ))
    .unwrap()
    .unwrap();
    db.revoke_credential(password).unwrap();
    assert_eq!(db.password("ada").unwrap(), Some((ada, "second".into())));

    db.remove_user(ada).unwrap();
    db.remove_user(0).unwrap();
    assert_eq!(rows(&db, ada), Some(0));
    assert_eq!(db.password("ada").unwrap(), None);
    assert_eq!(db.certificate_user(&format!("fp{ada}")).unwrap(), None);
    assert_eq!(db.api_token(&format!("token{ada}")).unwrap(), None);
    // Bob and logged out keep theirs.
    assert_eq!(rows(&db, bob), Some(4));
    let bob_by_cert = db.certificate_user(&format!("fp{bob}")).unwrap();
    assert_eq!(bob_by_cert, Some((bob, "bob".into(), Role::Read)));
    assert_eq!(db.logged_out().unwrap(), Role::Admin);
    let names: Vec<String> = db.users().unwrap().into_iter().map(|u| u.name).collect();
    assert_eq!(names, ["logged out", "bob"]);
}

/// A task gets the secrets the boss has of those it asked for; the boss tells which it lacks from
/// what is missing. Setting one again replaces its value.
#[test]
fn secrets_named_are_only_those_there_are_with_their_newest_values() {
    let db = db();
    db.set_secret("API_KEY", "old").unwrap();
    db.set_secret("API_KEY", "new").unwrap();
    db.set_secret("OTHER", "not asked for").unwrap();
    let asked = ["API_KEY".to_string(), "MISSING".to_string()];
    let found = db.secrets_named(&asked).unwrap();
    assert_eq!(found, BTreeMap::from([("API_KEY".into(), "new".into())]));
    assert_eq!(db.secrets_named(&[]).unwrap(), BTreeMap::new());

    db.remove_secret("API_KEY").unwrap();
    db.remove_secret("never there").unwrap();
    assert_eq!(db.secret_names().unwrap(), ["OTHER"]);
}

/// A worker added twice is one row, in the order it was first added, and forgetting it forgets
/// when it was last heard from: added back, it is not one that went away a moment ago.
#[test]
fn a_forgotten_worker_takes_its_heartbeat_along() {
    let db = db();
    db.add_worker("http://b:7358").unwrap();
    db.add_worker("http://a:7358").unwrap();
    db.add_worker("http://b:7358").unwrap();
    assert_eq!(db.workers().unwrap(), ["http://b:7358", "http://a:7358"]);

    db.heartbeat("http://b:7358", START).unwrap();
    db.heartbeat("http://b:7358", START + 1).unwrap();
    db.heartbeat("http://a:7358", START).unwrap();
    assert_eq!(db.last_heartbeat("http://b:7358").unwrap(), Some(START + 1));

    db.forget_worker("http://b:7358").unwrap();
    assert_eq!(db.workers().unwrap(), ["http://a:7358"]);
    assert_eq!(db.last_heartbeat("http://b:7358").unwrap(), None);
    assert_eq!(db.last_heartbeat("http://a:7358").unwrap(), Some(START));
}

/// Asked on every request, through a statement prepared once, logged out's role is always the one
/// set last.
#[test]
fn logged_out_s_role_is_the_one_set_last() {
    let db = db();
    for role in [Role::None, Role::Read, Role::Write, Role::Admin, Role::Read] {
        db.set_role(0, role).unwrap();
        assert_eq!(db.logged_out().unwrap(), role);
    }
}

/// A task a restart carried over published what the task that ran published, so the newest run
/// that has an artifact is the restart, as when the run is named by its id.
#[test]
fn the_latest_run_with_an_artifact_counts_a_carried_task_s() {
    let db = db();
    let pipeline = Pipeline {
        tasks: vec![task("deb")],
        sandboxes: Default::default(),
        groups: Default::default(),
        constants: Default::default(),
    };
    let ran = db.insert_run("app", &pipeline, None).unwrap();
    let built = ran.tasks[0].id;
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    db.add_artifact(built, &artifact).unwrap();
    db.set_task_state(built, TaskState::Pass, START).unwrap();
    let ran = db.run(ran.id).unwrap().unwrap();
    let restart = db.insert_run("app", &pipeline, None).unwrap();
    db.carry(restart.tasks[0].id, &ran.tasks[0]).unwrap();
    let latest = db.latest_run_with_artifact("app", "deb", "app.deb");
    assert_eq!(latest.unwrap(), Some(restart.id));
}

#[test]
fn worker_disabled_persists_and_migrates() {
    // Old schema without disabled column migrates cleanly with workers defaulting to enabled.
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE workers (url TEXT PRIMARY KEY, key TEXT);
         INSERT INTO workers (url, key) VALUES ('http://old:7358', 'abc');",
    )
    .unwrap();
    let db = prepare(conn).unwrap();
    assert!(!db.worker_disabled("http://old:7358").unwrap());
    db.set_worker_disabled("http://old:7358", true).unwrap();
    assert!(db.worker_disabled("http://old:7358").unwrap());
    db.set_worker_disabled("http://old:7358", false).unwrap();
    assert!(!db.worker_disabled("http://old:7358").unwrap());
    db.set_worker_disabled("http://missing:7358", true).unwrap();
    assert!(!db.worker_disabled("http://missing:7358").unwrap());
}
