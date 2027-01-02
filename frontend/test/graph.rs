use super::*;
use bettertest_shared::{Pipeline, Run, RunState, Task, TaskRun, TaskState};
use std::collections::HashMap;
use uuid::Uuid;

fn make_task(name: &str, group: Option<&str>, needs: &[&str]) -> Task {
    Task {
        name: name.into(),
        labels: vec![],
        image: None,
        vm: None,
        arch: None,
        needs: needs.iter().map(|s| (*s).into()).collect(),
        sandbox: None,
        secrets: vec![],
        timeout: None,
        disabled: false,
        group: group.map(str::to_string),
        either: vec![],
        cached: false,
    }
}

fn make_run(pipeline: &Pipeline) -> Run {
    Run {
        id: Uuid::from_u128(1),
        pipeline: "test".into(),
        state: RunState::Pass,
        tasks: pipeline
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| TaskRun {
                id: Uuid::from_u128(100 + i as u128),
                name: t.name.clone(),
                state: match i % 5 {
                    0 => TaskState::Pass,
                    1 => TaskState::Fail,
                    2 => TaskState::Running,
                    3 => TaskState::Pending,
                    _ => TaskState::Skipped,
                },
                started: Some(1000),
                ended: Some(2000),
                carried_from: None,
                worker: None,
                disabled: false,
            })
            .collect(),
        commit: None,
    }
}

