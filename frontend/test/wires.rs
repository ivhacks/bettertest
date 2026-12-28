use super::*;

/// Two strips 100px apart with a gutter between, no groups in the way: a wire a pair of rows.
fn between(pairs: &[(usize, usize)]) -> (Vec<usize>, Vec<Vec<(f64, f64)>>) {
    let rows = Rows {
        count: 12,
        top: 0.0,
        pitch: 10.0,
        clear: vec![vec![false; 12]; 2],
    };
    let port = |strip, side, row| Port {
        strip,
        side,
        rows: row..row + 1,
    };
    let wires: Vec<Wire> = (pairs.iter())
        .map(|&(from, to)| Wire {
            from: port(0, Side::Right, from),
            to: port(1, Side::Left, to),
        })
        .collect();
    let plan = plan(&rows, &wires).expect("a way for each");
    let mut lanes = Lanes {
        x: vec![],
        gutters: vec![],
    };
    for &n in &plan.lanes {
        let first = lanes.x.len();
        lanes.x.extend((0..n).map(|lane| 20.0 + lane as f64 * 10.0));
        lanes.gutters.push(first..lanes.x.len());
    }
    let ends = vec![(0.0, 100.0); wires.len()];
    let ways = route(&rows, &lanes, &wires, &plan, &ends);
    (plan.lanes, ways)
}

/// The straight pieces of these ways, as rows and lanes of whole pixels.
fn assert_none_share(ways: &[Vec<(f64, f64)>]) {
    let mut taken = std::collections::BTreeMap::new();
    for (w, way) in ways.iter().enumerate() {
        for piece in way.windows(2) {
            let ((x1, y1), (x2, y2)) = (piece[0], piece[1]);
            assert!(x1 == x2 || y1 == y2, "{piece:?} is slanted");
            let along = x1 != x2;
            let (from, to) = if along {
                (x1.min(x2), x1.max(x2))
            } else {
                (y1.min(y2), y1.max(y2))
            };
            for at in from as i64..to as i64 {
                let across = if along { y1 } else { x1 } as i64;
                let other = taken.insert((along, across, at), w);
                assert!(
                    other.is_none_or(|other| other == w),
                    "{w} runs on {other:?}: {ways:?}"
                );
            }
        }
    }
}

#[test]
fn a_wire_whose_rows_are_level_goes_straight() {
    let (lanes, ways) = between(&[(3, 3)]);
    assert_eq!(lanes, [0, 1, 0]);
    assert_eq!(ways, [[(0.0, 30.0), (100.0, 30.0)]]);
}

#[test]
fn a_wire_turns_twice_to_change_rows() {
    let (lanes, ways) = between(&[(1, 5)]);
    assert_eq!(lanes, [0, 1, 0]);
    assert_eq!(
        ways,
        [[(0.0, 10.0), (20.0, 10.0), (20.0, 50.0), (100.0, 50.0)]]
    );
}

#[test]
fn wires_that_fan_out_nest_without_crossing() {
    let (lanes, ways) = between(&[(4, 0), (5, 2), (6, 8), (7, 10)]);
    // Two up and two down: they share the two lanes.
    assert_eq!(lanes, [0, 2, 0]);
    assert_none_share(&ways);
    let lane = |w: usize| ways[w][1].0;
    assert!(lane(0) < lane(1) && lane(3) < lane(2), "{ways:?}");
}

#[test]
fn wires_that_swap_rows_go_around_each_other() {
    for pairs in [
        vec![(3, 7), (7, 3)],
        vec![(2, 5), (5, 8), (8, 2)],
        vec![(1, 9), (9, 1), (4, 6), (6, 4)],
        // A row down is too near for two turns in one lane.
        vec![(5, 6)],
        vec![(5, 6), (6, 5)],
    ] {
        let (_, ways) = between(&pairs);
        assert_none_share(&ways);
        for (way, (from, to)) in ways.iter().zip(pairs) {
            assert_eq!(way.first(), Some(&(0.0, from as f64 * 10.0)));
            assert_eq!(way.last(), Some(&(100.0, to as f64 * 10.0)));
            for turn in way[1..way.len() - 1].windows(2) {
                let long = (turn[1].0 - turn[0].0).abs() + (turn[1].1 - turn[0].1).abs();
                assert!(long >= 20.0, "two turns within {long}px: {way:?}");
            }
        }
    }
}

#[test]
fn there_is_no_plan_for_more_wires_than_rows() {
    let rows = Rows {
        count: 4,
        top: 0.0,
        pitch: 10.0,
        clear: vec![vec![false; 4]; 2],
    };
    let wire = || Wire {
        from: Port {
            strip: 0,
            side: Side::Right,
            rows: 0..2,
        },
        to: Port {
            strip: 1,
            side: Side::Left,
            rows: 0..4,
        },
    };
    assert!(plan(&rows, &[wire(), wire()]).is_some());
    assert!(plan(&rows, &[wire(), wire(), wire()]).is_none());
}

#[test]
fn every_turn_is_cut_at_45_degrees() {
    let turns = [(0.0, 10.0), (20.0, 10.0), (20.0, 50.0), (60.0, 50.0)];
    assert_eq!(
        chamfered_svg_path(&turns, 6.0),
        "M 0.0,10.0 L 14.0,10.0 L 20.0,16.0 L 20.0,44.0 L 26.0,50.0 L 60.0,50.0"
    );
    assert_eq!(
        chamfered_svg_path(&[(0.0, 1.0), (9.0, 1.0)], 6.0),
        "M 0.0,1.0 L 9.0,1.0"
    );
    assert_eq!(chamfered_svg_path(&[], 6.0), "");
}
