// Tests of view.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use uuid::Uuid;
use yew::virtual_dom::VNode;

// Yew has no to-string for a virtual dom outside the browser, so this renders the subset we use.
fn to_html(node: &Html) -> String {
    match node {
        VNode::VTag(tag) => {
            let name = tag.tag();
            let mut s = format!("<{name}");
            for (k, v) in tag.attributes.iter() {
                s.push_str(&format!(r#" {k}="{v}""#));
            }
            // Yew keeps an input's value apart from its attributes.
            if let Some(value) = tag.value() {
                s.push_str(&format!(r#" value="{value}""#));
            }
            s.push('>');
            if let Some(children) = tag.children() {
                s.push_str(&to_html(children));
            }
            s.push_str(&format!("</{name}>"));
            s
        }
        VNode::VText(text) => text.text.to_string(),
        VNode::VList(list) => list.iter().map(to_html).collect(),
        _ => String::new(),
    }
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// A grid 1000px wide, its names flat.
fn wide() -> GridLayout {
    GridLayout {
        names: Tilt::default(),
        width: 1000.0,
    }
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
    }
}

fn pipeline() -> Pipeline {
    Pipeline {
        tasks: vec![task("compile"), task("unit"), task("e2e")],
        sandboxes: Default::default(),
        groups: Default::default(),
    }
}

#[test]
fn grid_matches_tasks_by_name() {
    // The header is the pipedef as it is now. The run's row is the pipedef that run ran: no e2e.
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Running,
        tasks: vec![
            TaskRun {
                id: id(2),
                name: "compile".into(),
                state: TaskState::Pass,
                started: None,
                ended: None,
                carried_from: None,
                disabled: false,
            },
            TaskRun {
                id: id(3),
                name: "unit".into(),
                state: TaskState::Running,
                started: None,
                ended: None,
                carried_from: None,
                disabled: false,
            },
        ],
        commit: None,
    };
    assert_eq!(
        to_html(&grid(
            &pipeline(),
            &wide(),
            html! { <div></div> },
            &NodeRef::default()
        )),
        concat!(
            r#"<div role="table" class="grid"><div role="row" class="head"><div role="columnheader" class="run"></div>"#,
            r#"<div role="columnheader" class="task"><span>compile</span></div>"#,
            r#"<div role="columnheader" class="task"><span>unit</span></div>"#,
            r#"<div role="columnheader" class="task"><span>e2e</span></div></div>"#,
            r#"<div></div></div>"#,
        )
    );
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run running" role="rowheader"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="2"><a class="cell pass" href="/task/00000000-0000-0000-0000-000000000002" title="compile: pass" draggable="false"></a>"#,
            // The running task pulses, and stands for the run on a phone.
            r#"<a class="cell running most" href="/task/00000000-0000-0000-0000-000000000003" title="unit: running" draggable="false"></a></div>"#,
        )
    );
}

/// A branch run's row is its own tasks, not empty slots of the pipedef as it is now, and a
/// disabled task of that run is a skipped link, not a missing column.
#[test]
fn a_run_draws_the_pipedef_it_ran() {
    let master = Pipeline {
        tasks: vec![task("python_a"), task("python_b"), task("shared")],
        sandboxes: Default::default(),
        groups: Default::default(),
    };
    let branch = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![
            TaskRun {
                id: id(2),
                name: "rust_a".into(),
                state: TaskState::Pass,
                ..TaskRun::default()
            },
            TaskRun {
                id: id(3),
                name: "shared".into(),
                state: TaskState::Pass,
                ..TaskRun::default()
            },
            TaskRun {
                id: id(4),
                name: "rust_off".into(),
                state: TaskState::Skipped,
                disabled: true,
                ..TaskRun::default()
            },
        ],
        commit: None,
    };
    let html = to_html(&grid(&master, &wide(), html! {}, &NodeRef::default()));
    // The header still names master's tasks, which New Run would start.
    assert!(html.contains(">python_a</span>"));
    assert!(html.contains(">python_b</span>"));
    assert!(!html.contains(">rust_a</span>"));
    let row = run_row(&branch, Packing::Cells);
    assert!(row.contains(r#"title="rust_a: pass""#));
    assert!(row.contains(r#"title="shared: pass""#));
    assert!(row.contains(r#"title="rust_off: skipped""#));
    assert!(row.contains(r#"href="/task/00000000-0000-0000-0000-000000000004""#));
    assert!(!row.contains("python_a"));
    assert!(!row.contains("python_b"));
    assert_eq!(row.matches(r#"href="/task/"#).count(), 3);
}

/// Tilted, the names stand as tall as they need, all at one angle. Where the tasks are packed there
/// are none: none could stand over its own task.
#[test]
fn a_grid_names_its_tasks_where_they_are_wide_enough() {
    let head = |width| {
        let names = Tilt {
            sine: 0.6,
            height: 84.0,
        };
        let layout = GridLayout { names, width };
        to_html(&grid(&pipeline(), &layout, html! {}, &NodeRef::default()))
    };
    assert_eq!(
        head(72.0),
        concat!(
            r#"<div role="table" class="grid"><div role="row" style="height: 84px" class="head tilted"><div role="columnheader" class="run"></div>"#,
            r#"<div role="columnheader" class="task"><span style="transform: rotate(asin(-0.60000))">compile</span></div>"#,
            r#"<div role="columnheader" class="task"><span style="transform: rotate(asin(-0.60000))">unit</span></div>"#,
            r#"<div role="columnheader" class="task"><span style="transform: rotate(asin(-0.60000))">e2e</span></div>"#,
            r#"</div></div>"#,
        )
    );
    assert!(!head(71.0).contains("<span"));
}

/// On a phone a run is one cell: the task most in need of a look stands for it, in its color (the
/// link's class), and the link opens it. A failure before anything running, running before pending,
/// pending before cancelled (cut short, so started), cancelled before passed, passed before skipped
/// (disabled, or never reached), the first of equals; a run with no tasks is empty. A skipped task
/// that never ran says nothing of how the rest went: before passed, the disabled task every
/// soundslurp run skips painted each passing run gray on a phone.
#[test]
fn one_task_stands_for_a_run_on_a_phone() {
    use TaskState::*;
    // The tooltip of the cell a phone shows (`most`), which names the task it opens, and its
    // classes but that one.
    let picked = |states: &[TaskState], packing| {
        let tasks = (states.iter().enumerate())
            .map(|(t, state)| TaskRun {
                id: id(t as u128 + 2),
                name: format!("t{t}"),
                state: *state,
                ..TaskRun::default()
            })
            .collect();
        let run = Run {
            id: id(1),
            pipeline: "app".into(),
            state: RunState::Running,
            tasks,
            commit: None,
        };
        let row = run_row(&run, packing);
        let cell = (row.split('<'))
            .find(|element| element.contains(" most\""))
            .unwrap_or_default();
        let between = |from: &str, to: &str| {
            let rest = cell.split(from).nth(1).unwrap_or_default();
            rest.split(to).next().unwrap_or_default().to_string()
        };
        (between(r#"title=""#, "\""), between(r#"class=""#, " most"))
    };
    for (states, title, class) in [
        (
            vec![Pass, Skipped, Running, Fail, Pending, Fail],
            "t3: fail",
            "cell fail",
        ),
        (vec![Pass, Pending, Running], "t2: running", "cell running"),
        (vec![Pass, Skipped, Pending], "t2: pending", "cell pending"),
        (vec![Pass, Skipped], "t0: pass", "cell pass"),
        (vec![Skipped, Pass, Skipped], "t1: pass", "cell pass"),
        (vec![], "", ""),
    ] {
        for packing in [Packing::Cells, Packing::Summary] {
            let want = (title.to_string(), class.to_string());
            assert_eq!(picked(&states, packing), want, "{states:?} {packing:?}");
        }
    }
}

/// A failed run names what failed after its cells, across the task columns: on a phone a run
/// cannot name its tasks, and the failed cell alone said nothing of which it was (the 12/7 QA).
#[test]
fn a_failed_run_names_what_failed() {
    let task = |n: u128, name: &str, state| TaskRun {
        id: id(n),
        name: name.into(),
        state,
        started: None,
        ended: None,
        carried_from: None,
        disabled: false,
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Fail,
        tasks: vec![
            task(2, "compile", TaskState::Pass),
            task(3, "unit", TaskState::Fail),
            task(4, "e2e<b>", TaskState::Fail),
        ],
        commit: None,
    };
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run fail" role="rowheader"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="3"><a class="cell pass" href="/task/00000000-0000-0000-0000-000000000002" title="compile: pass" draggable="false"></a>"#,
            r#"<a class="cell fail most" href="/task/00000000-0000-0000-0000-000000000003" title="unit: fail" draggable="false"></a><a class="cell fail" href="/task/00000000-0000-0000-0000-000000000004" title="e2e&lt;b&gt;: fail" draggable="false"></a></div>"#,
            r#"<div class="failed" role="cell">unit, e2e&lt;b&gt;</div>"#,
        )
    );
}

/// The angle names lie at, in degrees.
fn angle(tilt: Tilt) -> f64 {
    tilt.sine.asin().to_degrees()
}

#[test]
fn names_lie_as_flat_as_they_can() {
    // Every name fits its column: flat.
    let flat = label_layout(200.0, &[60.0, 90.0], 24.0);
    assert_eq!((flat.sine, flat.height), (0.0, 0.0));
    // One does not: all tilt, by the angle that leaves neighbours half a line clear across, 36px
    // over 100.
    let tilt = label_layout(400.0, &[60.0, 150.0, 10.0, 10.0], 24.0);
    assert!((angle(tilt) - 21.1).abs() < 0.1, "{}", angle(tilt));
    assert_eq!(tilt.height, 81.0);
    // Narrower columns stand them up more.
    let narrow = label_layout(
        400.0,
        &[60.0, 150.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0],
        24.0,
    );
    assert!((angle(narrow) - 46.1).abs() < 0.1, "{}", angle(narrow));
    // Columns narrower than the spacing stand the names upright.
    assert_eq!(label_layout(20.0, &[150.0], 24.0).sine, 1.0);
    // Each name has the room from the middle of its column, where it rises, to the grid's right
    // edge. One near that edge tilts them all further, to stay inside the grid.
    let edge = label_layout(200.0, &[60.0, 150.0], 24.0);
    assert!((angle(edge) - 72.1).abs() < 0.1, "{}", angle(edge));
    // No names, or hidden ones (on a phone), lie flat.
    assert_eq!(label_layout(300.0, &[], 0.0).sine, 0.0);
    assert_eq!(label_layout(300.0, &[0.0; 6], 0.0).sine, 0.0);
}

#[test]
fn runs_show_their_commit() {
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![],
        commit: Some(Commit {
            sha: "3fe66e3c0ffee".into(),
            branch: "main".into(),
        }),
    };
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run pass" role="rowheader" title="main @ 3fe66e3"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            // No tasks yet.
            r#"<div class="tasks" role="cell" aria-colspan="0"></div>"#,
        )
    );
    // A branch name is anyone's: the row's HTML holds it as text.
    let branch = Run {
        commit: Some(Commit {
            sha: "3fe66e3c0ffee".into(),
            branch: r#"x"><script>&"#.into(),
        }),
        ..run.clone()
    };
    assert_eq!(
        run_row(&branch, Packing::Cells),
        concat!(
            r#"<div class="run pass" role="rowheader" title="x&quot;&gt;&lt;script&gt;&amp; @ 3fe66e3"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="0"></div>"#,
        )
    );
    let compile = TaskRun {
        id: id(2),
        name: "compile".into(),
        state: TaskState::Pass,
        started: None,
        ended: None,
        carried_from: None,
        disabled: false,
    };
    // The path is pipeline, run and task: the commit is a fact beside the worker, and a
    // pass, the usual end, goes unsaid (the 12/7 QA found the path in three lines at 390px).
    let path = concat!(
        r#"<a href="/pipeline/app">app</a><span class="run"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></span>"#,
        r#"<span>compile"#,
    );
    let crumbs = to_html(&task_crumbs(&run, &compile));
    assert_eq!(crumbs, format!("{path}</span>"));
    assert_eq!(
        to_html(&commit(&run)),
        r#"<span class="commit">main @ 3fe66e3</span>"#
    );
    // Any other state shares its name's crumb, so it never starts a line of the path, a word of its
    // own after the name: the 12/20 QA read "build_imagepending", the margin between them no text.
    let failed = TaskRun {
        state: TaskState::Fail,
        ..compile
    };
    assert_eq!(
        to_html(&task_crumbs(&run, &failed)),
        format!(r#"{path} <span class="state fail">fail</span></span>"#)
    );
}

#[test]
fn task_page_names_the_worker() {
    let mut task = TaskRun {
        id: id(2),
        name: "compile".into(),
        state: TaskState::Pending,
        started: None,
        ended: None,
        carried_from: None,
        disabled: false,
    };
    assert_eq!(to_html(&task_facts(None, &task, 0)), "");
    task.state = TaskState::Running;
    task.started = Some(1_000_000);
    assert_eq!(
        to_html(&task_facts(Some("http://worker-a:7358"), &task, 1_042_500)),
        concat!(
            r#"<span class="worker">on worker-a:7358</span>"#,
            r#"<span class="runtime running">42s</span>"#,
        )
    );
}

#[test]
fn task_page_runtime_takes_the_color_of_the_task_state() {
    let task = |state, started, ended| TaskRun {
        id: id(2),
        name: "compile".into(),
        state,
        started,
        ended,
        carried_from: None,
        disabled: false,
    };
    let runtime = |task: &TaskRun| {
        let html = to_html(&task_facts(None, task, 1_042_500));
        html.trim_start_matches("<span class=\"runtime ")
            .split('"')
            .next()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        runtime(&task(TaskState::Pass, Some(1_000_000), Some(1_042_000))),
        "pass"
    );
    assert_eq!(
        runtime(&task(TaskState::Fail, Some(1_000_000), Some(1_042_000))),
        "fail"
    );
    assert_eq!(
        runtime(&task(TaskState::Running, Some(1_000_000), None)),
        "running"
    );
    // Cut short by a cancel: cancelled, not skipped.
    assert_eq!(
        runtime(&task(TaskState::Skipped, Some(1_000_000), Some(1_042_000))),
        "cancelled"
    );
    // Never started: no time at all.
    assert_eq!(
        to_html(&task_facts(
            None,
            &task(TaskState::Skipped, None, Some(1)),
            0
        )),
        ""
    );
}

#[test]
fn finished_tasks_keep_their_runtime() {
    let compile = TaskRun {
        id: id(2),
        name: "compile".into(),
        state: TaskState::Fail,
        started: Some(1_000_000),
        ended: Some(1_083_000),
        carried_from: None,
        disabled: false,
    };
    // However late the page looks.
    assert_eq!(
        to_html(&task_facts(Some("http://worker:7358"), &compile, 9_000_000)),
        concat!(
            r#"<span class="worker">on worker:7358</span>"#,
            r#"<span class="runtime fail">1m 23s</span>"#,
        )
    );
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Fail,
        tasks: vec![compile],
        commit: None,
    };
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run fail" role="rowheader"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="1"><a class="cell fail most" href="/task/00000000-0000-0000-0000-000000000002" title="compile: fail in 1m 23s" draggable="false"></a></div>"#,
            r#"<div class="failed" role="cell">compile</div>"#,
        )
    );
}

/// A task a cancel cut short ran, and its log says why it stopped: its cell opens it, and its cell
/// and its page call it cancelled, as the run's results do (the 12/17 QA found it "skipped", and no
/// link). It keeps a skipped task's look.
#[test]
fn a_cut_short_task_is_cancelled_and_a_link() {
    let packages = TaskRun {
        id: id(2),
        name: "packages".into(),
        state: TaskState::Skipped,
        started: Some(1_000),
        ended: Some(337_000),
        carried_from: None,
        disabled: false,
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Fail,
        tasks: vec![packages.clone()],
        commit: None,
    };
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run fail" role="rowheader"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="1"><a class="cell skipped most" href="/task/00000000-0000-0000-0000-000000000002" title="packages: cancelled in 5m 36s" draggable="false"></a></div>"#,
        )
    );
    assert_eq!(
        to_html(&task_crumbs(&run, &packages)),
        concat!(
            r#"<a href="/pipeline/app">app</a><span class="run"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></span>"#,
            r#"<span>packages <span class="state cancelled">cancelled</span></span>"#,
        )
    );
}

#[test]
fn skipped_tasks_are_no_link() {
    let compile = TaskRun {
        id: id(2),
        name: "compile".into(),
        state: TaskState::Skipped,
        started: None,
        ended: None,
        carried_from: None,
        disabled: false,
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Fail,
        tasks: vec![compile],
        commit: None,
    };
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run fail" role="rowheader"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="1"><span class="cell skipped most"></span></div>"#,
        )
    );
}

#[test]
fn a_skipped_disabled_task_is_a_link_to_its_page() {
    let compile = TaskRun {
        id: id(2),
        name: "compile".into(),
        state: TaskState::Skipped,
        started: None,
        ended: None,
        carried_from: None,
        disabled: true,
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![compile],
        commit: None,
    };
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run pass" role="rowheader"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="1"><a class="cell skipped most" href="/task/00000000-0000-0000-0000-000000000002" title="compile: skipped" draggable="false"></a></div>"#,
        )
    );
}

