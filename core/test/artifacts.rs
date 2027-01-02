// Tests of boss/artifacts.rs: why a task gets no artifact when it asks for one. A child
// of the boss's tests (see the #[path] in test/boss.rs), so it reaches what the boss keeps private.

use super::*;

/// A run of pipeline() in a fresh boss's db, under `name`.
fn inserted(boss: &Boss, name: &str) -> Run {
    let db = boss.db();
    db.insert_run(name, &pipeline(), None).unwrap()
}

fn task_id(run: &Run, task: &str) -> Uuid {
    run.task(task).unwrap().id
}

#[test]
fn a_producer_that_has_not_published_yet_says_why() {
    let boss = boss(BTreeMap::new());
    let run = inserted(&boss, "app");
    // The run as the db has it now, as the routes that find artifacts read it.
    let found = |this_run, task| {
        let db = boss.db();
        let fresh = db.run(run.id).unwrap().unwrap();
        find_artifact(&db, &fresh, this_run, task, "app.deb")
    };
    let find = |this_run, task| found(this_run, task).unwrap_err();
    let short = short_id(run.id);
    assert_eq!(
        find(RunNamed::ThisRun, "unit"),
        "Can't get artifact app.deb of unit because unit hasn't run yet."
    );
    assert_eq!(
        find(RunNamed::ById, "unit"),
        format!(
            "Can't get artifact app.deb of unit because unit hasn't run yet in run \
             {short} of app."
        )
    );
    let set = |task, state| {
        let id = task_id(&run, task);
        boss.db().set_task_state(id, state, 1).unwrap();
    };
    let unit = task_id(&run, "unit");
    boss.db().start_task(unit, "http://w:7358", 1).unwrap();
    assert_eq!(
        find(RunNamed::ThisRun, "unit"),
        "Can't get artifact app.deb of unit because unit is still running."
    );
    set("e2e", TaskState::Skipped);
    assert_eq!(
        find(RunNamed::ById, "e2e"),
        format!(
            "Can't get artifact app.deb of e2e because e2e was skipped in run {short} \
             of app, so it published nothing."
        )
    );
    assert_eq!(
        find(RunNamed::ThisRun, "lint"),
        "Can't get artifact app.deb of lint: this run has no task lint."
    );

    // Retention got there first: said so, rather than that it never existed.
    set("unit", TaskState::Pass);
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    boss.db().add_artifact(unit, &artifact).unwrap();
    assert!(found(RunNamed::ThisRun, "unit").is_ok());
    boss.db().forget_artifacts(&[unit], 2).unwrap();
    assert_eq!(
        find(RunNamed::ById, "unit"),
        format!(
            "Can't get artifact app.deb of unit: retention deleted the artifacts of \
             unit in run {short} of app. The settings page says how long they are kept."
        )
    );
}

#[test]
fn a_carried_task_hands_over_what_the_run_that_ran_it_published() {
    let boss = boss(BTreeMap::new());
    let earlier = inserted(&boss, "app");
    let compile = task_id(&earlier, "compile");
    boss.db()
        .set_task_state(compile, TaskState::Pass, 1)
        .unwrap();
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    boss.db().add_artifact(compile, &artifact).unwrap();
    let earlier = boss.db().run(earlier.id).unwrap().unwrap();
    let restart = boss.db().insert_run("app", &pipeline(), None).unwrap();
    boss.db()
        .carry(restart.tasks[0].id, &earlier.tasks[0])
        .unwrap();
    let restart = boss.db().run(restart.id).unwrap().unwrap();
    let found = find_artifact(
        &boss.db(),
        &restart,
        RunNamed::ThisRun,
        "compile",
        "app.deb",
    );
    assert_eq!(
        found,
        Ok(task_artifacts_dir(compile).unwrap().join("app.deb"))
    );
}

