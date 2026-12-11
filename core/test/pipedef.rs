// Tests of pipedef.rs, a child module of it (see the #[path] at its end).

use super::{ask, glue, glue_stdin, library_line, parse};
use bettertest_shared::*;
use serde_json::Value;
use std::future::Future;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

fn run<T>(future: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(future)
}

#[test]
fn a_pipedef_asks_for_labels_and_names_no_worker() {
    let source = r#"
from bettertest import Labels, Sandbox, Stage, task

class Label(Labels):
    x86 = "x86"

DEBIAN = Sandbox(labels=[Label.x86], vm="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2")

class Hello(Stage):
    labels = [Label.x86]

    @task()
    def world():
        pass

class Install(Stage):
    @task(sandbox=DEBIAN)
    def debian():
        pass
"#;
    let pipeline = run(parse(source)).expect("pipedef");
    assert_eq!(pipeline.stages[0].tasks[0].labels, ["x86"]);
    assert_eq!(pipeline.stages[0].tasks[0].worker, None);
    assert_eq!(pipeline.sandboxes["DEBIAN"].labels, ["x86".to_string()]);
    assert_eq!(pipeline.sandboxes["DEBIAN"].worker, None);
    assert!(pipeline.workers().is_empty());
}

#[test]
fn a_pipedef_can_name_a_worker_url() {
    let by_keyword = r#"
from bettertest import Stage, task

class Hello(Stage):
    @task(worker="http://worker:7358")
    def world():
        pass
"#;
    let positional = r#"
from bettertest import Stage, task

class Hello(Stage):
    @task("http://worker:7358")
    def world():
        pass
"#;
    for source in [by_keyword, positional] {
        let pipeline = run(parse(source)).expect("pipedef");
        assert_eq!(
            pipeline.stages[0].tasks[0].worker.as_deref(),
            Some("http://worker:7358")
        );
        assert!(pipeline.stages[0].tasks[0].labels.is_empty());
        assert_eq!(pipeline.workers(), ["http://worker:7358"]);
    }

    let sandbox = r#"
from bettertest import Sandbox, Stage, task

BOX = Sandbox(worker="http://worker:7358", image="debian")

class Hello(Stage):
    @task(sandbox=BOX)
    def world():
        pass
"#;
    let pipeline = run(parse(sandbox)).expect("pipedef");
    assert_eq!(
        pipeline.sandboxes["BOX"].worker.as_deref(),
        Some("http://worker:7358")
    );
    assert_eq!(pipeline.workers(), ["http://worker:7358"]);

    let stage_worker = r#"
from bettertest import Stage, task

class Hello(Stage):
    worker = "http://worker:7358"

    @task()
    def world():
        pass
"#;
    let pipeline = run(parse(stage_worker)).expect("pipedef");
    assert_eq!(
        pipeline.stages[0].tasks[0].worker.as_deref(),
        Some("http://worker:7358")
    );
}

#[test]
fn a_task_with_neither_a_worker_nor_labels_does_not_parse() {
    let source = r#"
from bettertest import Stage, task

class Hello(Stage):
    @task()
    def world():
        pass
"#;
    let err = run(parse(source)).expect_err("a worker or labels are required");
    assert!(err.contains("needs a worker or labels"), "{err}");
}

