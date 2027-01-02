// Tests of pipedef.rs, a child module of it (see the #[path] at its end).

use super::{LIBRARY, ask, glue, line, parse};
use bettertest_shared::*;
use serde_json::Value;
use std::future::Future;
use uuid::Uuid;

fn run<T>(future: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(future)
}

#[test]
fn a_pipedef_asks_for_labels() {
    let source = r#"
from bettertest import Labels, Sandbox, task

class Label(Labels):
    x86 = "x86"

DEBIAN = Sandbox(labels=[Label.x86], vm="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2")

@task(labels=[Label.x86])
def world():
    pass

@task(sandbox=DEBIAN)
def debian():
    pass
"#;
    let pipeline = run(parse(source)).expect("pipedef");
    assert_eq!(pipeline.tasks[0].labels, ["x86"]);
    assert_eq!(pipeline.sandboxes["DEBIAN"].labels, ["x86".to_string()]);
}

/// Pipedefs know no workers: a worker's url is no argument of a task or a Sandbox, by keyword or
/// first, where it would be taken for something else.
#[test]
fn a_pipedef_that_names_a_worker_does_not_parse() {
    let cases = [
        (
            "task(worker=\"http://w:7358\")",
            "task() got an unexpected keyword argument 'worker'",
        ),
        (
            "task(\"http://w:7358\")",
            "task() takes 0 positional arguments but 1 was given",
        ),
        (
            "Sandbox(worker=\"http://w:7358\", image=\"debian\")",
            "__init__() got an unexpected keyword argument 'worker'",
        ),
        (
            "Sandbox(\"http://w:7358\", image=\"debian\")",
            "__init__() takes 1 positional argument but 2",
        ),
    ];
    for (call, why) in cases {
        let source = format!("from bettertest import Sandbox, task\n\n{call}\n");
        let err = run(parse(&source)).expect_err(call);
        assert!(err.contains(why), "{call}\nsaid: {err}");
    }
}

#[test]
fn a_task_without_labels_parses() {
    let source = r#"
from bettertest import Sandbox, task

BOX = Sandbox(image="debian")
EMPTY = Sandbox(image="debian", labels=[])

@task()
def world():
    pass

@task(image="alpine", labels=[])
def empty():
    pass

@task(sandbox=BOX)
def boxed():
    pass

@task(sandbox=EMPTY)
def empty_boxed():
    pass
"#;
    let pipeline = run(parse(source)).expect("pipedef without labels");
    assert_eq!(pipeline.tasks.len(), 4);
    for task in &pipeline.tasks {
        assert!(task.labels.is_empty());
    }
    for name in ["BOX", "EMPTY"] {
        assert!(pipeline.sandboxes[name].labels.is_empty());
    }
}

fn a_run() -> Run {
    let task = |n: u128, name: &str, carried_from: Option<Uuid>| TaskRun {
        id: Uuid::from_u128(n),
        name: name.into(),
        state: TaskState::Pass,
        started: Some(1_000),
        ended: Some(3_500),
        carried_from,
        worker: None,
        disabled: false,
    };
    Run {
        id: Uuid::from_u128(1),
        pipeline: "app".into(),
        state: RunState::Pass,
        tasks: vec![
            task(2, "unit", None),
            task(3, "e2e", Some(Uuid::from_u128(9))),
        ],
        commit: None,
    }
}

#[test]
fn views_draw_from_the_run_and_ask_for_logs() {
    let source = r#"
from bettertest import Labels, embed, log, task, view

print("the top level of a pipedef may print")

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
def unit():
    pass

@task(labels=[Label.x86])
def e2e():
    pass

@view()
def passed(run):
    print("so may a view")
    passed = sum(1 for t in run["tasks"] if t["state"] == "pass")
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
    return {"data": [{"type": "table", "cells": {"values": [log(unit), log(e2e)]}}]}

@view(wide=True)
def report(run):
    return embed(e2e, name="report.html")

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
        serde_json::json!({"name": "passed", "wide": false, "figure": {"data": [{"type": "indicator", "value": 2}]}})
    );
    // A view asks by the task's own id, carried over or not: the db answers a carried task with
    // the log of the task that really ran.
    let unit = format!("log of {}", Uuid::from_u128(2));
    let e2e = format!("log of {}", Uuid::from_u128(3));
    assert_eq!(
        views[1]["figure"]["data"][0]["cells"]["values"],
        serde_json::json!([unit, e2e])
    );
    assert_eq!(
        *asked.lock().expect("asked"),
        [Uuid::from_u128(2), Uuid::from_u128(3)]
    );
    let page = format!("/api/run/{}/artifact/e2e/report.html", Uuid::from_u128(1));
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