#[test]
fn a_run_is_named_by_latest_or_by_its_id() {
    let boss = boss(BTreeMap::new());
    let resolve = |pipeline: &str, run: &str| boss.resolve_run(pipeline, run, "compile", "app.deb");
    let cant = "Can't get artifact app.deb of app compile";
    assert_eq!(
        resolve("app", "latest"),
        Err("Can't get artifact app.deb of app compile: there is no pipeline named 'app'.".into())
    );
    // Seventeen runs: two of them start with the same hex digit.
    let runs: Vec<Run> = (0..17).map(|_| inserted(&boss, "app")).collect();
    assert_eq!(
        resolve("app", "latest"),
        Err(format!(
            "{cant}: no run of app has compile passing with an artifact named 'app.deb'."
        ))
    );
    for bad in ["", "LATEST!", "6dfde7x", &"a".repeat(33)] {
        assert_eq!(
            resolve("app", bad),
            Err(format!(
                "{cant}: '{bad}' is not a run id. Use LATEST, or a run's id like 6dfde7."
            )),
            "{bad:?}"
        );
    }

    // Whole, with or without dashes, in either case, or as much of it as tells it apart.
    let one = &runs[3];
    let simple = one.id.simple().to_string();
    for id in [
        one.id.to_string(),
        simple.clone(),
        simple.to_ascii_uppercase(),
        simple[..12].to_string(),
    ] {
        assert_eq!(resolve("app", &id).map(|r| r.id), Ok(one.id), "{id}");
    }
    // An id of another pipeline's run is not one of this pipeline's.
    let other = inserted(&boss, "web");
    let other_id = other.id.simple().to_string();
    assert_eq!(
        resolve("app", &other_id),
        Err(format!("{cant}: app has no run {other_id}."))
    );

    let first = |run: &Run| run.id.simple().to_string().chars().next().unwrap();
    let digit = (runs.iter().map(first))
        .find(|d| runs.iter().filter(|r| first(r) == *d).count() > 1)
        .unwrap();
    let mut sharing: Vec<String> = (runs.iter().rev())
        .filter(|r| first(r) == digit)
        .map(|r| r.id.simple().to_string()[..12].to_string())
        .collect();
    sharing.truncate(10);
    let prefix = digit.to_string();
    assert_eq!(
        resolve("app", &prefix),
        Err(format!(
            "{cant}: run id {prefix} could be any of {}. Use more of it.",
            sharing.join(", ")
        ))
    );

    // Latest is the newest run in which the task passed and published it.
    for run in [&runs[5], &runs[9]] {
        let compile = task_id(run, "compile");
        boss.db()
            .set_task_state(compile, TaskState::Pass, 1)
            .unwrap();
        let artifact = Artifact {
            name: "app.deb".into(),
            size: 3,
        };
        boss.db().add_artifact(compile, &artifact).unwrap();
    }
    let failed = task_id(&runs[12], "compile");
    boss.db()
        .set_task_state(failed, TaskState::Fail, 1)
        .unwrap();
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    boss.db().add_artifact(failed, &artifact).unwrap();
    assert_eq!(resolve("app", "latest").map(|r| r.id), Ok(runs[9].id));
}

/// What the artifact port answers for `path` in the artifacts of `task`: its status, its type (or
/// where it redirects to), and its body.
async fn fetched(boss: &Shared, task: &str, path: &str) -> (StatusCode, String, String) {
    fetched_at(boss, task, path, &format!("/{task}/{path}")).await
}

/// fetched, for a path the request had percent-encoded as `uri`.
async fn fetched_at(
    boss: &Shared,
    task: &str,
    path: &str,
    uri: &str,
) -> (StatusCode, String, String) {
    let peer = ConnectInfo(tls::Peer { certificate: None });
    let path = AxumPath((task.to_string(), path.to_string()));
    let uri = Uri::try_from(uri).unwrap();
    let answer = get_artifact_file(State(boss.clone()), peer, HeaderMap::new(), uri, path).await;
    let response = answer.unwrap_or_else(|failure| failure.into_response());
    let status = response.status();
    let headers = response.headers();
    let said = (headers.get(header::LOCATION)).or(headers.get(header::CONTENT_TYPE));
    let said = said.map_or("", |value| value.to_str().unwrap()).to_string();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await;
    (
        status,
        said,
        String::from_utf8(body.unwrap().to_vec()).unwrap(),
    )
}

