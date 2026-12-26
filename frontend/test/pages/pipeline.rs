// Tests of pages/pipeline.rs, a child module of it (see the #[path] at its end), so they reach
// what it keeps private.

use super::*;
use uuid::Uuid;

fn run(n: u128, state: RunState) -> Arc<Run> {
    Arc::new(Run {
        id: Uuid::from_u128(n),
        pipeline: "app".into(),
        state,
        stages: vec![],
        commit: None,
    })
}

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn ids(found: Option<(&Run, Option<&Run>)>) -> Option<(Uuid, Option<Uuid>)> {
    found.map(|(run, before)| (run.id, before.map(|before| before.id)))
}

#[test]
fn a_run_s_results_compare_with_the_newest_older_run_that_is_over() {
    // Newest first, as a snapshot holds them.
    let runs = [
        run(5, RunState::Running),
        run(4, RunState::Pass),
        run(3, RunState::Running),
        run(2, RunState::Fail),
        run(1, RunState::Pass),
    ];
    let u = Uuid::from_u128;
    assert_eq!(ids(and_before(&runs, &id(5))), Some((u(5), Some(u(4)))));
    // A running run older than it is not over yet: the one after it is.
    assert_eq!(ids(and_before(&runs, &id(4))), Some((u(4), Some(u(2)))));
    assert_eq!(ids(and_before(&runs, &id(3))), Some((u(3), Some(u(2)))));
    assert_eq!(ids(and_before(&runs, &id(2))), Some((u(2), Some(u(1)))));
    // The oldest run has none to compare with.
    assert_eq!(ids(and_before(&runs, &id(1))), Some((u(1), None)));
}

#[test]
fn a_run_the_snapshot_lacks_has_no_results() {
    let runs = [run(2, RunState::Pass), run(1, RunState::Pass)];
    assert_eq!(ids(and_before(&runs, &id(3))), None);
    // Only a whole id names a run: the URL carries the uuid, never its short form.
    assert_eq!(ids(and_before(&runs, &id(2)[..6])), None);
    assert_eq!(ids(and_before(&runs, "")), None);
    assert_eq!(ids(and_before(&[], &id(1))), None);
}

#[test]
fn a_run_loads_by_itself_only_where_the_snapshot_lacks_it_or_the_one_before() {
    let newest_first = |n: u128| (1..=n).rev().map(|n| run(n, RunState::Pass)).collect();
    let full: Vec<_> = newest_first(RECENT_RUNS as u128);
    assert!(!lacks(&full, &id(2)));
    // The last of a full snapshot: the one before it is out of sight.
    assert!(lacks(&full, &id(1)));
    assert!(lacks(&full, &id(1000)));
    // Fewer are all the pipeline has: the first has none before it.
    let few: Vec<_> = newest_first(3);
    assert!(!lacks(&few, &id(1)));
    assert!(lacks(&few, &id(1000)));
}

fn layout(stages: (f64, f64), tasks: (f64, f64), packings: Vec<view::Packing>) -> view::GridLayout {
    let tilt = |(sine, height)| view::Tilt { sine, height };
    view::GridLayout {
        stages: tilt(stages),
        tasks: tilt(tasks),
        packings,
        runs: HashMap::new(),
    }
}

#[test]
fn a_grid_never_measured_has_moved() {
    assert!(moved(None, &view::GridLayout::default()));
}

#[test]
fn measuring_settles_once_nothing_really_moved() {
    let cells = vec![view::Packing::Cells, view::Packing::Tiles(3)];
    let old = layout((0.5, 40.0), (0.7, 60.0), cells.clone());
    // The same, or within a thousandth of a sine and a pixel of height: a rounding, no render.
    assert!(!moved(
        Some(&old),
        &layout((0.5, 40.0), (0.7, 60.0), cells.clone())
    ));
    assert!(!moved(
        Some(&old),
        &layout((0.5009, 40.9), (0.6991, 59.1), cells.clone())
    ));
    // Past either, the names lie another way.
    assert!(moved(
        Some(&old),
        &layout((0.502, 40.0), (0.7, 60.0), cells.clone())
    ));
    assert!(moved(
        Some(&old),
        &layout((0.5, 41.5), (0.7, 60.0), cells.clone())
    ));
    assert!(moved(
        Some(&old),
        &layout((0.5, 40.0), (0.698, 60.0), cells.clone())
    ));
    assert!(moved(
        Some(&old),
        &layout((0.5, 40.0), (0.7, 58.5), cells.clone())
    ));
}

#[test]
fn a_stage_packed_another_way_has_moved() {
    let old = layout(
        (0.0, 0.0),
        (0.0, 0.0),
        vec![view::Packing::Cells, view::Packing::Tiles(3)],
    );
    let new = |packings| layout((0.0, 0.0), (0.0, 0.0), packings);
    assert!(moved(
        Some(&old),
        &new(vec![view::Packing::Cells, view::Packing::Tiles(4)])
    ));
    assert!(moved(
        Some(&old),
        &new(vec![view::Packing::Cells, view::Packing::Summary])
    ));
    // A stage the pipedef added or took away.
    assert!(moved(Some(&old), &new(vec![view::Packing::Cells])));
}

#[test]
fn a_run_packed_another_way_has_moved() {
    let mut old = layout((0.0, 0.0), (0.0, 0.0), vec![view::Packing::Cells]);
    old.runs = HashMap::from([(
        Uuid::from_u128(1),
        view::RowPacking::Stages(vec![view::Packing::Cells]),
    )]);
    let mut layout = old.clone();
    layout.runs.insert(
        Uuid::from_u128(1),
        view::RowPacking::Stages(vec![view::Packing::Tiles(2)]),
    );
    assert!(moved(Some(&old), &layout));
    // A run new at the top, the rest packed as they were.
    let mut layout = old.clone();
    layout.runs.insert(
        Uuid::from_u128(2),
        view::RowPacking::Stages(vec![view::Packing::Cells]),
    );
    assert!(moved(Some(&old), &layout));
}