/// Parse an SVG path string of "M x,y L x,y ..." into (x, y) points.
fn parse_svg_path_points(d: &str) -> Vec<(f64, f64)> {
    d.split_whitespace()
        .filter_map(|token| token.split_once(','))
        .map(|(x, y)| (x.parse().expect("valid x"), y.parse().expect("valid y")))
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Rect {
    fn grown(self, by: f64) -> Self {
        Self {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    /// Whether any point of the segment is inside (Liang-Barsky clipping), sides not included.
    fn cuts(self, (x1, y1): (f64, f64), (x2, y2): (f64, f64)) -> bool {
        let (dx, dy) = (x2 - x1, y2 - y1);
        let (mut enter, mut leave) = (0.0f64, 1.0f64);
        for (step, room) in [
            (-dx, x1 - self.left),
            (dx, self.right - x1),
            (-dy, y1 - self.top),
            (dy, self.bottom - y1),
        ] {
            if step.abs() < 1e-9 {
                if room <= 0.0 {
                    return false;
                }
            } else if step < 0.0 {
                enter = enter.max(room / step);
            } else {
                leave = leave.min(room / step);
            }
        }
        enter < leave
    }
}

/// Each part of a group, by name: what no wire may touch.
fn parts(layout: &GraphLayout, g: &GroupLayout) -> Vec<(&'static str, Rect)> {
    let rect = |left, top, right, bottom| Rect {
        left,
        top,
        right,
        bottom,
    };
    let (right, bottom) = (g.x + g.w, g.y + g.h);
    let mut parts = vec![
        ("frame", rect(g.x, g.y, right, bottom)),
        ("tasks", rect(g.ix, g.iy, g.ix + g.iw, g.iy + g.ih)),
        ("raised tab", rect(g.tab_x, g.y - layout.tab_h, right, g.y)),
        (
            "dropped tab",
            rect(g.x, bottom, g.x + right - g.tab_x, bottom + layout.tab_h),
        ),
    ];
    if g.label.is_some() {
        let end = g.tab_x + layout.tab_h;
        parts.push(("title", rect(g.x, g.y - layout.label_h, end, g.y)));
    }
    parts
}

/// All of a group: frame, tabs and title.
fn outer(layout: &GraphLayout, g: &GroupLayout) -> Rect {
    let above = if g.label.is_some() {
        layout.label_h
    } else {
        layout.tab_h
    };
    Rect {
        left: g.x,
        top: g.y - above,
        right: g.x + g.w,
        bottom: g.y + g.h + layout.tab_h,
    }
}

/// How near a wire may come to a group it does not join.
const CLEARANCE: f64 = 6.0;
/// How near one may turn to the group it leaves or arrives at.
const OWN_CLEARANCE: f64 = 4.0;

/// No wire touches any part of any group, nor comes within CLEARANCE of it, but where it leaves its
/// own group's right side and arrives at the other's left.
fn assert_wires_clear_of_groups(layout: &GraphLayout) {
    for edge in &layout.edges {
        let name = format!("wire {} -> {}", edge.src, edge.dst);
        let drawn = parse_svg_path_points(&edge.path_d);
        let (first, last) = (drawn[0], drawn[drawn.len() - 1]);
        let (from, to) = (&layout.groups[edge.src], &layout.groups[edge.dst]);
        assert_eq!(last.0, to.x, "{name} arrives at its group's left side");
        // On the sides themselves, clear of the corners the frame cuts off them.
        let c = layout.corner_c;
        let on_left = |g: &GroupLayout, y: f64| y > g.y + c + 2.0 && y < g.y + g.h - 2.0;
        let on_right = |g: &GroupLayout, y: f64| y > g.y + 2.0 && y < g.y + g.h - c - 2.0;
        // A phone's groups all stand in one column, their wires down its left.
        let column = layout.groups.iter().all(|g| g.x == from.x);
        let (side, on) = if column {
            (from.x, on_left(from, first.1))
        } else {
            (from.x + from.w, on_right(from, first.1))
        };
        assert_eq!(first.0, side, "{name} leaves its group's side");
        assert!(on, "{name} leaves at {first:?}, off {from:?}");
        assert!(
            on_left(to, last.1),
            "{name} arrives at {last:?}, off {to:?}"
        );
        for w in drawn.windows(2) {
            for g in &layout.groups {
                for (part, rect) in parts(layout, g) {
                    assert!(
                        !rect.cuts(w[0], w[1]),
                        "{name} runs through the {part} of group {} ({:?}): {:?} in {rect:?}",
                        g.index,
                        g.name,
                        w
                    );
                }
                // The piece that leaves a group starts on it, and the one that arrives ends there.
                let joins =
                    (g.index == edge.src && w[0] == first) || (g.index == edge.dst && w[1] == last);
                let clearance = if g.index == edge.src || g.index == edge.dst {
                    OWN_CLEARANCE
                } else {
                    CLEARANCE
                };
                assert!(
                    joins || !outer(layout, g).grown(clearance).cuts(w[0], w[1]),
                    "{name} comes within {clearance}px of group {} ({:?}): {w:?} at {:?}",
                    g.index,
                    g.name,
                    outer(layout, g)
                );
            }
            for (x, y) in w {
                assert!(
                    (0.0..=layout.width).contains(x) && (0.0..=layout.height).contains(y),
                    "{name} leaves the graph at {x}, {y}"
                );
            }
        }
    }
}

/// Assert every PCB edge obeys strict orthogonality, exact uniform 45 deg chamfers on every 90 deg
/// turn, and that no two edges share a piece of a line or run closer than 6px side by side.
fn assert_pcb_invariants(layout: &GraphLayout) {
    let c = layout.chamfer;
    // Across or down, where, from, to, whose.
    let mut runs: Vec<(bool, f64, f64, f64, usize)> = Vec::new();
    for (ei, edge) in layout.edges.iter().enumerate() {
        let pts = parse_svg_path_points(&edge.path_d);
        assert!(pts.len() >= 2, "edge {ei} must have at least 2 points");
        let expected_turns = edge.points.len().saturating_sub(2);
        let mut diag_count = 0usize;
        for w in pts.windows(2) {
            let ((x1, y1), (x2, y2)) = (w[0], w[1]);
            let (dx, dy) = ((x2 - x1).abs(), (y2 - y1).abs());
            if dx > 0.05 && dy > 0.05 {
                assert!(
                    (dx - c).abs() < 0.15 && (dy - c).abs() < 0.15,
                    "edge {ei} diagonal ({dx:.2}, {dy:.2}) does not match uniform chamfer {c:.2}: {}",
                    edge.path_d
                );
                diag_count += 1;
            } else if dx > 0.05 {
                runs.push((true, y1, x1.min(x2), x1.max(x2), ei));
            } else if dy > 0.05 {
                runs.push((false, x1, y1.min(y2), y1.max(y2), ei));
            }
        }
        assert_eq!(
            diag_count, expected_turns,
            "edge {ei} must have exactly one 45 deg chamfer per 90 deg turn: {}",
            edge.path_d
        );
        // Two chamfers never eat more than the line between them.
        for (i, w) in edge.points.windows(2).enumerate() {
            let long = (w[1].0 - w[0].0).abs() + (w[1].1 - w[0].1).abs();
            let turns = usize::from(i > 0) + usize::from(i + 2 < edge.points.len());
            assert!(
                long + 0.1 >= turns as f64 * c,
                "edge {ei} turns twice within {long}px: {:?}",
                edge.points
            );
        }
    }
    for (i, a) in runs.iter().enumerate() {
        for b in &runs[i + 1..] {
            let together = a.3.min(b.3) - a.2.max(b.2);
            assert!(
                a.4 == b.4 || a.0 != b.0 || (a.1 - b.1).abs() >= 6.0 || together <= 0.1,
                "wires {} and {} run {}px apart for {together}px: {a:?}, {b:?}",
                a.4,
                b.4,
                (a.1 - b.1).abs(),
            );
        }
    }
}

/// Every group is whole inside the graph and apart from every other, its tasks inside its frame, and
/// its title inside the outline around it.
fn assert_groups_stand_apart(layout: &GraphLayout, pipeline: &Pipeline) {
    let all = Rect {
        left: 0.0,
        top: 0.0,
        right: layout.width,
        bottom: layout.height,
    };
    for g in &layout.groups {
        let own = outer(layout, g);
        assert!(
            own.left >= all.left
                && own.top >= all.top
                && own.right <= all.right
                && own.bottom <= all.bottom,
            "group {:?} at {own:?} is cut off by {all:?}",
            g.name
        );
        for other in &layout.groups[g.index + 1..] {
            assert!(
                !own.grown(12.0).overlaps(outer(layout, other)),
                "groups {:?} and {:?} are closer than 12px",
                g.name,
                other.name
            );
        }
        let (cols, rows, side) = match g.tier {
            Tier::Grid24 { cols, rows, cell } => (cols, rows, cell as f64 + 2.0),
            Tier::Dense { cols, rows, cell } => (cols, rows, cell as f64),
            Tier::List => (1, g.tasks.len(), 0.0),
        };
        assert!(
            cols * rows >= g.tasks.len(),
            "{:?} has too few squares",
            g.name
        );
        assert!(
            cols * (rows - 1) < g.tasks.len(),
            "{:?} has an empty row",
            g.name
        );
        assert!(
            g.iw + 0.1 >= cols as f64 * side + 2.0 && g.ih + 0.1 >= rows as f64 * side + 2.0,
            "{:?}: {cols} by {rows} squares of {side}px in {} by {}",
            g.name,
            g.iw,
            g.ih
        );
        assert!(
            g.ix >= g.x + 8.0
                && g.iy >= g.y + 8.0
                && g.ix + g.iw <= g.x + g.w - 8.0
                && g.iy + g.ih <= g.y + g.h - 8.0,
            "{:?} has no whole frame around its tasks: {g:?}",
            g.name
        );
        if let Some(label) = &g.label {
            assert_title_has_room(layout, g, label);
        }
    }
    assert_eq!(
        layout.groups.iter().map(|g| g.tasks.len()).sum::<usize>(),
        pipeline.tasks.len()
    );
}

/// How tall TikTok Sans stands at 15px over the baseline (d, k, f) and hangs under it (g, p, y), as
/// brand/fonts.py measures the font.
const ASCENT: f64 = 11.1;
const DESCENT: f64 = 3.2;

/// A title's letters stand 4px or more from its outline: over, under, before, and after, where the
/// outline and the raised tab slope toward them.
fn assert_title_has_room(layout: &GraphLayout, g: &GroupLayout, label: &str) {
    let wide = title(label, f64::INFINITY).1;
    let top = g.y - layout.label_h;
    let baseline = top + TITLE_BASELINE;
    let (over, under) = (TITLE_BASELINE - ASCENT, g.y - baseline - DESCENT);
    assert!(
        over >= 4.0 && under >= 4.0,
        "{label}: {over}px over, {under}px under"
    );
    let text = Rect {
        left: g.x + TITLE_X,
        top: baseline - ASCENT,
        right: g.x + TITLE_X + wide,
        bottom: baseline + DESCENT,
    };
    for w in outline(g, layout).windows(2) {
        assert!(
            !text.grown(4.0).cuts(w[0], w[1]),
            "{label}: its outline {w:?} comes within 4px of its text {text:?}"
        );
    }
    let slope = [(g.tab_x, g.y), (g.tab_x + layout.tab_h, g.y - layout.tab_h)];
    assert!(
        !text.grown(4.0).cuts(slope[0], slope[1]),
        "{label}: the raised tab {slope:?} comes within 4px of its text {text:?}"
    );
    assert!(
        g.tab_x + layout.tab_h < g.x + g.w,
        "{label}: no raised tab left"
    );
}

/// Everything true of every graph, whatever the pipeline and the viewport.
fn assert_sound(layout: &GraphLayout, pipeline: &Pipeline) {
    assert_wires_clear_of_groups(layout);
    assert_pcb_invariants(layout);
    assert_groups_stand_apart(layout, pipeline);
    assert_all_wired(layout, pipeline);
}

/// A pipeline of groups, each a name, how many tasks it has and the groups they depend on (their
/// first task): the shape of a graph is all these tests need.
fn grouped(groups: &[(&str, usize, &[&str])]) -> Pipeline {
    let mut tasks = vec![];
    for (group, size, needs) in groups {
        let needs: Vec<String> = needs.iter().map(|n| format!("{n}_0")).collect();
        let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
        for i in 0..*size {
            tasks.push(make_task(&format!("{group}_{i}"), Some(group), &needs));
        }
    }
    Pipeline {
        tasks,
        sandboxes: Default::default(),
        groups: (groups.iter())
            .map(|(group, ..)| (group.to_string(), "#22c55e".to_string()))
            .collect(),
        constants: Default::default(),
    }
}

/// soundslurp's run c8040ce8 as it is: 609 tasks in ten groups, nine of them on `build`.
const SOUNDSLURP: [(&str, usize); 10] = [
    ("build", 5),
    ("checks", 4),
    ("api", 15),
    ("browser", 16),
    ("startup & proxy", 8),
    ("soundscrape formats & tags", 127),
    ("soundscrape parsing", 132),
    ("soundscrape cover art", 110),
    ("soundscrape lookups", 100),
    ("soundscrape cli & pipeline", 92),
];

fn soundslurp() -> Pipeline {
    let mut groups: Vec<(&str, usize, &[&str])> = vec![];
    for (name, size) in SOUNDSLURP {
        groups.push((name, size, if name == "build" { &[] } else { &["build"] }));
    }
    let mut pipeline = grouped(&groups);
    // Its own names, which the group is as wide as.
    let own = [
        "clone",
        "backend_arm",
        "backend_x86",
        "node_modules",
        "soundscrape_tests_arm",
    ];
    for task in &mut pipeline.tasks {
        if task.needs == ["build_0"] {
            task.needs = vec!["clone".into()];
        }
    }
    for (task, name) in pipeline.tasks.iter_mut().zip(own) {
        task.name = name.into();
    }
    pipeline
}

fn mouse(width: f64, height: f64) -> GraphViewport {
    GraphViewport {
        width,
        height,
        touch: false,
    }
}

/// What a run's results leave the graph of a window this large: the header, the totals over it and the
/// tabs under it take 215px, main's padding and scrollbar 47px. graph_page.py holds a browser to it.
fn window(width: f64, height: f64) -> GraphViewport {
    mouse(width - 47.0, height - 215.0)
}

/// The desktops the graph is drawn for.
const DESKTOPS: [(f64, f64); 3] = [(1857.0, 900.0), (1440.0, 900.0), (1280.0, 800.0)];

/// A phone of 390 by 844.
const PHONE: GraphViewport = GraphViewport {
    width: 358.0,
    height: 391.0,
    touch: true,
};

fn finger(width: f64, height: f64) -> GraphViewport {
    GraphViewport {
        width,
        height,
        touch: true,
    }
}

fn named<'a>(layout: &'a GraphLayout, name: &str) -> &'a GroupLayout {
    let is = |g: &&GroupLayout| g.name.as_deref() == Some(name);
    layout.groups.iter().find(is).expect("the group is there")
}

/// Tasks of no group, each with the ones it needs, by number.
fn lone(needs: &[Vec<usize>]) -> Pipeline {
    let tasks = needs.iter().enumerate().map(|(i, needs)| {
        let needs: Vec<String> = needs.iter().map(|need| format!("task_{need}")).collect();
        let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
        make_task(&format!("task_{i}"), None, &needs)
    });
    Pipeline {
        tasks: tasks.collect(),
        ..grouped(&[])
    }
}

/// The same numbers every time (a linear congruential generator).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = (self.0)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % sides
    }
}