/// The artifact port serves a task's files at their paths, with their types: a file artifact, and
/// the files of a directory artifact, whose own path is its index.html once it ends in a slash. Not
/// a path out of the task's artifacts, and nothing to whoever may not read.
#[tokio::test]
async fn the_artifact_port_serves_files_and_directories_to_readers() {
    let boss = boss(BTreeMap::new());
    let task = Uuid::new_v4();
    let dir = task_artifacts_dir(task).unwrap();
    fs::create_dir_all(dir.join("playwright-report/trace")).unwrap();
    fs::write(dir.join("notes.txt"), "notes").unwrap();
    fs::write(dir.join("playwright-report/index.html"), "<p>report</p>").unwrap();
    fs::write(dir.join("playwright-report/trace/sw.bundle.js"), "self").unwrap();
    let id = task.to_string();
    let ok = |kind: &str, body: &str| (StatusCode::OK, kind.to_string(), body.to_string());
    let notes = ok("text/plain", "notes");
    assert_eq!(fetched(&boss, &id, "notes.txt").await, notes);
    let script = ok("text/javascript", "self");
    assert_eq!(
        fetched(&boss, &id, "playwright-report/trace/sw.bundle.js").await,
        script
    );
    let index = ok("text/html", "<p>report</p>");
    assert_eq!(fetched(&boss, &id, "playwright-report/").await, index);
    // So that the page's links to the files beside it find them.
    let redirect = format!("/{id}/playwright-report/");
    let redirected = (StatusCode::TEMPORARY_REDIRECT, redirect, String::new());
    assert_eq!(fetched(&boss, &id, "playwright-report").await, redirected);

    let missing = fetched(&boss, &id, "playwright-report/data/a.zip").await;
    let no = format!("no playwright-report/data/a.zip in the artifacts of task {id}");
    assert_eq!((missing.0, missing.2), (StatusCode::NOT_FOUND, no));
    for out in [
        "playwright-report/../../other/notes.txt",
        "./notes.txt",
        "playwright-report//x",
    ] {
        let (status, _, why) = fetched(&boss, &id, out).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
        assert_eq!(why, format!("{out:?} is not a path in an artifact"));
    }
    assert_eq!(
        fetched(&boss, "1", "notes.txt").await.0,
        StatusCode::BAD_REQUEST
    );

    boss.db().set_role(0, Role::None).unwrap();
    let (status, _, why) = fetched(&boss, &id, "notes.txt").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(why, "log in to do this: it needs read access");
    fs::remove_dir_all(dir).unwrap();
}

/// A directory in a directory artifact whose name no URL path holds as it is (a line break, a '?')
/// is redirected to its slash as the request named it, percent-encoded.
#[tokio::test]
async fn a_directory_with_an_odd_name_redirects_to_its_slash() {
    let boss = boss(BTreeMap::new());
    let task = Uuid::new_v4();
    let dir = task_artifacts_dir(task).unwrap();
    fs::create_dir_all(dir.join("report/a\nb?c")).unwrap();
    let id = task.to_string();
    let uri = format!("/{id}/report/a%0Ab%3Fc");
    let redirected = (
        StatusCode::TEMPORARY_REDIRECT,
        format!("{uri}/"),
        String::new(),
    );
    assert_eq!(
        fetched_at(&boss, &id, "report/a\nb?c", &uri).await,
        redirected
    );
    fs::remove_dir_all(dir).unwrap();
}

