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