/// A wire for every two groups of which one needs the other, and no more.
fn assert_all_wired(layout: &GraphLayout, pipeline: &Pipeline) {
    let place: HashMap<&str, usize> = (pipeline.tasks.iter().enumerate())
        .map(|(i, task)| (task.name.as_str(), i))
        .collect();
    let mut needed = BTreeSet::new();
    for (i, task) in pipeline.tasks.iter().enumerate() {
        for need in &task.needs {
            let from = layout.task_to_group[place[need.as_str()]];
            if from != layout.task_to_group[i] {
                needed.insert((from, layout.task_to_group[i]));
            }
        }
    }
    let wired: BTreeSet<(usize, usize)> = (layout.edges.iter())
        .map(|edge| (edge.src, edge.dst))
        .collect();
    assert_eq!(wired.len(), layout.edges.len(), "a wire drawn twice");
    assert_eq!(wired, needed);
}

/// How many tasks each tier shows: names, squares to click, dense squares.
fn tiers(layout: &GraphLayout) -> [usize; 3] {
    let mut shown = [0; 3];
    for g in &layout.groups {
        let tier = match g.tier {
            Tier::List => 0,
            Tier::Grid24 { .. } => 1,
            Tier::Dense { .. } => 2,
        };
        shown[tier] += g.tasks.len();
    }
    shown
}