/// The trace viewer of the report playwright() kept runs the boss's script first, put at the head
/// of its page once, and is a page. Another page of the report is served as the task made it.
#[tokio::test]
async fn the_trace_viewer_runs_the_boss_s_script_first() {
    let boss = boss(BTreeMap::new());
    let task = Uuid::new_v4();
    let id = task.to_string();
    let dir = task_artifacts_dir(task).unwrap();
    let missing = fetched(&boss, &id, "playwright-report/trace/index.html").await;
    let no = format!("no playwright-report/trace/index.html in the artifacts of task {id}");
    assert_eq!((missing.0, missing.2), (StatusCode::NOT_FOUND, no));

    fs::create_dir_all(dir.join("playwright-report/trace")).unwrap();
    let viewer = "<html><head><title>v</title></head><body><head></body></html>";
    fs::write(dir.join("playwright-report/trace/index.html"), viewer).unwrap();
    fs::write(dir.join("playwright-report/index.html"), viewer).unwrap();
    let script = include_str!("../scripts/trace.js");
    let page = format!(
        "<html><head><script>{script}</script><title>v</title></head><body><head></body></html>"
    );
    let html = "text/html; charset=utf-8".to_string();
    let traced = (StatusCode::OK, html, page);
    assert_eq!(
        fetched(&boss, &id, "playwright-report/trace/index.html").await,
        traced
    );
    let traced_too = fetched(&boss, &id, "playwright-report/trace/").await;
    assert_eq!(traced_too, traced);
    let report = (StatusCode::OK, "text/html".to_string(), viewer.to_string());
    assert_eq!(fetched(&boss, &id, "playwright-report/").await, report);
    fs::remove_dir_all(dir).unwrap();
}