/// An old run's pipedef, as its commit has it, may import what the library no longer has. Its
/// results show no views then, rather than a traceback; parsing it still says why it is broken.
#[test]
fn a_pipedef_that_no_longer_loads_has_no_views() {
    let source = "from bettertest import task, gone_from_the_library\n";
    let views = run(ask("views", source, Some(&a_run()), |_| Ok(String::new())));
    assert_eq!(views, Ok("[]".to_string()));
    let err = run(parse(source)).expect_err("broken");
    assert!(
        err.contains("ImportError: cannot import name 'gone_from_the_library' from 'bettertest'"),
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
from bettertest import Labels, log, task, view

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
def unit():
    pass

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

/// A debugging print at the top of a pipedef goes to stderr: stdout carries the parse, and the
/// boss read "debug" in front of it as a pipedef that dumped bad json.
#[test]
fn a_pipedef_that_prints_at_its_top_level_still_parses() {
    let source = r#"
from bettertest import Labels, task

print("debug")

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
def world():
    print("only when it runs")
"#;
    let pipeline = run(parse(source)).expect("parses");
    let tasks: Vec<&str> = pipeline.tasks.iter().map(|t| &*t.name).collect();
    assert_eq!(tasks, ["world"]);
}

/// What a program the pipedef starts prints goes to the file it inherits, not through python's
/// own stdout: "started" in front of the parse was a pipedef that dumped bad json. A view's
/// programs the same, between its questions for the boss and the answer.
#[test]
fn what_a_pipedef_s_programs_print_stays_out_of_the_answer() {
    let source = r#"
import subprocess
from bettertest import Labels, log, task, view

subprocess.run(["echo", "started"], check=True)

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
def unit():
    pass

@view()
def logs(run):
    subprocess.run(["echo", "drawing"], check=True)
    text = log(unit)
    subprocess.run(["echo", "drawn"], check=True)
    return {"data": [{"type": "table", "cells": {"values": [[text]]}}]}
"#;
    let pipeline = run(parse(source)).expect("parses");
    assert_eq!(pipeline.tasks[0].name, "unit");
    let views = run(ask("views", source, Some(&a_run()), |_| {
        Ok("the log".into())
    }));
    let views: Value = serde_json::from_str(&views.expect("drawn")).unwrap();
    assert_eq!(
        views[0]["figure"]["data"][0]["cells"]["values"][0][0],
        "the log"
    );
}

/// A program the pipedef started and left running holds stderr open, and the parse waited for it
/// to end, failing at the limit if it never did, though python had answered.
#[test]
fn a_parse_does_not_wait_for_what_the_pipedef_left_running() {
    let source = r#"
import subprocess
from bettertest import Labels, task

subprocess.Popen(["sleep", "30"])

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
def unit():
    pass
"#;
    let started = std::time::Instant::now();
    let pipeline = run(parse(source)).expect("parses");
    assert_eq!(pipeline.tasks[0].name, "unit");
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
}

/// What the program the pipedef left running held, stderr, held back the complaint of a pipedef
/// that then failed: the parse waited out its limit and said only that.
#[test]
fn a_broken_pipedef_says_why_at_once_though_it_left_a_program_running() {
    let source = "import subprocess\nsubprocess.Popen(['sleep', '90'])\n1 / 0\n";
    let started = std::time::Instant::now();
    let err = run(parse(source)).expect_err("broken");
    assert!(
        err.ends_with("ZeroDivisionError: division by zero\n"),
        "{err:?}"
    );
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
}

/// The boss parses a pipedef again whenever it changed, and draws views on every look at a run's
/// results: a program the pipedef's top level started and left running ends with each python,
/// rather than one more of it staying on the boss each time.
#[test]
fn what_a_parse_left_running_does_not_outlive_it() {
    let mark = Uuid::new_v4().simple().to_string();
    let source = format!(
        "import subprocess\n\
         from bettertest import Labels, task\n\
         subprocess.Popen(['sh', '-c', 'sleep 30; :', '{mark}'])\n\
         class Label(Labels):\n    x86 = 'x86'\n\
         @task(labels=[Label.x86])\ndef unit():\n    pass\n"
    );
    run(parse(&source)).expect("parses");
    let running = || {
        let processes = std::fs::read_dir("/proc").unwrap().flatten();
        let cmdline =
            |p: std::fs::DirEntry| std::fs::read(p.path().join("cmdline")).unwrap_or_default();
        processes
            .map(cmdline)
            .any(|c| String::from_utf8_lossy(&c).contains(&mark))
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while running() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        !running(),
        "the program the pipedef started is still running"
    );
}

/// A complaint with bytes that are not UTF-8 is still the complaint, not nothing.
#[test]
fn a_complaint_that_is_not_utf8_still_says_why() {
    let source = "import sys\nsys.stderr.buffer.write(b'caf\\xe9\\n')\nsys.stderr.flush()\n1 / 0\n";
    let err = run(parse(source)).expect_err("broken");
    assert!(err.starts_with("caf\u{fffd}\n"), "{err:?}");
    assert!(
        err.ends_with("ZeroDivisionError: division by zero\n"),
        "{err:?}"
    );
}

/// Glue starts a task by its name at the pipedef's top level, so each needs one, and only one: of
/// two functions named alike, the first could never start, and its test would be lost without a word.
#[test]
fn a_task_without_a_name_of_its_own_does_not_parse() {
    let head = "from bettertest import Labels, task\n\n\
                class Label(Labels):\n    x86 = \"x86\"\n\n\
                @task(labels=[Label.x86])\ndef unit():\n    pass\n\n";
    let cases = [
        (
            "@task(labels=[Label.x86])\ndef unit():\n    pass\n",
            "ValueError: task unit is not at the pipedef's top level, or something defined after it has its name",
        ),
        (
            "unit = 5\n",
            "ValueError: task unit is not at the pipedef's top level, or something defined after it has its name",
        ),
        (
            "def make():\n    @task(labels=[Label.x86])\n    def inner():\n        pass\n\nmake()\n",
            "ValueError: task inner is not at the pipedef's top level",
        ),
        (
            "class Build:\n    @task(labels=[Label.x86])\n    def inner():\n        pass\n",
            "ValueError: task inner is not at the pipedef's top level",
        ),
        (
            "again = unit\n",
            "ValueError: task unit is also called again: give it one name",
        ),
    ];
    for (body, why) in cases {
        let err = run(parse(&format!("{head}{body}"))).expect_err(why);
        assert!(err.contains(why), "{body}\nsaid: {err}");
    }
}

/// Tasks come in the order the pipedef defines them, which free slots go by.
#[test]
fn tasks_are_in_the_order_of_the_pipedef() {
    let source = r#"
from bettertest import Labels, task

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
def second():
    pass

@task(labels=[Label.x86], depends=[second])
def first():
    pass
"#;
    let pipeline = run(parse(source)).expect("parses");
    let tasks: Vec<&str> = pipeline.tasks.iter().map(|t| &*t.name).collect();
    assert_eq!(tasks, ["second", "first"]);

    let pipeline = run(parse("import bettertest\n")).expect("parses");
    assert_eq!(pipeline.tasks, []);
}

/// A task needs the tasks it lists, those whose files its parameters ask for, and the one that
/// publishes its image or its Sandbox's, each once however many ways it depends on it.
#[test]
fn a_task_needs_every_task_it_depends_on_in_any_way() {
    let source = r#"
from pathlib import Path

from bettertest import Artifact, Labels, Sandbox, depends, task

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
def app():
    pass

@task(labels=[Label.x86])
def image():
    pass

@task(labels=[Label.x86], depends=[app, image])
def listed():
    pass

@task(labels=[Label.x86])
def named(deb: Path = depends(app, "app.deb"), retries: int = 3, *args, **kwargs):
    pass

@task(labels=[Label.x86])
def unnamed(deb: Path = depends(app)):
    pass

@task(labels=[Label.x86], image=Artifact(image, "image.tar"))
def own_image():
    pass

BOX = Sandbox(labels=[Label.x86], image=Artifact(image, "image.tar"))

@task(sandbox=BOX)
def sandbox_image():
    pass

@task(sandbox=BOX, depends=[sandbox_image, app])
def all_of_them(deb: Path = depends(app, "app.deb"), rpm: Path = depends(app, "app.rpm"), log: Path = depends(listed)):
    pass
"#;
    let pipeline = run(parse(source)).expect("parses");
    let needs: Vec<(&str, Vec<&str>)> = (pipeline.tasks.iter())
        .map(|task| (&*task.name, task.needs.iter().map(|n| &**n).collect()))
        .collect();
    assert_eq!(
        needs,
        [
            ("app", vec![]),
            ("image", vec![]),
            ("listed", vec!["app", "image"]),
            ("named", vec!["app"]),
            ("unnamed", vec!["app"]),
            ("own_image", vec!["image"]),
            ("sandbox_image", vec!["image"]),
            (
                "all_of_them",
                vec!["sandbox_image", "app", "listed", "image"]
            ),
        ]
    );
}

/// A dependency that could never be met, or a parameter nothing fills, is refused at parse rather
/// than found out by a run.
#[test]
fn a_dependency_that_cannot_be_met_does_not_parse() {
    let head = "from bettertest import Labels, depends, task\n\n\
                class Label(Labels):\n    x86 = \"x86\"\n\n\
                def helper():\n    pass\n\n\
                @task(labels=[Label.x86])\ndef build():\n    pass\n\n\
                @task(labels=[Label.x86], disabled=True)\ndef off():\n    pass\n\n";
    let cases = [
        (
            "@task(labels=[Label.x86], depends=[helper])\ndef t():\n    pass\n",
            "ValueError: <function helper at ",
        ),
        (
            "@task(labels=[Label.x86], depends=[\"build\"])\ndef t():\n    pass\n",
            "ValueError: 'build' is not a task: mark it with @task(...)",
        ),
        (
            "@task(labels=[Label.x86])\ndef t(app=depends(helper)):\n    pass\n",
            "ValueError: <function helper at ",
        ),
        (
            "@task(labels=[Label.x86])\ndef t(app=depends(build, \"../app\")):\n    pass\n",
            "ValueError: t: '../app' is not an artifact name",
        ),
        (
            "@task(labels=[Label.x86])\ndef t(app=depends(build, \"playwright-report\")):\n    pass\n",
            "ValueError: t: playwright-report is the task page's, not an artifact",
        ),
        (
            "@task(labels=[Label.x86], depends=[off])\ndef t():\n    pass\n",
            "ValueError: t depends on off, which is disabled: disable t too",
        ),
        (
            "@task(labels=[Label.x86])\ndef t(app=depends(off)):\n    pass\n",
            "ValueError: t depends on off, which is disabled: disable t too",
        ),
        (
            "@task(labels=[Label.x86])\ndef t(app):\n    pass\n",
            "ValueError: t: nothing says what its parameter app is: give it a default, like app: Path = depends(build)",
        ),
        (
            "@task(labels=[Label.x86])\ndef t(*, app):\n    pass\n",
            "ValueError: t: nothing says what its parameter app is",
        ),
        (
            "@task(labels=[Label.x86])\ndef t(app=depends(build), /):\n    pass\n",
            "ValueError: t: its parameter app is positional-only, and tasks get theirs by name",
        ),
        (
            // Only a list changed after the fact can name a task further down, or the task itself.
            "later = []\n\n@task(labels=[Label.x86], depends=later)\ndef t():\n    pass\n\n\
             @task(labels=[Label.x86])\ndef u():\n    pass\n\nlater.append(u)\n",
            "ValueError: t depends on u, which is defined after it: move it above",
        ),
    ];
    for (body, why) in cases {
        let err = run(parse(&format!("{head}{body}"))).expect_err(why);
        assert!(err.contains(why), "{body}\nsaid: {err}");
    }
}

/// What one task does to a Sandbox the next one finds, so which goes first has to be said: each
/// depends on the one before it, through others too, unless the Sandbox says it does not matter.
#[test]
fn tasks_that_share_a_sandbox_are_in_line_unless_it_says_otherwise() {
    let source = r#"
from bettertest import Labels, Sandbox, task

class Label(Labels):
    x86 = "x86"

BOX = Sandbox(labels=[Label.x86], image="debian")

@task(sandbox=BOX)
def a():
    pass

@task(labels=[Label.x86], depends=[a])
def between():
    pass

@task(sandbox=BOX, depends=[between])
def b():
    pass

@task(sandbox=BOX, depends=[b])
def c():
    pass
"#;
    let pipeline = run(parse(source)).expect("in line");
    assert!(!pipeline.sandboxes["BOX"].parallel);
    let sandboxes: Vec<Option<&str>> = (pipeline.tasks.iter())
        .map(|t| t.sandbox.as_deref())
        .collect();
    assert_eq!(sandboxes, [Some("BOX"), None, Some("BOX"), Some("BOX")]);

    let cases = [
        (
            source.replace("[between]", "[]"),
            "ValueError: b and a share Sandbox BOX, and neither depends on the other: add \
             depends=[a] to b, or independent=True to BOX if it does not matter which goes first",
        ),
        (
            // Both after a, but in no order of their own.
            source.replace("depends=[b]", "depends=[a]"),
            "ValueError: c and b share Sandbox BOX, and neither depends on the other",
        ),
    ];
    for (source, why) in cases {
        let err = run(parse(&source)).expect_err(why);
        assert!(err.contains(why), "{source}\nsaid: {err}");
        for (option, parallel) in [("independent", false), ("parallel", true)] {
            let said = source.replace(
                "image=\"debian\")",
                &format!("image=\"debian\", {option}=True)"),
            );
            let pipeline = run(parse(&said)).expect(option);
            assert_eq!(pipeline.sandboxes["BOX"].parallel, parallel, "{option}");
        }
    }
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
    let head = "from bettertest import Labels, Sandbox, task\n\n\
                class Label(Labels):\n    x86 = \"x86\"\n\n";
    let cases = [
        (
            "@task(labels=[Label.x86], image=\"debian\", vm=\"http://d.qcow2\")\ndef t():\n    pass\n",
            "a task gets an image or a vm, not both",
        ),
        (
            "@task(labels=[Label.x86], arch=\"aarch64\")\ndef t():\n    pass\n",
            "a task: arch is the architecture of a vm: give it a vm too",
        ),
        (
            "B = Sandbox(labels=[Label.x86], image=\"debian\", arch=\"aarch64\")\n\n@task(sandbox=B)\ndef t():\n    pass\n",
            "a Sandbox: arch is the architecture of a vm: give it a vm too",
        ),
        (
            "@task(labels=[Label.x86], timeout=0)\ndef t():\n    pass\n",
            "timeout is a finite number of seconds above 0, not 0",
        ),
        (
            "@task(labels=[Label.x86], timeout=True)\ndef t():\n    pass\n",
            "timeout is a finite number of seconds above 0, not True",
        ),
        (
            "@task(labels=[Label.x86], timeout=float(\"inf\"))\ndef t():\n    pass\n",
            "timeout is a finite number of seconds above 0, not inf",
        ),
        (
            "@task(labels=[Label.x86], timeout=float(\"nan\"))\ndef t():\n    pass\n",
            "timeout is a finite number of seconds above 0, not nan",
        ),
        (
            "@task(labels=[\"x86\"])\ndef t():\n    pass\n",
            "TypeError: t: labels are members of the pipedef's Labels class, like Label.arm, not 'x86'",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=\"debian\")\n\n@task(sandbox=BOX, timeout=5, image=\"fedora\")\ndef t():\n    pass\n",
            "a task in a Sandbox runs where the Sandbox is: leave out labels, image, vm and arch",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=\"debian\")\n\n@task(sandbox=BOX, labels=[Label.x86])\ndef t():\n    pass\n",
            "a task in a Sandbox runs where the Sandbox is: leave out labels, image, vm and arch",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86])\n",
            "a Sandbox is an image or a vm: give it one of them",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=\"debian\")\n\n@task(labels=[Label.x86])\ndef t():\n    pass\n",
            "no task runs in Sandbox BOX",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=\"debian\")\nAGAIN = BOX\n\n@task(sandbox=BOX)\ndef t():\n    pass\n",
            "Sandbox BOX is also called AGAIN: give it one name",
        ),
        (
            "@task(sandbox=Sandbox(labels=[Label.x86], image=\"debian\"))\ndef t():\n    pass\n",
            "ValueError: t: its Sandbox is not one the pipedef declares at its top level",
        ),
        (
            "class More(Labels):\n    gpu = \"gpu\"\n\n@task(labels=[Label.x86])\ndef t():\n    pass\n",
            "a pipedef declares its labels in one Labels class, not in Label, More",
        ),
        (
            "@task(labels=[Label.x86], disabled=1)\ndef t():\n    pass\n",
            "TypeError: disabled is True or False, not 1",
        ),
        (
            "@task(labels=[Label.x86], disabled=\"yes\")\ndef t():\n    pass\n",
            "TypeError: disabled is True or False, not 'yes'",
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

from bettertest import Labels, task, view

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86])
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
    return Figure([{"type": "bar", "x": ["unit"], "y": [len(run["tasks"])]}])

@view()
def no_bars(run):
    return Figure([{"type": "bar", "x": [], "y": []}])
"#;
    let views = run(ask("views", source, Some(&a_run()), |_| Ok(String::new()))).expect("views");
    let views: Value = serde_json::from_str(&views).expect("json");
    let figure = serde_json::json!({
        "data": [{"type": "bar", "x": ["unit"], "y": [a_run().tasks.len()]}],
        "layout": {"title": {"text": "tests"}},
    });
    assert_eq!(
        views,
        serde_json::json!([{"name": "bars", "wide": true, "figure": figure}])
    );
}

