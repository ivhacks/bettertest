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

fn lines(from: usize, to: usize) -> Vec<LogLine> {
    (from..to)
        .map(|i| LogLine {
            stream: LogStream::Stdout,
            line: format!("line {i}"),
        })
        .collect()
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// Each chunk's lines, by the text of each.
fn texts(log: &Log) -> Vec<Vec<String>> {
    (log.chunks.iter())
        .map(|chunk| chunk.lines.iter().map(|l| l.line.clone()).collect())
        .collect()
}

#[test]
fn an_empty_log_has_no_chunk() {
    assert!(Log::default().chunks.is_empty());
    assert!(Log::new(vec![], &names(&["select1-1.4"])).chunks.is_empty());
}

#[test]
fn a_log_is_chunks_of_its_lines_in_order() {
    let short = Log::new(lines(0, 3), &[]);
    assert_eq!(texts(&short), vec![vec!["line 0", "line 1", "line 2"]]);
    let long = Log::new(lines(0, 2 * CHUNK + 1), &[]);
    let sizes: Vec<usize> = long.chunks.iter().map(|c| c.lines.len()).collect();
    assert_eq!(sizes, [CHUNK, CHUNK, 1]);
    let all: Vec<String> = texts(&long).concat();
    let want: Vec<String> = lines(0, 2 * CHUNK + 1)
        .into_iter()
        .map(|l| l.line)
        .collect();
    assert_eq!(all, want);
}

/// A line that comes changes the last chunk alone: the chunks before it compare equal by pointer,
/// so they are not drawn again, and the last is a copy where a LogChunk still draws the old one.
#[test]
fn lines_that_come_change_only_the_last_chunk() {
    let mut log = Log::new(lines(0, CHUNK + 10), &[]);
    let drawn: Vec<Chunk> = log.chunks.clone();
    log.add(lines(CHUNK + 10, CHUNK + 12));
    assert_eq!(log.chunks.len(), 2);
    assert!(log.chunks[0] == drawn[0], "a full chunk stays as it was");
    assert!(Rc::ptr_eq(&log.chunks[0].lines, &drawn[0].lines));
    assert!(log.chunks[1] != drawn[1], "the last chunk is drawn again");
    assert_eq!(drawn[1].lines.len(), 10, "what is drawn is left alone");
    assert_eq!(log.chunks[1].lines.len(), 12);
    // Filling the last chunk starts a new one, and changes none before it.
    let drawn: Vec<Chunk> = log.chunks.clone();
    log.add(lines(CHUNK + 12, 2 * CHUNK + 1));
    assert_eq!(log.chunks.len(), 3);
    assert!(log.chunks[0] == drawn[0]);
    assert_eq!(log.chunks[1].lines.len(), CHUNK);
    assert_eq!(log.chunks[2].lines.len(), 1);
}

/// Nothing that leaves the log alone (a second passing, a notice, the same failures again) changes
/// any chunk's props, so none is drawn again.
#[test]
fn an_unchanged_log_draws_no_chunk_again() {
    let failures = names(&["line 3"]);
    let mut log = Log::new(lines(0, CHUNK + 5), &failures);
    let drawn: Vec<Chunk> = log.chunks.clone();
    log.add(vec![]);
    log.mark(&failures);
    assert!(log.chunks == drawn);
}

/// A new snapshot is a new log: every chunk is drawn again, even with the same lines.
#[test]
fn a_new_snapshot_draws_every_chunk_again() {
    let old = Log::new(lines(0, CHUNK + 5), &[]);
    let new = Log::new(lines(0, CHUNK + 5), &[]);
    assert_eq!(texts(&old), texts(&new));
    assert!(old.chunks[0] != new.chunks[0]);
    assert!(old.chunks[1] != new.chunks[1]);
}

/// Each chunk marks the failures no chunk before it names: the first line naming each is marked,
/// in whichever chunk it is, and no later one.
#[test]
fn each_chunk_marks_what_no_chunk_before_it_names() {
    let failures = names(&["line 3", "line 300", "line 9999"]);
    let mut log = Log::new(lines(0, 2 * CHUNK + 5), &failures);
    let unseen: Vec<Vec<String>> = log.chunks.iter().map(|c| c.unseen.to_vec()).collect();
    // "line 3" is named by line 3 of the first chunk; "line 300" by the second chunk (and
    // "line 3" there again, which marks nothing); "line 9999" never.
    assert_eq!(
        unseen,
        [
            names(&["line 3", "line 300", "line 9999"]),
            names(&["line 300", "line 9999"]),
            names(&["line 9999"]),
        ]
    );
    // A chunk that starts as lines come gets what the one before it left.
    log.add(lines(2 * CHUNK + 5, 3 * CHUNK + 1));
    assert_eq!(log.chunks[3].unseen.to_vec(), names(&["line 9999"]));
}

/// The task names its failures as it ends, after its lines: the chunks are marked then, and only
/// those whose marks change are drawn again.
#[test]
fn failures_named_late_mark_the_chunks_already_there() {
    let mut log = Log::new(lines(0, 2 * CHUNK + 5), &[]);
    let drawn: Vec<Chunk> = log.chunks.clone();
    assert!(log.chunks.iter().all(|c| c.unseen.is_empty()));
    log.mark(&names(&["line 300"]));
    assert!(log.chunks[0] != drawn[0]);
    assert!(log.chunks[1] != drawn[1]);
    assert!(
        log.chunks[2] == drawn[2],
        "nothing left to mark there, as before"
    );
    assert_eq!(log.chunks[1].unseen.to_vec(), names(&["line 300"]));
    // Lines are the same lines: only the marks changed.
    assert!(Rc::ptr_eq(&log.chunks[1].lines, &drawn[1].lines));
    // Put back to pending, the task names none again.
    log.mark(&[]);
    assert!(log.chunks.iter().all(|c| c.unseen.is_empty()));
}

/// tests(failures=[""]) names no test: every line contains "", so marking it would open the log at
/// its first line, which names no failure.
#[test]
fn an_empty_failure_name_marks_no_line() {
    let log = Log::new(lines(0, 3), &names(&["", "line 1"]));
    assert_eq!(log.chunks[0].unseen.to_vec(), names(&["line 1"]));
    let log = Log::new(lines(0, 3), &names(&[""]));
    assert!(log.chunks[0].unseen.is_empty());
}