/// What a later task of the run gets for `task`'s artifact `name` in run `run`: the status,
/// the body or why there is none.
async fn of_run(boss: &Shared, run: &str, task: &str, name: &str) -> (StatusCode, String) {
    let [run, task, name] = [run, task, name].map(str::to_string);
    let path = AxumPath((run, task, name));
    let answer = get_run_artifact(State(boss.clone()), path, HeaderMap::new()).await;
    let response = answer.unwrap_or_else(|failure| failure.into_response());
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await;
    (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
}

/// A later task of the run gets an artifact by its names, or a 404 that says why not. A name that
/// is no artifact's is refused before any run is looked up, the run's own id or not.
#[tokio::test]
async fn a_later_task_gets_an_artifact_of_its_run_or_why_not() {
    let boss = boss(BTreeMap::new());
    let run = inserted(&boss, "app");
    let id = run.id.to_string();
    let compile = task_id(&run, "compile");
    boss.db()
        .set_task_state(compile, TaskState::Pass, 1)
        .unwrap();
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    boss.db().add_artifact(compile, &artifact).unwrap();
    let dir = task_artifacts_dir(compile).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("app.deb"), "deb").unwrap();

    let got = of_run(&boss, &id, "compile", "app.deb").await;
    assert_eq!(got, (StatusCode::OK, "deb".to_string()));
    // A worker that holds the same bytes is sent none.
    let sum = format!(
        "\"{}\"",
        crate::client::sha256(&dir.join("app.deb")).unwrap()
    );
    for (held, status) in [(sum.as_str(), 304), ("\"other\"", 200)] {
        let mut asked = HeaderMap::new();
        asked.insert(header::IF_NONE_MATCH, held.parse().unwrap());
        let named = AxumPath((id.clone(), "compile".into(), "app.deb".into()));
        let answer = get_run_artifact(State(boss.clone()), named, asked.clone()).await;
        assert_eq!(answer.unwrap().status(), status);
        let only = AxumPath((id.clone(), "compile".into()));
        let answer = get_only_artifact(State(boss.clone()), only, asked)
            .await
            .unwrap();
        assert_eq!(answer.status(), status);
        assert_eq!(answer.headers()["bettertest-artifact"], "app.deb");
    }
    let other = of_run(&boss, &id, "compile", "app.rpm").await;
    let published = "compile published no artifact named 'app.rpm'. It published: app.deb.";
    assert_eq!(other, (StatusCode::NOT_FOUND, published.to_string()));
    // A directory artifact is no file a task can get, though the task page lists it.
    let site = Artifact {
        name: "site".into(),
        size: 0,
    };
    boss.db().add_artifact(compile, &site).unwrap();
    fs::create_dir(dir.join("site")).unwrap();
    let got = of_run(&boss, &id, "compile", "site").await;
    let directory = "artifact site is a directory".to_string();
    assert_eq!(got, (StatusCode::NOT_FOUND, directory));
    let unknown = Uuid::new_v4().to_string();
    let no_run = of_run(&boss, &unknown, "compile", "app.deb").await;
    assert_eq!(no_run, (StatusCode::NOT_FOUND, format!("no run {unknown}")));

    let report = "playwright-report is the task page's, not an artifact";
    let names = "artifact names are letters, digits, '.', '-' and '_', not starting with '.'";
    for run in [id.as_str(), unknown.as_str(), "not-a-run"] {
        for (name, why) in [
            ("playwright-report", report),
            ("..", names),
            (".hidden", names),
            ("a b", names),
            ("", names),
        ] {
            let refused = of_run(&boss, run, "compile", name).await;
            assert_eq!(
                refused,
                (StatusCode::BAD_REQUEST, why.to_string()),
                "{run} {name:?}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Publishes `bytes` as artifact `name` of a new task that ended at `ended_at`, as the boss does.
/// Returns the task and where the file is.
fn publish(boss: &Boss, name: &str, bytes: &str, ended_at: u64) -> (Uuid, PathBuf) {
    let task = task_id(&inserted(boss, "app"), "compile");
    let dir = task_artifacts_dir(task).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), bytes).unwrap();
    let artifact = Artifact {
        name: name.into(),
        size: bytes.len() as u64,
    };
    boss.db().add_artifact(task, &artifact).unwrap();
    boss.db()
        .set_task_state(task, TaskState::Pass, ended_at)
        .unwrap();
    boss.share_artifact(task, &artifact).unwrap();
    (task, dir.join(name))
}

fn inode(path: &Path) -> u64 {
    std::os::unix::fs::MetadataExt::ino(&fs::metadata(path).unwrap())
}

/// Artifacts with the same bytes are one file on disk, whatever their names, and other bytes of the
/// same size and name another. One whose earlier copy is gone keeps its own.
#[test]
fn artifacts_with_the_same_bytes_are_one_file() {
    let boss = boss(BTreeMap::new());
    let (first, app) = publish(&boss, "app.tar", "same bytes", 1);
    let (other, changed) = publish(&boss, "app.tar", "other byte", 1);
    let (second, again) = publish(&boss, "again.tar", "same bytes", 1);
    assert_eq!(inode(&app), inode(&again));
    assert_ne!(inode(&app), inode(&changed));
    assert_eq!(fs::read_to_string(&changed).unwrap(), "other byte");
    // Nothing is left beside them.
    for file in [&app, &changed, &again] {
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }

    // Deleted, though the db still has them, as while retention is at it.
    delete_artifact_files(first);
    delete_artifact_files(second);
    let (third, alone) = publish(&boss, "app.tar", "same bytes", 1);
    assert_eq!(fs::read_to_string(&alone).unwrap(), "same bytes");
    delete_artifact_files(third);
    delete_artifact_files(other);
}

/// Retention deletes an artifact from the task it is through with, and a later task's of the same
/// bytes stays.
#[test]
fn retention_leaves_a_later_artifact_of_the_same_bytes() {
    let boss = boss(BTreeMap::new());
    let (old, expired) = publish(&boss, "app.tar", "same bytes", 1);
    let (new, kept) = publish(&boss, "app.tar", "same bytes", now());
    assert_eq!(inode(&expired), inode(&kept));
    let settings = Settings {
        artifact_days: Some(1),
        log_days: None,
    };
    assert_eq!(boss.sweep(&settings).unwrap().artifacts, 1);
    assert!(!expired.exists());
    assert!(boss.db().artifacts(old).unwrap().is_empty());
    assert_eq!(fs::read_to_string(&kept).unwrap(), "same bytes");
    delete_artifact_files(new);
}
