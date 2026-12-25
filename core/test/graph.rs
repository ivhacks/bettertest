// Tests of boss/graph.rs, a child module of it (see the #[path] at its end).

use super::*;
use bettertest_shared::{Stage, TASKS};
use std::collections::BTreeMap;

use Fate::{Doomed, Ready, Waits};
use TaskState::{Fail, Pass, Pending, Running, Skipped};

/// A pipeline of `tasks`: each one's name, the Sandbox it runs in ("" for none), and the tasks it
/// depends on.
fn pipeline(tasks: &[(&str, &str, &[&str])]) -> Pipeline {
    let tasks = tasks.iter().map(|(name, sandbox, needs)| Task {
        name: name.to_string(),
        worker: None,
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        timeout: None,
        sandbox: (!sandbox.is_empty()).then(|| sandbox.to_string()),
        needs: (needs.iter())
            .map(|n| (TASKS.into(), n.to_string()))
            .collect(),
        secrets: vec![],
        disabled: false,
    });
    Pipeline {
        stages: vec![Stage {
            name: TASKS.into(),
            sandbox: None,
            tasks: tasks.collect(),
        }],
        sandboxes: BTreeMap::new(),
    }
}

/// Which tasks run again when only `asked` does.
fn again(pipeline: &Pipeline, asked: &str) -> Vec<String> {
    let graph = Graph::new(pipeline);
    let marks = graph.tasks.iter().map(|task| task.name == asked).collect();
    let again = graph.runs_again(marks);
    (graph.tasks.iter().zip(again))
        .filter_map(|(task, again)| again.then(|| task.name.clone()))
        .collect()
}

/// Two binaries, built, tested apart and then run together.
fn hello_world() -> Pipeline {
    pipeline(&[
        ("build_hello", "", &[]),
        ("build_world", "", &[]),
        ("test_hello", "", &["build_hello"]),
        ("test_world", "", &["build_world"]),
        ("together", "", &["build_hello", "build_world"]),
    ])
}

/// A task is ready once all it depends on has passed, whatever else is still running.
#[test]
fn a_task_waits_only_for_what_it_depends_on() {
    let pipeline = hello_world();
    let graph = Graph::new(&pipeline);
    let fates = graph.fates(&[Pending; 5]);
    let wait = Some(Waits);
    assert_eq!(fates, [Some(Ready), Some(Ready), wait, wait, wait]);
    // World is built, hello is not: its test does not wait.
    let fates = graph.fates(&[Running, Pass, Pending, Pending, Pending]);
    assert_eq!(fates, [None, None, wait, Some(Ready), wait]);
}

/// What depends on a failed task never runs, nor what depends on that; the rest does.
#[test]
fn a_failure_dooms_only_what_depends_on_it() {
    let pipeline = hello_world();
    let graph = Graph::new(&pipeline);
    let fates = graph.fates(&[Fail, Pass, Pending, Pending, Pending]);
    let doomed = Some(Doomed);
    assert_eq!(fates, [None, None, doomed, Some(Ready), doomed]);

    let line = pipeline_line();
    let graph = Graph::new(&line);
    for ended in [Fail, Skipped] {
        assert_eq!(
            graph.fates(&[ended, Pending, Pending]),
            [None, doomed, doomed]
        );
    }
}

fn pipeline_line() -> Pipeline {
    pipeline(&[("a", "", &[]), ("b", "", &["a"]), ("c", "", &["b"])])
}

#[test]
fn restarting_a_task_runs_again_only_what_depends_on_it() {
    let pipeline = hello_world();
    let world = ["build_world", "test_world", "together"];
    assert_eq!(again(&pipeline, "build_world"), world);
    assert_eq!(again(&pipeline, "test_world"), ["test_world"]);
    assert_eq!(again(&pipeline_line(), "a"), ["a", "b", "c"]);
}

/// A Sandbox goes with its run: a task that builds on what others did there needs them again, and
/// what depends on those runs again too. Tasks there it does not depend on stay as they ended.
#[test]
fn restarting_a_task_in_a_sandbox_builds_the_sandbox_up_again() {
    let pipeline = pipeline(&[
        ("package", "", &[]),
        ("boot", "VM", &[]),
        ("install", "VM", &["package"]),
        ("reboot", "VM", &["install"]),
        ("services", "VM", &["reboot"]),
        ("web", "VM", &["reboot"]),
        ("report", "", &["web"]),
    ]);
    let all = ["install", "reboot", "services", "web", "report"];
    assert_eq!(again(&pipeline, "web"), all);
    assert_eq!(again(&pipeline, "boot"), ["boot"]);
    assert_eq!(again(&pipeline, "report"), ["report"]);
}

/// Of a task that depends on one in the same Sandbox through one that is not, both count.
#[test]
fn what_a_task_builds_on_is_found_through_other_tasks() {
    let pipeline = pipeline(&[
        ("write", "VM", &[]),
        ("elsewhere", "", &["write"]),
        ("read", "VM", &["elsewhere"]),
    ]);
    let graph = Graph::new(&pipeline);
    assert_eq!(graph.built_on(2), [0]);
    assert_eq!(graph.built_on(1), Vec::<usize>::new());
    assert_eq!(again(&pipeline, "read"), ["write", "elsewhere", "read"]);
}
