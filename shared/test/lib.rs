// Tests of lib.rs, a child module of it (see the #[path] at its end), so they reach what it keeps
// private.

use super::*;

fn run(n: u128) -> Run {
    Run {
        id: Uuid::from_u128(n),
        pipeline: "app".into(),
        state: RunState::Running,
        stages: vec![StageRun {
            name: "Test".into(),
            tasks: vec![TaskRun {
                id: Uuid::from_u128(n + 100),
                name: "unit".into(),
                state: TaskState::Pending,
                started: None,
                ended: None,
                carried_from: None,
                tests: None,
                disabled: false,
            }],
        }],
        commit: None,
    }
}

#[test]
fn an_event_replaces_only_the_run_it_changes() {
    let mut snapshot = PipelineSnapshot {
        name: "app".into(),
        pipelines: vec!["app".into()],
        pipeline: Err("not needed".into()),
        runs: vec![Arc::new(run(2)), Arc::new(run(1))],
    };
    let before = snapshot.runs.clone();
    snapshot.apply(&Event::TaskStarted {
        pipeline: "app".into(),
        run: Uuid::from_u128(1),
        task: Uuid::from_u128(101),
        worker: "http://w:7358".into(),
        at: 5,
    });
    let [newer, older] = [&snapshot.runs[0], &snapshot.runs[1]];
    assert!(Arc::ptr_eq(newer, &before[0]));
    assert!(!Arc::ptr_eq(older, &before[1]));
    assert_eq!(older.stages[0].tasks[0].state, TaskState::Running);
    assert_eq!(older.stages[0].tasks[0].started, Some(5));
    // An event about no run here changes nothing, not even a pointer.
    let before = snapshot.runs.clone();
    snapshot.apply(&Event::RunFinished {
        pipeline: "app".into(),
        run: Uuid::from_u128(9),
        state: RunState::Pass,
    });
    assert!(
        snapshot
            .runs
            .iter()
            .zip(&before)
            .all(|(a, b)| Arc::ptr_eq(a, b))
    );
}

#[test]
fn a_run_takes_only_events_about_itself() {
    let mut one = run(1);
    let state = |run: Uuid, task: Uuid| Event::TaskState {
        pipeline: "app".into(),
        run,
        task,
        state: TaskState::Pass,
        at: 7,
    };
    let finished = |run: Uuid| Event::RunFinished {
        pipeline: "app".into(),
        run,
        state: RunState::Pass,
    };
    let log = Event::Log {
        task: Uuid::from_u128(101),
        line: LogLine {
            stream: LogStream::Stdout,
            line: "hi".into(),
        },
    };
    // Another run's task of the same id, another run finishing, a log line: no change.
    for event in [
        state(Uuid::from_u128(9), Uuid::from_u128(101)),
        finished(Uuid::from_u128(9)),
        log,
    ] {
        one.apply(&event);
        assert_eq!(one, run(1));
    }
    one.apply(&state(Uuid::from_u128(1), Uuid::from_u128(101)));
    assert_eq!(one.stages[0].tasks[0].state, TaskState::Pass);
    assert_eq!(one.stages[0].tasks[0].ended, Some(7));
    assert_eq!(one.state, RunState::Running);
    one.apply(&finished(Uuid::from_u128(1)));
    assert_eq!(one.state, RunState::Pass);
}

#[test]
fn test_counts_land_on_their_task() {
    let tests = Tests {
        total: 1234,
        failed: 2,
    };
    let event = Event::TaskTests {
        pipeline: "app".into(),
        run: Uuid::from_u128(1),
        task: Uuid::from_u128(101),
        tests,
        failures: vec!["select1-1.4".into()],
    };
    assert_eq!(event.run(), Some(("app", Uuid::from_u128(1))));
    let mut snapshot = PipelineSnapshot {
        name: "app".into(),
        pipelines: vec!["app".into()],
        pipeline: Err("not needed".into()),
        runs: vec![Arc::new(run(2)), Arc::new(run(1))],
    };
    snapshot.apply(&event);
    assert_eq!(snapshot.runs[1].stages[0].tasks[0].tests, Some(tests));
    assert_eq!(snapshot.runs[0].stages[0].tasks[0].tests, None);
    let mut snapshot = TaskSnapshot {
        now: 0,
        run: run(1),
        carried_from: None,
        log_deleted: None,
        artifacts_deleted: None,
        stage: "Test".into(),
        task: run(1).stages[0].tasks[0].clone(),
        worker: None,
        lines: vec![],
        artifacts: vec![],
        failures: vec![],
        playwright_trace: None,
        pipeline: None,
    };
    snapshot.apply(event);
    assert_eq!(snapshot.failures, ["select1-1.4"]);
    assert_eq!(snapshot.task.tests, Some(tests));
    assert_eq!(snapshot.run.stages[0].tasks[0].tests, Some(tests));
}

