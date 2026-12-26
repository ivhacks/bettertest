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

fn layout(sine: f64, height: f64, width: f64) -> view::GridLayout {
    view::GridLayout {
        names: view::Tilt { sine, height },
        width,
    }
}

#[test]
fn a_grid_never_measured_has_moved() {
    assert!(moved(None, &view::GridLayout::default()));
}

#[test]
fn measuring_settles_once_nothing_really_moved() {
    let old = layout(0.5, 40.0, 900.0);
    // The same, or within a thousandth of a sine and a pixel of height: a rounding, no render.
    assert!(!moved(Some(&old), &layout(0.5, 40.0, 900.0)));
    assert!(!moved(Some(&old), &layout(0.5009, 40.9, 900.0)));
    assert!(!moved(Some(&old), &layout(0.4991, 39.1, 900.0)));
    // Past either, the names lie another way.
    assert!(moved(Some(&old), &layout(0.502, 40.0, 900.0)));
    assert!(moved(Some(&old), &layout(0.5, 41.5, 900.0)));
    // Another width may pack a run another way.
    assert!(moved(Some(&old), &layout(0.5, 40.0, 899.5)));
}
