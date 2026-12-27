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
                disabled: false,
            })
            .collect(),
        commit: None,
    }
}

/// Parse an SVG path string of "M x,y L x,y ..." into (x, y) points.
fn parse_svg_path_points(d: &str) -> Vec<(f64, f64)> {
    let mut pts = Vec::new();
    for tok in d.split_whitespace() {
        if tok == "M" || tok == "L" || tok == "Z" {
            continue;
        }
        if let Some((xs, ys)) = tok.split_once(',') {
            let x: f64 = xs.parse().expect("valid x");
            let y: f64 = ys.parse().expect("valid y");
            pts.push((x, y));
        }
    }
    pts
}

/// Assert every PCB edge obeys strict orthogonality, exact uniform 45 deg chamfers on every 90 deg
/// turn, and zero overlapping vertical or horizontal segments between distinct edges.
fn assert_pcb_invariants(layout: &GraphLayout) {
    let c = layout.chamfer;
    // Track (x, y_min, y_max, edge_idx) for vertical segments and (y, x_min, x_max, edge_idx) for horizontal.
    let mut v_segs: Vec<(f64, f64, f64, usize)> = Vec::new();
    let mut h_segs: Vec<(f64, f64, f64, usize)> = Vec::new();

    for (ei, edge) in layout.edges.iter().enumerate() {
        let pts = parse_svg_path_points(&edge.path_d);
        assert!(pts.len() >= 2, "edge {ei} must have at least 2 points");
        let expected_turns = edge.points.len().saturating_sub(2);
        let mut diag_count = 0usize;

        for w in pts.windows(2) {
            let dx = (w[1].0 - w[0].0).abs();
            let dy = (w[1].1 - w[0].1).abs();
            if dx < 0.05 && dy > 0.05 {
                v_segs.push((w[0].0, w[0].1.min(w[1].1), w[0].1.max(w[1].1), ei));
            } else if dy < 0.05 && dx > 0.05 {
                h_segs.push((w[0].1, w[0].0.min(w[1].0), w[0].0.max(w[1].0), ei));
            } else if dx > 0.05 && dy > 0.05 {
                // Must be an exact 45 deg chamfer of length layout.chamfer!
                assert!(
                    (dx - c).abs() < 0.15 && (dy - c).abs() < 0.15,
                    "edge {ei} diagonal ({dx:.2}, {dy:.2}) does not match uniform chamfer {c:.2}: {}",
                    edge.path_d
                );
                diag_count += 1;
            }
        }
        assert_eq!(
            diag_count, expected_turns,
            "edge {ei} must have exactly one 45 deg chamfer per 90 deg turn: {}",
            edge.path_d
        );
    }

    // No two distinct edges may share a vertical segment (overlapping y range at same x).
    for i in 0..v_segs.len() {
        for j in (i + 1)..v_segs.len() {
            let a = v_segs[i];
            let b = v_segs[j];
            if a.3 != b.3 && (a.0 - b.0).abs() < 1.0 {
                let overlap = a.2.min(b.2) - a.1.max(b.1);
                assert!(
                    overlap <= 0.1,
                    "vertical PCB wires {} and {} overlap at x={:.1} (y {:.1}..{:.1} vs {:.1}..{:.1})",
                    a.3,
                    b.3,
                    a.0,
                    a.1,
                    a.2,
                    b.1,
                    b.2
                );
            }
        }
    }

    // No two distinct edges may share a horizontal segment (overlapping x range at same y).
    for i in 0..h_segs.len() {
        for j in (i + 1)..h_segs.len() {
            let a = h_segs[i];
            let b = h_segs[j];
            if a.3 != b.3 && (a.0 - b.0).abs() < 1.0 {
                let overlap = a.2.min(b.2) - a.1.max(b.1);
                assert!(
                    overlap <= 0.1,
                    "horizontal PCB wires {} and {} overlap at y={:.1} (x {:.1}..{:.1} vs {:.1}..{:.1})",
                    a.3,
                    b.3,
                    a.0,
                    a.1,
                    a.2,
                    b.1,
                    b.2
                );
            }
        }
    }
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
    };
    let run = make_run(&pipeline);

    let a = layout_graph(&pipeline, GraphViewport::desktop());
    let b = layout_graph(&pipeline, GraphViewport::desktop());
    assert_eq!(a.columns, b.columns);
    assert_eq!(
        render_graph_svg(&a, &pipeline, &run, None),
        render_graph_svg(&b, &pipeline, &run, None)
    );
    assert_pcb_invariants(&a);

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
    assert_pcb_invariants(&narrower);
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
    };
    let run = make_run(&pipeline);
    let layout = layout_graph(&pipeline, GraphViewport::desktop());

    assert_eq!(layout.columns.len(), 2);
    assert_eq!(layout.edges.len(), 2);
    assert_eq!(layout.edges.iter().filter(|e| e.is_back_edge).count(), 1);
    assert_pcb_invariants(&layout);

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
    // 500-task huge group -> should land in Tier 3 (dense gapless grid, cell < 24)
    for i in 0..500 {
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
    assert_pcb_invariants(&layout);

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