/// A task's page opens the Playwright trace its task named once it comes, and not another task's.
#[test]
fn a_task_s_playwright_trace_comes_to_its_page() {
    let mut snapshot = TaskSnapshot {
        now: 0,
        run: run(1),
        carried_from: None,
        log_deleted: None,
        artifacts_deleted: None,
        stage: "Test".into(),
        task: run(1).stages[0].tasks[0].clone(),
        worker: None,
        lines: vec![],
        artifacts: vec![],
        failures: vec![],
        playwright_trace: None,
        pipeline: None,
    };
    let trace = "data/f002d325073bf33078459d2b8bf5f2c4b0a846b4.zip".to_string();
    let other = Uuid::from_u128(999);
    snapshot.apply(Event::PlaywrightTrace {
        task: other,
        trace: trace.clone(),
    });
    assert_eq!(snapshot.playwright_trace, None);
    let task = snapshot.task.id;
    snapshot.apply(Event::PlaywrightTrace {
        task,
        trace: trace.clone(),
    });
    assert_eq!(snapshot.playwright_trace, Some(trace));
}

/// A task's page follows one try of its task: what it logs while it waits for a slot, the worker
/// it starts on, its artifacts, and how it ends. Events of other tasks change nothing of it but
/// the run.
#[test]
fn a_task_s_page_follows_one_try_of_it() {
    let mut snapshot = TaskSnapshot {
        now: 0,
        run: run(1),
        carried_from: None,
        log_deleted: None,
        artifacts_deleted: None,
        stage: "Test".into(),
        task: run(1).stages[0].tasks[0].clone(),
        worker: None,
        lines: vec![],
        artifacts: vec![],
        failures: vec![],
        playwright_trace: None,
        pipeline: None,
    };
    let task = snapshot.task.id;
    let waiting = LogLine {
        stream: LogStream::Bettertest,
        line: "waiting for a free slot".into(),
    };
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    let events = [
        Event::Log {
            task,
            line: waiting.clone(),
        },
        Event::TaskStarted {
            pipeline: "app".into(),
            run: Uuid::from_u128(1),
            task,
            worker: "http://w:7358".into(),
            at: 5,
        },
        Event::Artifact {
            task,
            artifact: artifact.clone(),
        },
        Event::TaskStarted {
            pipeline: "app".into(),
            run: Uuid::from_u128(1),
            task: Uuid::from_u128(999),
            worker: "http://other:7358".into(),
            at: 6,
        },
        Event::TaskState {
            pipeline: "app".into(),
            run: Uuid::from_u128(1),
            task,
            state: TaskState::Pass,
            at: 9,
        },
    ];
    for event in events {
        snapshot.apply(event);
    }
    assert_eq!(snapshot.lines, [waiting]);
    assert_eq!(snapshot.worker.as_deref(), Some("http://w:7358"));
    assert_eq!(snapshot.artifacts, [artifact]);
    let ended = (
        snapshot.task.state,
        snapshot.task.started,
        snapshot.task.ended,
    );
    assert_eq!(ended, (TaskState::Pass, Some(5), Some(9)));
    assert_eq!(snapshot.run.stages[0].tasks[0], snapshot.task);
}