/// The sqlite pipeline: testfixture, then every script testrunner.tcl's full run has, each a task
/// named after its file, in the order testrunner.tcl started them, all at once in one container of
/// the image testfixture made. Two scripts named alike would leave one task for both, and a lost
/// test.
#[test]
fn the_sqlite_pipedef_has_a_task_per_script_in_testrunner_s_order() {
    let source = include_str!("../../pipedefs/sqlite.py");
    let pipeline = run(parse(source)).expect("pipedef");
    let [testfixture, tests @ ..] = &pipeline.tasks[..] else {
        panic!("no tasks");
    };
    assert_eq!(testfixture.name, "testfixture");
    assert_eq!(testfixture.sandbox, None);
    assert!(testfixture.needs.is_empty());
    assert_eq!(pipeline.sandboxes.len(), 1);
    let sandbox = &pipeline.sandboxes["SQLITE"];
    assert_eq!(
        sandbox.image,
        Some(Image::Name("bettertest-sqlite:3540100".into()))
    );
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
    let names: Vec<String> = tests.iter().map(|t| t.name.clone()).collect();
    assert_eq!(names, expected);
    assert_eq!(expected[..2], ["shared3", "sort4"]);
    let unique: std::collections::BTreeSet<_> = expected.iter().collect();
    assert_eq!(unique.len(), expected.len());
    assert!(tests.iter().all(|t| t.timeout == Some(1200.0)
        && t.image.is_none()
        && t.sandbox.as_deref() == Some("SQLITE")
        && t.needs == ["testfixture"]));
}

/// What a task's depends() and get_artifact() ask of the boss, and what they make of its answers:
/// the run's artifact once, then the copy in inputs/; one asked for without a name under the name
/// the boss gives; the token in every request; the run it came from, logged; and the boss's reason,
/// when it has none, as the LookupError. Outside any run there is no boss to ask.
#[test]
fn a_task_fetches_artifacts_from_its_boss() {
    let script = r#"
import http.server, json, pathlib, sys, tempfile, threading, types
library = types.ModuleType("bettertest")
exec(sys.stdin.read(), library.__dict__)
asked = []
class Boss(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        asked.append([self.path, self.headers.get("Authorization")])
        found = not self.path.endswith("/gone.txt")
        body = b"made in a vm\n" if found else b"packages published no artifact named 'gone.txt'."
        self.send_response(200 if found else 404)
        if found:
            self.send_header("bettertest-run", "6dfde7aa-0000-4000-8000-000000000000")
            name = "only.txt" if self.path.endswith("/single") else "made.txt"
            self.send_header("bettertest-artifact", name)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *_):
        pass
boss = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Boss)
threading.Thread(target=boss.serve_forever, daemon=True).start()
task = tempfile.mkdtemp()
pathlib.Path(task, "inputs").mkdir()
library._files = {"dir": task, "boss": f"http://127.0.0.1:{boss.server_port}", "boss_token": "t0k3n", "boss_address": None, "run": "r1"}
@library.task()
def packages():
    pass