fn a_run() -> Run {
    let task = |n: u128, name: &str, carried_from: Option<Uuid>| TaskRun {
        id: Uuid::from_u128(n),
        name: name.into(),
        state: TaskState::Pass,
        worker: None,
        started: Some(1_000),
        ended: Some(3_500),
        carried_from,
        tests: Some(Tests {
            total: 12,
            failed: 1,
        }),
    };
    Run {
        id: Uuid::from_u128(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        stages: vec![StageRun {
            name: "Test".into(),
            tasks: vec![
                task(2, "unit", None),
                task(3, "e2e", Some(Uuid::from_u128(9))),
            ],
        }],
        commit: None,
    }
}

#[test]
fn views_draw_from_the_run_and_ask_for_logs() {
    let source = r#"
from bettertest import Labels, Stage, embed, log, task, view

print("the top level of a pipedef may print")

class Label(Labels):
    x86 = "x86"

class Test(Stage):
    labels = [Label.x86]

    @task()
    def unit():
        pass

    @task()
    def e2e():
        pass

@view()
def passed(run):
    print("so may a view")
    tests = [t["tests"] for s in run["stages"] for t in s["tasks"]]
    passed = sum(t["total"] - t["failed"] for t in tests)
    return {"data": [{"type": "indicator", "value": passed}]}

# Nothing to chart: it shows nothing at all, rather than empty axes.
@view(wide=True)
def empty(run):
    return None

# Nor do charts with no points: the timing charts f42507f's pipedef drew for run 763287, which
# Check never got to, were axes from 0 to 4 ms around nothing.
@view(wide=True)
def no_bars(run):
    bar = {"type": "bar", "x": [], "y": [], "text": [], "marker": {"color": []}}
    return {"data": [bar], "layout": {"shapes": [], "yaxis": {"ticksuffix": " ms"}}}

@view()
def no_slices(run):
    return {"data": [{"type": "pie", "values": [], "labels": []}]}

@view()
def no_traces(run):
    return {"data": []}

@view(wide=True)
def logs(run):
    return {"data": [{"type": "table", "cells": {"values": [log(Test.unit), log(Test.e2e)]}}]}

@view(wide=True)
def report(run):
    return embed(Test.e2e, name="report.html")

@view()
def broken(run):
    return {"no": "figure"}
"#;
    let asked = std::sync::Mutex::new(vec![]);
    let log = |task: Uuid| {
        asked.lock().expect("asked").push(task);
        Ok(format!("log of {task}"))
    };
    let views = run(ask("views", source, Some(&a_run()), log)).expect("views");
    let views: serde_json::Value = serde_json::from_str(&views).expect("json");
    assert_eq!(
        views[0],
        serde_json::json!({"name": "passed", "wide": false, "figure": {"data": [{"type": "indicator", "value": 22}]}})
    );
    // A carried over task's log is the one of the task that really ran.
    let unit = format!("log of {}", Uuid::from_u128(2));
    let e2e = format!("log of {}", Uuid::from_u128(9));
    assert_eq!(
        views[1]["figure"]["data"][0]["cells"]["values"],
        serde_json::json!([unit, e2e])
    );
    assert_eq!(
        *asked.lock().expect("asked"),
        [Uuid::from_u128(2), Uuid::from_u128(9)]
    );
    let page = format!(
        "/api/run/{}/artifact/Test/e2e/report.html",
        Uuid::from_u128(1)
    );
    assert_eq!(
        views[2],
        serde_json::json!({"name": "report", "wide": true, "page": page})
    );
    // One view failing shows why, in its place, and the others still draw.
    assert_eq!(views.as_array().map(Vec::len), Some(4), "{views}");
    assert_eq!(views[3]["name"], "broken");
    let error = views[3]["error"].as_str().expect("error");
    assert!(
        error.contains(
            "TypeError: view broken returns a Plotly figure or embed(...), not {'no': 'figure'}"
        ),
        "{error}"
    );
}

#[test]
fn views_of_a_broken_pipedef_say_why() {
    let err = run(ask("views", "import nonexistent", Some(&a_run()), |_| {
        Ok(String::new())
    }))
    .expect_err("broken");
    assert!(
        err.contains("ModuleNotFoundError: No module named 'nonexistent'"),
        "{err}"
    );
}

/// Python 3.13+ colors a traceback wherever FORCE_COLOR is set, even to 0, unless NO_COLOR is.
/// The UI shows it as text, so it stays plain whatever the boss's environment says.
#[test]
fn a_traceback_is_plain_wherever_color_is_forced() {
    let source =
        "import os\nos.environ.pop('NO_COLOR', None)\nos.environ['FORCE_COLOR'] = '1'\n1 / 0";
    let err = run(parse(source)).expect_err("broken");
    assert!(
        err.ends_with("\nZeroDivisionError: division by zero\n"),
        "{err:?}"
    );
}

#[test]
fn a_log_that_cannot_be_read_ends_the_views() {
    let source = r#"
from bettertest import Stage, log, view

class Test(Stage):
    pass

def unit():
    pass
unit.__qualname__ = "Test.unit"

@view()
def logs(run):
    return {"data": [log(unit)]}
"#;
    let err = run(ask("views", source, Some(&a_run()), |_| {
        Err("the db is gone".into())
    }))
    .expect_err("no log");
    assert_eq!(err, "the db is gone");
}

#[test]
fn glue_refuses_a_command_it_does_not_know() {
    let output = run(async {
        let mut child = glue("prase").unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let line = glue_stdin("print('ran')", Value::Null, Value::Null, None, None, None);
        stdin
            .write_all(&[library_line(), line].concat())
            .await
            .unwrap();
        drop(stdin);
        child.wait_with_output().await.unwrap()
    });
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "unknown command 'prase'\n"
    );
    // It fails before the pipedef runs.
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

/// A debugging print at the top of a pipedef goes to stderr: stdout carries the parse, and the
/// boss read "debug" in front of it as a pipedef that dumped bad json.
#[test]
fn a_pipedef_that_prints_at_its_top_level_still_parses() {
    let source = r#"
from bettertest import Labels, Stage, task

print("debug")

class Label(Labels):
    x86 = "x86"

class Hello(Stage):
    labels = [Label.x86]

    @task()
    def world():
        print("only when it runs")
"#;
    let pipeline = run(parse(source)).expect("parses");
    let tasks: Vec<&str> = pipeline.stages[0].tasks.iter().map(|t| &*t.name).collect();
    assert_eq!(tasks, ["world"]);
}

/// Python lets a pipedef define a class again under the same name, and glue starts a task by the
/// name of its stage, which is the second class. The first is no stage: listed, its tasks could
/// never start ("type object 'Build' has no attribute 'unit'").
#[test]
fn a_stage_defined_again_replaces_the_first() {
    let source = r#"
from bettertest import Labels, Stage, task

class Label(Labels):
    x86 = "x86"

class Build(Stage):
    labels = [Label.x86]

    @task()
    def unit():
        pass

class Test(Stage):
    labels = [Label.x86]

    @task()
    def e2e():
        pass

class Build(Stage):
    labels = [Label.x86]

    @task()
    def packages():
        pass
"#;
    let pipeline = run(parse(source)).expect("parses");
    let stages: Vec<(&str, Vec<&str>)> = (pipeline.stages.iter())
        .map(|s| (&*s.name, s.tasks.iter().map(|t| &*t.name).collect()))
        .collect();
    assert_eq!(stages, [("Test", vec!["e2e"]), ("Build", vec!["packages"])]);
}

/// A pipedef whose top level never returns (a request to a host that never answers, say) is a
/// broken pipedef, not a boss that waits forever: the boss parses its repos' pipedefs before it
/// listens.
#[test]
fn a_pipedef_that_hangs_at_its_top_level_fails_to_parse_in_time() {
    let source = "import time\n\ntime.sleep(3600)\n";
    let started = std::time::Instant::now();
    let parsed = run(async {
        let limit = std::time::Duration::from_secs(90);
        tokio::time::timeout(limit, parse(source)).await
    });
    let err = parsed.expect("parse gave up").expect_err("hangs");
    assert_eq!(err, "parse took over 60s");
    assert!(started.elapsed() >= std::time::Duration::from_secs(60));
}

/// Each mistake a pipedef can make about where its tasks run is refused at parse, saying what is
/// wrong, rather than a run finding out.
#[test]
fn pipedefs_that_say_nonsense_about_where_tasks_run_do_not_parse() {
    let head = "from bettertest import Labels, Sandbox, Stage, task\n\n\
                class Label(Labels):\n    x86 = \"x86\"\n\n";
    let cases = [
        (
            "class S(Stage):\n    @task(worker=\"http://w\", labels=[Label.x86])\n    def t():\n        pass\n",
            "a task names its worker or picks one by labels, not both",
        ),
        (
            "class S(Stage):\n    @task(labels=[Label.x86], image=\"debian\", vm=\"http://d.qcow2\")\n    def t():\n        pass\n",
            "a task gets an image or a vm, not both",
        ),
        (
            "class S(Stage):\n    @task(labels=[Label.x86], arch=\"aarch64\")\n    def t():\n        pass\n",
            "arch is the architecture of a vm: give the task a vm too",
        ),
        (
            "class S(Stage):\n    @task(labels=[Label.x86], timeout=0)\n    def t():\n        pass\n",
            "timeout is a number of seconds above 0, not 0",
        ),
        (
            "class S(Stage):\n    @task(labels=[Label.x86], timeout=True)\n    def t():\n        pass\n",
            "timeout is a number of seconds above 0, not True",
        ),
        (
            "class S(Stage):\n    @task(labels=[\"x86\"])\n    def t():\n        pass\n",
            "S.t: labels are members of the pipedef's Labels class, like Label.arm, not 'x86'",
        ),
        (
            "class S(Stage):\n    labels = (Label.x86,)\n    parallel = True\n\n    @task()\n    def t():\n        pass\n",
            "stage S sets parallel, which is for tasks that share the stage's sandbox",
        ),
        (
            "class S(Stage):\n    image = \"debian\"\n\n    @task()\n    def t():\n        pass\n",
            "stage S has a sandbox, so it needs a worker or labels",
        ),
        (
            "class S(Stage):\n    labels = (Label.x86,)\n    image = \"debian\"\n\n    @task(timeout=5, image=\"fedora\")\n    def t():\n        pass\n",
            "S.t runs in its stage's sandbox: use @task()",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86])\n",
            "a Sandbox is an image or a vm: give it one of them",
        ),
        (
            "BOX = Sandbox(image=\"debian\")\n",
            "a Sandbox names its worker or picks one by labels: give it one",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=\"debian\")\n\nclass S(Stage):\n    @task(labels=[Label.x86])\n    def t():\n        pass\n",
            "no task runs in Sandbox BOX",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=\"debian\")\nAGAIN = BOX\n\nclass S(Stage):\n    @task(sandbox=BOX)\n    def t():\n        pass\n",
            "Sandbox BOX is also called AGAIN: give it one name",
        ),
        (
            "class S(Stage):\n    @task(sandbox=Sandbox(labels=[Label.x86], image=\"debian\"))\n    def t():\n        pass\n",
            "S.t: its Sandbox is not one the pipedef declares at its top level",
        ),
        (
            "class More(Labels):\n    gpu = \"gpu\"\n\nclass S(Stage):\n    @task(labels=[Label.x86])\n    def t():\n        pass\n",
            "a pipedef declares its labels in one Labels class, not in Label, More",
        ),
    ];
    for (body, why) in cases {
        let err = run(parse(&format!("{head}{body}"))).expect_err(why);
        assert!(err.contains(why), "{body}\nsaid: {err}");
    }
}