#[test]
fn workers_stay_sorted_by_url_one_each() {
    let worker = |url: &str, since| Worker {
        url: url.into(),
        info: None,
        since,
        problem: None,
        tasks: vec![],
        stats: None,
        updating: false,
    };
    let mut snapshot = WorkersSnapshot {
        now: 0,
        workers: vec![worker("http://b", 0), worker("http://d", 0)],
    };
    let urls = |s: &WorkersSnapshot| -> Vec<(String, u64)> {
        s.workers.iter().map(|w| (w.url.clone(), w.since)).collect()
    };
    for (url, since) in [
        ("http://c", 1),
        ("http://a", 2),
        ("http://e", 3),
        ("http://d", 4),
    ] {
        snapshot.apply(Event::Worker(Box::new(worker(url, since))));
    }
    let want = [
        ("http://a", 2),
        ("http://b", 0),
        ("http://c", 1),
        ("http://d", 4),
        ("http://e", 3),
    ];
    assert_eq!(urls(&snapshot), want.map(|(u, s)| (u.to_string(), s)));
    snapshot.apply(Event::WorkerForgotten {
        url: "http://c".into(),
    });
    assert_eq!(snapshot.workers.len(), 4);
    assert!(snapshot.workers.iter().all(|w| w.url != "http://c"));
}

/// A task a restart puts back to pending (to run it again) keeps nothing of its last try: the db
/// forgets its worker, times, tests, carried-over result and artifacts, so a page that folds the
/// event has to forget them too, or it shows what a fresh snapshot no longer has.
#[test]
fn a_task_put_back_to_pending_keeps_nothing_of_its_last_try() {
    let mut ran = run(1);
    let earlier = Uuid::from_u128(7);
    ran.stages[0].tasks[0] = TaskRun {
        state: TaskState::Skipped,
        started: Some(5),
        ended: Some(9),
        carried_from: Some(Uuid::from_u128(77)),
        tests: Some(Tests {
            total: 3,
            failed: 0,
        }),
        ..run(1).stages[0].tasks[0].clone()
    };
    let rewound = Event::TaskState {
        pipeline: "app".into(),
        run: Uuid::from_u128(1),
        task: Uuid::from_u128(101),
        state: TaskState::Pending,
        at: 12,
    };
    let mut snapshot = PipelineSnapshot {
        name: "app".into(),
        pipelines: vec!["app".into()],
        pipeline: Err("not needed".into()),
        runs: vec![Arc::new(ran.clone())],
    };
    snapshot.apply(&rewound);
    assert_eq!(*snapshot.runs[0], run(1));

    let mut task = TaskSnapshot {
        now: 0,
        run: ran.clone(),
        carried_from: Some(earlier),
        log_deleted: None,
        artifacts_deleted: None,
        stage: "Test".into(),
        task: ran.stages[0].tasks[0].clone(),
        worker: Some("http://w:7358".into()),
        lines: vec![LogLine {
            stream: LogStream::Stdout,
            line: "the earlier run's log".into(),
        }],
        artifacts: vec![Artifact {
            name: "app.deb".into(),
            size: 3,
        }],
        failures: vec!["select1-1.4".into()],
        playwright_trace: Some("data/f002d325073bf33078459d2b8bf5f2c4b0a846b4.zip".into()),
        pipeline: None,
    };
    task.apply(rewound);
    let again = LogLine {
        stream: LogStream::Bettertest,
        line: "the boss restarted: running this again".into(),
    };
    task.apply(Event::Log {
        task: Uuid::from_u128(101),
        line: again.clone(),
    });
    let fresh = TaskSnapshot {
        now: 0,
        run: run(1),
        carried_from: None,
        log_deleted: None,
        artifacts_deleted: None,
        stage: "Test".into(),
        task: run(1).stages[0].tasks[0].clone(),
        worker: None,
        lines: vec![again],
        artifacts: vec![],
        failures: vec![],
        playwright_trace: None,
        pipeline: None,
    };
    assert_eq!(task, fresh);
}