@library.task()
def single():
    pass
got = []
@library.task()
def check(named=library.depends(packages, "made.txt"), again=library.depends(packages, "made.txt"), only=library.depends(single), retries=3):
    got.extend([named, again, only])
    assert retries == 3
@library.task()
def late(gone=library.depends(packages, "gone.txt")):
    got.append("late ran without its file")
library._pipedef = globals()
library._start("check")
got.append(library.get_artifact(pipeline="app", task="packages", name="made.txt", run="latest"))
def refused(task):
    try:
        library._start(task)
    except LookupError as e:
        return str(e)
missing = refused("late")
texts = [p.read_text() for p in got]
got = [p.relative_to(task).as_posix() for p in got]
library._files["boss"] = None
alone = [refused("late")]
late.__defaults__ = (library.depends(single),)
alone.append(refused("late"))
print(json.dumps({"asked": asked, "got": got, "texts": texts, "missing": missing, "alone": alone}))
"#;
    let mut python = std::process::Command::new("python3")
        .args(["-I", "-c", script])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("python3");
    use std::io::Write;
    let mut stdin = python.stdin.take().unwrap();
    stdin.write_all(LIBRARY.as_bytes()).unwrap();
    drop(stdin);
    let out = python.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    let (said, result) = text.trim_end().rsplit_once('\n').unwrap();
    // Only the run it named once it is from another run: this run's needs no saying.
    assert_eq!(said, "got made.txt of app packages from run 6dfde7");
    let result: Value = serde_json::from_str(result).unwrap();
    let artifact = "/api/run/r1/artifact";
    let latest = "/api/pipeline/app/run/latest/artifact/packages";
    let alone = "this task runs alone, outside any run (dispatch), so there is no boss to ask.";
    assert_eq!(
        result,
        serde_json::json!({
            "asked": [
                [format!("{artifact}/packages/made.txt"), "Bearer t0k3n"],
                [format!("{artifact}/single"), "Bearer t0k3n"],
                [format!("{latest}/made.txt"), "Bearer t0k3n"],
                [format!("{artifact}/packages/gone.txt"), "Bearer t0k3n"],
            ],
            "got": [
                "inputs/this-run.packages/made.txt",
                "inputs/this-run.packages/made.txt",
                "inputs/this-run.single/only.txt",
                "inputs/app.latest.packages/made.txt",
            ],
            "texts": ["made in a vm\n", "made in a vm\n", "made in a vm\n", "made in a vm\n"],
            "missing": "packages published no artifact named 'gone.txt'.",
            "alone": [
                format!("Can't get artifact gone.txt of packages: {alone}"),
                format!("Can't get the artifact of single: {alone}"),
            ],
        })
    );
}

/// An artifact depends() or get_artifact() fetched is kept on the worker, and the next task there
/// that asks for it gets a copy without asking the boss again: one asked for by name, a task's only
/// one, and one of another run named by its id. One asked for by LATEST is fetched every time, as
/// it may be another run's. Tasks asking at once, on the worker's slots, download it once between
/// them, and each gets all of it. A task that writes to its copy leaves the kept one as it was.
#[test]
fn a_later_task_gets_an_artifact_the_worker_kept() {
    let script = r#"
import http.server, json, os, pathlib, subprocess, sys, tempfile, threading, time, types
library = types.ModuleType("bettertest")
source = sys.stdin.read()
exec(source, library.__dict__)
asked = []
class Boss(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        asked.append(self.path)
        time.sleep(0.3)
        body = b"x" * 1000000
        self.send_response(200)
        self.send_header("bettertest-artifact", "only.tgz")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *_):
        pass
boss = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Boss)
threading.Thread(target=boss.serve_forever, daemon=True).start()
run = "0b6f3c1e-5d2a-4e8b-9f10-123456789abc"
downloads = tempfile.mkdtemp()
def files():
    task = tempfile.mkdtemp()
    pathlib.Path(task, "inputs").mkdir()
    return {"dir": task, "boss": f"http://127.0.0.1:{boss.server_port}", "boss_token": None, "boss_address": None, "run": run, "downloads": downloads}
library._files = files()
@library.task()
def build():
    pass
library._pipedef = globals()
named = f"{library._files['boss']}/api/run/{run}/artifact/build/tests.tgz"
only = f"{library._files['boss']}/api/run/{run}/artifact/build"
other = f"{library._files['boss']}/api/pipeline/app/run/6dfde7aa-0000-4000-8000-000000000000/artifact/build/tests.tgz"
latest = f"{library._files['boss']}/api/pipeline/app/run/latest/artifact/build/tests.tgz"
counts = []
got = []
for url, source_, name in [(named, ["this-run", "build"], "tests.tgz"), (only, ["this-run", "build"], None), (other, ["app", "6dfde7aa-0000-4000-8000-000000000000", "build"], "tests.tgz"), (latest, ["app", "latest", "build"], "tests.tgz")]:
    before = len(asked)
    for _ in range(2):
        library._files = files()
        got.append(library._fetch(library._files, url, source_, name, None).read_bytes())
    counts.append(len(asked) - before)
# Tasks on other slots, each its own python, asking at once for one artifact none has.
library._files = files()
url = f"{library._files['boss']}/api/run/{run}/artifact/build/concurrent.tgz"
child = """
import sys, types, json
library = types.ModuleType("bettertest")
exec(sys.stdin.read(), library.__dict__)
library._files = json.loads(sys.argv[1])
print(len(library._fetch(library._files, sys.argv[2], ["this-run", "build"], "concurrent.tgz", None).read_bytes()))
"""
before = len(asked)
procs = [subprocess.Popen([sys.executable, "-I", "-c", child, json.dumps(files()), url], stdin=subprocess.PIPE, stdout=subprocess.PIPE) for _ in range(4)]
sizes = [int(p.communicate(source.encode())[0]) for p in procs]
concurrent = len(asked) - before
# A task writing to its copy.
library._files = files()
copy = library._fetch(library._files, named, ["this-run", "build"], "tests.tgz", None)
copy.write_bytes(b"changed")
library._files = files()
again = library._fetch(library._files, named, ["this-run", "build"], "tests.tgz", None).read_bytes()
kept = sorted(p.name for p in pathlib.Path(downloads).iterdir() if not p.name.startswith("."))
print(json.dumps({"counts": counts, "same": all(g == b"x" * 1000000 for g in got), "concurrent": concurrent, "sizes": sizes, "again": again == b"x" * 1000000, "kept": len(kept)}))
"#;
    let mut python = std::process::Command::new("python3")
        .args(["-I", "-c", script])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("python3");
    use std::io::Write;
    let mut stdin = python.stdin.take().unwrap();
    stdin.write_all(LIBRARY.as_bytes()).unwrap();
    drop(stdin);
    let out = python.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        result,
        serde_json::json!({
            "counts": [1, 1, 1, 2],
            "same": true,
            "concurrent": 1,
            "sizes": [1000000, 1000000, 1000000, 1000000],
            "again": true,
            "kept": 4,
        })
    );
}