#[test]
fn layout_is_deterministic_and_topology_invariant_on_resize() {
    let pipeline = Pipeline {
        tasks: vec![
            make_task("clone", None, &[]),
            make_task("build_image", Some("Build"), &["clone"]),
            make_task("packages", Some("Build"), &["clone"]),
            make_task("arm_binary", Some("Build"), &["clone"]),
            make_task("install_debian", Some("Debian"), &["packages"]),
            make_task("debian_web_ui", Some("Debian"), &["install_debian"]),
            make_task("install_fedora", Some("Fedora"), &["packages"]),
            make_task(
                "fedora_selinux_startup_warning",
                Some("Fedora"),
                &["install_fedora"],
            ),
            make_task("arm_runs", Some("Arm"), &["arm_binary", "clone"]),
            make_task("intern", Some("Intern"), &["packages", "build_image"]),
        ],
        sandboxes: Default::default(),
        groups: HashMap::from([
            ("Build".into(), "#da8b45".into()),
            ("Debian".into(), "#a371f7".into()),
            ("Fedora".into(), "#3fb950".into()),
            ("Arm".into(), "#f78166".into()),
            ("Intern".into(), "#d2a8ff".into()),
        ]),
        constants: Default::default(),
    };
    let run = make_run(&pipeline);

    let a = layout_graph(&pipeline, GraphViewport::desktop());
    let b = layout_graph(&pipeline, GraphViewport::desktop());
    assert_eq!(a.columns, b.columns);
    assert_eq!(
        render_graph_svg(&a, &pipeline, &run, None),
        render_graph_svg(&b, &pipeline, &run, None)
    );
    assert_sound(&a, &pipeline);

    // Every group fits in Tier 1 on desktop.
    assert!(a.groups.iter().all(|g| g.tier == Tier::List));

    // Resizing viewport must NEVER change column assignment or vertical ordering!
    let narrower = layout_graph(
        &pipeline,
        GraphViewport {
            width: 720.0,
            height: 480.0,
            touch: false,
        },
    );
    assert_eq!(a.columns, narrower.columns);
    assert_sound(&narrower, &pipeline);
}

#[test]
fn group_level_cycle_layers_cleanly_and_renders_return_wire() {
    // Valid task DAG (a1 -> b1 -> a2) that forms a group-level cycle (Alpha -> Beta -> Alpha).
    let pipeline = Pipeline {
        tasks: vec![
            make_task("a1", Some("Alpha"), &[]),
            make_task("a2", Some("Alpha"), &["b1"]),
            make_task("b1", Some("Beta"), &["a1"]),
        ],
        sandboxes: Default::default(),
        groups: HashMap::from([
            ("Alpha".into(), "#38bdf8".into()),
            ("Beta".into(), "#f97316".into()),
        ]),
        constants: Default::default(),
    };
    let run = make_run(&pipeline);
    let layout = layout_graph(&pipeline, GraphViewport::desktop());

    assert_eq!(layout.columns.len(), 2);
    assert_eq!(layout.edges.len(), 2);
    assert_eq!(layout.edges.iter().filter(|e| e.is_back_edge).count(), 1);
    assert_sound(&layout, &pipeline);

    let svg = render_graph_svg(&layout, &pipeline, &run, None);
    assert!(svg.contains("back-edge"));
}