/// A pipeline page holds the newest RECENT_RUNS runs of its own pipeline, however many start.
#[test]
fn a_page_keeps_only_its_pipelines_newest_runs() {
    let mut snapshot = PipelineSnapshot {
        name: "app".into(),
        pipelines: vec!["app".into(), "web".into()],
        pipeline: Err("not needed".into()),
        runs: vec![],
    };
    for n in 0..RECENT_RUNS as u128 + 5 {
        snapshot.apply(&Event::RunStarted(run(n)));
    }
    let mut web = run(1000);
    web.pipeline = "web".into();
    snapshot.apply(&Event::RunStarted(web));
    let ids: Vec<u128> = snapshot.runs.iter().map(|r| r.id.as_u128()).collect();
    let newest: Vec<u128> = (5..RECENT_RUNS as u128 + 5).rev().collect();
    assert_eq!(ids, newest);
    // A run that fell off the page changes nothing on it.
    let before = snapshot.runs.clone();
    snapshot.apply(&Event::RunFinished {
        pipeline: "app".into(),
        run: Uuid::from_u128(0),
        state: RunState::Pass,
    });
    assert!(
        snapshot
            .runs
            .iter()
            .zip(&before)
            .all(|(a, b)| Arc::ptr_eq(a, b))
    );
}

/// A task page takes the log lines and artifacts of its own task, and of no other.
#[test]
fn a_task_page_takes_only_its_own_tasks_lines_and_artifacts() {
    let mut snapshot = TaskSnapshot {
        now: 0,
        run: run(1),
        carried_from: None,
        log_deleted: None,
        artifacts_deleted: None,
        stage: "Test".into(),
        task: run(1).stages[0].tasks[0].clone(),
        worker: None,
        lines: vec![],
        artifacts: vec![],
        failures: vec![],
        playwright_trace: None,
        pipeline: None,
    };
    let line = |text: &str| LogLine {
        stream: LogStream::Stderr,
        line: text.into(),
    };
    let artifact = Artifact {
        name: "app.deb".into(),
        size: 3,
    };
    for task in [Uuid::from_u128(101), Uuid::from_u128(999)] {
        let said = format!("from {}", task.as_u128());
        snapshot.apply(Event::Log {
            task,
            line: line(&said),
        });
        let artifact = artifact.clone();
        snapshot.apply(Event::Artifact { task, artifact });
    }
    assert_eq!(snapshot.lines, [line("from 101")]);
    assert_eq!(snapshot.artifacts, [artifact]);
    snapshot.apply(Event::RunFinished {
        pipeline: "app".into(),
        run: Uuid::from_u128(1),
        state: RunState::Fail,
    });
    assert_eq!(snapshot.run.state, RunState::Fail);
}

/// The workers a pipedef names by url, sandboxes first: the boss enrolls each.
#[test]
fn a_pipedef_names_its_workers() {
    let task = |name: &str, worker: Option<&str>| Task {
        name: name.into(),
        worker: worker.map(Into::into),
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled: false,
    };
    let sandbox = |worker: Option<&str>| Sandbox {
        worker: worker.map(Into::into),
        labels: vec!["x86".into()],
        image: Some(Image::Name("debian".into())),
        vm: None,
        arch: Some(Arch::Aarch64),
        parallel: false,
    };
    let pipeline = Pipeline {
        stages: vec![
            Stage {
                name: "Build".into(),
                sandbox: None,
                tasks: vec![
                    task("a", Some("http://b:7358")),
                    task("b", None),
                    task("c", None),
                ],
            },
            Stage {
                name: "Deploy".into(),
                sandbox: Some(sandbox(Some("http://a:7358"))),
                // As parse gives it: the stage's worker.
                tasks: vec![task("d", Some("http://a:7358"))],
            },
        ],
        sandboxes: BTreeMap::from([
            ("ARM".to_string(), sandbox(Some("http://c:7358"))),
            ("ANY".to_string(), sandbox(None)),
        ]),
    };
    assert_eq!(
        pipeline.workers(),
        ["http://c:7358", "http://b:7358", "http://a:7358"]
    );
    assert_eq!(Arch::Aarch64.label(), "arm");
    assert_eq!(Arch::X86_64.label(), "x86");
}

