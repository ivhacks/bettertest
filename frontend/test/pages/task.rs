// Tests of pages/task.rs, a child module of it (see the #[path] at its end), so they reach what it
// keeps private.

use super::*;
use uuid::Uuid;

fn restart(stages: Vec<StageRun>) -> Run {
    Run {
        id: Uuid::from_u128(9),
        pipeline: "app".into(),
        state: RunState::Running,
        stages,
        commit: None,
    }
}

fn stage(name: &str, tasks: &[(u128, &str)]) -> StageRun {
    StageRun {
        name: name.into(),
        tasks: (tasks.iter())
            .map(|&(id, name)| TaskRun::pending(Uuid::from_u128(id), name.into()))
            .collect(),
    }
}

#[test]
fn a_restart_goes_to_the_same_task_in_the_new_run() {
    let run = restart(vec![
        stage("Build", &[(1, "compile"), (2, "unit")]),
        stage("Test", &[(3, "unit")]),
    ]);
    // By its stage as well as its name: Build and Test both have a unit.
    assert_eq!(
        restarted(&run, "Test", "unit"),
        format!("/task/{}", Uuid::from_u128(3))
    );
    assert_eq!(
        restarted(&run, "Build", "unit"),
        format!("/task/{}", Uuid::from_u128(2))
    );
}

#[test]
fn a_restart_without_the_task_goes_to_its_pipeline() {
    // The pipedef at the run's commit no longer has it, or has it in another stage.
    let run = restart(vec![stage("Build", &[(1, "compile")])]);
    assert_eq!(restarted(&run, "Test", "unit"), "/pipeline/app");
    assert_eq!(restarted(&run, "Test", "compile"), "/pipeline/app");
    assert_eq!(
        restarted(&restart(vec![]), "Build", "compile"),
        "/pipeline/app"
    );
}

#[test]
fn only_a_running_task_in_sight_counts_up() {
    let mut task = TaskRun::pending(Uuid::from_u128(1), "unit".into());
    assert!(!counts_up(Some(&task), true), "pending: no time to count");
    task.state = TaskState::Running;
    assert!(counts_up(Some(&task), true));
    // A task page left in a tab out of sight drew its whole log again every second.
    assert!(!counts_up(Some(&task), false), "hidden");
    assert!(!counts_up(None, true), "before the snapshot");
}

#[test]
fn only_log_lines_wait_to_be_drawn() {
    let task = Uuid::from_u128(1);
    let line = LogLine {
        stream: LogStream::Stdout,
        line: "ok 1".into(),
    };
    assert!(!draws_at_once(&bettertest_shared::Event::Log {
        task,
        line
    }));
    // The task's end shows at once, with every line before it, as does its start.
    for state in [TaskState::Pass, TaskState::Fail, TaskState::Running] {
        let changed = bettertest_shared::Event::TaskState {
            pipeline: "app".into(),
            run: Uuid::from_u128(9),
            task,
            state,
            at: 0,
        };
        assert!(draws_at_once(&changed), "{state:?}");
    }
}