/// A view may return a plotly Figure, where the boss has plotly: anything with to_json() shows as
/// the figure that json is. One with no points shows nothing, as a dict with none does.
#[test]
fn a_view_may_return_a_plotly_figure() {
    let source = r#"
import json

from bettertest import Labels, Stage, task, view

class Label(Labels):
    x86 = "x86"

class Test(Stage):
    labels = [Label.x86]

    @task()
    def unit():
        pass

class Figure:
    """What plotly.graph_objects.Figure gives a view: its json."""

    def __init__(self, data):
        self.data = data

    def to_json(self):
        return json.dumps({"data": self.data, "layout": {"title": {"text": "tests"}}})

@view(wide=True)
def bars(run):
    return Figure([{"type": "bar", "x": ["unit"], "y": [len(run["stages"])]}])

@view()
def no_bars(run):
    return Figure([{"type": "bar", "x": [], "y": []}])
"#;
    let views = run(ask("views", source, Some(&a_run()), |_| Ok(String::new()))).expect("views");
    let views: Value = serde_json::from_str(&views).expect("json");
    let figure = serde_json::json!({
        "data": [{"type": "bar", "x": ["unit"], "y": [a_run().stages.len()]}],
        "layout": {"title": {"text": "tests"}},
    });
    assert_eq!(
        views,
        serde_json::json!([{"name": "bars", "wide": true, "figure": figure}])
    );
}