#[test]
fn a_task_is_found_by_its_stage_and_name() {
    let mut run = run(1);
    let mut build = run.stages[0].clone();
    build.name = "Build".into();
    build.tasks[0].id = Uuid::from_u128(7);
    run.stages.insert(0, build);
    assert_eq!(
        run.task("Test", "unit").map(|t| t.id),
        Some(Uuid::from_u128(101))
    );
    assert_eq!(
        run.task("Build", "unit").map(|t| t.id),
        Some(Uuid::from_u128(7))
    );
    assert!(run.task("Test", "lint").is_none());
    assert!(run.task("Deploy", "unit").is_none());
}

#[test]
fn a_snapshot_s_runs_come_back_from_the_wire_as_they_were_in_half_the_json() {
    let task = |id: u128, started: Option<u64>, ended: Option<u64>| TaskRun {
        id: Uuid::from_u128(id),
        name: format!("task_{id}"),
        state: TaskState::Pass,
        started,
        ended,
        carried_from: None,
        tests: None,
        disabled: false,
    };
    // Ids counting up from one random id, as the boss makes them, and ids that do not; times
    // going back (tasks of a stage run at once), none at all, and the ends of the clock.
    let base = u128::MAX - 2;
    let mut odd = task(7, Some(u64::MAX), Some(0));
    odd.carried_from = Some(Uuid::from_u128(base));
    odd.tests = Some(Tests {
        total: 1520,
        failed: 3,
    });
    odd.disabled = true;
    let many = (0..30).map(|i| {
        task(
            base.wrapping_add(i),
            Some(1_797_183_309_857 + 3 * i as u64),
            Some(1_797_183_309_860 + 3 * i as u64),
        )
    });
    let mut runs = vec![Arc::new(run(1)), Arc::new(run(2))];
    let first = Arc::make_mut(&mut runs[0]);
    first.commit = Some(Commit {
        sha: "3fe66e3".into(),
        branch: "main".into(),
    });
    first.stages.push(StageRun {
        name: "Build".into(),
        tasks: many
            .chain([odd, task(5, Some(9), None), task(6, None, None)])
            .collect(),
    });
    let snapshot = PipelineSnapshot {
        name: "app".into(),
        pipelines: vec!["app".into()],
        pipeline: Err("broken".into()),
        runs,
    };
    let wire = serde_json::to_string(&snapshot).unwrap();
    let back: PipelineSnapshot = serde_json::from_str(&wire).unwrap();
    assert_eq!(back, snapshot);
    // Enabled tasks leave `disabled` off the wire; a disabled one ends with true.
    assert!(wire.contains("true"));
    assert!(!wire.contains("false"));
    let plain = serde_json::to_string(&snapshot.runs).unwrap();
    let compact = serde_json::to_string(&Part::Pipeline(snapshot)).unwrap();
    assert!(
        compact.len() * 4 < plain.len() * 3,
        "{} of {}",
        compact.len(),
        plain.len()
    );
}

/// Each unit takes over where the one below it would read badly: no "0.0s" for a quick test, no
/// seconds past an hour.
#[test]
fn durations_read_in_the_unit_that_fits() {
    let cases = [
        (0, "0ms"),
        (60, "60ms"),
        (999, "999ms"),
        (1000, "1.0s"),
        (3_450, "3.4s"),
        (9_999, "9.9s"),
        (10_000, "10s"),
        (59_999, "59s"),
        (60_000, "1m 00s"),
        (83_000, "1m 23s"),
        (3_599_999, "59m 59s"),
        (3_600_000, "1h 00m"),
        (3_720_000, "1h 02m"),
        (100 * 3_600_000, "100h 00m"),
        (u64::MAX, "5124095576030h 25m"),
    ];
    for (ms, said) in cases {
        assert_eq!(duration(ms), said, "{ms} ms");
    }
}