/// Any task can be restarted, whatever became of it. A failed task's own restart is the one to
/// press, and so is a disabled one's a normal run skipped: that is how it is run.
#[test]
fn restart_buttons_offer_the_task_and_the_run() {
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Fail,
        tasks: vec![],
        commit: None,
    };
    let restart = |state, disabled, started| {
        let task = TaskRun {
            name: "unit".into(),
            state,
            disabled,
            started,
            ..TaskRun::default()
        };
        to_html(&restart_buttons(&run, &task, &Callback::noop()))
    };
    let plain = concat!(
        r#"<span role="group" aria-label="Restart" class="restart">Restart"#,
        r#"<button>Task</button><button>Run</button></span>"#
    );
    let primary = plain.replace("<button>Task", r#"<button class="primary">Task"#);
    assert_eq!(restart(TaskState::Pass, false, Some(1)), plain);
    assert_eq!(restart(TaskState::Fail, false, Some(1)), primary);
    // A task it needs failed, so it never ran.
    assert_eq!(restart(TaskState::Skipped, false, None), plain);
    assert_eq!(restart(TaskState::Skipped, true, None), primary);
}

/// Play is Restart Task of a skipped disabled task, drawn where its log would be.
#[test]
fn play_kicks_a_skipped_disabled_task() {
    let html = to_html(&play_button(
        "/api/restart/run/x86".into(),
        &Callback::noop(),
    ));
    assert_eq!(
        html,
        concat!(
            r#"<button title="Play" aria-label="Play" class="play primary">"#,
            r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 19.5V4.5L20 12L8 19.5Z"></path></svg>"#,
            r#"</button>"#,
        )
    );
}

#[test]
fn carried_over_tasks_say_where_from() {
    let task = TaskRun {
        id: id(5),
        name: "unit".into(),
        state: TaskState::Pass,
        started: None,
        ended: None,
        carried_from: Some(id(4)),
        disabled: false,
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![task.clone()],
        commit: None,
    };
    assert_eq!(
        run_row(&run, Packing::Cells),
        concat!(
            r#"<div class="run pass" role="rowheader"><a href="/pipeline/app?run=00000000-0000-0000-0000-000000000001">000000</a></div>"#,
            r#"<div class="tasks" role="cell" aria-colspan="1"><a class="cell pass carried most" href="/task/00000000-0000-0000-0000-000000000005" title="unit: pass, carried over" draggable="false"></a></div>"#,
        )
    );
    assert_eq!(
        to_html(&carried(&task, Some(Uuid::from_u128(0x6dfde7 << 104)))),
        concat!(
            r#"<p class="note">Carried over from run "#,
            r#"<a href="/task/00000000-0000-0000-0000-000000000004">6dfde7</a>"#,
            r#".</p>"#,
        )
    );
}

#[test]
fn retention_says_what_it_deleted() {
    let mut task = TaskRun {
        id: id(2),
        name: "compile".into(),
        state: TaskState::Pass,
        started: Some(1_000),
        ended: Some(2_000),
        carried_from: None,
        disabled: false,
    };
    let mut snapshot = TaskSnapshot {
        playwright_trace: None,
        now: 0,
        run: Run {
            id: id(1),
            pipeline: "app".into(),
            state: RunState::Pass,
            tasks: vec![task.clone()],
            commit: None,
        },
        carried_from: None,
        log_deleted: None,
        artifacts_deleted: None,
        task: task.id,
        worker: None,
        lines: vec![],
        artifacts: vec![],
    };
    assert_eq!(to_html(&retention_note(&snapshot, &task)), "");
    snapshot.log_deleted = Some(9_000);
    snapshot.artifacts_deleted = Some(9_000);
    assert_eq!(
        to_html(&retention_note(&snapshot, &task)),
        concat!(
            r#"<p class="note">Retention deleted this task's log and artifacts. "#,
            r#"<a href="/settings">Settings</a> say how long they are kept.</p>"#,
        )
    );
    // A task that never started had no log, so there is none to have deleted.
    task.started = None;
    snapshot.artifacts_deleted = None;
    assert_eq!(to_html(&retention_note(&snapshot, &task)), "");
}

#[test]
fn settings_show_days_or_forever() {
    let settings = Settings {
        artifact_days: Some(30),
        log_days: None,
    };
    let refs = (NodeRef::default(), NodeRef::default());
    assert_eq!(
        to_html(&super::settings(
            &settings,
            &refs.0,
            &refs.1,
            Callback::noop()
        )),
        concat!(
            r#"<form class="settings">"#,
            r#"<label>Keep artifacts for <input type="number" min="1" max="36500" placeholder="forever" value="30"></input> days</label>"#,
            r#"<label>Keep logs for <input type="number" min="1" max="36500" placeholder="forever" value=""></input> days</label>"#,
            r#"<p class="hint">Counted from when each task ends.</p>"#,
            r#"<button type="submit" class="primary">Save</button></form>"#,
        )
    );
}

#[test]
fn durations_read_like_stopwatches() {
    assert_eq!(duration(0), "0ms");
    assert_eq!(duration(60), "60ms");
    assert_eq!(duration(999), "999ms");
    assert_eq!(duration(1_000), "1.0s");
    assert_eq!(duration(3_456), "3.4s");
    assert_eq!(duration(42_000), "42s");
    assert_eq!(duration(83_000), "1m 23s");
    assert_eq!(duration(3_600_000 + 120_000), "1h 02m");
}

#[test]
fn log_lines_keep_their_stream() {
    let lines = vec![
        LogLine {
            stream: LogStream::Bettertest,
            line: "starting container debian".into(),
        },
        LogLine {
            stream: LogStream::Stderr,
            line: "oops".into(),
        },
    ];
    assert_eq!(
        to_html(&log_lines(&lines)),
        r#"<div class="bettertest">starting container debian</div><div class="stderr">oops</div>"#
    );
}

/// The first line naming each test the task failed is marked, the page opens at the first, and
/// the lines around it keep their block and their line breaks.
#[test]
fn an_empty_log_draws_no_line() {
    assert_eq!(to_html(&log_lines(&[])), "");
}