/// What run() relays from a command's stdout (fd 1) and stderr (fd 2), as the writes it makes,
/// given a python function `write(out, err)` that writes to those pipes and then returns. Gathering
/// is 10 s here, so that a write it does not wait out is one that something ended early.
fn relayed(write: &str) -> Value {
    let script = format!(
        r#"
import json, os, sys, threading, time, types
library = types.ModuleType("bettertest")
exec(sys.stdin.read(), library.__dict__)
library.GATHER = 10
writes = []
real_write = os.write
def record(fd, data):
    if fd in (1, 2):
        writes.append([fd, bytes(data).decode()])
        return len(data)
    return real_write(fd, data)
os.write = record
out, err = os.pipe(), os.pipe()
{write}
def writer():
    write(out[1], err[1])
    os.close(out[1])
    os.close(err[1])
threading.Thread(target=writer).start()
started = time.monotonic()
copied = library._relay(out[0], err[0])
took = time.monotonic() - started
real_write(1, json.dumps({{"writes": writes, "copied": copied.decode(), "quick": took < 5}}).encode())
"#
    );
    let mut python = std::process::Command::new("python3")
        .args(["-I", "-c", &script])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("python3");
    use std::io::Write;
    let mut stdin = python.stdin.take().unwrap();
    stdin.write_all(LIBRARY.as_bytes()).unwrap();
    drop(stdin);
    let out = python.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// A command that flushes every line (SQLite's tester) would cost a wakeup a line: once a line
/// has gone on, those after it gather until the command ends, here, or the other stream speaks.
#[test]
fn lines_that_follow_one_go_on_together() {
    let relayed = relayed(
        "
def write(out, err):
    for line in (b'a\\n', b'b\\n', b'c\\n'):
        os.write(out, line)
        time.sleep(0.05)
",
    );
    assert_eq!(
        relayed,
        serde_json::json!({
            "writes": [[1, "a\n"], [1, "b\nc\n"]],
            "copied": "a\nb\nc\n",
            "quick": true,
        })
    );
}

/// A line of the other stream ends the gathering at once, and goes after what gathered before it.
#[test]
fn a_line_of_the_other_stream_goes_in_its_place() {
    let relayed = relayed(
        "
def write(out, err):
    os.write(out, b'out 1\\n')
    time.sleep(0.05)
    os.write(out, b'out 2\\n')
    time.sleep(0.05)
    os.write(err, b'err 1\\n')
    time.sleep(0.05)
    os.write(out, b'out 3\\n')
    time.sleep(0.05)
    os.write(err, b'err 2\\n')
",
    );
    assert_eq!(
        relayed,
        serde_json::json!({
            "writes": [
                [1, "out 1\n"],
                [1, "out 2\n"],
                [2, "err 1\n"],
                [1, "out 3\n"],
                [2, "err 2\n"],
            ],
            "copied": "out 1\nout 2\nout 3\n",
            "quick": true,
        })
    );
}

/// A task gets the secrets it names, each once, and no other's; a name that could not be a key of
/// the file is refused. Tasks of a parallel Sandbox get theirs too: each has a file of its own.
#[test]
fn a_task_s_secrets_are_the_ones_it_names() {
    let source = r#"
from bettertest import Labels, Sandbox, task

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86], secrets=["TOKEN", "KEY", "KEY", "CLIENT_ID"])
def upload():
    pass

@task(labels=[Label.x86], secrets=("TOKEN",))
def check():
    pass

@task(labels=[Label.x86])
def neither():
    pass
"#;
    let secrets = |source: &str| -> Vec<Vec<String>> {
        let pipeline = run(parse(source)).expect("pipedef");
        let tasks = pipeline.tasks.iter();
        tasks.map(|t| t.secrets.clone()).collect()
    };
    let expected = [vec!["TOKEN", "KEY", "CLIENT_ID"], vec!["TOKEN"], vec![]];
    assert_eq!(secrets(source), expected);

    let bad = source.replace(r#"secrets=("TOKEN",)"#, r#"secrets=["2FA"]"#);
    let err = run(parse(&bad)).expect_err("a bad name");
    assert!(
        err.contains("ValueError: check: '2FA' is not a secret's name"),
        "{err}"
    );

    let parallel = source
        .replace("@task(labels=[Label.x86]", "@task(sandbox=BOX")
        .replace(
            "    x86 = \"x86\"\n",
            "    x86 = \"x86\"\n\nBOX = Sandbox(labels=[Label.x86], image=\"debian:trixie\", parallel=True)\n",
        );
    assert_eq!(secrets(&parallel), expected);
}

/// A task and a Sandbox may each start from a `docker save` tarball another task published, its
/// name given either way. A plain image stays a string.
#[test]
fn an_image_may_be_an_artifact_of_another_task() {
    let source = r#"
from bettertest import Artifact, Labels, Sandbox, task

class Label(Labels):
    x86 = "x86"

@task(labels=[Label.x86], image="debian:trixie")
def app_image():
    pass

BOX = Sandbox(labels=[Label.x86], image=Artifact(app_image, name="app.tar"))

@task(labels=[Label.x86], image=Artifact(app_image, "app.tar"))
def own():
    pass

@task(sandbox=BOX)
def shared():
    pass
"#;
    let pipeline = run(parse(source)).expect("pipedef");
    let app = Some(Image::Artifact(ArtifactImage {
        task: "app_image".into(),
        name: "app.tar".into(),
    }));
    let [app_image, own, shared] = &pipeline.tasks[..] else {
        panic!("{:?}", pipeline.tasks);
    };
    assert_eq!(app_image.image, Some(Image::Name("debian:trixie".into())));
    assert_eq!(own.image, app);
    assert_eq!(shared.image, None);
    assert_eq!(pipeline.sandboxes["BOX"].image, app);

    // As JSON, a name is a string and an artifact the task and name.
    let json: Value = serde_json::to_value(&pipeline).unwrap();
    assert_eq!(json["tasks"][0]["image"], "debian:trixie");
    assert_eq!(
        json["sandboxes"]["BOX"]["image"],
        serde_json::json!({"task": "app_image", "name": "app.tar"})
    );
}