/// A disk is low under 15% free, or under 20 GiB once 15% would be more; a worker that has not
/// measured (all zeros) is never low.
#[test]
fn a_disk_is_low_under_15_percent_or_20_gib() {
    const GIB: u64 = 1 << 30;
    let low = |total, available| {
        let stats = WorkerStats {
            disk_total: total,
            disk_available: available,
            ..WorkerStats::default()
        };
        stats.disk_low()
    };
    assert!(!low(0, 0));
    assert!(low(100 * GIB, 15 * GIB - 1));
    assert!(!low(100 * GIB, 15 * GIB));
    assert!(low(1000 * GIB, 20 * GIB - 1));
    assert!(!low(1000 * GIB, 20 * GIB));
    assert!(!low(1000 * GIB, 100 * GIB));
    assert!(!low(u64::MAX, u64::MAX / 2));
    assert!(low(u64::MAX, 20 * GIB - 1));
}

/// Artifact names go into paths and urls as they are, so only plain ones pass: nothing hidden,
/// no separators, nothing that climbs out.
#[test]
fn only_plain_artifact_names_are_valid() {
    for good in [
        "app.deb",
        "report.html",
        "a",
        "x86_64-app_1.2.tar.gz",
        "a..b",
        "-v",
    ] {
        assert!(valid_artifact_name(good), "{good}");
    }
    for bad in [
        "", ".", "..", ".hidden", "a/b", "../x", "a\\b", "a b", "a%2fb", "café", "a\nb", "a?b",
    ] {
        assert!(!valid_artifact_name(bad), "{bad:?}");
    }
}

/// Ids and commits are cut the way git cuts them, and a sha shorter than that stays whole.
#[test]
fn run_ids_and_commits_read_short() {
    let id = Uuid::parse_str("6dfde7a1-0000-4000-8000-000000000000").unwrap();
    assert_eq!(short_id(id), "6dfde7");
    let commit = |sha: &str| Commit {
        sha: sha.into(),
        branch: "main".into(),
    };
    assert_eq!(commit("3fe66e3c0ffee").label(), "main @ 3fe66e3");
    assert_eq!(commit("3fe").label(), "main @ 3fe");
}

/// Logged out, the answer says to log in; logged in, who has what, and what it needs.
#[test]
fn a_refusal_says_what_to_do() {
    let me = |logged_in| Me {
        name: "intern".into(),
        role: Role::Read,
        logged_in,
    };
    assert_eq!(
        me(false).refused(Role::Write),
        "log in to do this: it needs write access"
    );
    assert_eq!(
        me(true).refused(Role::Admin),
        "intern has read access, and this needs admin"
    );
}

/// Each role may do all the one before it may, and each state sorts by how much it needs a look.
#[test]
fn roles_and_states_sort_as_they_matter() {
    assert!(Role::None < Role::Read && Role::Read < Role::Write && Role::Write < Role::Admin);
    let mut states = [
        TaskState::Pass,
        TaskState::Skipped,
        TaskState::Pending,
        TaskState::Running,
        TaskState::Fail,
    ];
    states.sort();
    assert_eq!(
        states,
        [
            TaskState::Fail,
            TaskState::Running,
            TaskState::Pending,
            TaskState::Skipped,
            TaskState::Pass,
        ]
    );
    let over: Vec<bool> = states.iter().map(|s| s.is_over()).collect();
    assert_eq!(over, [true, false, false, true, true]);
}

/// The names the db and CSS use are the ones the wire uses, and each reads back as itself.
#[test]
fn names_are_the_wire_s_and_read_back() {
    fn check<T: Serialize + PartialEq + std::fmt::Debug + Copy>(
        all: &[T],
        name: fn(T) -> &'static str,
        parse: fn(&str) -> Option<T>,
    ) {
        for &value in all {
            let wire = serde_json::to_string(&value).unwrap();
            assert_eq!(wire, format!("\"{}\"", name(value)));
            assert_eq!(parse(name(value)), Some(value));
        }
        assert_eq!(parse("nonsense"), None);
        assert_eq!(parse(""), None);
    }
    check(&[Arch::X86_64, Arch::Aarch64], Arch::as_str, Arch::parse);
    let roles = [Role::None, Role::Read, Role::Write, Role::Admin];
    check(&roles, Role::as_str, Role::parse);
    let states = [
        TaskState::Pending,
        TaskState::Running,
        TaskState::Pass,
        TaskState::Fail,
        TaskState::Skipped,
    ];
    check(&states, TaskState::as_str, TaskState::parse);
    let runs = [RunState::Running, RunState::Pass, RunState::Fail];
    check(&runs, RunState::as_str, RunState::parse);
    let streams = [LogStream::Stdout, LogStream::Stderr, LogStream::Bettertest];
    check(&streams, LogStream::as_str, LogStream::parse);
    assert_eq!(Role::parse("Admin"), None);
    assert_eq!(Arch::X86_64.label(), "x86");
    assert_eq!(Arch::Aarch64.label(), "arm");
}