/// The sqlite pipeline: Build, then every script testrunner.tcl's full run has, each a task named
/// after its file, in the order testrunner.tcl started them, all at once in one container of the
/// image Build made. Two scripts named alike would leave one task for both, and a lost test.
#[test]
fn the_sqlite_pipedef_has_a_task_per_script_in_testrunner_s_order() {
    let source = include_str!("../../pipedefs/sqlite.py");
    let pipeline = run(parse(source)).expect("pipedef");
    let names =
        |stage: &Stage| -> Vec<String> { stage.tasks.iter().map(|t| t.name.clone()).collect() };
    let [build, test] = &pipeline.stages[..] else {
        panic!("{:?}", pipeline.stages);
    };
    assert_eq!(
        (build.name.as_str(), names(build)),
        ("Build", vec!["testfixture".to_string()])
    );
    assert_eq!(build.sandbox, None);
    assert_eq!(test.name, "Test");
    let sandbox = test.sandbox.as_ref().expect("Test shares a container");
    assert_eq!(sandbox.image.as_deref(), Some("bettertest-sqlite:3540100"));
    assert!(sandbox.parallel);
    assert_eq!(sandbox.labels, ["x86"]);

    let scripts = source.split(r#"SCRIPTS = """"#).nth(1).unwrap();
    let scripts = scripts.split(r#"""""#).next().unwrap();
    let expected: Vec<String> = (scripts.split_whitespace())
        .map(|path| {
            path.rsplit('/')
                .next()
                .unwrap()
                .trim_end_matches(".test")
                .to_string()
        })
        .collect();
    assert_eq!(expected.len(), 1520);
    assert_eq!(names(test), expected);
    assert_eq!(expected[..2], ["shared3", "sort4"]);
    let unique: std::collections::BTreeSet<_> = expected.iter().collect();
    assert_eq!(unique.len(), expected.len());
    assert!(
        test.tasks
            .iter()
            .all(|t| t.timeout.is_none() && t.image.is_none())
    );
}