#[test]
fn three_tier_downgrade_crossover_preserves_small_lists_and_densifies_huge_groups() {
    let mut tasks = vec![
        make_task("fetch_repo", Some("Setup"), &[]),
        make_task("restore_cache", Some("Setup"), &["fetch_repo"]),
        make_task("gen_proto", Some("Setup"), &["fetch_repo"]),
    ];
    // 24-task medium group -> should land in Tier 2 (24px grid)
    for i in 0..24 {
        tasks.push(make_task(
            &format!("unit_{i:02}"),
            Some("Unit"),
            &["gen_proto"],
        ));
    }
    // 1500-task huge group -> should land in Tier 3 (dense gapless grid, cell < 24)
    for i in 0..1500 {
        tasks.push(make_task(
            &format!("fuzz_{i:03}"),
            Some("Fuzz"),
            &["unit_00"],
        ));
    }
    // Small 3-task tail group -> should stay in Tier 1 (full-name list)
    tasks.push(make_task("sign_binaries", Some("Release"), &["fuzz_000"]));
    tasks.push(make_task(
        "publish_deb",
        Some("Release"),
        &["sign_binaries"],
    ));
    tasks.push(make_task(
        "deploy_canary",
        Some("Release"),
        &["publish_deb"],
    ));

    let pipeline = Pipeline {
        tasks,
        sandboxes: Default::default(),
        groups: HashMap::from([
            ("Setup".into(), "#a855f7".into()),
            ("Unit".into(), "#14b8a6".into()),
            ("Fuzz".into(), "#2ea44f".into()),
            ("Release".into(), "#ec4899".into()),
        ]),
        constants: Default::default(),
    };
    let run = make_run(&pipeline);
    let layout = layout_graph(&pipeline, GraphViewport::desktop());

    let tier_of = |name: &str| {
        layout
            .groups
            .iter()
            .find(|g| g.name.as_deref() == Some(name))
            .expect("group exists")
            .tier
    };

    assert_eq!(tier_of("Setup"), Tier::List);
    assert_eq!(tier_of("Release"), Tier::List);
    assert!(
        matches!(tier_of("Unit"), Tier::Grid24 { cell: 24, .. }),
        "expected Unit in Tier 2 (24px), got {:?}",
        tier_of("Unit")
    );
    assert!(
        matches!(tier_of("Fuzz"), Tier::Dense { cell, .. } if (2..24).contains(&cell)),
        "expected Fuzz in Tier 3 (<24px dense), got {:?}",
        tier_of("Fuzz")
    );

    assert!(
        layout.width <= 1232.0 + 1.0 && layout.height <= 620.0 + 1.0,
        "mixed graph should fit desktop viewport without scrolling: {}x{}",
        layout.width,
        layout.height
    );
    assert_sound(&layout, &pipeline);

    let svg = render_graph_svg(&layout, &pipeline, &run, None);
    // Tier 1 shows full names with no ellipsis
    assert!(svg.contains("deploy_canary"));
    assert!(svg.contains("restore_cache"));
    // Tier 3 has a single group click target (.dense-hit) and does not wrap fuzz tasks in <a>
    assert!(svg.contains("dense-hit"));
    assert!(!svg.contains(r#"aria-label="fuzz_000""#));
}

#[test]
fn hover_subgraph_highlights_exact_upstream_and_downstream_tasks() {
    let pipeline = Pipeline {
        tasks: vec![
            make_task("clone", None, &[]),
            make_task("packages", Some("Build"), &["clone"]),
            make_task("arm_binary", Some("Build"), &["clone"]),
            make_task("debian", Some("Debian"), &["packages"]),
            make_task("arm_runs", Some("Arm"), &["arm_binary"]),
            make_task("unrelated", Some("Other"), &[]),
        ],
        sandboxes: Default::default(),
        groups: HashMap::from([
            ("Build".into(), "#da8b45".into()),
            ("Debian".into(), "#a371f7".into()),
            ("Arm".into(), "#f78166".into()),
            ("Other".into(), "#8b949e".into()),
        ]),
        constants: Default::default(),
    };
    let run = make_run(&pipeline);
    let layout = layout_graph(&pipeline, GraphViewport::desktop());

    // Hover "packages" (index 1): active tasks = {0 (clone), 1 (packages), 3 (debian)}
    let (active_tasks, active_edges) = hover_subgraph(&pipeline, &layout.task_to_group, 1);
    assert_eq!(active_tasks, BTreeSet::from([0, 1, 3]));
    assert!(active_edges.contains(&(layout.task_to_group[0], layout.task_to_group[1])));
    assert!(active_edges.contains(&(layout.task_to_group[1], layout.task_to_group[3])));
    assert!(!active_edges.contains(&(layout.task_to_group[2], layout.task_to_group[4])));

    let svg = render_graph_svg(&layout, &pipeline, &run, Some(1));
    assert!(svg.contains("has-hover"));
    assert!(svg.contains("pcb-edge active"));
    assert!(svg.contains("pcb-edge dim"));
}

#[test]
fn soundslurps_tasks_are_squares_to_click_on_a_desktop() {
    let pipeline = soundslurp();
    assert_eq!(pipeline.tasks.len(), 609);
    for (width, height) in DESKTOPS {
        let viewport = window(width, height);
        let layout = layout_graph(&pipeline, viewport);
        assert_sound(&layout, &pipeline);
        let [names, squares, dense] = tiers(&layout);
        assert_eq!((names + squares, dense), (609, 0), "at {width} by {height}");
        for g in &layout.groups {
            assert!(
                matches!(g.tier, Tier::List | Tier::Grid24 { cell: 24, .. }),
                "{:?} is {:?} at {width} by {height}",
                g.name,
                g.tier
            );
        }
        // Within the window whole, but for a little scrolling on the smallest.
        let over = if height < 900.0 { 1.2 } else { 1.0 };
        assert!(
            layout.width <= viewport.width && layout.height <= viewport.height * over,
            "{} by {} at {width} by {height}",
            layout.width,
            layout.height
        );
    }
    // With the room of the widest, the small groups' tasks go by name.
    let wide = layout_graph(&pipeline, window(1857.0, 900.0));
    assert_eq!(tiers(&wide), [48, 561, 0]);
}

#[test]
fn large_groups_stand_closest_to_what_they_depend_on() {
    let pipeline = soundslurp();
    for (width, height) in DESKTOPS {
        let layout = layout_graph(&pipeline, window(width, height));
        let build = named(&layout, "build");
        let (mut large, mut small) = (vec![], vec![]);
        for (name, size) in SOUNDSLURP {
            let g = named(&layout, name);
            match size {
                90.. => large.push(g),
                _ if name != "build" => small.push(g),
                _ => {}
            }
        }
        assert_eq!((large.len(), small.len()), (5, 4));
        let farthest = large.iter().map(|g| g.x + g.w).fold(0.0, f64::max);
        for g in small {
            assert!(
                g.x > farthest,
                "{:?} at {} is as close to build as a large group, which end at {farthest}",
                g.name,
                g.x
            );
        }
        // And of the large ones, the largest two are first.
        for name in ["soundscrape parsing", "soundscrape formats & tags"] {
            let first = large.iter().map(|g| g.x).fold(f64::INFINITY, f64::min);
            assert_eq!(named(&layout, name).x, first, "{name}");
            assert!(first > build.x + build.w);
        }
    }
}

#[test]
fn wires_stay_clear_of_groups_at_every_window_size() {
    let pipeline = soundslurp();
    for width in (320..2600).step_by(95) {
        for height in [480.0, 700.0, 900.0, 1300.0] {
            for touch in [false, true] {
                let viewport = GraphViewport {
                    touch,
                    ..window(f64::from(width), height)
                };
                let layout = layout_graph(&pipeline, viewport);
                assert_sound(&layout, &pipeline);
                assert!(
                    layout.width <= viewport.width,
                    "{} in {viewport:?}",
                    layout.width
                );
            }
        }
    }
}

/// Whatever depends on whatever: groups of any size, tasks of none, long titles, cycles of groups.
#[test]
fn wires_stay_clear_of_groups_in_graphs_of_any_shape() {
    let mut dice = Dice(7);
    let mut back_edges = 0;
    for case in 0..400 {
        let groups = 1 + dice.roll(14);
        let names: Vec<String> = (0..groups)
            .map(|g| {
                format!(
                    "{} {g}",
                    "title & words ".repeat(1 + dice.roll(4)).trim_end()
                )
            })
            .collect();
        let sizes: Vec<usize> = (0..groups)
            .map(|_| [1, 3, 9, 40, 200][dice.roll(5)] + dice.roll(20))
            .collect();
        let mut tasks: Vec<Task> = vec![];
        // Each task needs only ones before it, but a group's are not all together, so groups may need
        // each other both ways.
        for turn in 0..3 {
            for g in 0..groups {
                let count = sizes[g]
                    .div_ceil(3)
                    .min(sizes[g] - (sizes[g] * turn / 3).min(sizes[g]));
                for i in 0..count {
                    let mut needs: Vec<String> = vec![];
                    if i == 0 {
                        for _ in 0..dice.roll(4) {
                            if !tasks.is_empty() && (turn == 0 || dice.roll(3) == 0) {
                                needs.push(tasks[dice.roll(tasks.len())].name.clone());
                            }
                        }
                    }
                    let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
                    let group = (g % 5 != 4).then_some(names[g].as_str());
                    tasks.push(make_task(&format!("t{turn}_{g}_{i}"), group, &needs));
                    if group.is_none() {
                        break;
                    }
                }
            }
        }
        let pipeline = Pipeline {
            tasks,
            ..grouped(&[])
        };
        let viewport = match case % 5 {
            0 => PHONE,
            1 => finger(980.0, 600.0),
            2 => window(1280.0, 800.0),
            3 => window(1857.0, 900.0),
            _ => mouse(
                700.0 + dice.roll(1900) as f64,
                300.0 + dice.roll(900) as f64,
            ),
        };
        let layout = layout_graph(&pipeline, viewport);
        back_edges += layout.edges.iter().filter(|edge| edge.is_back_edge).count();
        assert_sound(&layout, &pipeline);
    }
    assert!(
        back_edges > 50,
        "only {back_edges} return wires in all of them"
    );
}

#[test]
fn tangles_come_out_clean() {
    // Everything in a stage needs everything in the one before; a chain; steps that skip some.
    let stages = |wide: usize, deep: usize| {
        let before = move |i: usize| ((i / wide).max(1) - 1) * wide;
        lone(
            &(0..wide * deep)
                .map(|i| {
                    (0..if i < wide { 0 } else { wide })
                        .map(|k| before(i) + k)
                        .collect()
                })
                .collect::<Vec<_>>(),
        )
    };
    let chain = lone(
        &(0..60)
            .map(|i| (i > 0).then(|| i - 1).into_iter().collect())
            .collect::<Vec<_>>(),
    );
    let skips = lone(
        &(0..30)
            .map(|i| {
                [1, 2, 5, 9]
                    .iter()
                    .filter(|&&k| k <= i)
                    .map(|k| i - k)
                    .collect()
            })
            .collect::<Vec<_>>(),
    );
    let both_ways = Pipeline {
        tasks: vec![
            make_task("a1", Some("A"), &[]),
            make_task("b1", Some("B"), &["a1"]),
            make_task("c1", Some("C"), &["b1"]),
            make_task("a2", Some("A"), &["b1", "c1"]),
            make_task("b2", Some("B"), &["c1", "a2"]),
            make_task("c2", Some("C"), &["a2", "b2"]),
        ],
        ..grouped(&[])
    };
    for pipeline in [
        stages(3, 4),
        stages(6, 5),
        stages(9, 3),
        chain,
        skips,
        both_ways,
    ] {
        for viewport in [
            PHONE,
            finger(980.0, 600.0),
            window(1280.0, 800.0),
            window(1857.0, 900.0),
        ] {
            assert_sound(&layout_graph(&pipeline, viewport), &pipeline);
        }
    }
}

/// SQLite's pipedef has 1519 tasks of no group on one: a frame and a wire each would be no picture.
#[test]
fn many_tasks_alike_stand_as_one_group() {
    let on_one = |n: usize| {
        lone(
            &(0..=n)
                .map(|i| vec![0; usize::from(i > 0)])
                .collect::<Vec<_>>(),
        )
    };
    let few = layout_graph(&on_one(12), window(1440.0, 900.0));
    assert_eq!((few.groups.len(), few.edges.len()), (13, 12));

    let pipeline = on_one(1519);
    for (viewport, dense) in [
        (window(1857.0, 900.0), false),
        (window(1280.0, 800.0), true),
    ] {
        let layout = layout_graph(&pipeline, viewport);
        assert_sound(&layout, &pipeline);
        assert_eq!((layout.groups.len(), layout.edges.len()), (2, 1));
        assert_eq!(layout.groups[1].tasks, (1..=1519).collect::<Vec<_>>());
        assert_eq!(matches!(layout.groups[1].tier, Tier::Dense { .. }), dense);
        // It has no title, but it lists its tasks as any group does.
        let svg = render_graph_svg(&layout, &pipeline, &make_run(&pipeline), None);
        assert!(
            svg.contains(r#"data-group="1" role="button" tabindex="0" aria-label="1519 tasks""#)
        );
    }

    // Needed by different tasks, they are not alike.
    let mut needs: Vec<Vec<usize>> = vec![vec![]; 20];
    needs.extend((0..20).map(|i| vec![i]));
    assert_eq!(
        layout_graph(&lone(&needs), window(1440.0, 900.0))
            .groups
            .len(),
        40
    );
}

/// What this thread has spent on a CPU, in seconds: waiting for one is the machine's load, not the
/// layout's time.
fn worked() -> f64 {
    let schedstat = std::fs::read_to_string("/proc/thread-self/schedstat").expect("schedstat");
    let ran = schedstat.split(' ').next().expect("time run");
    ran.parse::<f64>().expect("a number") / 1e9
}

/// No page waits for its graph. The slowest here takes a tenth of the limit on an idle machine.
#[test]
fn huge_pipelines_lay_out_at_once() {
    let names: Vec<String> = (0..60).map(|i| format!("group {i}")).collect();
    let needs: Vec<Vec<&str>> = (0..60)
        .map(|i: usize| match i {
            0..6 => vec![],
            _ => vec![names[i - 6].as_str(), names[i / 2].as_str()],
        })
        .collect();
    let groups: Vec<(&str, usize, &[&str])> = (names.iter().zip(&needs).enumerate())
        .map(|(i, (name, needs))| (name.as_str(), 1 + (i * 37) % 90, needs.as_slice()))
        .collect();
    let fleet = grouped(&groups);
    let apart = lone(
        &(0..600)
            .map(|i| vec![i / 2; usize::from(i > 0)])
            .collect::<Vec<_>>(),
    );
    let huge = grouped(&[("build", 1, &[]), ("tests", 20_000, &["build"])]);
    for pipeline in [fleet, apart, huge] {
        for viewport in [PHONE, window(1280.0, 800.0), window(1857.0, 900.0)] {
            let before = worked();
            let layout = layout_graph(&pipeline, viewport);
            let took = worked() - before;
            eprintln!(
                "ZZ {took:.2} s for {} tasks at {}",
                pipeline.tasks.len(),
                viewport.width
            );
            assert!(took < 4.0, "{took} s for {} tasks", pipeline.tasks.len());
            assert_sound(&layout, &pipeline);
        }
    }
}

#[test]
fn titles_have_room_whatever_they_say() {
    for name in [
        "a",
        "api",
        "startup & proxy",
        "soundscrape formats & tags",
        "WWWWWWWWWW MMMMMMMMMM @@@@@@@@@@",
        "iiiiiiiiii llllllllll ||||||||||",
        "Prüfung für Größe",
        "ビルドとテスト",
        "a group whose name says all there is to say about what its tasks are for, and then some",
    ] {
        for size in [1, 5, 30, 400] {
            let pipeline = grouped(&[("build", 1, &[]), (name, size, &["build"])]);
            for viewport in [PHONE, window(1280.0, 800.0)] {
                let layout = layout_graph(&pipeline, viewport);
                assert_sound(&layout, &pipeline);
                let label = named(&layout, name).label.as_deref().expect("a title");
                let whole = label == name;
                assert!(
                    whole
                        || label
                            .strip_suffix('…')
                            .is_some_and(|start| name.starts_with(start)),
                    "{name} is titled {label}"
                );
                let most = if viewport == PHONE { 179.0 } else { 360.0 };
                assert_eq!(
                    whole,
                    title(name, f64::INFINITY).1 <= most,
                    "{name} is titled {label}"
                );
            }
        }
    }
}

#[test]
fn a_title_too_wide_for_any_group_ends_in_an_ellipsis() {
    assert_eq!(title("build", 360.0).0, "build");
    let (short, wide) = title(&"words ".repeat(40), 200.0);
    assert!(short.ends_with("words…") || short.ends_with('…'), "{short}");
    assert!((150.0..=200.0).contains(&wide), "{wide}");
    assert_eq!(title(&short, 200.0), (short, wide));
    // A name breaks out of nothing.
    let pipeline = grouped(&[(r#"<b x="1">&"#, 2, &[])]);
    let layout = layout_graph(&pipeline, GraphViewport::desktop());
    let svg = render_graph_svg(&layout, &pipeline, &make_run(&pipeline), None);
    assert!(
        svg.contains(">&lt;b x=&quot;1&quot;&gt;&amp;</text>"),
        "{svg}"
    );
}

#[test]
fn a_phone_shows_one_column_with_what_is_needed_first() {
    let pipeline = soundslurp();
    let layout = layout_graph(&pipeline, PHONE);
    assert_sound(&layout, &pipeline);
    assert!(
        layout.width <= PHONE.width,
        "{} is wider than a phone",
        layout.width
    );
    let mut column: Vec<&GroupLayout> = layout.groups.iter().collect();
    column.sort_by(|a, b| a.y.total_cmp(&b.y));
    assert!(column.iter().all(|g| g.x == column[0].x));
    assert_eq!(column[0].name.as_deref(), Some("build"));
    let sizes: Vec<usize> = column[1..].iter().map(|g| g.tasks.len()).collect();
    assert!(sizes.is_sorted_by(|a, b| a >= b), "{sizes:?}");
    for g in &layout.groups {
        // A finger's squares, or, for groups with too many for that, one large thing to tap.
        match g.tier {
            Tier::Grid24 { cell, .. } => assert_eq!(cell, 44),
            Tier::Dense { cell, .. } => assert!(cell >= 8 && g.tasks.len() >= 24, "{g:?}"),
            Tier::List => {}
        }
    }
    // Wires that leave a group together nest: none crosses another.
    let mut leaves: Vec<(f64, f64)> = (layout.edges.iter())
        .map(|edge| (edge.points[0].1, edge.points[edge.points.len() - 1].1))
        .collect();
    leaves.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert!(leaves.is_sorted_by(|a, b| a.1 > b.1), "{leaves:?}");
}

/// The numbers of a tag's attributes, in the order they are asked for.
fn numbers<const N: usize>(svg: &str, tag: &str, attributes: [&str; N]) -> Vec<[f64; N]> {
    svg.split(tag)
        .skip(1)
        .map(|rest| {
            attributes.map(|name| {
                let (_, value) = rest
                    .split_once(&format!(" {name}=\""))
                    .expect("the attribute");
                value
                    .split('"')
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("a number")
            })
        })
        .collect()
}

/// Every pixel of a grid of squares is some task's to click, the gaps between them too.
#[test]
fn squares_to_click_leave_no_gap() {
    let pipeline = grouped(&[("tests", 100, &[])]);
    let run = make_run(&pipeline);
    for (viewport, cell) in [(window(1280.0, 800.0), 24.0), (finger(980.0, 600.0), 44.0)] {
        let layout = layout_graph(&pipeline, viewport);
        let svg = render_graph_svg(&layout, &pipeline, &run, None);
        let sizes = ["x", "y", "width", "height"];
        let cells = numbers(&svg, r#"<rect class="task-cell "#, sizes);
        let hits = numbers(&svg, r#"<rect class="task-cell-hit""#, sizes);
        assert_eq!((cells.len(), hits.len()), (100, 100));
        for (cell_at, hit) in cells.iter().zip(&hits) {
            let [x, y, ..] = *cell_at;
            assert_eq!(*cell_at, [x, y, cell, cell]);
            assert_eq!(*hit, [x - 1.0, y - 1.0, cell + 2.0, cell + 2.0]);
        }
        let Tier::Grid24 { cols, .. } = layout.groups[0].tier else {
            panic!("{:?}", layout.groups[0].tier);
        };
        for (i, [x, y, ..]) in hits.iter().enumerate() {
            let (col, row) = ((i % cols) as f64, (i / cols) as f64);
            let [left, top, ..] = hits[0];
            assert_eq!(
                (*x, *y),
                (left + col * (cell + 2.0), top + row * (cell + 2.0))
            );
        }
    }
}

/// A group whose tasks are too small to click is one thing to click, its tasks and title in it, and
/// what lights up covers all of it.
#[test]
fn a_dense_group_is_one_thing_to_click() {
    let pipeline = grouped(&[("build", 1, &[]), ("tests", 3000, &["build"])]);
    let layout = layout_graph(&pipeline, window(1280.0, 800.0));
    let g = named(&layout, "tests");
    assert!(matches!(g.tier, Tier::Dense { .. }));
    let svg = render_graph_svg(&layout, &pipeline, &make_run(&pipeline), None);
    let (_, bar) = (svg.split_once(r#"<g class="group-bar dense" data-group="1""#)).expect("a bar");
    let (bar, _) = bar.split_once("</g>").expect("its end");
    assert!(
        !bar.contains("<a "),
        "a link in a group that is one thing to click"
    );
    assert_eq!(bar.matches(r#"<rect class="task-dense "#).count(), 3000);
    // Drawn over the tasks and under the title.
    let at = |what: &str| bar.rfind(what).expect("it is there");
    assert!(at("task-dense") < at("dense-hit") && at("dense-hit") < at("group-label\""));

    let (_, hit) = bar
        .split_once(r#"class="dense-hit" d=""#)
        .expect("a hit area");
    let around = parse_svg_path_points(hit.split('"').next().expect("its path"));
    let least = |of: fn(&(f64, f64)) -> f64| around.iter().map(of).fold(f64::INFINITY, f64::min);
    let most = |of: fn(&(f64, f64)) -> f64| around.iter().map(of).fold(0.0, f64::max);
    let own = outer(&layout, g);
    assert!((least(|p| p.0) - own.left).abs() <= 0.5 && (least(|p| p.1) - own.top).abs() <= 0.5);
    assert_eq!((most(|p| p.0), most(|p| p.1)), (own.right, own.bottom));
}