/// An image is a name or a tarball's url as a plain string, an artifact as an object, and either
/// reads back as it was.
#[test]
fn an_image_is_a_name_or_an_artifact_on_the_wire() {
    let name = Image::Name("debian:trixie".into());
    let artifact = Image::Artifact(ArtifactImage {
        stage: "Build".into(),
        task: "app_image".into(),
        name: "app.tar".into(),
    });
    assert_eq!(serde_json::to_string(&name).unwrap(), "\"debian:trixie\"");
    let wire = serde_json::to_string(&artifact).unwrap();
    assert_eq!(
        wire,
        r#"{"stage":"Build","task":"app_image","name":"app.tar"}"#
    );
    for image in [name, artifact] {
        let wire = serde_json::to_string(&image).unwrap();
        assert_eq!(serde_json::from_str::<Image>(&wire).unwrap(), image);
    }
    let url = Image::Name("https://example.com/app.tar".into());
    assert_eq!(url.to_string(), "https://example.com/app.tar");
    let artifact: Image =
        serde_json::from_str(r#"{"stage":"Build","task":"app_image","name":"app.tar"}"#).unwrap();
    assert_eq!(artifact.to_string(), "artifact app.tar of Build.app_image");
    // An object missing a field is no image, rather than a name.
    assert!(serde_json::from_str::<Image>(r#"{"stage":"Build"}"#).is_err());
}

/// A pipedef of an older boss, with no `disabled`, reads as every task enabled.
#[test]
fn a_task_without_disabled_is_enabled() {
    let task: Task = serde_json::from_str(
        r#"{"name":"unit","worker":null,"labels":["x86"],"image":null,"vm":null,"arch":null,
            "timeout":null,"sandbox":null,"needs":[],"secrets":[]}"#,
    )
    .unwrap();
    assert!(!task.disabled);
}

/// A stage counts as done when each task passed, or was disabled and skipped. A task that failed or
/// was skipped for a failure, or one disabled that ran and failed, holds it back.
#[test]
fn a_task_is_settled_when_it_passed_or_was_disabled_and_skipped() {
    let task = |disabled| Task {
        name: "unit".into(),
        worker: None,
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: None,
        needs: vec![],
        secrets: vec![],
        disabled,
    };
    let ran = |state| TaskRun {
        state,
        ..TaskRun::pending(Uuid::nil(), "unit".into())
    };
    for disabled in [false, true] {
        assert!(task(disabled).settled(&ran(TaskState::Pass)));
        assert!(!task(disabled).settled(&ran(TaskState::Fail)));
        assert!(!task(disabled).settled(&ran(TaskState::Pending)));
        assert!(!task(disabled).settled(&ran(TaskState::Running)));
    }
    assert!(!task(false).settled(&ran(TaskState::Skipped)));
    assert!(task(true).settled(&ran(TaskState::Skipped)));
}

/// A task's runtime counts up from its start while it runs, stops at its end, and is none before it
/// starts. A clock that went back reads as no time, never as a wrapped one.
#[test]
fn a_task_s_runtime_counts_while_it_runs_and_stops_at_its_end() {
    let task = |state, started, ended| TaskRun {
        state,
        started,
        ended,
        ..TaskRun::pending(Uuid::nil(), "unit".into())
    };
    assert_eq!(task(TaskState::Pending, None, None).runtime(5_000), None);
    assert_eq!(
        task(TaskState::Running, Some(1_000), None).runtime(5_000),
        Some(4_000)
    );
    assert_eq!(
        task(TaskState::Pass, Some(1_000), Some(3_000)).runtime(5_000),
        Some(2_000)
    );
    // Skipped without starting: no time at all.
    assert_eq!(
        task(TaskState::Skipped, None, Some(3_000)).runtime(5_000),
        None
    );
    // A task that has ended but whose end the page has not heard of yet.
    assert_eq!(
        task(TaskState::Fail, Some(1_000), None).runtime(5_000),
        None
    );
    assert_eq!(
        task(TaskState::Running, Some(9_000), None).runtime(5_000),
        Some(0)
    );
}

/// What an event is about: a run's events name it, a task's name the task, and the workers' and
/// the pipelines' name neither.
#[test]
fn an_event_names_the_run_and_the_task_it_is_about() {
    let (run_id, task) = (Uuid::from_u128(1), Uuid::from_u128(101));
    let pipeline = || "app".to_string();
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "hi".into(),
    };
    let cases = [
        (Event::RunStarted(run(1)), Some(("app", run_id)), None),
        (
            Event::TaskStarted {
                pipeline: pipeline(),
                run: run_id,
                task,
                worker: "http://w:7358".into(),
                at: 1,
            },
            Some(("app", run_id)),
            Some(task),
        ),
        (
            Event::TaskState {
                pipeline: pipeline(),
                run: run_id,
                task,
                state: TaskState::Pass,
                at: 2,
            },
            Some(("app", run_id)),
            Some(task),
        ),
        (
            Event::TaskTests {
                pipeline: pipeline(),
                run: run_id,
                task,
                tests: Tests {
                    total: 1,
                    failed: 0,
                },
                failures: vec![],
            },
            Some(("app", run_id)),
            Some(task),
        ),
        (
            Event::RunFinished {
                pipeline: pipeline(),
                run: run_id,
                state: RunState::Pass,
            },
            Some(("app", run_id)),
            None,
        ),
        (Event::Log { task, line }, None, Some(task)),
        (
            Event::Artifact {
                task,
                artifact: Artifact {
                    name: "app.deb".into(),
                    size: 3,
                },
            },
            None,
            Some(task),
        ),
        (
            Event::PlaywrightTrace {
                task,
                trace: "data/1.zip".into(),
            },
            None,
            Some(task),
        ),
        (Event::PipelinesChanged, None, None),
        (Event::Worker(Box::default()), None, None),
        (
            Event::WorkerForgotten {
                url: "http://w:7358".into(),
            },
            None,
            None,
        ),
    ];
    for (event, about, task) in cases {
        assert_eq!(event.run(), about, "{event:?}");
        assert_eq!(event.task(), task, "{event:?}");
    }
}

/// A run ends in the state its last event says, and a task finds its stage by its id.
#[test]
fn a_run_finishes_and_locates_its_tasks() {
    let mut run = run(1);
    run.apply(&Event::RunFinished {
        pipeline: "app".into(),
        run: Uuid::from_u128(1),
        state: RunState::Fail,
    });
    assert_eq!(run.state, RunState::Fail);
    assert_eq!(run.locate(Uuid::from_u128(101)), Some(("Test", "unit")));
    assert_eq!(run.locate(Uuid::from_u128(1)), None);
    let names: Vec<&str> = run.tasks().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["unit"]);
}

/// A snapshot with no runs, and runs with no stages or a stage with no tasks, travel too.
#[test]
fn an_empty_snapshot_comes_back_from_the_wire() {
    let mut bare = run(1);
    bare.stages = vec![];
    let mut empty_stage = run(2);
    empty_stage.stages[0].tasks.clear();
    for runs in [vec![], vec![Arc::new(bare), Arc::new(empty_stage)]] {
        let snapshot = PipelineSnapshot {
            name: "app".into(),
            pipelines: vec![],
            pipeline: Ok(Arc::new(Pipeline {
                stages: vec![],
                sandboxes: BTreeMap::new(),
            })),
            runs,
        };
        let wire = serde_json::to_string(&snapshot).unwrap();
        assert_eq!(
            serde_json::from_str::<PipelineSnapshot>(&wire).unwrap(),
            snapshot
        );
    }
}