/// An artifact image comes from a task that publishes it before the container starts, and has an
/// artifact's name.
#[test]
fn an_artifact_image_no_task_publishes_in_time_or_with_a_bad_name_does_not_parse() {
    let head = "from bettertest import Artifact, Labels, Sandbox, task\n\n\
                class Label(Labels):\n    x86 = \"x86\"\n\n\
                @task(labels=[Label.x86])\ndef app_image():\n    pass\n\n\
                @task(labels=[Label.x86], disabled=True)\ndef off():\n    pass\n\n";
    let cases = [
        (
            "@task(labels=[Label.x86], image=Artifact(\"app_image\", \"x.tar\"))\ndef t():\n    pass\n",
            "ValueError: 'app_image' is not a task: mark it with @task(...)",
        ),
        (
            "@task(labels=[Label.x86], image=Artifact(off, \"x.tar\"))\ndef t():\n    pass\n",
            "ValueError: t depends on off, which is disabled: disable t too",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=Artifact(off, \"x.tar\"))\n\n@task(sandbox=BOX)\ndef t():\n    pass\n",
            "ValueError: t depends on off, which is disabled: disable t too",
        ),
        (
            // The task that publishes a Sandbox's image cannot run in it.
            "BOX = Sandbox(labels=[Label.x86], image=\"debian\")\n\n@task(sandbox=BOX)\ndef t():\n    pass\n\nBOX.image = Artifact(t, \"x.tar\")\n",
            "ValueError: t depends on t, which is defined after it",
        ),
        (
            "@task(labels=[Label.x86], image=Artifact(app_image, \"../x.tar\"))\ndef t():\n    pass\n",
            "ValueError: t: '../x.tar' is not an artifact name",
        ),
        (
            "@task(labels=[Label.x86], image=Artifact(app_image, \"playwright-report\"))\ndef t():\n    pass\n",
            "ValueError: t: playwright-report is the task page's, not an artifact",
        ),
        (
            "BOX = Sandbox(labels=[Label.x86], image=Artifact(app_image, \"../x.tar\"))\n\n@task(sandbox=BOX)\ndef t():\n    pass\n",
            "ValueError: Sandbox BOX: '../x.tar' is not an artifact name",
        ),
    ];
    for (body, why) in cases {
        let err = run(parse(&format!("{head}{body}"))).expect_err(why);
        assert!(err.contains(why), "{body}\nsaid: {err}");
    }
}

/// What a library call says when it cannot do what it was asked: one that needs a task, called
/// outside any (at a pipedef's top level, say), and an artifact's name that no artifact could
/// have, refused before anything else, wherever a name is given.
#[test]
fn the_library_refuses_calls_outside_a_task_and_names_no_artifact_could_have() {
    let script = r#"
import json, sys, types
library = types.ModuleType("bettertest")
exec(sys.stdin.read(), library.__dict__)
@library.task()
def packages():
    pass
@library.task()
def check(deb=library.depends(packages, "app.deb")):
    pass
library._pipedef = globals()
said = []
def say(call):
    try:
        call()
        said.append(None)
    except Exception as e:
        said.append(f"{type(e).__name__}: {e}")
say(lambda: library.artifact("app.deb", name="app.deb"))
say(lambda: library.playwright("report"))
say(lambda: library._start("check"))
say(lambda: library.get_artifact(pipeline="app", task="packages", name="app.deb", run="latest"))
for name in ["../app.deb", ".hidden", 5, "playwright-report"]:
    say(lambda: library.artifact("app.deb", name=name))
library._run = {"id": "r1", "tasks": [{"id": "t1", "name": "packages"}]}
say(lambda: library.embed(packages, name="playwright-report"))
say(lambda: library.embed(check, name="report.html"))
print(json.dumps([said, library.embed(packages, name="report.html")]))
"#;
    let mut python = std::process::Command::new("python3")
        .args(["-I", "-c", script])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("python3");
    use std::io::Write;
    let mut stdin = python.stdin.take().unwrap();
    stdin.write_all(LIBRARY.as_bytes()).unwrap();
    drop(stdin);
    let out = python.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    let (logged, said) = text.trim_end().rsplit_once('\n').unwrap();
    // A name is checked before artifact() logs it, so only the calls outside a task got that far.
    assert_eq!(logged, "$ artifact app.deb\n$ playwright report");
    let said: Value = serde_json::from_str(said).unwrap();
    let not_a_name = "is not an artifact name, which is letters, digits, '.', '-' and '_', not \
                      starting with '.'";
    assert_eq!(
        said,
        serde_json::json!([
            [
                    "RuntimeError: only a task can call artifact() or playwright()",
                "RuntimeError: only a task can call artifact() or playwright()",
                "RuntimeError: only a task can call depends() or get_artifact()",
                "RuntimeError: only a task can call depends() or get_artifact()",
                format!("ValueError: artifact(): '../app.deb' {not_a_name}"),
                format!("ValueError: artifact(): '.hidden' {not_a_name}"),
                format!("ValueError: artifact(): 5 {not_a_name}"),
                "ValueError: artifact(): playwright-report is the task page's, not an artifact",
                "ValueError: embed(): playwright-report is the task page's, not an artifact",
                "LookupError: run r1 has no task check",
            ],
            {"page": "/api/run/r1/artifact/packages/report.html"},
        ])
    );
}

/// A Sandbox says where it runs, what it starts from, and whether its tasks run at once. Its labels
/// are checked as a task's.
#[test]
fn a_sandbox_says_where_it_runs_and_what_it_starts() {
    let source = r#"
from bettertest import Labels, Sandbox, task

class Label(Labels):
    arm = "arm"

FEDORA = Sandbox(labels=[Label.arm], vm="https://f.qcow2", arch="aarch64")
DEBIAN = Sandbox(labels=[Label.arm], vm="https://d.qcow2", arch="x86_64", parallel=True)

@task(sandbox=DEBIAN)
def a():
    pass

@task(sandbox=FEDORA)
def b():
    pass
"#;
    let pipeline = run(parse(source)).expect("pipedef");
    assert_eq!(
        pipeline.sandboxes["DEBIAN"],
        Sandbox {
            labels: vec!["arm".into()],
            image: None,
            vm: Some("https://d.qcow2".into()),
            arch: Some(Arch::X86_64),
            parallel: true,
        }
    );
    assert_eq!(
        pipeline.sandboxes["FEDORA"],
        Sandbox {
            labels: vec!["arm".into()],
            image: None,
            vm: Some("https://f.qcow2".into()),
            arch: Some(Arch::Aarch64),
            parallel: false,
        }
    );

    let bad = source.replace(
        r#"FEDORA = Sandbox(labels=[Label.arm],"#,
        r#"FEDORA = Sandbox(labels=["arm"],"#,
    );
    let err = run(parse(&bad)).expect_err("a label that is no Labels member");
    assert!(
        err.contains("Sandbox FEDORA: labels are members of the pipedef's Labels class"),
        "{err}"
    );
}

/// What `script` prints to stdout, run by python with the library as module `library` and stdin
/// its source.
fn library_says(script: &str) -> String {
    let script = format!(
        "import json, os, pathlib, sys, tempfile, types\n\
         library = types.ModuleType('bettertest')\n\
         exec(sys.stdin.read(), library.__dict__)\n\
         {script}"
    );
    let mut python = std::process::Command::new("python3")
        .args(["-I", "-c", &script])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("python3");
    use std::io::Write;
    let mut stdin = python.stdin.take().unwrap();
    stdin.write_all(LIBRARY.as_bytes()).unwrap();
    drop(stdin);
    let out = python.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// `disabled=True` keeps a task out of a normal run. Left out, a task is enabled. A disabled one may
/// depend on any other.
#[test]
fn a_disabled_task_parses_as_disabled() {
    let source = r#"
from bettertest import Labels, task

class Label(Labels):
    x86 = "x86"
    arm = "arm"

@task(labels=[Label.arm])
def arm():
    pass

@task(labels=[Label.x86], disabled=True, secrets=["ghcr_token"])
def x86():
    pass

@task(labels=[Label.x86], disabled=True, depends=[arm, x86])
def both():
    pass
"#;
    let pipeline = run(parse(source)).expect("pipedef");
    let tasks = &pipeline.tasks;
    assert!(!tasks[0].disabled);
    assert!(tasks[1].disabled);
    assert!(tasks[2].disabled);
    assert_eq!(tasks[1].secrets, ["ghcr_token"]);
    assert_eq!(tasks[1].labels, ["x86"]);
}

/// A string where a list goes is refused, rather than read as its letters: secrets="API_KEY" once
/// parsed as secrets A, P, I, _, K, E and Y, and the task failed at its start for want of them. A
/// lone label or task, where a list of them goes, is refused saying so too.
#[test]
fn a_list_of_one_given_alone_does_not_parse() {
    let head = "from bettertest import Labels, Sandbox, task\n\n\
                class Label(Labels):\n    x86 = \"x86\"\n\n";
    let cases = [
        (
            "@task(labels=[Label.x86], secrets=\"API_KEY\")\ndef t():\n    pass\n",
            "TypeError: t: secrets is a list, not 'API_KEY': ['API_KEY'] for one",
        ),
        (
            "@task(labels=Label.x86)\ndef t():\n    pass\n",
            "TypeError: t: labels is a list, not <Label.x86: 'x86'>",
        ),
        (
            "@task(labels=\"x86\")\ndef t():\n    pass\n",
            "TypeError: t: labels is a list, not 'x86'",
        ),
        (
            "B = Sandbox(labels=\"x86\", image=\"debian\")\n\n@task(sandbox=B)\ndef t():\n    pass\n",
            "TypeError: Sandbox B: labels is a list, not 'x86'",
        ),
        (
            "@task(labels=[Label.x86])\ndef a():\n    pass\n\n@task(labels=[Label.x86], depends=a)\ndef t():\n    pass\n",
            "TypeError: t: depends is a list, not <function a",
        ),
        (
            "@task(labels=[Label.x86])\ndef a():\n    pass\n\n@task(labels=[Label.x86], depends=\"a\")\ndef t():\n    pass\n",
            "TypeError: t: depends is a list, not 'a': ['a'] for one",
        ),
    ];
    for (body, why) in cases {
        let err = run(parse(&format!("{head}{body}"))).expect_err(why);
        assert!(err.contains(why), "{body}\nsaid: {err}");
    }
}

/// cache()'s key files, given as one string, rather than taking its letters for names
/// (cache("cargo", key_files="Cargo.lock") read files C, a, r, g...).
#[test]
fn cache_refuses_what_it_cannot_use() {
    let said = library_says(
        r#"
task = tempfile.mkdtemp()
pathlib.Path(task, "src").mkdir()
library._files = {"dir": task}
library._target = {"kind": "container", "id": "c", "commands": "/nonexistent/commands", "caches": task}
said = []
def say(call):
    try:
        call()
        said.append(None)
    except Exception as e:
        said.append(f"{type(e).__name__}: {e}")
say(lambda: library.cache("cargo", key_files="Cargo.lock", path="/root/.cargo"))
print(json.dumps(said))
"#,
    );
    let said: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(
        said,
        serde_json::json!([
            "TypeError: cache(): key_files is a list, not 'Cargo.lock': ['Cargo.lock'] for one",
        ])
    );
}

/// A view whose figure json cannot write (a datetime in it) shows why in its place, and the other
/// views still show: written all at once, it left every view of the run blank.
#[test]
fn a_view_json_cannot_write_shows_why_and_the_others_still_show() {
    let source = r#"
import datetime

from bettertest import view

@view()
def when(run):
    return {"data": [{"type": "bar", "x": [datetime.date(2026, 12, 19)], "y": [1]}]}

@view()
def bars(run):
    return {"data": [{"type": "bar", "x": ["unit"], "y": [1]}]}
"#;
    let views = run(ask("views", source, Some(&a_run()), |_| Ok(String::new()))).expect("views");
    let views: Value = serde_json::from_str(&views).expect("json");
    assert_eq!(views.as_array().map(Vec::len), Some(2), "{views}");
    assert_eq!(views[0]["name"], "when");
    let error = views[0]["error"].as_str().expect("error");
    assert!(
        // Python 3.14 goes on to say where in the figure it was.
        error.contains("TypeError: Object of type date is not JSON serializable\n"),
        "{error}"
    );
    assert_eq!(
        views[1],
        serde_json::json!({"name": "bars", "wide": false, "figure": {"data": [{"type": "bar", "x": ["unit"], "y": [1]}]}})
    );
}

/// A task the worker gave up on before its python came to it (its caller hung up, and its
/// directory went) is passed over: the python goes on to fork the next, and to say how each task
/// it forked ends. It crashed, and the tasks it was running failed with no exit code.
#[test]
fn a_task_the_worker_gave_up_on_stops_no_other() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let dir = crate::workdir::dir(&format!("glue-{}", Uuid::new_v4())).unwrap();
    std::fs::create_dir(dir.join("src")).unwrap();
    let pipedef = "\
from bettertest import Labels, task

class Label(Labels):
    x86 = 'x86'

@task(labels=[Label.x86])
def t():
    print('ran')
";
    let payload = |dir: &std::path::Path| {
        line(serde_json::json!({
            "secrets": null,
            "target": null,
            "files": {"dir": dir, "boss": null, "run": null},
            "task": "t",
        }))
    };
    let (code, stdout) = run(async {
        let listener = tokio::net::UnixListener::bind(dir.join("s")).unwrap();
        let mut python = glue("start").unwrap();
        let mut stdin = python.stdin.take().unwrap();
        let input = [
            line(LIBRARY),
            line(pipedef),
            payload(std::path::Path::new("/nonexistent/gone")),
            payload(&dir),
        ];
        stdin.write_all(&input.concat()).await.unwrap();
        let accepted = async {
            let accept = async || listener.accept().await.unwrap().0;
            let (code, mut stdout) = (accept().await, accept().await);
            let _stderr = accept().await;
            let mut printed = String::new();
            stdout.read_to_string(&mut printed).await.unwrap();
            let code = BufReader::new(code).lines().next_line().await.unwrap();
            (code, printed)
        };
        let ten = std::time::Duration::from_secs(10);
        tokio::time::timeout(ten, accepted)
            .await
            .expect("the task never started")
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(stdout, "ran\n");
    assert_eq!(code.as_deref(), Some("0"));
}

/// copy() takes a local path with a colon in it for a file, where docker cp would read it as a
/// container's and scp as a host's.
#[test]
fn copy_takes_a_local_path_with_a_colon_for_a_file() {
    let said = library_says(
        r#"
bin = tempfile.mkdtemp()
for tool in ("docker", "scp"):
    fake = pathlib.Path(bin, tool)
    fake.write_text(f'#!/bin/sh\necho "$@" >> {bin}/args\n')
    fake.chmod(0o755)
os.environ["PATH"] = f"{bin}:{os.environ['PATH']}"
os.chdir(bin)
library._target = {"kind": "container", "id": "c"}
library.copy("a:b.txt", "/x")
library._target = {"kind": "vm", "ssh": "ssh", "scp": "scp", "options": "-p 22"}
library.copy("a:b.txt", "/x")
args = pathlib.Path(bin, "args").read_text().replace(bin, "BIN").splitlines()
print(json.dumps(args))
"#,
    );
    let args: Value = serde_json::from_str(said.lines().last().unwrap()).unwrap();
    assert_eq!(
        args,
        serde_json::json!([
            "cp BIN/a:b.txt c:/x",
            "-r -S ssh -p 22 BIN/a:b.txt bt@127.0.0.1:/x",
        ])
    );
}

/// A python that stops reading its stdin (one too old for the library, say, which has the rest of
/// the input still to read) says why on stderr: that is the complaint, not the broken pipe.
#[test]
fn a_python_that_stops_reading_says_why() {
    let source = r#"
import json, os, sys, time
import bettertest
from bettertest import view

@view()
def gone(run):
    os.close(0)
    print(json.dumps({"log": "00000000-0000-0000-0000-000000000002"}), file=bettertest._answers, flush=True)
    time.sleep(0.5)
    print("python stopped reading", file=sys.stderr, flush=True)
    os._exit(1)
"#;
    let err =
        run(ask("views", source, Some(&a_run()), |_| Ok("a log".into()))).expect_err("no answer");
    assert_eq!(err, "python stopped reading\n");
}

/// One that ends without a word still says something: a blank notice reads as nothing wrong.
#[test]
fn a_python_that_ends_silently_says_so() {
    let err = run(parse("import os\nos._exit(0)")).expect_err("no answer");
    assert_eq!(err, "python3 ended without answering parse");
}

/// either() and @cache reach the boss, and are refused where they could not work.
#[test]
fn either_and_the_cache_decorator_parse() {
    let head = "from bettertest import Sandbox, cache, depends, either, task
@task(image='x')
@cache(keep=['target'])
def a(source=None): pass
@task()
def b(): pass
";
    let good = "\n@task()\ndef t(f=either(depends(a), depends(b, 'f'))): pass\n";
    let pipeline = run(parse(&format!("{head}{good}"))).expect("pipedef");
    assert!(pipeline.tasks[0].cached && !pipeline.tasks[1].cached);
    assert_eq!(pipeline.tasks[2].needs, ["a", "b"]);
    assert_eq!(pipeline.tasks[2].either, ["a", "b"]);
    let cases = [
        (
            "@task()\ndef t(f=either(depends(a))): pass",
            "either() takes two or more",
        ),
        (
            "@task()\ndef t(f=either(a, b)): pass",
            "either() takes two or more",
        ),
        (
            "@task(depends=[a])\ndef t(f=either(depends(a), depends(b))): pass",
            "t names a in either()",
        ),
        (
            "@task()\ndef t(f=either(depends(a), depends(b)), g=either(depends(a), depends(b))): pass",
            "one either() at most",
        ),
        (
            "BOX = Sandbox(image='x')\n@task(sandbox=BOX)\ndef t(f=either(depends(a), depends(b))): pass",
            "may be in a Sandbox",
        ),
        (
            "@task()\n@cache(keep=['o'])\ndef t(source=None): pass",
            "needs a container of the task's own",
        ),
        (
            "@task(image='x', secrets=['K'])\n@cache(keep=['o'])\ndef t(source=None): pass",
            "a task with secrets has none",
        ),
        (
            "@task(image='x')\n@cache(keep=['o'])\ndef t(): pass",
            "unpacks the tarball of parameter source",
        ),
        ("cache(keep=[])", "keep lists the directories"),
        ("cache(keep=['../o'])", "not a plain path"),
        ("cache(keep=['o/../p'])", "not a plain path"),
        ("cache(keep=['/o'])", "not a plain path"),
        ("cache(keep=['o; rm'])", "not a plain path"),
        ("cache(keep=['o', 'o/p'])", "is kept twice"),
        ("cache(keep=['o'], path='src')", "plain absolute path"),
    ];
    for (body, why) in cases {
        let err = run(parse(&format!("{head}\n{body}\n"))).expect_err(why);
        assert!(err.contains(why), "{body}\nsaid: {err}");
    }
}

/// @cache keeps only the directories named, puts the new sources around them, leaves unchanged
/// files' times alone, starts over after a failure, and gives a second task at once nothing kept.
/// The container is a directory here.
#[test]
fn the_cache_decorator_keeps_builds_and_replaces_sources() {
    let said = library_says(
        r##"
import io, shutil, subprocess, tarfile, time
d = tempfile.mkdtemp()
os.mkdir(d + "/caches")
src = d + "/src"
here = lambda p: p.replace("/.bettertest-caches", d + "/caches").replace("/tmp/.bettertest", d + "/.b")
def run(command):
    subprocess.run(["sh", "-c", here(command)], check=True)
    return ""
library.run = run
library.copy = lambda a, b: shutil.copyfile(a, here(b))
library._files = {"dir": d, "pipeline": "app"}
library._target = {"kind": "container", "caches": d + "/caches"}
clock = [1000]
time.time = lambda: clock[0]
seen = []
then = [None]

@library.task(image="x")
@library.cache(keep=["pkg/target"], path=src)
def build(source=d + "/s.tar"):
    os.makedirs(src + "/pkg/target", exist_ok=True)
    counter = pathlib.Path(src, "pkg/target/n")
    n = int(counter.read_text()) if counter.exists() else 0
    counter.write_text(str(n + 1))
    found = sorted(os.path.relpath(os.path.join(a, f), src) for a, _, fs in os.walk(src, followlinks=True) for f in fs)
    same = pathlib.Path(src, "pkg/same")
    seen.append([n, found, same.read_text(), int(same.stat().st_mtime) - 1000])
    pathlib.Path(src, "left").write_text("x")
    same.write_text("edited")
    todo, then[0] = then[0], None
    if todo:
        todo()

library._pipedef = globals()

def go(files, todo=None):
    with tarfile.open(d + "/s.tar", "w") as tar:
        for name, text in {"pkg/same": "s", **files}.items():
            entry = tarfile.TarInfo(name)
            entry.size = len(text)
            tar.addfile(entry, io.BytesIO(text.encode()))
    clock[0] += 10
    then[0] = todo
    shutil.rmtree(src, ignore_errors=True)  # a new container
    try:
        library._start("build")
    except (SystemExit, ValueError) as e:
        seen.append(type(e).__name__)

go({"old/f": "1"})
go({"new": "2"})
go({"new": "2", "pkg/same": "t"}, lambda: sys.exit(1))
# Another container at the same time.
def other():
    os.rename(src, src + ".first")
    library._start("build")
    shutil.rmtree(src)
    os.rename(src + ".first", src)
go({"new": "2"}, other)
go({"new": "2"})
clock[0] -= 10
go({"new": "2"})
go({"pkg/target/x": "in the sources"})
go({"../out": "x"})
shutil.rmtree(d)
print(json.dumps(seen))
"##,
    );
    let said: Value = serde_json::from_str(said.lines().last().unwrap()).unwrap();
    let n = "pkg/target/n";
    assert_eq!(
        said,
        serde_json::json!([
            [0, ["old/f", "pkg/same", n], "s", 10],
            [1, ["new", "pkg/same", n], "s", 10],
            [2, ["new", "pkg/same", n], "t", 30],
            "SystemExit",
            [0, ["new", "pkg/same", n], "s", 40],
            [0, ["new", "pkg/same", n], "s", 40],
            [1, ["new", "pkg/same", n], "s", 40],
            // Within the same second, times could not tell old from new.
            [0, ["new", "pkg/same", n], "s", 50],
            "ValueError",
            "ValueError",
        ])
    );
}

/// A worker that holds an artifact of an earlier run, or published it itself, offers it to the
/// boss and takes its own copy when the boss says it is the same.
#[test]
fn an_artifact_the_worker_holds_is_not_sent_again() {
    let said = library_says(
        r##"
import hashlib, http.server, shutil, threading, uuid
body, sent = [b"one"], []
class Boss(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        same = self.headers.get("If-None-Match") == '"%s"' % hashlib.sha256(body[0]).hexdigest()
        sent.append("same" if same else "whole")
        self.send_response(304 if same else 200)
        self.send_header("bettertest-artifact", "a.bin")
        self.send_header("Content-Length", "0" if same else str(len(body[0])))
        self.end_headers()
        if not same:
            self.wfile.write(body[0])
    def log_message(self, *_):
        pass
boss = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Boss)
threading.Thread(target=boss.serve_forever, daemon=True).start()
downloads = tempfile.mkdtemp()
@library.task()
def build():
    pass
library._pipedef = globals()
def task(run=None, name="test"):
    d = tempfile.mkdtemp()
    os.mkdir(d + "/inputs")
    os.mkdir(d + "/outputs")
    library._files = {"dir": d, "boss": f"http://127.0.0.1:{boss.server_port}", "run": run or str(uuid.uuid4()), "downloads": downloads, "pipeline": "app", "task": name}
    return d
got = []
def get(name="a.bin", run=None):
    task(run)
    f = library._depended_on(library.depends(build, name))
    got.append(f.name + " " + f.read_text())
    f.write_text("mine")
run = str(uuid.uuid4())
get()
get(run=run)
get(run=run)
body[0] = b"two"
get()
get(None)
get(None)
d = task(name="build")
pathlib.Path(d, "made").write_text("three")
library.artifact(d + "/made", name="a.bin")
body[0] = b"three"
get()
print(json.dumps([sent, got]))
"##,
    );
    let said: Value = serde_json::from_str(said.lines().last().unwrap()).unwrap();
    assert_eq!(
        said,
        serde_json::json!([
            ["whole", "same", "whole", "whole", "same", "same"],
            [
                "a.bin one",
                "a.bin one",
                "a.bin one",
                "a.bin two",
                "a.bin two",
                "a.bin two",
                "a.bin three"
            ]
        ])
    );
}

/// A download cut short fails, and leaves nothing for this task or the next.
#[test]
fn a_download_cut_short_is_not_kept() {
    let said = library_says(
        r##"
import http.server, threading, uuid
cut = [True]
class Boss(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "5")
        self.end_headers()
        self.wfile.write(b"wh" if cut[0] else b"whole")
    def log_message(self, *_):
        pass
boss = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Boss)
threading.Thread(target=boss.serve_forever, daemon=True).start()
downloads, run = tempfile.mkdtemp(), str(uuid.uuid4())
@library.task()
def build():
    pass
library._pipedef = globals()
def get():
    d = tempfile.mkdtemp()
    os.mkdir(d + "/inputs")
    library._files = {"dir": d, "boss": f"http://127.0.0.1:{boss.server_port}", "run": run, "downloads": downloads, "pipeline": "app", "task": "test"}
    try:
        return library._depended_on(library.depends(build, "a.bin")).read_text()
    except ConnectionError as e:
        left = [f for _, _, fs in os.walk(d) for f in fs]
        left += [f for _, _, fs in os.walk(downloads) for f in fs if not f.endswith(".lock")]
        return [str(e), left]
first = get()
cut[0] = False
print(json.dumps([first, get()]))
"##,
    );
    let said: Value = serde_json::from_str(said.lines().last().unwrap()).unwrap();
    assert_eq!(
        said,
        serde_json::json!([
            ["the download of a.bin was cut short, 3 bytes missing", []],
            "whole"
        ])
    );
}

#[test]
fn constants_are_a_finite_typed_list() {
    let task = "from bettertest import task\n\n@task()\ndef a():\n    pass\n";
    let parsed = |head: &str| run(parse(&format!("{head}{task}")));
    assert!(!parsed("").unwrap().constants.auto_rebase);
    assert!(
        parsed("import bettertest\nbettertest.AUTO_REBASE = True\n")
            .unwrap()
            .constants
            .auto_rebase
    );
    assert!(
        parsed("import bettertest as bt\nbt.AUTO_REBASE = True\n")
            .unwrap()
            .constants
            .auto_rebase
    );
    assert!(
        parsed("AUTO_REBASE = True\n")
            .unwrap()
            .constants
            .auto_rebase
    );

    let unknown = parsed("import bettertest\nbettertest.AUTO_REBAS = True\n").unwrap_err();
    assert!(
        unknown.contains("AUTO_REBAS is not a bettertest constant; did you mean AUTO_REBASE?"),
        "{unknown}"
    );
    let unknown = parsed("import bettertest\nbettertest.RANDOM_THING = True\n").unwrap_err();
    assert!(
        unknown.contains("RANDOM_THING is not a bettertest constant"),
        "{unknown}"
    );
    let unknown = parsed("import bettertest\nprint(bettertest.RANDOM_THING)\n").unwrap_err();
    assert!(
        unknown.contains("RANDOM_THING is not a bettertest constant"),
        "{unknown}"
    );
    let unknown = parsed("from bettertest import RANDOM_THING\n").unwrap_err();
    assert!(
        unknown.contains("RANDOM_THING is not a bettertest constant"),
        "{unknown}"
    );

    let wrong = parsed("import bettertest\nbettertest.AUTO_REBASE = 1\n").unwrap_err();
    assert!(wrong.contains("AUTO_REBASE is bool, not 1"), "{wrong}");
    let wrong = parsed("AUTO_REBASE = \"yes\"\n").unwrap_err();
    assert!(wrong.contains("AUTO_REBASE is bool, not 'yes'"), "{wrong}");
}