/// A run that was cancelled says so at the head of its line, and the run before it, compared
/// against, says it too, whether or not a task had failed before the cancel. A run that failed for
/// a task, and so skipped the rest, was not cancelled.
#[test]
fn a_cancelled_run_says_so() {
    let task = |n: u128, name: &str, state, started: Option<u64>| TaskRun {
        id: id(n),
        name: name.into(),
        state,
        started,
        ended: started.map(|at| at + 2_000),
        carried_from: None,
        disabled: false,
    };
    let cancelled = Run {
        id: id(1),
        pipeline: "sqlite".into(),
        state: RunState::Fail,
        tasks: vec![
            task(2, "quick", TaskState::Pass, Some(1_000)),
            task(3, "walthread", TaskState::Skipped, Some(1_000)),
            task(4, "round1", TaskState::Skipped, None),
        ],
        commit: None,
    };
    let html = to_html(&results(
        &cancelled,
        Some(&cancelled),
        &Callback::noop(),
        html! {},
        None,
    ));
    let totals = html.split("<table").next();
    let link = r#"<a href="/pipeline/sqlite?run=00000000-0000-0000-0000-000000000001">000000</a>"#;
    assert_eq!(
        totals,
        Some(
            [
                r#"<p class="totals"><span class="state run-cancelled">run cancelled</span>"#,
                r#"<span>1 of 3 tasks passed</span><span class="state cancelled">1 cancelled</span>"#,
                r#"<span class="state skipped">1 skipped</span><span>took 2.0s</span></p>"#,
                r#"<p class="totals previous"><span>Previous run "#,
                link,
                r#"</span><span class="state run-cancelled">run cancelled</span>"#,
                r#"<span>1 of 3 tasks passed</span><span>took 2.0s</span></p>"#,
            ]
            .concat()
            .as_str()
        )
    );
    // A task failed, then the run was cancelled: it cut another short.
    let mut failed = cancelled.clone();
    failed.tasks[0].state = TaskState::Fail;
    let html = to_html(&results(&failed, None, &Callback::noop(), html! {}, None));
    assert!(
        html.starts_with(r#"<p class="totals"><span class="state run-cancelled">"#),
        "{html}"
    );
    // A task failed, and the run stopped there: nothing was cut short.
    failed.tasks[1].state = TaskState::Fail;
    let html = to_html(&results(&failed, None, &Callback::noop(), html! {}, None));
    assert!(!html.contains("run cancelled"), "{html}");
    let mut running = cancelled;
    running.state = RunState::Running;
    let html = to_html(&results(&running, None, &Callback::noop(), html! {}, None));
    assert!(!html.contains("run cancelled"), "{html}");
}

#[test]
fn artifacts_link_to_where_the_artifact_port_serves_them() {
    let files = "http://ci:7359/00000000-0000-0000-0000-000000000007";
    let artifacts = vec![
        Artifact {
            name: "frame.png".into(),
            size: 48_213,
        },
        Artifact {
            name: "playwright-report".into(),
            size: 12,
        },
    ];
    assert_eq!(
        to_html(&super::artifacts(files, &artifacts)),
        concat!(
            r#"<nav class="artifacts">"#,
            r#"<a href="http://ci:7359/00000000-0000-0000-0000-000000000007/frame.png">frame.png<span class="size">48.2 KB</span></a>"#,
            r#"<a href="http://ci:7359/00000000-0000-0000-0000-000000000007/playwright-report">playwright-report<span class="size">12 B</span></a>"#,
            r#"</nav>"#,
        )
    );
    assert_eq!(to_html(&super::artifacts(files, &[])), "");
}

/// A Playwright task's page frames the trace of its test in the report's trace viewer, in the
/// artifacts' origin, or the report itself for a test with no trace.
#[test]
fn a_playwright_trace_shows_in_the_trace_viewer() {
    let files = "http://ci:7359/00000000-0000-0000-0000-000000000008";
    let frame = |src: &str| {
        format!(
            r#"<iframe src="{files}/playwright-report/{src}" title="Playwright trace" sandbox="allow-scripts allow-same-origin allow-downloads" class="playwright"></iframe>"#
        )
    };
    assert_eq!(
        to_html(&super::playwright_trace(files, "data/f002.zip")),
        frame(&format!(
            "trace/index.html?trace={files}/playwright-report/data/f002.zip"
        )),
    );
    assert_eq!(to_html(&super::playwright_trace(files, "")), frame(""));
}

#[test]
fn update_and_reboot_is_two_arrows_round_a_circle() {
    // OpenBridge's sync, as it draws it: two arrowheads, one at the bottom left and one at the top
    // right, each ending an arc of the circle.
    assert!(UPDATE.starts_with("M4 20V18H6.75L"));
    assert!(UPDATE.contains("ZM14 19.75V17.65C"));
    assert!(UPDATE.ends_with("15.7833 19.2833 14 19.75Z"));
    // Not the arrow up into a tray it was.
    assert!(!UPDATE.contains("M12 3 18 9"));
}

/// Used reads in its total's unit, the unit once: "616.1 MiB/3.8 GiB" did not fit its column at
/// 1280px, where a worker is a line.
#[test]
fn used_reads_in_its_totals_unit() {
    const GIB: u64 = 1 << 30;
    let total = 38 * GIB / 10;
    let pair = |short: &str, whole: &str| (short.to_string(), whole.to_string());
    assert_eq!(
        super::used(total - 616 * (1 << 20), total, 1),
        pair("0.6/3.8 GiB", "0.6 GiB of 3.8 GiB used")
    );
    assert_eq!(
        super::used(total, total, 1),
        pair("0.0/3.8 GiB", "0.0 GiB of 3.8 GiB used")
    );
    assert_eq!(
        super::used(0, total, 1),
        pair("3.8/3.8 GiB", "3.8 GiB of 3.8 GiB used")
    );
    // Disk, to whole GiB: under one used is 0.
    assert_eq!(
        super::used(233 * GIB - GIB / 3, 233 * GIB, 0),
        pair("0/233 GiB", "0 GiB of 233 GiB used")
    );
    // A total under a GiB keeps its own unit.
    assert_eq!(
        super::used(256 << 20, 512 << 20, 1),
        pair("256.0/512.0 MiB", "256.0 MiB of 512.0 MiB used")
    );
}

#[test]
fn workers_show_what_runs_where() {
    let workers = vec![
        Worker {
            url: "http://worker-b:7358".into(),
            info: None,
            since: 1_000_000,
            problem: Some("could not reach http://worker-b:7358/events".into()),
            tasks: vec![],
            stats: None,
            updating: false,
            disabled: false,
        },
        Worker {
            url: "http://worker-a:7358".into(),
            info: Some(WorkerInfo {
                hostname: "rack-1".into(),
                arch: Arch::X86_64,
                version: "0.1.0".into(),
                labels: vec!["x86".into()],
                capacity: 2,
            }),
            since: 1_000_000,
            problem: None,
            tasks: vec![WorkerTask {
                id: id(3),
                pipeline: "app".into(),
                run: id(1),
                task: "unit".into(),
            }],
            stats: Some(WorkerStats {
                memory_total: 8_000_000_000,
                memory_available: 3_800_000_000,
                disk_total: 250_000_000_000,
                disk_available: 41_200_000_000,
                sweep: SweepState::Idle,
                swept: Some(Sweep {
                    at: 1_000_000,
                    freed: 3_200_000_000,
                }),
            }),
            updating: false,
            disabled: false,
        },
    ];
    // Each heading an icon, named; uptime and the buttons have none.
    let column = |name: &str, path: &str| {
        format!(
            r#"<th title="{name}" aria-label="{name}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{path}"></path></svg></th>"#
        )
    };
    let head = [
        r#"<table class="workers"><thead><tr>"#.to_string(),
        column("Worker", super::SERVER),
        column("IP", super::ETHERNET),
        column("Arch", super::CHIP),
        column("Labels", super::TAG),
        column("Version", super::CODE),
        column("Busy", super::GAUGE),
        column("Memory", super::RAM),
        column("Disk", super::DRIVE),
        r#"<th aria-label="Uptime"></th>"#.to_string(),
        column("Running", super::PLAY),
        r#"<th></th></tr></thead><tbody>"#.to_string(),
    ]
    .concat();
    let button = |name: &str, path: &str| {
        format!(
            r#"<button title="{name}" aria-label="{name}" class="glyph"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{path}"></path></svg></button>"#
        )
    };
    let forget = button("Forget", super::BIN);
    // Its name says when the worker last swept, and what that freed.
    let sweep_button = button("Sweep (last swept 1m 23s ago, 3.0 GiB freed)", super::BROOM);
    let update_button = button("Update and reboot", super::UPDATE);
    let terminal_button = button("Terminal", super::TERMINAL);
    // Down, a worker is its url; up, the name it gives itself, and its url in the title. Its IP is
    // where the boss reaches it.
    let rows = concat!(
        r#"<tr class="down"><td title="http://worker-b:7358" class="worker">http://worker-b:7358</td><td title="worker-b" class="address">worker-b</td>"#,
        r#"<td colspan="6" title="could not reach http://worker-b:7358/events" class="problem">could not reach http://worker-b:7358/events</td>"#,
        r#"<td class="since">down 1m 23s</td><td class="tasks"></td><td class="buttons">"#,
    );
    let up = concat!(
        r#"</td></tr><tr class="up"><td title="rack-1, http://worker-a:7358" class="worker">rack-1</td><td title="worker-a" class="address">worker-a</td>"#,
        r#"<td>x86_64</td><td title="x86" class="labels">x86</td><td>0.1.0</td><td>1/2</td>"#,
        r#"<td title="3.9 GiB of 7.5 GiB used" data-label="memory">3.9/7.5 GiB</td>"#,
    );
    let tail = concat!(
        r#"<td class="since">up 1m 23s</td>"#,
        r#"<td title="app 000000 unit" class="tasks"><a href="/task/00000000-0000-0000-0000-000000000003">app 000000 unit</a></td>"#,
        r#"<td class="buttons">"#,
    );
    let end = "</td></tr></tbody></table>";
    let switch_on = r#"<button role="switch" aria-checked="true" title="Disable" aria-label="Takes new tasks" class="switch on"><span class="track"><span class="knob"></span></span></button>"#;
    let switch_off = r#"<button role="switch" aria-checked="false" title="Enable" aria-label="Takes new tasks" class="switch"><span class="track"><span class="knob"></span></span></button>"#;
    // Not an admin: no Sweep, no Update and Reboot, and nothing of the last sweep, an idle state.
    let disk = r#"<td title="194 GiB of 233 GiB used" data-label="disk">194/233 GiB</td>"#;
    assert_eq!(
        to_html(&super::workers(
            &workers,
            1_083_000,
            &Callback::noop(),
            &Callback::noop(),
            None,
            None,
            None
        )),
        [
            &head, rows, switch_on, &forget, up, disk, tail, switch_on, &forget, end
        ]
        .concat()
    );
    // An admin sweeps a worker that is up and not sweeping already, and updates one that is up.
    let (sweep, update, terminal) = (Callback::noop(), Callback::noop(), Callback::noop());
    let admin = |workers: &[Worker]| {
        to_html(&super::workers(
            workers,
            1_083_000,
            &Callback::noop(),
            &Callback::noop(),
            Some(&sweep),
            Some(&update),
            Some(&terminal),
        ))
    };
    assert_eq!(
        admin(&workers),
        [
            &head,
            rows,
            switch_on,
            &forget,
            up,
            disk,
            tail,
            switch_on,
            &terminal_button,
            &sweep_button,
            &update_button,
            &forget,
            end
        ]
        .concat()
    );
    // A disabled worker gets the disabled row class and an off switch.
    let mut disabled = workers.clone();
    disabled[1].disabled = true;
    let up_disabled = up.replace(r#"<tr class="up">"#, r#"<tr class="up disabled">"#);
    assert_eq!(
        admin(&disabled),
        [
            &head,
            rows,
            switch_on,
            &forget,
            &up_disabled,
            disk,
            tail,
            switch_off,
            &terminal_button,
            &sweep_button,
            &update_button,
            &forget,
            end
        ]
        .concat()
    );
    // While it updates, it says so, and there is nothing to do with it but toggle or forget it;
    // down, its reboot under way, it still says so.
    let mut updating = workers.clone();
    for worker in &mut updating {
        worker.updating = true;
    }
    let says = r#"<span class="updating">updating</span>"#;
    assert_eq!(
        admin(&updating),
        [
            &head, rows, says, switch_on, &forget, up, disk, tail, says, switch_on, &forget, end
        ]
        .concat()
    );
    // A low disk is a badge; while a sweep is under way, it says so before what runs on it, and
    // there is no Sweep.
    let sweeping = |says: &str| {
        tail.replace(
            r#"class="tasks"><a"#,
            &format!(r#"class="tasks"><span class="sweeping">{says}</span><a"#),
        )
    };
    let mut low = workers.clone();
    let stats = low[1].stats.as_mut().unwrap();
    (stats.disk_available, stats.sweep) = (9_000_000_000, SweepState::Sweeping);
    assert_eq!(
        admin(&low),
        [
            &head,
            rows,
            switch_on,
            &forget,
            up,
            r#"<td title="224 GiB of 233 GiB used" data-label="disk"><span class="state low">low</span> 224/233 GiB</td>"#,
            &sweeping("sweeping"),
            switch_on,
            &terminal_button,
            &update_button,
            &forget,
            end,
        ]
        .concat()
    );
    // Asked to sweep, it waits for the runs that use it to end.
    low[1].stats.as_mut().unwrap().sweep = SweepState::Waiting;
    assert_eq!(
        admin(&low),
        [
            &head,
            rows,
            switch_on,
            &forget,
            up,
            r#"<td title="224 GiB of 233 GiB used" data-label="disk"><span class="state low">low</span> 224/233 GiB</td>"#,
            &sweeping("waiting to sweep"),
            switch_on,
            &terminal_button,
            &update_button,
            &forget,
            end,
        ]
        .concat()
    );
    // Never swept, its Sweep is named that alone.
    let mut unswept = workers.clone();
    unswept[1].stats.as_mut().unwrap().swept = None;
    assert_eq!(
        admin(&unswept),
        [
            &head,
            rows,
            switch_on,
            &forget,
            up,
            disk,
            tail,
            switch_on,
            &terminal_button,
            &button("Sweep", super::BROOM),
            &update_button,
            &forget,
            end
        ]
        .concat()
    );
    // A worker up that gave no hostname is still its url.
    let mut nameless = workers.clone();
    nameless[1].info.as_mut().unwrap().hostname = String::new();
    let up = up.replace(
        r#""rack-1, http://worker-a:7358" class="worker">rack-1<"#,
        r#""http://worker-a:7358" class="worker">http://worker-a:7358<"#,
    );
    assert_eq!(
        to_html(&super::workers(
            &nameless,
            1_083_000,
            &Callback::noop(),
            &Callback::noop(),
            None,
            None,
            None
        )),
        [
            &head, rows, switch_on, &forget, &up, disk, tail, switch_on, &forget, end
        ]
        .concat()
    );
    assert_eq!(
        to_html(&super::workers(
            &[],
            0,
            &Callback::noop(),
            &Callback::noop(),
            None,
            None,
            None
        )),
        r#"<p class="empty">No workers yet.</p>"#
    );
}

#[test]
fn a_workers_ip_is_the_host_of_its_url() {
    for (url, ip) in [
        ("http://[::1]:7358", "::1"),
        ("http://100.64.1.7:7358", "100.64.1.7"),
        ("http://worker-host:7358", "worker-host"),
        ("https://[fd00::2]:7358/", "fd00::2"),
        ("http://worker-host", "worker-host"),
        ("http://user:pass@10.0.0.3:7358/x", "10.0.0.3"),
    ] {
        assert_eq!(super::address(url), ip, "{url}");
    }
}

#[test]
fn forgetting_a_worker_asks_first() {
    assert_eq!(
        to_html(&ask_window(
            Ask::Forget,
            "http://worker-03:7358",
            Callback::noop(),
            Callback::noop()
        )),
        concat!(
            r#"<div class="backdrop"><div role="dialog" class="window"><h2>Forget Worker?</h2>"#,
            r#"<p>http://worker-03:7358 stops getting tasks.</p>"#,
            r#"<div class="buttons"><button>Cancel</button><button class="primary">Forget</button></div></div></div>"#,
        )
    );
}

#[test]
fn updating_a_worker_asks_first() {
    assert_eq!(
        to_html(&ask_window(
            Ask::Update,
            "http://worker-03:7358",
            Callback::noop(),
            Callback::noop()
        )),
        concat!(
            r#"<div class="backdrop"><div role="dialog" class="window"><h2>Update and Reboot Worker?</h2>"#,
            r#"<p>http://worker-03:7358 gets this boss's bettertest binary and upgrades its system packages once its running tasks end, then reboots its machine.</p>"#,
            r#"<div class="buttons"><button>Cancel</button><button class="primary">Update & Reboot</button></div></div></div>"#,
        )
    );
}

#[test]
fn users_show_how_each_can_log_in() {
    let users = vec![
        User {
            id: 0,
            name: "logged out".into(),
            role: Role::Admin,
            passwords: 0,
            tokens: 0,
            certs: vec![],
            keys: vec![],
        },
        User {
            id: 2,
            name: "iv".into(),
            role: Role::Write,
            passwords: 1,
            tokens: 1,
            certs: vec![Certificate {
                id: 9,
                label: "iv 1".into(),
                expires: "Nov  4 12:00:00 2028 GMT".into(),
            }],
            keys: vec![Passkey {
                id: 11,
                label: "iv 1".into(),
            }],
        },
    ];
    let actions = UserActions {
        change: Callback::noop(),
        password: Callback::noop(),
        token: Callback::noop(),
        certificate: Callback::noop(),
        passkey: Callback::noop(),
        revoke: Callback::noop(),
        remove: Callback::noop(),
    };
    let html = to_html(&super::users(&users, 0, &actions));
    assert_eq!(
        html,
        concat!(
            r#"<table class="users"><thead><tr><th>User</th><th>Role</th><th>Password</th><th>Certificate</th>"#,
            r#"<th>Passkey</th><th>API Tokens</th><th></th></tr></thead><tbody>"#,
            r#"<tr><td class="name">logged out</td><td data-label="role"><select>"#,
            r#"<option value="none">none</option><option value="read">read</option>"#,
            r#"<option value="write">write</option><option value="admin" selected="selected">admin</option></select></td>"#,
            r#"<td colspan="4" class="hint">Anyone who has not logged in</td><td class="actions"></td></tr>"#,
            r#"<tr><td class="name">iv</td><td data-label="role"><select>"#,
            r#"<option value="none">none</option><option value="read">read</option>"#,
            r#"<option value="write" selected="selected">write</option><option value="admin">admin</option></select></td>"#,
            r#"<td data-label="password">set</td><td data-label="certificate"><span title="expires Nov  4 12:00:00 2028 GMT" class="cert">iv 1<button class="small">Revoke</button></span></td>"#,
            r#"<td data-label="passkey"><span class="cert">iv 1<button class="small">Revoke</button></span></td><td data-label="api tokens">1</td>"#,
            r#"<td class="actions"><button class="small">Set Password</button><button class="small">New Token</button><button class="small">New Certificate</button>"#,
            r#"<button class="small">New Passkey</button><button class="small">Remove</button></td></tr>"#,
            r#"</tbody></table>"#,
        )
    );
}

// A secret is its name and what can be done to it: its value never reaches the page.
#[test]
fn secrets_are_names_with_actions() {
    let names = ["API_KEY".to_string(), "TOKEN".to_string()];
    assert_eq!(
        to_html(&secrets(&names, &Callback::noop())),
        concat!(
            r#"<table class="users secrets"><tbody>"#,
            r#"<tr><td><code>API_KEY</code></td><td class="actions"><button class="small">Remove</button></td></tr>"#,
            r#"<tr><td><code>TOKEN</code></td><td class="actions"><button class="small">Remove</button></td></tr>"#,
            r#"</tbody></table>"#,
        )
    );
}

const PERSON: &str = concat!(
    r#"<svg aria-hidden="true">"#,
    r#"<circle cx="12" cy="8" r="3.5"></circle><path d="M5 20c1.3-3.3 3.7-5 7-5s5.7 1.7 7 5"></path></svg>"#,
);

// The account is one of the header's icons, as the page links are: the same class, title and label,
// a button only because it opens a menu rather than a page. Secrets, for someone logged in, come
// before it, and before Log In when logged out is admin, on a boss nobody locked down.
#[test]
fn account_is_a_person_icon() {
    let me = Me {
        name: "iv".into(),
        role: Role::Write,
        logged_in: true,
    };
    assert_eq!(
        to_html(&account(&me)),
        [
            r#"<a href="/secrets" title="Secrets" aria-label="Secrets" class="icon"><svg aria-hidden="true">"#,
            r#"<rect x="5.5" y="10.5" width="13" height="9"></rect><path d="M8.5 10.5v-3a3.5 3.5 0 0 1 7 0v3"></path></svg></a>"#,
            r#"<button popovertarget="account" title="Account, iv" aria-label="Account, iv" class="icon">"#,
            PERSON,
            r#"</button>"#,
        ]
        .concat()
    );
    assert_eq!(
        to_html(&menu(&me, Callback::noop(), Callback::noop())),
        concat!(
            r#"<span id="account" popover="auto" class="menu"><span class="me">iv</span>"#,
            r#"<button class="small">Add Passkey</button><button class="small">Log Out</button></span>"#,
        )
    );
    let me = Me {
        name: "logged out".into(),
        role: Role::Admin,
        logged_in: false,
    };
    assert_eq!(
        to_html(&account(&me)),
        [
            r#"<a href="/secrets" title="Secrets" aria-label="Secrets" class="icon"><svg aria-hidden="true">"#,
            r#"<rect x="5.5" y="10.5" width="13" height="9"></rect><path d="M8.5 10.5v-3a3.5 3.5 0 0 1 7 0v3"></path></svg></a>"#,
            r#"<a href="/login" title="Log In" aria-label="Log In" class="icon">"#,
            PERSON,
            "</a>"
        ]
        .concat()
    );
    assert_eq!(to_html(&menu(&me, Callback::noop(), Callback::noop())), "");
    // Logged out below admin has no Secrets.
    let me = Me {
        role: Role::Read,
        ..me
    };
    assert!(!to_html(&account(&me)).contains("/secrets"));
}

#[test]
fn header_is_one_row_of_the_mark_the_page_and_icons() {
    let svg = r#"<svg aria-hidden="true">"#;
    let icons = [
        r#"<nav class="links"><a href="/" title="Pipelines" aria-label="Pipelines" class="icon">"#,
        svg,
        r#"<rect x="3.5" y="4.5" width="17" height="15"></rect><path d="M3.5 9.5h17M3.5 14.5h17M9.5 9.5v10M15 9.5v10"></path></svg></a>"#,
        r#"<a href="/workers" title="Workers" aria-label="Workers" class="icon">"#,
        svg,
        r#"<rect x="3.5" y="4.5" width="17" height="6"></rect><rect x="3.5" y="13.5" width="17" height="6"></rect><path d="M7 7.5h2M7 16.5h2"></path></svg></a>"#,
        r#"<a href="/settings" title="Settings" aria-label="Settings" class="icon">"#,
        svg,
        r#"<path d="M3.5 7.5h17M3.5 16.5h17"></path><circle cx="9" cy="7.5" r="2.5" fill="var(--background)"></circle>"#,
        r#"<circle cx="15" cy="16.5" r="2.5" fill="var(--background)"></circle></svg></a>"#,
        r#"<a href="/users" title="Users" aria-label="Users" class="icon">"#,
        svg,
        r#"<circle cx="9" cy="8.5" r="3"></circle><path d="M3 19.5c1-3 3-4.5 6-4.5s5 1.5 6 4.5"></path>"#,
        r#"<path d="M15 5.8a3 3 0 0 1 0 5.4M17.5 15.3c1.6.6 2.7 2 3.3 4.2"></path></svg></a>"#,
        r#"<button class="account">me</button></nav>"#,
    ]
    .concat();
    assert_eq!(
        to_html(&header(
            html! { <a href="/pipeline/app">{ "app" }</a> },
            html! { <button class="primary">{ "New Run" }</button> },
            html! { <button class="account">{ "me" }</button> },
        )),
        [
            r#"<header><a href="/" aria-label="bettertest" class="home"></a>"#,
            r#"<span class="context"><a href="/pipeline/app">app</a>"#,
            r#"<span class="actions"><button class="primary">New Run</button></span></span>"#,
            &icons,
            "</header>",
        ]
        .concat()
    );
    // A page with nothing of its own has an empty part, which takes no line on a phone (run_page.py
    // holds the header to one row there).
    assert_eq!(
        to_html(&header(
            html! {},
            html! {},
            html! { <button class="account">{ "me" }</button> }
        )),
        [
            r#"<header><a href="/" aria-label="bettertest" class="home"></a>"#,
            r#"<span class="context"><span class="actions"></span></span>"#,
            &icons,
            "</header>",
        ]
        .concat()
    );
}

#[test]
fn https_says_when_the_certificate_runs_out() {
    assert_eq!(
        to_html(&https(None)),
        concat!(
            r#"<section class="https"><h2>HTTPS</h2>"#,
            r#"<p>Off. Start the boss with --cert and --key to turn it on.</p></section>"#,
        )
    );
    let mut on = Some(Https {
        names: vec!["ci.site.example".into(), "ci".into()],
        expires: "Mar  1 12:00:00 2027 GMT".into(),
        days_left: 119,
    });
    assert_eq!(
        to_html(&https(on.as_ref())),
        concat!(
            r#"<section class="https"><h2>HTTPS</h2>"#,
            r#"<p>On, with a certificate for ci.site.example, ci, expiring Mar  1 12:00:00 2027 GMT.</p></section>"#,
        )
    );
    if let Some(https) = &mut on {
        https.days_left = 1;
    }
    assert_eq!(
        to_html(&https(on.as_ref())),
        concat!(
            r#"<section class="https"><h2>HTTPS</h2>"#,
            r#"<p>On, with a certificate for ci.site.example, ci, expiring Mar  1 12:00:00 2027 GMT.</p>"#,
            r#"<pre class="notice">The certificate expires in 1 day. Restart the boss with a new one before then.</pre></section>"#,
        )
    );
}

#[test]
fn sizes_read_like_file_managers() {
    assert_eq!(size(999), "999 B");
    assert_eq!(size(1_000), "1.0 KB");
    assert_eq!(size(8_777_704), "8.8 MB");
    assert_eq!(size(583_729_152_000), "583.7 GB");
}

/// A size just short of the next unit rounds into it, as "1.0 MB", never "1000.0 KB".
#[test]
fn sizes_just_under_a_unit_round_into_it() {
    assert_eq!(size(999_949), "999.9 KB");
    assert_eq!(size(999_950), "1.0 MB");
    assert_eq!(size(999_999), "1.0 MB");
    assert_eq!(size(999_999_999), "1.0 GB");
}

#[test]
fn tabs_mark_the_current_pipeline() {
    assert_eq!(
        to_html(&tabs(&["app".into(), "docs".into()], "docs")),
        r#"<nav class="tabs"><a href="/pipeline/app" class="tab">app</a><a href="/pipeline/docs" class="tab current">docs</a></nav>"#
    );
}

/// A pipeline the URL names that the boss lacks marks no tab; a boss with none draws no bar.
#[test]
fn tabs_mark_no_pipeline_the_boss_lacks_and_none_draw_nothing() {
    assert_eq!(
        to_html(&tabs(&["app".into()], "gone")),
        r#"<nav class="tabs"><a href="/pipeline/app" class="tab">app</a></nav>"#
    );
    assert_eq!(to_html(&tabs(&[], "gone")), "");
}

/// Until its data arrives, a page says so in words: no skeleton, no spinner.
#[test]
fn loading_says_so() {
    assert_eq!(to_html(&loading()), r#"<p class="empty">Loading…</p>"#);
}

#[test]
fn results_put_failures_first_then_the_slowest() {
    let task = |n: u128, name: &str, state, seconds: u64| TaskRun {
        id: id(n),
        name: name.into(),
        state,
        started: (state != TaskState::Skipped).then_some(1_000_000),
        ended: (state != TaskState::Skipped).then_some(1_000_000 + seconds * 1000),
        carried_from: None,
        disabled: false,
    };
    let run = Run {
        id: id(1),
        pipeline: "sqlite".into(),
        state: RunState::Fail,
        tasks: vec![
            task(2, "testfixture", TaskState::Pass, 90),
            task(3, "quick", TaskState::Pass, 2),
            task(4, "crash", TaskState::Fail, 5),
            task(5, "fts", TaskState::Fail, 1),
            task(6, "busy", TaskState::Fail, 7),
            task(7, "summary", TaskState::Skipped, 0),
            // Cut short by a cancel: it started, and never passed or failed.
            TaskRun {
                started: Some(1_000_000),
                ended: Some(1_003_000),
                ..task(8, "upload", TaskState::Skipped, 0)
            },
        ],
        commit: None,
    };
    // The run before it, to compare with: its time leaves out a task a restart carried over, which
    // ran an hour before.
    let before = Run {
        id: id(0xe2d36a << 104),
        state: RunState::Pass,
        tasks: vec![
            TaskRun {
                carried_from: Some(id(9)),
                ..task(10, "quick", TaskState::Pass, 4000)
            },
            TaskRun {
                started: Some(4_000_000),
                ended: Some(4_295_000),
                ..task(11, "fts", TaskState::Pass, 0)
            },
        ],
        ..run.clone()
    };
    let row = |o: &str, n: u128, name: &str, took: &str| {
        format!(
            r#"<tr><td><span class="state {o}">{o}</span></td><td><a href="/task/{}">{name}</a></td><td data-label="took" class="number">{took}</td></tr>"#,
            id(n)
        )
    };
    let expected = [
        concat!(
            r#"<p class="totals"><span class="state run-cancelled">run cancelled</span>"#,
            r#"<span>2 of 7 tasks passed</span><span class="state failed">3 failed</span>"#,
            r#"<span class="state cancelled">1 cancelled</span>"#,
            r#"<span class="state skipped">1 skipped</span>"#,
            r#"<span>took 1m 30s</span></p><p class="totals previous"><span>Previous run "#,
            r#"<a href="/pipeline/sqlite?run=e2d36a00-0000-0000-0000-000000000000">e2d36a</a></span>"#,
            r#"<span>2 of 2 tasks passed</span>"#,
            r#"<span>took 4m 55s</span></p>"#,
        )
        .to_string(),
        // Failures first, then the slowest.
        r#"<table class="results"><thead><tr><th></th><th>Task</th><th>Took</th></tr></thead><tbody>"#.to_string(),
        row("failed", 6, "busy", "7.0s"),
        row("failed", 4, "crash", "5.0s"),
        row("failed", 5, "fts", "1.0s"),
        row("cancelled", 8, "upload", "3.0s"),
        row("skipped", 7, "summary", ""),
        row("passed", 2, "testfixture", "1m 30s"),
        row("passed", 3, "quick", "2.0s"),
        "</tbody></table>".to_string(),
    ];
    assert_eq!(
        to_html(&results(
            &run,
            Some(&before),
            &Callback::noop(),
            html! {},
            None
        )),
        expected.concat()
    );
}

#[test]
fn views_show_figures_pages_and_what_went_wrong() {
    let shown = |name: &str, wide, figure, page: Option<&str>, error: Option<&str>| View {
        name: name.into(),
        wide,
        figure,
        page: page.map(Into::into),
        error: error.map(Into::into),
    };
    let views = [
        shown(
            "tests_by_task",
            false,
            Some(serde_json::json!({"data": []})),
            None,
            None,
        ),
        shown(
            "report",
            true,
            None,
            Some("/api/run/1/artifact/e2e/report.html"),
            None,
        ),
        shown(
            "broken",
            false,
            None,
            None,
            Some("Traceback ...\nKeyError: 'x'"),
        ),
    ];
    let figure =
        |figure: &serde_json::Value| html! { <div class="figure">{ figure.to_string() }</div> };
    let expected = concat!(
        r#"<section class="views">"#,
        r#"<figure class="view"><figcaption>tests by task</figcaption><div class="figure">{"data":[]}</div></figure>"#,
        r#"<figure class="view wide"><figcaption>report</figcaption>"#,
        r#"<iframe src="/api/run/1/artifact/e2e/report.html" sandbox="allow-scripts" title="report"></iframe></figure>"#,
        r#"<figure class="view"><figcaption>broken</figcaption><pre class="notice">Traceback ...
KeyError: 'x'</pre></figure>"#,
        "</section>",
    );
    assert_eq!(to_html(&super::views(&views, figure)), expected);
    // A pipedef without views adds nothing to the page.
    assert_eq!(to_html(&super::views(&[], figure)), "");
}

/// One task is "task", any other number "tasks" (the review of #89 found "1 of 1 tasks passed"),
/// and none at all says nothing.
#[test]
fn tallies_count_in_words() {
    let tally = |passed, total| to_html(&tally(passed, total));
    assert_eq!(tally(1, 1), "<span>1 of 1 task passed</span>");
    assert_eq!(tally(1, 2), "<span>1 of 2 tasks passed</span>");
    assert_eq!(tally(0, 1_520), "<span>0 of 1,520 tasks passed</span>");
    assert_eq!(tally(0, 0), "");
}

/// A run of one task that passed says so in the singular.
#[test]
fn results_of_one_task() {
    let task = TaskRun {
        id: id(2),
        name: "unit".into(),
        state: TaskState::Pass,
        started: Some(1_000),
        ended: Some(2_000),
        carried_from: None,
        disabled: false,
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![task],
        commit: None,
    };
    let html = to_html(&results(&run, None, &Callback::noop(), html! {}, None));
    let totals = html.split("<table").next();
    assert_eq!(
        totals,
        Some(concat!(
            r#"<p class="totals"><span>1 of 1 task passed</span>"#,
            r#"<span>took 1.0s</span></p>"#
        ))
    );
}

#[test]
fn counts_group_their_thousands() {
    assert_eq!(count(0), "0");
    assert_eq!(count(999), "999");
    assert_eq!(count(1000), "1,000");
    assert_eq!(count(1_031_284), "1,031,284");
}

/// On its own page a run's path is its id: the tab names the pipeline, the totals say how it went
/// (the 12/7 QA found a "pass" label there, saying nothing), and a run without a commit has no fact.
#[test]
fn run_page_path_is_the_run() {
    let run = Run {
        id: id(1),
        pipeline: "sqlite".into(),
        state: RunState::Pass,
        tasks: vec![],
        commit: None,
    };
    assert_eq!(
        to_html(&run_crumb(&run)),
        r#"<span class="run"><a href="/pipeline/sqlite?run=00000000-0000-0000-0000-000000000001">000000</a></span>"#,
    );
    assert_eq!(to_html(&commit(&run)), "");
}

/// A running run's results start with a Cancel Run button, which cancels it all; a finished run's
/// have none. Labelled, where a red X before the run's id said nothing on a phone, which shows no
/// tooltips. Not in the header beside what the run tested: at 320px that wrapped onto a line of its
/// own, where at 390 it did not (the 12/7 7pm QA).
#[test]
fn a_running_run_can_be_cancelled() {
    let mut run = Run {
        id: id(0xabcdef << 104),
        pipeline: "sqlite".into(),
        state: RunState::Running,
        tasks: vec![],
        commit: Some(Commit {
            sha: "3fe66e3a1b".into(),
            branch: "main".into(),
        }),
    };
    let cancelled = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let heard = cancelled.clone();
    let cancel = Callback::from(move |id: String| heard.borrow_mut().push(id));
    // A run of no tasks, none of which said what its tests did: no "0 of 0 tasks passed", no
    // "0 of 0 tests failed".
    let totals = r#"<p class="totals"></p>"#;
    let table = r#"<table class="results"><thead><tr><th></th><th>Task</th><th>Took</th></tr></thead><tbody></tbody></table>"#;
    assert_eq!(
        to_html(&results(&run, None, &cancel, html! {}, None)),
        format!(r#"<div class="add"><button>Cancel Run</button></div>{totals}{table}"#)
    );
    assert_eq!(
        to_html(&cancel_button(&run, &cancel)),
        "<button>Cancel Run</button>"
    );
    assert_eq!(
        to_html(&commit(&run)),
        r#"<span class="commit">main @ 3fe66e3</span>"#
    );
    run.state = RunState::Pass;
    assert_eq!(
        to_html(&results(&run, None, &cancel, html! {}, None)),
        format!("{totals}{table}")
    );
    assert!(cancelled.borrow().is_empty());
}

#[test]
fn retention_names_only_what_it_deleted() {
    let task = TaskRun {
        id: id(2),
        name: "compile".into(),
        state: TaskState::Pass,
        started: Some(1_000),
        ended: Some(2_000),
        carried_from: None,
        disabled: false,
    };
    let mut snapshot = TaskSnapshot {
        playwright_trace: None,
        now: 0,
        run: Run {
            id: id(1),
            pipeline: "app".into(),
            state: RunState::Pass,
            tasks: vec![task.clone()],
            commit: None,
        },
        carried_from: None,
        log_deleted: Some(9_000),
        artifacts_deleted: None,
        task: task.id,
        worker: None,
        lines: vec![],
        artifacts: vec![],
    };
    let note = |what: &str| {
        format!(
            r#"<p class="note">Retention deleted this task's {what}. <a href="/settings">Settings</a> say how long they are kept.</p>"#
        )
    };
    assert_eq!(to_html(&retention_note(&snapshot, &task)), note("log"));
    snapshot.log_deleted = None;
    snapshot.artifacts_deleted = Some(9_000);
    assert_eq!(
        to_html(&retention_note(&snapshot, &task)),
        note("artifacts")
    );
}

/// A run shows a cell a task while each is 24px wide or more. Narrower, it is one link, its tasks
/// tiles in rows of the 24px row's height shared: the most rows whose tiles are no wider than they
/// are tall, so a tile is a square or taller, never a wide band. One row of tiles the row's full
/// height, until two rows' would be square, and so on down to twelve rows of tiles 2px tall, then
/// narrower, down to a pixel wide. Narrower still, a summary.
#[test]
fn packing_adds_rows_once_tasks_would_be_square() {
    use Packing::*;
    // 10 tasks: 24px each or wider is a cell each.
    assert_eq!(packing(240.0, 10), Cells);
    assert_eq!(packing(1000.0, 10), Cells);
    // Under 24px each: one row of tiles 24px tall, while two rows' would be wider than 12px.
    assert_eq!(packing(239.0, 10), Tiles(1));
    assert_eq!(packing(61.0, 10), Tiles(1));
    // 60px: 2 rows of 5 columns, 12px squares.
    assert_eq!(packing(60.0, 10), Tiles(2));
    assert_eq!(packing(33.0, 10), Tiles(2));
    // 32px: 3 rows, 4 columns of 8px squares.
    assert_eq!(packing(32.0, 10), Tiles(3));
    // Never more rows than tasks: 3 tasks 2px wide are one column of three.
    assert_eq!(packing(2.0, 3), Tiles(3));
    // Every number of rows in turn: 1,520 tasks (SQLite's).
    let rows = |width| match packing(width, 1520) {
        Tiles(rows) => rows,
        other => panic!("{width}px: {other:?}"),
    };
    assert_eq!(rows(36_479.0), 1);
    // 2 rows: 760 columns, 12px squares at 9,120px.
    assert_eq!(rows(9_121.0), 1);
    assert_eq!(rows(9_120.0), 2);
    // 6 rows: 254 columns, 4px squares at 1,016px.
    assert_eq!(rows(1_017.0), 5);
    assert_eq!(rows(1_016.0), 6);
    // 12 rows of 2px squares at 254px, then narrower, down to a pixel wide at 127px.
    assert_eq!(rows(255.0), 11);
    assert_eq!(rows(254.0), 12);
    assert_eq!(rows(127.0), 12);
    assert_eq!(packing(126.0, 1520), Summary);
    assert_eq!(packing(0.0, 1520), Summary);
    // Each count of rows from 1 to 12 is reached on the way down, none skipped.
    let reached: std::collections::BTreeSet<u32> = (127..=36_480)
        .filter_map(|w| match packing(f64::from(w), 1520) {
            Tiles(rows) => Some(rows),
            _ => None,
        })
        .collect();
    assert_eq!(reached, (1..=12).collect());
    // A lone task is its cell, however narrow: it is the whole row already.
    assert_eq!(packing(3.0, 1), Cells);
    assert_eq!(packing(0.0, 0), Cells);
}

/// However many tasks and however wide the row, a tile is never wider than it is tall, in a row
/// of 24px or a touch screen's 32: a whole column's tiles share the row's height by the rows, the
/// last column's, fewer, share it all.
#[test]
fn tiles_are_never_wider_than_they_are_tall() {
    let mut checked = 0;
    for tasks in 2..=200usize {
        for tenth in 1..=(24 * tasks * 10) {
            let width = tenth as f64 / 10.0;
            let Packing::Tiles(rows) = packing(width, tasks) else {
                continue;
            };
            let rows = rows as usize;
            assert!(rows <= tasks, "{tasks} tasks in {rows} rows at {width}px");
            let columns = tasks.div_ceil(rows);
            let tile_width = width / columns as f64;
            // A whole column's tile; the last column's, if it is not whole, is taller still.
            let tile_height = 24.0 / rows as f64;
            assert!(
                tile_width <= tile_height + 1e-9,
                "{tasks} tasks in {rows} rows at {width}px: {tile_width}x{tile_height}"
            );
            // And each as large as the rule allows: one more row would be wider than tall.
            if rows < 12.min(tasks) {
                let more = width / tasks.div_ceil(rows + 1) as f64;
                assert!(
                    more > 24.0 / (rows + 1) as f64,
                    "{tasks} tasks at {width}px: fewer rows than they could be"
                );
            }
            assert!(
                tile_width >= 1.0,
                "{tasks} tasks at {width}px: tiles {tile_width}px wide"
            );
            checked += 1;
        }
    }
    assert!(checked > 100_000, "{checked}");
}

/// Tiles run down a column, then on to the next: the first task at the top left, the second under
/// it, the third at the top of the next column. Tasks alike in a row of them are a few rectangles:
/// the end of a column, whole columns, the start of one, and their share of a last column that is
/// not full, whose tasks share its whole height, so the row has no hole at its end.
#[test]
fn tiles_run_down_each_column() {
    // One task's tile, in full columns, where a task is a unit tall: [its column, its row, 1, 1].
    let one = |task: usize, rows: usize, tasks: usize| tiles(task, task + 1, rows, tasks);
    assert_eq!(one(0, 2, 4), vec![[0, 0, 1, 1]]);
    assert_eq!(one(1, 2, 4), vec![[0, 1, 1, 1]]);
    assert_eq!(one(2, 2, 4), vec![[1, 0, 1, 1]]);
    assert_eq!(one(3, 2, 4), vec![[1, 1, 1, 1]]);
    assert_eq!(one(7, 3, 9), vec![[2, 1, 1, 1]]);
    assert_eq!(one(11, 12, 24), vec![[0, 11, 1, 1]]);
    assert_eq!(one(12, 12, 24), vec![[1, 0, 1, 1]]);
    // [x, y, width, height], y and height in units of a column's height: 15 tasks in 3 rows fill
    // 5 columns, a task a unit tall.
    assert_eq!(column_height(15, 3), 3);
    assert_eq!(tiles(4, 6, 3, 15), vec![[1, 1, 1, 2]]);
    assert_eq!(tiles(5, 6, 3, 15), vec![[1, 2, 1, 1]]);
    // From mid-column to mid-column, with whole ones between.
    assert_eq!(
        tiles(2, 13, 3, 15),
        vec![[0, 2, 1, 1], [1, 0, 3, 3], [4, 0, 1, 1]]
    );
    // Whole columns only.
    assert_eq!(tiles(3, 9, 3, 15), vec![[1, 0, 2, 3]]);
    // A column's end and the next one's start, with none whole between; a column's end, then a
    // whole one.
    assert_eq!(tiles(1, 3, 2, 4), vec![[0, 1, 1, 1], [1, 0, 1, 1]]);
    assert_eq!(tiles(1, 4, 2, 4), vec![[0, 1, 1, 1], [1, 0, 1, 2]]);
    assert_eq!(tiles(3, 3, 2, 4), Vec::<[usize; 4]>::new());
    // 3 tasks in 2 rows: the last column's one task stands its whole height. A column is 2 units
    // tall, a whole column's task one of them.
    assert_eq!(column_height(3, 2), 2);
    assert_eq!(tiles(0, 3, 2, 3), vec![[0, 0, 1, 2], [1, 0, 1, 2]]);
    // 8 tasks in 3 rows: two whole columns, then two tasks sharing the third. A column is 6 units
    // tall: 2 for a task in a whole column, 3 in the last.
    assert_eq!(column_height(8, 3), 6);
    assert_eq!(tiles(5, 8, 3, 8), vec![[1, 4, 1, 2], [2, 0, 1, 6]]);
    assert_eq!(tiles(7, 8, 3, 8), vec![[2, 3, 1, 3]]);
    // Every unit of the row is covered once, by the tasks of each stretch alone, whatever the
    // tasks and rows: no hole, no overlap.
    for rows in 1..=12 {
        for tasks in 1..30_usize {
            let (columns, height) = (tasks.div_ceil(rows), column_height(tasks, rows));
            let mut whole = vec![0; columns * height];
            for from in 0..tasks {
                for to in from + 1..=tasks {
                    let mut covered = vec![0; columns * height];
                    let rects = tiles(from, to, rows, tasks);
                    assert!(
                        rects.len() <= 4,
                        "{from}..{to} of {tasks} in {rows}: {rects:?}"
                    );
                    for [x, y, w, h] in rects {
                        for column in x..x + w {
                            for unit in y..y + h {
                                covered[column * height + unit] += 1;
                            }
                        }
                    }
                    // Each task's own units: they cover as much as its stretch alone.
                    let units: usize = covered.iter().sum();
                    assert!(
                        covered.iter().all(|c| *c <= 1),
                        "{from}..{to} of {tasks} in {rows}"
                    );
                    let tall = |t: usize| {
                        if t < tasks - tasks % rows {
                            height / rows
                        } else {
                            rows
                        }
                    };
                    assert_eq!(
                        units,
                        (from..to).map(tall).sum::<usize>(),
                        "{from}..{to} of {tasks} in {rows}"
                    );
                    if to == from + 1 {
                        for (unit, c) in covered.iter().enumerate() {
                            whole[unit] += c;
                        }
                    }
                }
            }
            assert!(
                whole.iter().all(|c| *c == 1),
                "{tasks} in {rows} rows: {whole:?}"
            );
        }
    }
}

/// The pointer `across` a packed run stands at a task and a fraction past it: moving right moves
/// on smoothly. In a column of tiles its left side is the top task, its right side the bottom one.
#[test]
fn scrub_moves_smoothly_through_the_tasks() {
    // 5 tasks in 2 rows: columns [0, 1], [2, 3], [4].
    let at = |across| scrub(across, 5, Packing::Tiles(2));
    assert_eq!(at(0.0), 0.0);
    // The first column's left half is its top task, the right half its bottom one.
    assert_eq!(at(1.0 / 12.0), 0.5);
    assert_eq!(at(1.0 / 6.0), 1.0);
    assert!((at(0.3) - 1.8).abs() < 1e-9);
    assert_eq!(at(1.0 / 3.0), 2.0);
    // The last column holds one task, across all of it.
    assert_eq!(at(5.0 / 6.0), 4.5);
    assert_eq!(at(1.0), 5.0);
    // Out of the row, its ends.
    assert_eq!(at(-0.5), 0.0);
    assert_eq!(at(1.5), 5.0);
    // Never back: the further right, the further on, in steps no bigger than the move.
    let mut before = 0.0;
    for step in 0..=1000 {
        let now = scrub(f64::from(step) / 1000.0, 1520, Packing::Tiles(6));
        assert!(
            now >= before && now - before < 2.0,
            "{step}: {before} then {now}"
        );
        before = now;
    }
    // In 6 rows, the left edge of column 3 is task 18, its middle task 21, its right edge task 24.
    let column = |offset: f64| scrub((3.0 + offset) / 254.0, 1520, Packing::Tiles(6));
    assert!((column(0.0) - 18.0).abs() < 1e-9);
    assert!((column(0.5) - 21.0).abs() < 1e-9);
    assert!((column(0.99) - 23.94).abs() < 1e-9);
    // In one row, each task is its own column: the pointer goes through them evenly.
    assert_eq!(scrub(0.25, 8, Packing::Tiles(1)), 2.0);
    assert_eq!(scrub(0.5625, 8, Packing::Tiles(1)), 4.5);
    // A summary goes through its tasks evenly, as it draws them.
    assert_eq!(scrub(0.25, 8, Packing::Summary), 2.0);
    assert_eq!(scrub(0.5, 0, Packing::Summary), 0.0);
}

/// A run of seven tasks, of every look a packed run draws.
fn packed_run() -> Run {
    let task_run = |t: u128, state, carried: bool| TaskRun {
        id: id(t + 2),
        name: format!("t{t}"),
        state,
        carried_from: carried.then(|| id(99)),
        ..TaskRun::default()
    };
    use TaskState::*;
    Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Running,
        tasks: vec![
            task_run(0, Pass, false),
            task_run(1, Pass, false),
            task_run(2, Fail, false),
            task_run(3, Running, false),
            task_run(4, Pass, true),
            task_run(5, Pass, true),
            task_run(6, Pass, false),
        ],
        commit: None,
    }
}

/// A summary's popup lists the tasks by state.
#[test]
fn a_summary_s_popup_goes_by_state() {
    let run = packed_run();
    let order: Vec<_> = (popup_tasks(&run, Packing::Summary).into_iter())
        .map(|task_run| (task_run.name.as_str(), task_run.state.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            ("t0", "pass"),
            ("t1", "pass"),
            ("t4", "pass"),
            ("t5", "pass"),
            ("t6", "pass"),
            ("t3", "running"),
            ("t2", "fail"),
        ]
    );
}

/// A packed run is one link, to its results, its tasks drawn in it: tiles in columns, a rectangle
/// for each stretch of tasks alike (carried over is unlike run), or a summary, a bar of each state.
/// The cell a phone shows stays beside it. Cells are a link each, which lights up alone.
#[test]
fn a_packed_run_is_one_link() {
    let run = packed_run();
    let tasks = |packing| {
        let row = run_row(&run, packing);
        let (_, tasks) = row.split_once(r#"<div class="tasks""#).unwrap_or_default();
        let (tasks, _) = tasks.split_once("</div>").unwrap_or_default();
        tasks.to_string()
    };
    let packed = |drawn: &str| {
        [
            r#" role="cell" aria-colspan="7"><a class="bar" href="/pipeline/app?run=00000000-0000-0000-0000-000000000001""#,
            r#" aria-label="000000, 5 passed, 1 running, 1 failed" draggable="false">"#,
            drawn,
            r#"</a><a class="cell fail most" href="/task/00000000-0000-0000-0000-000000000004" title="t2: fail" draggable="false"></a>"#,
        ]
        .concat()
    };
    assert_eq!(
        tasks(Packing::Tiles(2)),
        packed(concat!(
            r#"<svg viewBox="0 0 4 2" preserveAspectRatio="none" shape-rendering="crispEdges" aria-hidden="true">"#,
            // t0 and t1 down the first column, t2 and t3 down the second.
            r#"<rect class="pass" x="0" y="0" width="1" height="2"/>"#,
            r#"<rect class="fail" x="1" y="0" width="1" height="1"/>"#,
            r#"<rect class="running" x="1" y="1" width="1" height="1"/>"#,
            r#"<rect class="pass carried" x="2" y="0" width="1" height="2"/>"#,
            // t6 alone in the last column, the column's whole height.
            r#"<rect class="pass" x="3" y="0" width="1" height="2"/></svg>"#,
        ))
    );
    // In 3 rows: t0 to t2 down the first column, t3 to t5 the second, t6 the third, the column's
    // whole height. A column is 3 units tall.
    assert_eq!(
        tasks(Packing::Tiles(3)),
        packed(concat!(
            r#"<svg viewBox="0 0 3 3" preserveAspectRatio="none" shape-rendering="crispEdges" aria-hidden="true">"#,
            r#"<rect class="pass" x="0" y="0" width="1" height="2"/>"#,
            r#"<rect class="fail" x="0" y="2" width="1" height="1"/>"#,
            r#"<rect class="running" x="1" y="0" width="1" height="1"/>"#,
            r#"<rect class="pass carried" x="1" y="1" width="1" height="2"/>"#,
            r#"<rect class="pass" x="2" y="0" width="1" height="3"/></svg>"#,
        ))
    );
    // In 1 row, each the row's full height: tasks alike side by side are one rectangle.
    assert_eq!(
        tasks(Packing::Tiles(1)),
        packed(concat!(
            r#"<svg viewBox="0 0 7 1" preserveAspectRatio="none" shape-rendering="crispEdges" aria-hidden="true">"#,
            r#"<rect class="pass" x="0" y="0" width="2" height="1"/>"#,
            r#"<rect class="fail" x="2" y="0" width="1" height="1"/>"#,
            r#"<rect class="running" x="3" y="0" width="1" height="1"/>"#,
            r#"<rect class="pass carried" x="4" y="0" width="2" height="1"/>"#,
            r#"<rect class="pass" x="6" y="0" width="1" height="1"/></svg>"#,
        ))
    );
    // A summary: passed, running, failed, then what has not run, each its share.
    assert_eq!(
        tasks(Packing::Summary),
        packed(concat!(
            r#"<span class="summary" aria-hidden="true"><i class="pass" style="flex-grow: 5"></i>"#,
            r#"<i class="running" style="flex-grow: 1"></i><i class="fail" style="flex-grow: 1"></i></span>"#,
        ))
    );
    // Cells: a link a task, however alike, each its own column.
    assert_eq!(
        tasks(Packing::Cells),
        concat!(
            r#" role="cell" aria-colspan="7">"#,
            r#"<a class="cell pass" href="/task/00000000-0000-0000-0000-000000000002" title="t0: pass" draggable="false"></a>"#,
            r#"<a class="cell pass" href="/task/00000000-0000-0000-0000-000000000003" title="t1: pass" draggable="false"></a>"#,
            r#"<a class="cell fail most" href="/task/00000000-0000-0000-0000-000000000004" title="t2: fail" draggable="false"></a>"#,
            r#"<a class="cell running" href="/task/00000000-0000-0000-0000-000000000005" title="t3: running" draggable="false"></a>"#,
            r#"<a class="cell pass carried" href="/task/00000000-0000-0000-0000-000000000006" title="t4: pass, carried over" draggable="false"></a>"#,
            r#"<a class="cell pass carried" href="/task/00000000-0000-0000-0000-000000000007" title="t5: pass, carried over" draggable="false"></a>"#,
            r#"<a class="cell pass" href="/task/00000000-0000-0000-0000-000000000008" title="t6: pass" draggable="false"></a>"#,
        )
    );
}

/// A run of every state: passed, failed, running, queued (pending), and the two that will not
/// run, skipped and cancelled (skipped once started). Each carries its state's class wherever it is
/// drawn, so style.css colors it: a cell, a tile, a summary's share and a popup's name. A cancelled
/// task looks as a skipped one does on the grid; only the popup, which names it, says cancelled.
fn every_state() -> Run {
    use TaskState::*;
    let states = [
        (Pass, false),
        (Fail, false),
        (Running, false),
        (Pending, false),
        (Skipped, false),
        (Skipped, true),
    ];
    let tasks = (states.iter().enumerate())
        .map(|(t, (state, started))| TaskRun {
            id: id(t as u128 + 2),
            name: format!("t{t}"),
            state: *state,
            started: started.then_some(1_000),
            ..TaskRun::default()
        })
        .collect();
    Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Running,
        tasks,
        commit: None,
    }
}

/// What follows each `opening` in `html`, in order, up to the end of the attribute it opens: the
/// classes style.css colors by.
fn classes_after<'a>(html: &'a str, opening: &str) -> Vec<&'a str> {
    (html.split(opening).skip(1))
        .filter_map(|rest| rest.split('"').next())
        .collect()
}

#[test]
fn every_state_carries_its_class_wherever_it_is_drawn() {
    let run = every_state();
    let row = run_row(&run, Packing::Cells);
    assert_eq!(
        classes_after(&row, r#"class="cell "#),
        [
            "pass",
            "fail most",
            "running",
            "pending",
            "skipped",
            "skipped"
        ]
    );
    // Only the skipped task, which never started, has no page to open.
    assert_eq!(
        row.matches(r#"<span class="cell skipped"></span>"#).count(),
        1
    );
    let tiles = run_row(&run, Packing::Tiles(2));
    // The two that will not run are one stretch of tasks alike, one rectangle.
    assert_eq!(
        classes_after(&tiles, r#"<rect class=""#),
        ["pass", "fail", "running", "pending", "skipped"]
    );
    assert!(tiles.contains(r#"<rect class="skipped" x="2" y="0" width="1" height="2"/>"#));
    // A summary: passed, running, failed, then queued, then what will not run, cancelled included.
    let summary = run_row(&run, Packing::Summary);
    assert!(summary.contains(concat!(
        r#"<span class="summary" aria-hidden="true"><i class="pass" style="flex-grow: 1"></i>"#,
        r#"<i class="running" style="flex-grow: 1"></i><i class="fail" style="flex-grow: 1"></i>"#,
        r#"<i class="pending" style="flex-grow: 1"></i><i class="skipped" style="flex-grow: 2"></i></span>"#,
    )));

    let tasks = popup_tasks(&run, Packing::Tiles(2));
    let html = popup(&tasks, 30.0, 0..tasks.len());
    let chips: Vec<_> = (classes_after(&html, r#"class="chip "#).into_iter())
        .map(|class| class.split(' ').next().unwrap_or_default())
        .collect();
    assert_eq!(
        chips,
        ["pass", "fail", "running", "pending", "skipped", "cancelled"]
    );
    assert!(html.starts_with(concat!(
        r#"<p class="counts"><span>1 passed</span><span>1 running</span>"#,
        r#"<span>1 failed</span><span>1 pending</span><span>1 cancelled</span><span>1 skipped</span></p>"#
    )));
}

/// The popup over a packed run counts its states, then shows the tasks asked for, each
/// a link to its task as a cell is, as wide as asked and placed by its place among them, its
/// name whole. The last one is wider by `--tail`, the rest of the window; a task with no page is the
/// same place, linking nothing. The longest name is there unseen, so the popup is as tall as it.
#[test]
fn popup_shows_the_tasks_as_links_side_by_side() {
    let run = packed_run();
    let tasks = popup_tasks(&run, Packing::Tiles(2));
    let link = |class: &str, left: &str, t: u128, title: &str| {
        format!(
            r#"<a class="chip {class}" style="left: {left}px; width: 30.000px" href="/task/00000000-0000-0000-0000-{:012x}" draggable="false" title="{title}"><span>t{t}</span></a>"#,
            t + 2
        )
    };
    assert_eq!(
        popup(&tasks, 30.0, 2..7),
        [
            r#"<p class="counts"><span>5 passed</span><span>1 running</span><span>1 failed</span></p>"#,
            r#"<div class="strip"><div class="track">"#,
            &link("fail", "60.000", 2, "t2: fail"),
            &link("running", "90.000", 3, "t3: running"),
            &link("pass carried", "120.000", 4, "t4: pass, carried over"),
            &link("pass carried", "150.000", 5, "t5: pass, carried over"),
            &link("pass", "180.000", 6, "t6: pass").replace(
                r#"width: 30.000px"#,
                r#"width: calc(30.000px + var(--tail, 0px))"#,
            ),
            r#"</div><span class="measure">t6</span></div>"#,
        ]
        .concat()
    );
    // A summary goes through its tasks as it draws them: passed, running, failed.
    let names = |packing| -> Vec<&str> {
        popup_tasks(&run, packing)
            .iter()
            .map(|task_run| task_run.name.as_str())
            .collect()
    };
    assert_eq!(
        names(Packing::Summary),
        ["t0", "t1", "t4", "t5", "t6", "t3", "t2"]
    );
    assert_eq!(
        names(Packing::Tiles(2)),
        ["t0", "t1", "t2", "t3", "t4", "t5", "t6"]
    );
}

/// A name no test has but by accident is cut short at 96 characters; any other shows whole.
#[test]
fn only_a_silly_name_is_cut_short() {
    let normal = "test_the_scheduler_hands_a_freed_slot_to_the_oldest_waiting_run";
    assert_eq!(short_name(normal), normal);
    let silly = "x".repeat(200);
    assert_eq!(short_name(&silly), format!("{}…", "x".repeat(96)));
    assert_eq!(short_name(&"é".repeat(96)), "é".repeat(96));
}

/// Each task of the popup is the window shared, but never under 24px, which its name stands in
/// upright.
#[test]
fn the_popup_s_tasks_share_the_window() {
    assert_eq!(chip_width(1250.0, 50), 25.0);
    assert_eq!(chip_width(1280.0, 1520), 24.0);
}

/// The popup goes on the side of the row with more of the window: below near the top, above near
/// the bottom, below when they are even.
#[test]
fn the_popup_goes_where_there_is_more_room() {
    assert_eq!(side(100.0, 124.0, 800.0), Side::Below);
    assert_eq!(side(700.0, 724.0, 800.0), Side::Above);
    assert_eq!(side(388.0, 412.0, 800.0), Side::Below);
    assert_eq!(side(389.0, 413.0, 800.0), Side::Above);
}

/// The popup's tasks glide toward where the pointer asks: the gap shrinks by the same share each
/// moment, never past it, and once under half a pixel they are there. Reduced motion goes at once.
#[test]
fn the_popup_glides_smoothly_to_the_pointer() {
    let mut shown = 0.0;
    let mut gap = 300.0;
    let mut frames = 0;
    while shown != 300.0 {
        shown = glide(shown, 300.0, 16.0, false);
        let now = 300.0 - shown;
        assert!(now < gap && now >= 0.0, "{gap} then {now}");
        gap = now;
        frames += 1;
    }
    // About a quarter of a second at 60 frames a second.
    assert!((10..=30).contains(&frames), "{frames} frames");
    // A frame closes the same share of any gap, either way.
    let step = |from: f64, to: f64| (glide(from, to, 16.0, false) - from) / (to - from);
    assert!((step(0.0, 300.0) - step(-50.0, -1000.0)).abs() < 1e-9);
    assert!((step(0.0, 300.0) - (1.0 - (-16.0f64 / 60.0).exp())).abs() < 1e-9);
    // No time, no move; within half a pixel, there.
    assert_eq!(glide(10.0, 300.0, 0.0, false), 10.0);
    assert_eq!(glide(299.6, 300.0, 0.0, false), 300.0);
    assert_eq!(glide(-5.0, -5.4, 0.0, false), -5.4);
    // Reduced motion: there at once.
    assert_eq!(glide(0.0, 300.0, 0.0, true), 300.0);
    assert_eq!(glide(0.0, -300.0, 16.0, true), -300.0);
}

/// A length in px as CSS takes it, a hundredth at most, below 0 too.
#[test]
fn px_is_css() {
    assert_eq!(px(12.0), "12.00px");
    assert_eq!(px(-1234.567), "-1234.57px");
    assert_eq!(px(0.004), "0.00px");
}

/// The wheel over the popup moves its tasks along the way it turned most, down or right to later
/// ones, a line or a page counted in px.
#[test]
fn the_wheel_moves_the_popup_along() {
    // Pixels, lines and pages.
    assert_eq!(wheel(0.0, 100.0, 0, 1280.0), 100.0);
    assert_eq!(wheel(0.0, -3.0, 1, 1280.0), -96.0);
    assert_eq!(wheel(0.0, 1.0, 2, 1280.0), 1280.0);
    // A trackpad's sideways swipe, and the axis moved along more.
    assert_eq!(wheel(40.0, 0.0, 0, 1280.0), 40.0);
    assert_eq!(wheel(-40.0, 10.0, 0, 1280.0), -40.0);
    assert_eq!(wheel(5.0, -20.0, 0, 1280.0), -20.0);
    assert_eq!(wheel(0.0, 0.0, 0, 1280.0), 0.0);
    assert_eq!(wheel(f64::NAN, f64::INFINITY, 0, 1280.0), 0.0);
    // On to later tasks moves the track left, as far as its end; back, as far as its start.
    assert_eq!(wheeled(0.0, 100.0, -5000.0), -100.0);
    assert_eq!(wheeled(-100.0, -40.0, -5000.0), -60.0);
    assert_eq!(wheeled(-4950.0, 100.0, -5000.0), -5000.0);
    assert_eq!(wheeled(-50.0, -100.0, -5000.0), 0.0);
    // Where every task fits, the track stays at its start.
    assert_eq!(wheeled(0.0, 300.0, 0.0), 0.0);
    assert_eq!(wheeled(0.0, -300.0, 0.0), 0.0);
    assert_eq!(wheeled(0.0, 300.0, f64::NAN), 0.0);
}

/// The graph view draws grouped tasks in colored boxes, ungrouped tasks as standalone dots, and
/// edges from dependencies to dependents.
#[test]
fn graph_view_draws_groups_and_edges() {
    use std::collections::HashMap;
    let mut build = task("build");
    build.group = Some("compile".into());
    let mut lint = task("lint");
    lint.group = Some("compile".into());
    let mut test = task("test");
    test.needs = vec!["build".into()];
    test.group = Some("verify".into());
    let deploy = Task {
        name: "deploy".into(),
        needs: vec!["test".into()],
        ..task("deploy")
    };
    let pipeline = Pipeline {
        tasks: vec![build, lint, test, deploy],
        sandboxes: Default::default(),
        groups: HashMap::from([
            ("compile".into(), "#3b82f6".into()),
            ("verify".into(), "#ef4444".into()),
        ]),
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![
            TaskRun {
                id: id(10),
                name: "build".into(),
                state: TaskState::Pass,
                started: Some(1_000),
                ended: Some(2_000),
                carried_from: None,
                disabled: false,
            },
            TaskRun {
                id: id(11),
                name: "lint".into(),
                state: TaskState::Pass,
                started: Some(1_000),
                ended: Some(1_500),
                carried_from: None,
                disabled: false,
            },
            TaskRun {
                id: id(12),
                name: "test".into(),
                state: TaskState::Fail,
                started: Some(2_000),
                ended: Some(3_000),
                carried_from: None,
                disabled: false,
            },
            TaskRun {
                id: id(13),
                name: "deploy".into(),
                state: TaskState::Skipped,
                started: None,
                ended: None,
                carried_from: None,
                disabled: false,
            },
        ],
        commit: None,
    };
    let html = to_html(&graph_view(&pipeline, &run));

    // The graph wraps in a div.graph-view; the SVG is raw HTML so to_html gives "" for it,
    // but the outer structure and group detail sections are testable.
    assert!(html.contains(r#"<div class="graph-view">"#));
    assert!(html.contains(r#"<div class="graph-groups">"#));

    // Group details sections with their colors.
    assert!(html.contains(r#"<details class="graph-group">"#));
    assert!(html.contains(r#"background: #3b82f6"#));
    assert!(html.contains(r#"background: #ef4444"#));
    assert!(html.contains("compile"));
    assert!(html.contains("verify"));
}

/// An empty pipeline draws nothing.
#[test]
fn graph_view_of_empty_pipeline_is_empty() {
    let pipeline = Pipeline {
        tasks: vec![],
        sandboxes: Default::default(),
        groups: Default::default(),
    };
    let run = Run {
        id: id(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![],
        commit: None,
    };
    assert_eq!(to_html(&graph_view(&pipeline, &run)), "");
}

/// The task scroller lists tasks vertically as chips with their state class.
#[test]
fn task_scroller_lists_tasks_vertically() {
    let tasks = vec![
        TaskRun {
            id: id(10),
            name: "build".into(),
            state: TaskState::Pass,
            started: Some(1_000),
            ended: Some(2_000),
            carried_from: None,
            disabled: false,
        },
        TaskRun {
            id: id(11),
            name: "test".into(),
            state: TaskState::Fail,
            started: Some(2_000),
            ended: Some(3_000),
            carried_from: None,
            disabled: false,
        },
    ];
    let refs: Vec<&TaskRun> = tasks.iter().collect();
    let html = to_html(&task_scroller(&refs));
    assert_eq!(
        html,
        concat!(
            r#"<div class="task-scroller">"#,
            r#"<a href="/task/00000000-0000-0000-0000-00000000000a" title="build: pass in 1.0s" class="chip pass"><span>build</span></a>"#,
            r#"<a href="/task/00000000-0000-0000-0000-00000000000b" title="test: fail in 1.0s" class="chip fail"><span>test</span></a>"#,
            r#"</div>"#,
        )
    );
}

/// A scroller with no tasks draws nothing.
#[test]
fn task_scroller_empty_is_empty() {
    assert_eq!(to_html(&task_scroller(&[])), "");
}

#[test]
fn layers_computes_topological_depth() {
    let pipeline = Pipeline {
        tasks: vec![
            task("a"),
            Task {
                needs: vec!["a".into()],
                ..task("b")
            },
            Task {
                needs: vec!["a".into()],
                ..task("c")
            },
            Task {
                needs: vec!["b".into(), "c".into()],
                ..task("d")
            },
        ],
        sandboxes: Default::default(),
        groups: Default::default(),
    };
    assert_eq!(pipeline.layers(), vec![0, 1, 1, 2]);
}
