// The run graph: every group of tasks, what depends on what, laid out for a viewport and drawn as SVG.
// The same pipeline and viewport always lay out the same.
//
// 1. Topology, from the pipedef alone: groups in the order it declares them (a task without a group is
//    one of its own), in layers by longest path. An edge that closes a cycle of groups is a return wire.
// 2. Strips: a layer stands as strips of groups side by side, the largest first, so the large groups
//    are the ones closest to what they depend on. Past a strip, wires have rows of their own: between its
//    groups where it has several, above and below where it has one. Between strips is a gutter, whose
//    lanes take wires up and down. So no wire has a way through a group (see wires.rs).
// 3. What a group shows, by what fits: its tasks' names, one a line; else a square a task to click;
//    else, for the largest groups, smaller squares with no gaps, the group one thing to click.
// 4. Wires, along the lanes and rows left for them. Too few lanes for them all, and it is laid out
//    again with more.

use crate::font::{GROUP_LABEL_WIDTHS, TASK_NAME_ADVANCE};
use crate::wires::{self, Lanes, Port, Rows, Side, Wire, chamfered_svg_path};
use bettertest_shared::{Pipeline, Run, TaskRun, TaskState};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// Canvas dimensions and pointer mode for laying out the run graph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphViewport {
    pub width: f64,
    pub height: f64,
    /// True on touch devices or narrow phone screens (min click target 44px vs 24px).
    pub touch: bool,
}

impl GraphViewport {
    #[cfg(test)]
    pub const fn desktop() -> Self {
        Self {
            width: 1232.0,
            height: 620.0,
            touch: false,
        }
    }

    /// A phone's: too narrow for groups side by side, so they stand in a column, as tall as it needs
    /// to be, and the page scrolls.
    fn narrow(&self) -> bool {
        self.width < 700.0
    }
}

/// The three density tiers for a task group block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Tier 1 (preferred): horizontal status-colored task names stacked vertically, no blocks, no ellipsis.
    List,
    /// Tier 2: a square a task to click, 24px with a mouse and 44px for a finger, 2px apart.
    Grid24 {
        cols: usize,
        rows: usize,
        cell: usize,
    },
    /// Tier 3: smaller squares with no gaps. The whole group is one click target.
    Dense {
        cols: usize,
        rows: usize,
        cell: usize,
    },
}

impl Tier {
    /// The tasks' own size in the frame, without the edge around them.
    fn content(&self, spec: &GroupSpec, m: &Metrics) -> (f64, f64) {
        let grid = |cols: usize, rows: usize, cell: usize, gap: f64| {
            let side = |n: usize| n as f64 * (cell as f64 + gap) - gap;
            (side(cols), side(rows))
        };
        match *self {
            Tier::List => (
                spec.names_width + 2.0 * m.list_pad_x,
                spec.tasks.len() as f64 * m.min_target + 2.0 * m.list_pad_y,
            ),
            Tier::Grid24 { cols, rows, cell } => grid(cols, rows, cell, m.cell_gap),
            Tier::Dense { cols, rows, cell } => grid(cols, rows, cell, 0.0),
        }
    }
}

/// What a finger needs is larger than what a mouse does.
#[derive(Clone, Copy, Debug)]
struct Metrics {
    min_target: f64,
    frame_t: f64,
    tab_h: f64,
    label_h: f64,
    corner_c: f64,
    edge_gap: f64,
    cell_gap: f64,
    list_pad_x: f64,
    list_pad_y: f64,
    /// The widest a group's title may be before it ends in an ellipsis.
    longest_label: f64,
}

impl Metrics {
    fn for_viewport(vp: GraphViewport) -> Self {
        let (min_target, frame_t, corner_c) = if vp.touch {
            (44.0, 8.0, 9.0)
        } else {
            (24.0, 10.0, 11.0)
        };
        Self {
            min_target,
            frame_t,
            tab_h: 8.0,
            label_h: 26.0,
            corner_c,
            edge_gap: 2.0,
            cell_gap: 2.0,
            list_pad_x: 10.0,
            list_pad_y: 2.0,
            longest_label: if vp.narrow() {
                (vp.width * 0.5).max(100.0)
            } else {
                360.0
            },
        }
    }

    fn frame(&self) -> f64 {
        2.0 * (self.frame_t + self.edge_gap)
    }

    /// How far a group reaches above its frame's body: its title does, or, without one, its tab.
    fn above(&self, spec: &GroupSpec) -> f64 {
        if spec.label.is_some() {
            self.label_h
        } else {
            self.tab_h
        }
    }
}

/// A group's title, from its left edge: TITLE_X of room, the text, and TITLE_END from the text to
/// where the raised tab starts, whose slope and the outline's meet beside the text (see `outline`).
/// The tab is at least TAB_FLAT wide past its slope.
const TITLE_X: f64 = 10.0;
const TITLE_END: f64 = 13.0;
const TAB_FLAT: f64 = 10.0;
/// The size style.css gives a task's name.
const TASK_NAME_PX: f64 = 12.0;

/// How far apart things stand.
#[derive(Clone, Copy, Debug)]
struct Spacing {
    /// Between two wires side by side.
    pitch: f64,
    chamfer: f64,
    /// Between a wire and a group it passes.
    clear: f64,
    /// Between two groups of a strip.
    gap: f64,
}

impl Spacing {
    /// From roomy to tight.
    const ALL: [Self; 3] = [
        Self {
            pitch: 12.0,
            chamfer: 8.0,
            clear: 14.0,
            gap: 32.0,
        },
        Self {
            pitch: 10.0,
            chamfer: 7.0,
            clear: 11.0,
            gap: 24.0,
        },
        Self {
            pitch: 8.0,
            chamfer: 6.0,
            clear: 8.0,
            gap: 16.0,
        },
    ];
    const TIGHT: Self = Self::ALL[2];

    /// From a group to the first lane of the gutter on its right: a wire's pin, then its first turn.
    fn leave(&self) -> f64 {
        self.chamfer + 4.0
    }

    /// From a gutter's last lane to the group on its right: a wire's last turn, then its arrow.
    fn arrive(&self) -> f64 {
        self.chamfer + ARROW + 2.0
    }

    fn gutter(&self, lanes: usize) -> f64 {
        if lanes == 0 {
            return 0.0;
        }
        self.leave() + (lanes - 1) as f64 * self.pitch + self.arrive()
    }
}

/// How long a wire's arrow is.
const ARROW: f64 = 6.0;
/// Around the whole graph, so nothing at its edge is cut off.
const MARGIN: f64 = 2.0;

/// One group block in the laid-out graph.
#[derive(Clone, Debug)]
pub struct GroupLayout {
    /// Canonical index in pipedef declaration order.
    pub index: usize,
    /// Group name (None for a standalone ungrouped task).
    pub name: Option<String>,
    /// The name as its title shows it: whole, but for one wider than any group should be.
    pub label: Option<String>,
    /// Safe hex color string (None falls back to var(--muted)).
    pub color: Option<String>,
    /// Indices into Pipeline::tasks, in declaration order.
    pub tasks: Vec<usize>,
    /// Chosen density tier.
    pub tier: Tier,
    /// Outer frame top-left X.
    pub x: f64,
    /// Outer frame body top Y (the title and the top-right tab stand above it).
    pub y: f64,
    /// Outer frame body width.
    pub w: f64,
    /// Outer frame body height (bottom-left tab extends down to y + h + tab_h).
    pub h: f64,
    /// Inner transparent cutout rect (ix, iy, iw, ih).
    pub ix: f64,
    pub iy: f64,
    pub iw: f64,
    pub ih: f64,
    /// Where the raised tab's slope leaves the frame's body.
    pub tab_x: f64,
}

/// A routed PCB bus wire between two groups.
#[derive(Clone, Debug)]
pub struct RoutedEdge {
    pub src: usize,
    pub dst: usize,
    pub is_back_edge: bool,
    /// Orthogonal polyline vertices BEFORE chamfering (consecutive points share x or y).
    pub points: Vec<(f64, f64)>,
    /// Final SVG path d attribute with uniform 45 deg chamfers on every 90 deg turn.
    pub path_d: String,
}

/// Complete deterministic layout of a pipeline's run graph for a given viewport.
#[derive(Clone, Debug, Default)]
pub struct GraphLayout {
    pub width: f64,
    pub height: f64,
    #[cfg_attr(not(test), allow(dead_code))]
    pub chamfer: f64,
    pub tab_h: f64,
    pub label_h: f64,
    pub corner_c: f64,
    pub edge_gap: f64,
    pub cell_gap: f64,
    pub min_target: f64,
    pub list_pad_x: f64,
    pub groups: Vec<GroupLayout>,
    /// Group indices per column, ordered top-to-bottom.
    #[cfg_attr(not(test), allow(dead_code))]
    pub columns: Vec<Vec<usize>>,
    pub edges: Vec<RoutedEdge>,
    /// Task index -> group index.
    pub task_to_group: Vec<usize>,
}

/// The layout a page drew last: a hover or a live change draws the graph again, but only another
/// pipedef or viewport lays it out again.
#[derive(Default)]
pub struct LayoutCache(RefCell<Option<LaidOut>>);

struct LaidOut {
    pipeline: Arc<Pipeline>,
    viewport: GraphViewport,
    layout: Rc<GraphLayout>,
}

impl LayoutCache {
    pub fn get(&self, pipeline: &Arc<Pipeline>, viewport: GraphViewport) -> Rc<GraphLayout> {
        let mut held = self.0.borrow_mut();
        if let Some(last) = &*held
            && last.viewport == viewport
            && (Arc::ptr_eq(&last.pipeline, pipeline) || last.pipeline == *pipeline)
        {
            return last.layout.clone();
        }
        let layout = Rc::new(layout_graph(pipeline, viewport));
        *held = Some(LaidOut {
            pipeline: pipeline.clone(),
            viewport,
            layout: layout.clone(),
        });
        layout
    }
}

/// Phase 1 output: pure topology derived solely from the pipedef.
#[derive(Clone, Debug)]
struct Topology {
    groups: Vec<GroupSpec>,
    edges: Vec<(usize, usize, bool)>, // (src, dst, is_back_edge)
    columns: Vec<Vec<usize>>,         // col -> ordered group indices
    task_to_group: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
struct GroupSpec {
    name: Option<String>,
    label: Option<String>,
    label_width: f64,
    color: Option<String>,
    tasks: Vec<usize>,
    /// The longest of its tasks' names.
    names_width: f64,
    /// How many wires arrive at it, and how many leave it.
    arriving: usize,
    leaving: usize,
}

/// Validates a group color is a safe #rrggbb or #rgb hex code so untrusted pipedef values
/// cannot break out of SVG attributes.
pub fn safe_hex(raw: &str) -> Option<&str> {
    let hex = raw.strip_prefix('#')?;
    if (hex.len() == 3 || hex.len() == 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(raw)
    } else {
        None
    }
}

/// More tasks than this without a group, that need the same tasks and are needed by the same, stand as
/// one group without a title: a frame and a wire each (SQLite's pipedef has 1519 on one task) would be
/// a picture of nothing.
const MOST_ALIKE: usize = 12;

/// By task without a group: the first of the tasks it stands as one group with, if it does.
fn alike(pipeline: &Pipeline, by_name: &BTreeMap<&str, usize>) -> Vec<Option<usize>> {
    let needs: Vec<BTreeSet<usize>> = (pipeline.tasks.iter())
        .map(|task| (task.needs.iter()).filter_map(|need| by_name.get(need.as_str()).copied()))
        .map(Iterator::collect)
        .collect();
    let mut needed_by: Vec<Vec<usize>> = vec![vec![]; needs.len()];
    for (i, needs) in needs.iter().enumerate() {
        for &need in needs {
            needed_by[need].push(i);
        }
    }
    let mut kinds: BTreeMap<(&BTreeSet<usize>, &[usize]), Vec<usize>> = BTreeMap::new();
    for (i, task) in pipeline.tasks.iter().enumerate() {
        if task.group.is_none() {
            let kind = (&needs[i], needed_by[i].as_slice());
            kinds.entry(kind).or_default().push(i);
        }
    }
    let mut alike = vec![None; needs.len()];
    for tasks in kinds.values().filter(|tasks| tasks.len() > MOST_ALIKE) {
        for &task in tasks {
            alike[task] = tasks.first().copied();
        }
    }
    alike
}

/// Phase 1: Build canonical group list, cycle-safe longest-path columns, and barycenter-ordered rows.
/// Which groups there are, their columns and their order depend only on the pipeline, never on the
/// viewport; `longest_label` only cuts titles short.
fn build_topology(pipeline: &Pipeline, longest_label: f64) -> Topology {
    let mut groups: Vec<GroupSpec> = Vec::new();
    let mut group_by_name: BTreeMap<&str, usize> = BTreeMap::new();
    let mut task_to_group = vec![0usize; pipeline.tasks.len()];
    let name_to_task: BTreeMap<&str, usize> = (pipeline.tasks.iter().enumerate())
        .map(|(i, task)| (task.name.as_str(), i))
        .collect();
    let alike = alike(pipeline, &name_to_task);
    let mut group_alike: BTreeMap<usize, usize> = BTreeMap::new();

    for (i, task) in pipeline.tasks.iter().enumerate() {
        let name_len = name_width(&task.name);
        match task.group.as_deref() {
            Some(gname) => {
                if let Some(&gi) = group_by_name.get(gname) {
                    groups[gi].tasks.push(i);
                    groups[gi].names_width = groups[gi].names_width.max(name_len);
                    task_to_group[i] = gi;
                } else {
                    let gi = groups.len();
                    group_by_name.insert(gname, gi);
                    let color = pipeline
                        .groups
                        .get(gname)
                        .and_then(|c| safe_hex(c))
                        .map(str::to_string);
                    let (label, label_width) = title(gname, longest_label);
                    groups.push(GroupSpec {
                        name: Some(gname.to_string()),
                        label: Some(label),
                        label_width,
                        color,
                        tasks: vec![i],
                        names_width: name_len,
                        ..GroupSpec::default()
                    });
                    task_to_group[i] = gi;
                }
            }
            None => {
                if let Some(first) = alike[i] {
                    if let Some(&gi) = group_alike.get(&first) {
                        groups[gi].tasks.push(i);
                        groups[gi].names_width = groups[gi].names_width.max(name_len);
                        task_to_group[i] = gi;
                        continue;
                    }
                    group_alike.insert(first, groups.len());
                }
                let gi = groups.len();
                groups.push(GroupSpec {
                    tasks: vec![i],
                    names_width: name_len,
                    ..GroupSpec::default()
                });
                task_to_group[i] = gi;
            }
        }
    }

    let n = groups.len();
    let mut raw_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (i, task) in pipeline.tasks.iter().enumerate() {
        let dst = task_to_group[i];
        for dep in &task.needs {
            if let Some(&di) = name_to_task.get(dep.as_str()) {
                let src = task_to_group[di];
                if src != dst {
                    raw_edges.insert((src, dst));
                }
            }
        }
    }

    // Build deterministic adjacency list for cycle detection (3-color DFS in declaration order).
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(u, v) in &raw_edges {
        adj[u].push(v);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Color {
        White,
        Gray,
        Black,
    }

    let mut color = vec![Color::White; n];
    let mut back_edges: BTreeSet<(usize, usize)> = BTreeSet::new();

    fn dfs(
        u: usize,
        adj: &[Vec<usize>],
        color: &mut [Color],
        back_edges: &mut BTreeSet<(usize, usize)>,
    ) {
        color[u] = Color::Gray;
        for &v in &adj[u] {
            match color[v] {
                Color::White => dfs(v, adj, color, back_edges),
                Color::Gray => {
                    back_edges.insert((u, v));
                }
                Color::Black => {}
            }
        }
        color[u] = Color::Black;
    }

    for u in 0..n {
        if color[u] == Color::White {
            dfs(u, &adj, &mut color, &mut back_edges);
        }
    }

    // Longest-path layering on the DAG (all edges except back_edges).
    let mut dag_out: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut dag_in: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_deg = vec![0usize; n];
    for &(u, v) in &raw_edges {
        if !back_edges.contains(&(u, v)) {
            dag_out[u].push(v);
            dag_in[v].push(u);
            in_deg[v] += 1;
        }
    }

    let mut col_of = vec![0usize; n];
    let mut queue: VecDeque<usize> = (0..n).filter(|&u| in_deg[u] == 0).collect();
    while let Some(u) = queue.pop_front() {
        for &v in &dag_out[u] {
            col_of[v] = col_of[v].max(col_of[u] + 1);
            in_deg[v] -= 1;
            if in_deg[v] == 0 {
                queue.push_back(v);
            }
        }
    }

    let num_cols = col_of.iter().copied().max().map_or(0, |m| m + 1);
    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); num_cols];
    for (g, &c) in col_of.iter().enumerate() {
        columns[c].push(g);
    }

    // Two deterministic barycenter passes (left-to-right, then right-to-left) to cut wire crossings,
    // breaking ties strictly by declaration order g.
    if num_cols > 1 {
        let mut row_pos = vec![0usize; n];
        let update_pos = |cols: &[Vec<usize>], pos: &mut [usize]| {
            for col in cols {
                for (r, &g) in col.iter().enumerate() {
                    pos[g] = r;
                }
            }
        };
        update_pos(&columns, &mut row_pos);

        // Pass 1: left to right using predecessors in earlier columns.
        for c in 1..num_cols {
            let mut keyed: Vec<(f64, usize)> = columns[c]
                .iter()
                .enumerate()
                .map(|(cur_r, &g)| {
                    let mut sum = 0.0;
                    let mut cnt = 0usize;
                    for &p in &dag_in[g] {
                        if col_of[p] < c {
                            sum += row_pos[p] as f64;
                            cnt += 1;
                        }
                    }
                    let bary = if cnt > 0 {
                        sum / cnt as f64
                    } else {
                        cur_r as f64
                    };
                    (bary, g)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            columns[c] = keyed.into_iter().map(|(_, g)| g).collect();
            update_pos(&columns, &mut row_pos);
        }

        // Pass 2: right to left using successors in later columns.
        for c in (0..num_cols - 1).rev() {
            let mut keyed: Vec<(f64, usize)> = columns[c]
                .iter()
                .enumerate()
                .map(|(cur_r, &g)| {
                    let mut sum = 0.0;
                    let mut cnt = 0usize;
                    for &s in &dag_out[g] {
                        if col_of[s] > c {
                            sum += row_pos[s] as f64;
                            cnt += 1;
                        }
                    }
                    let bary = if cnt > 0 {
                        sum / cnt as f64
                    } else {
                        cur_r as f64
                    };
                    (bary, g)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            columns[c] = keyed.into_iter().map(|(_, g)| g).collect();
            update_pos(&columns, &mut row_pos);
        }
    }

    for &(u, v) in &raw_edges {
        groups[u].leaving += 1;
        groups[v].arriving += 1;
    }

    let edges: Vec<(usize, usize, bool)> = raw_edges
        .into_iter()
        .map(|(u, v)| (u, v, back_edges.contains(&(u, v))))
        .collect();

    Topology {
        groups,
        edges,
        columns,
        task_to_group,
    }
}

/// A name's width as `.task-name` in style.css draws it, in px.
fn name_width(name: &str) -> f64 {
    let em: f64 = (name.chars())
        .map(|c| match c {
            ' '..='~' => TASK_NAME_ADVANCE,
            _ => 1.0,
        })
        .sum();
    em * TASK_NAME_PX
}

/// A group's name as its title shows it, and how wide `.group-label` in style.css draws that.
fn title(name: &str, longest: f64) -> (String, f64) {
    // Past ASCII a character may be as wide as the type is tall, 15px, and no wider.
    let width = |c: char| {
        let place = u32::from(c).checked_sub(u32::from(' '));
        (place.and_then(|place| GROUP_LABEL_WIDTHS.get(place as usize)))
            .copied()
            .unwrap_or(15.0)
    };
    let whole: f64 = name.chars().map(width).sum();
    if whole <= longest {
        return (name.to_string(), whole);
    }
    let (mut short, mut wide) = (String::new(), width('…'));
    for c in name.chars() {
        if wide + width(c) > longest {
            break;
        }
        wide += width(c);
        short.push(c);
    }
    (format!("{}…", short.trim_end()), wide)
}

/// How a group shows its tasks: names, or squares this large.
#[derive(Clone, Copy, PartialEq)]
enum Fill {
    Names,
    Squares(usize),
}

/// A group's size in a strip, title and tabs included.
#[derive(Clone, Copy, PartialEq)]
struct Block {
    tier: Tier,
    w: f64,
    h: f64,
}

/// `spec` drawn as `fill`, no wider than `room` where it can be, with `wires` on a side.
fn block(spec: &GroupSpec, fill: Fill, room: f64, wires: usize, m: &Metrics, s: &Spacing) -> Block {
    let n = spec.tasks.len().max(1);
    let title = if spec.label.is_some() {
        TITLE_X + spec.label_width + TITLE_END + m.tab_h + TAB_FLAT
    } else {
        0.0
    };
    let tier = match fill {
        Fill::Names => Tier::List,
        Fill::Squares(cell) => {
            let click = cell as f64 >= m.min_target;
            let gap = if click { m.cell_gap } else { 0.0 };
            // Where the title needs more than that: as many squares as go under it, and one more where
            // less than half of it stands out.
            let room = if room < title {
                title + (cell as f64 + gap) / 2.0
            } else {
                room
            };
            let most = ((room - m.frame() + gap) / (cell as f64 + gap)).floor();
            let rows = n.div_ceil((most.max(1.0) as usize).min(n));
            // As many rows as that takes, and no column more than they need.
            let cols = n.div_ceil(rows);
            if click {
                Tier::Grid24 { cols, rows, cell }
            } else {
                Tier::Dense { cols, rows, cell }
            }
        }
    };
    let (w, h) = tier.content(spec, m);
    // Its wires each meet its side on a row of their own, clear of the cut corners.
    let wires = (wires + 1) as f64 * s.pitch + m.corner_c + 2.0 * PORT_EDGE;
    let body = (h + m.frame()).max(wires).ceil();
    Block {
        tier,
        w: (w + m.frame()).max(title).ceil(),
        h: m.above(spec) + body + m.tab_h,
    }
}

/// From a corner of a group's side to the first wire that may meet it.
const PORT_EDGE: f64 = 5.0;

/// How many rows the wires passing a strip of `groups` groups take: above the first, between each
/// two, below the last. A bus down the middle is the shortest way for most, so between them if there
/// is a between, the middle first.
fn passing_rows(passing: usize, groups: usize) -> Vec<usize> {
    let mut rows = vec![0; groups + 1];
    if groups < 2 {
        rows[0] = passing / 2;
        rows[groups] += passing - passing / 2;
        return rows;
    }
    let mut gaps: Vec<usize> = (1..groups).collect();
    gaps.sort_by_key(|gap| (2 * gap).abs_diff(groups));
    for i in 0..passing {
        rows[gaps[i % gaps.len()]] += 1;
    }
    rows
}

/// The tops of blocks this tall, stacked with `passing` rows for wires among them, and how tall the
/// whole is. Rows are the lattice's: a pitch apart from 0.
fn stack(heights: &[f64], passing: usize, s: &Spacing) -> (Vec<f64>, f64) {
    let rows = passing_rows(passing, heights.len());
    let mut tops = Vec::with_capacity(heights.len());
    // The first row clear of what is above, `y`.
    let after = |y: f64| ((y + s.clear) / s.pitch).ceil() * s.pitch;
    let mut y = 0.0;
    for (i, (&h, &rows)) in heights.iter().zip(&rows).enumerate() {
        let first = i == 0;
        let least = if first { 0.0 } else { y + s.gap };
        let top = if rows > 0 {
            let lane = if first { 0.0 } else { after(y) };
            (lane + (rows - 1) as f64 * s.pitch + s.clear).max(least)
        } else {
            least
        };
        tops.push(top);
        y = top + h;
    }
    if let Some(&below) = rows.last()
        && below > 0
    {
        y = after(y) + (below - 1) as f64 * s.pitch;
    }
    (tops, y)
}

/// The groups in the order the strips take them, layer by layer and in each the largest first, and
/// the wires between them.
struct Order {
    layers: Vec<Vec<usize>>,
    /// Where each group stands among the ones in its strip, the topmost least.
    down: Vec<usize>,
    /// Forward wires from before place `a` to place `b` or later: `[a][b]`.
    over: Vec<Vec<usize>>,
    /// Return wires, by the places they join.
    back: Vec<(usize, usize)>,
    arriving: Vec<usize>,
    leaving: Vec<usize>,
}

impl Order {
    fn new(topo: &Topology) -> Self {
        let n = topo.groups.len();
        let mut layers = topo.columns.clone();
        for layer in &mut layers {
            layer.sort_by_key(|&g| (std::cmp::Reverse(topo.groups[g].tasks.len()), g));
        }
        let mut place = vec![0; n];
        for (i, &g) in layers.iter().flatten().enumerate() {
            place[g] = i;
        }
        let mut down = vec![0; n];
        for (i, &g) in topo.columns.iter().flatten().enumerate() {
            down[g] = i;
        }
        let mut over = vec![vec![0usize; n + 2]; n + 2];
        let (mut arriving, mut leaving) = (vec![0; n], vec![0; n]);
        let mut back = vec![];
        for &(src, dst, is_back) in &topo.edges {
            if is_back {
                back.push((place[src], place[dst]));
                continue;
            }
            leaving[place[src]] += 1;
            arriving[place[dst]] += 1;
            over[place[src] + 1][place[dst]] += 1;
        }
        for row in &mut over {
            for b in (0..n + 1).rev() {
                row[b] += row[b + 1];
            }
        }
        let mut rows = over.iter_mut();
        if let Some(mut previous) = rows.next() {
            for row in rows {
                for (cell, above) in row.iter_mut().zip(previous.iter()).take(n + 1) {
                    *cell += above;
                }
                previous = row;
            }
        }
        Self {
            layers,
            down,
            over,
            back,
            arriving,
            leaving,
        }
    }

    /// How many wires pass a strip of the groups at places `from..end`.
    fn passing(&self, from: usize, end: usize) -> usize {
        let back = (self.back.iter()).filter(|&&(src, dst)| src >= from && dst < end);
        self.over[from][end] + back.count()
    }

    /// How many lanes the wires of such a strip need in the gutter on its left, and on its right: the
    /// ones around a lone group turn off half above it and half below, and the ones that fan out to
    /// several nest above and below the bus. A guess, and `extra` lanes when it was wrong.
    fn lanes(&self, from: usize, end: usize) -> (usize, usize) {
        let around = self.passing(from, end).div_ceil(2);
        let fan = |ends: &[usize]| -> usize { ends[from..end].iter().sum::<usize>().div_ceil(2) };
        if end - from == 1 {
            (around.max(1), around.max(1))
        } else {
            (fan(&self.arriving).max(1), fan(&self.leaving).max(1))
        }
    }
}

/// Groups one above another.
#[derive(PartialEq)]
struct Strip {
    groups: Vec<usize>,
    blocks: Vec<Block>,
    tops: Vec<f64>,
    width: f64,
    height: f64,
    lanes: (usize, usize),
}

/// How a strip was chosen, and the strips before it: which starts where, what they cost and how wide
/// they are, gutters between them included.
struct Ending {
    start: usize,
    /// The strip before it, in the list of those that end where it starts.
    before: Option<usize>,
    cost: f64,
    wide: f64,
    room: f64,
    lanes: (usize, usize),
}

/// What strips lack for their wires.
enum Short {
    OfRows,
    /// This many in a gutter, beyond the ones it was thought to need. In a column, all it needs.
    OfLanes(usize),
}

/// What a wire that has to go around a group is worth, in px of width.
const DETOUR: f64 = 12.0;

/// What the strips have to fit in, and how.
struct Fit<'a> {
    topo: &'a Topology,
    order: &'a Order,
    m: &'a Metrics,
    width: f64,
    height: f64,
    s: Spacing,
    fills: Vec<Fill>,
    /// Lanes in each gutter beyond the ones the wires should need.
    extra: usize,
    /// Whether a small group may stand under a large one, as close to what both depend on.
    mixed: bool,
    /// Whether it is all one strip, whose wires leave groups on the left, as they arrive.
    column: bool,
}

impl Fit<'_> {
    /// Whether there is no room for the groups however they stand: a quick no, before looking for a way.
    fn hopeless(&self) -> bool {
        let area = |g: usize| {
            let narrow = self.block(g, 0.0);
            let square = self.block(g, (narrow.w * narrow.h).sqrt());
            let wide = self.block(g, self.width.min(1e6));
            // A group is no smaller than its narrowest is wide and its widest tall, and of all its
            // shapes the one nearest a square wastes the least on its frame.
            let least = narrow.w * wide.h;
            least.max(0.9 * square.w * square.h.min(narrow.w * narrow.h / square.w))
        };
        let all: f64 = (0..self.topo.groups.len()).map(area).sum();
        all > self.width * self.height
    }

    /// The strips, left to right, or None if they do not fit. `looks` weighs how good they look against
    /// the width they take.
    fn strips(&self, looks: f64) -> Option<Vec<Strip>> {
        // By where a strip ends: every strip that may end there, after the cheapest strips before it.
        // How wide a gutter is depends on the strips on both its sides, so it is their choice together.
        let places: Vec<usize> = self.order.layers.iter().flatten().copied().collect();
        let mut ending: Vec<Vec<Ending>> = (0..=places.len()).map(|_| vec![]).collect();
        let mut layer_start = 0;
        for layer in &self.order.layers {
            let layer_end = layer_start + layer.len();
            for end in layer_start + 1..=layer_end {
                // Every length up to more groups than any window is tall. Beyond, where it only matters
                // that there is a way, one in a few: each length for hundreds of groups took seconds.
                let longest = end - layer_start;
                let longer = |&n: &usize| {
                    let step = if n < 24 { 1 } else { n / 4 };
                    (n < longest).then(|| (n + step).min(longest))
                };
                for length in std::iter::successors(Some(1), longer) {
                    let start = end - length;
                    // A strip only gets taller, and no group is shorter than its frame.
                    let least = (end - start - 1) as f64 * (self.m.frame() + self.s.gap);
                    if least > self.height {
                        break;
                    }
                    let Some(strip) = self.strip(&places[start..end], start..end, looks) else {
                        continue;
                    };
                    let gutter = |before: &Ending| {
                        let lanes = before.lanes.1.max(strip.lanes.0) + self.extra;
                        self.s.gutter(lanes)
                    };
                    let before = (ending[start].iter().enumerate())
                        .map(|(i, before)| (before.cost + gutter(before), i, gutter(before)))
                        .min_by(|a, b| a.0.total_cmp(&b.0));
                    let (cost, before, gutter) = match before {
                        Some((cost, i, gutter)) => (cost, Some(i), gutter),
                        None if start == 0 => (0.0, None, 0.0),
                        None => continue,
                    };
                    let wide = before.map_or(0.0, |i| ending[start][i].wide) + gutter;
                    if wide + strip.wide > self.width {
                        continue;
                    }
                    ending[end].push(Ending {
                        start,
                        before,
                        cost: cost + strip.cost,
                        wide: wide + strip.wide,
                        ..strip
                    });
                }
            }
            layer_start = layer_end;
        }
        let mut strips = vec![];
        let mut end = places.len();
        let mut last = (ending[end].iter()).min_by(|a, b| a.cost.total_cmp(&b.cost));
        while let Some(strip) = last {
            strips.push(self.stand(&places[strip.start..end], strip.start..end, strip.room));
            end = strip.start;
            last = strip.before.and_then(|i| ending[end].get(i));
        }
        strips.reverse();
        (!strips.is_empty()).then_some(strips)
    }

    /// The best a strip of these groups can do, or None if it is too tall however wide.
    fn strip(&self, groups: &[usize], places: Range<usize>, looks: f64) -> Option<Ending> {
        let size = |g: usize| self.topo.groups[g].tasks.len();
        let most = groups.iter().map(|&g| size(g)).max()?;
        let least = groups.iter().map(|&g| size(g)).min()?;
        if !self.mixed && places.start > 0 && most > 4 * least && most > least + 12 {
            return None;
        }
        // The wires passing a lone group all go around it.
        let detours = if groups.len() == 1 {
            self.order.passing(places.start, places.end) as f64 * DETOUR
        } else {
            0.0
        };
        // As narrow as its titles and names let it be, then wider a square at a time.
        let narrowest = (groups.iter())
            .map(|&g| self.block(g, 0.0).w)
            .fold(0.0, f64::max);
        let step = (groups.iter())
            .filter_map(|&g| match self.fills[g] {
                Fill::Names => None,
                Fill::Squares(cell) => Some(cell as f64 + self.m.cell_gap),
            })
            .fold(f64::INFINITY, f64::min)
            .max(6.0);
        let mut best: Option<Ending> = None;
        let mut room = narrowest;
        while room <= self.width {
            let strip = self.stand(groups, places.clone(), room);
            if strip.height <= self.height {
                let shape: f64 = (strip.groups.iter().zip(&strip.blocks))
                    .map(|(&g, block)| self.shape(size(g), block))
                    .sum();
                let cost = strip.width + looks * (shape + detours);
                if best.as_ref().is_none_or(|best| cost < best.cost) {
                    best = Some(Ending {
                        start: places.start,
                        before: None,
                        cost,
                        wide: strip.width,
                        room,
                        lanes: strip.lanes,
                    });
                }
            }
            let done = (strip.blocks.iter()).all(|block| match block.tier {
                Tier::List => true,
                Tier::Grid24 { rows, .. } | Tier::Dense { rows, .. } => rows == 1,
            });
            // No wider strip costs less than its width.
            if done || best.as_ref().is_some_and(|best| strip.width > best.cost) {
                break;
            }
            room += step;
        }
        best
    }

    /// How far a block of squares is from a good shape, in px of width it is worth.
    fn shape(&self, tasks: usize, block: &Block) -> f64 {
        let (Tier::Grid24 { cols, rows, .. } | Tier::Dense { cols, rows, .. }) = block.tier else {
            return 0.0;
        };
        if tasks < 6 {
            return 0.0;
        }
        let ratio = (block.w / block.h / 1.3).ln();
        let empty = (cols * rows - tasks) as f64 / cols as f64;
        60.0 * ratio * ratio + 12.0 * empty
    }

    fn block(&self, g: usize, room: f64) -> Block {
        let spec = &self.topo.groups[g];
        let wires = if self.column {
            spec.arriving + spec.leaving
        } else {
            spec.arriving.max(spec.leaving)
        };
        block(spec, self.fills[g], room, wires, self.m, &self.s)
    }

    /// These groups as a strip of that room, top to bottom in the order that crosses fewest wires.
    fn stand(&self, groups: &[usize], places: Range<usize>, room: f64) -> Strip {
        let mut groups = groups.to_vec();
        if !self.column {
            groups.sort_by_key(|&g| self.order.down[g]);
        }
        let blocks: Vec<Block> = groups.iter().map(|&g| self.block(g, room)).collect();
        let heights: Vec<f64> = blocks.iter().map(|block| block.h).collect();
        // A column's wires all go down beside it.
        let passing = if self.column {
            0
        } else {
            self.order.passing(places.start, places.end)
        };
        let (tops, height) = stack(&heights, passing, &self.s);
        Strip {
            width: blocks.iter().map(|block| block.w).fold(0.0, f64::max),
            groups,
            blocks,
            tops,
            height,
            lanes: self.order.lanes(places.start, places.end),
        }
    }

    /// Places the strips and routes the wires. Or says how many lanes a gutter needs beyond the ones it
    /// was thought to, where that makes the graph too wide.
    fn place(&self, strips: &[Strip]) -> Result<GraphLayout, Short> {
        let (m, s) = (self.m, &self.s);
        let height = strips.iter().map(|strip| strip.height).fold(0.0, f64::max);
        // The bus down the middle runs straight where the strips' middles are level.
        let middle = |strip: &Strip| -> f64 {
            let n = strip.groups.len();
            let edge = |i: usize| strip.tops[i] + strip.blocks[i].h;
            if n.is_multiple_of(2) && n > 0 {
                (edge(n / 2 - 1) + strip.tops[n / 2]) / 2.0
            } else {
                strip.tops[n / 2] + strip.blocks[n / 2].h / 2.0
            }
        };
        let level = (strips.iter())
            .find(|strip| strip.height == height)
            .map_or(0.0, middle);

        // Wires may use the room below the groups, too: at most two rows each.
        let most = height + (2 * self.topo.edges.len() + 4) as f64 * s.pitch;
        let mut rows = Rows {
            count: (self.height.min(most) / s.pitch).floor() as usize + 1,
            top: MARGIN,
            pitch: s.pitch,
            clear: vec![],
        };
        // Each group's strip, block and top.
        let mut stands = vec![None; self.topo.groups.len()];
        for (i, strip) in strips.iter().enumerate() {
            let slack = ((height - strip.height) / s.pitch).floor();
            let down = ((level - middle(strip)) / s.pitch)
                .round()
                .clamp(0.0, slack)
                * s.pitch;
            let mut clear = vec![true; rows.count];
            for ((&g, &block), top) in strip.groups.iter().zip(&strip.blocks).zip(&strip.tops) {
                let top = MARGIN + top + down;
                for row in rows.within(top - s.clear + 0.5, top + block.h + s.clear - 0.5) {
                    clear[row] = false;
                }
                stands[g] = Some((i, block, top));
            }
            rows.clear.push(clear);
        }
        let stands: Option<Vec<(usize, Block, f64)>> = stands.into_iter().collect();
        let stands = stands.ok_or(Short::OfRows)?;

        // Where a group's left side is whole, and its right: the frame cuts the corner of each. In a
        // column the lower half of the left side is for the wires that leave.
        let port = |g: usize, arrives: bool| {
            let (strip, block, top) = stands[g];
            let spec = &self.topo.groups[g];
            let top = top + m.above(spec) + PORT_EDGE;
            let bottom = top + self.body(g, &block) - 2.0 * PORT_EDGE;
            let left = rows.within(top + m.corner_c, bottom);
            let half = (left.start + left.len() / 2)
                .min(left.end.saturating_sub(spec.leaving))
                .max(left.start + spec.arriving);
            let (side, rows) = match (arrives, self.column) {
                (true, true) => (Side::Left, left.start..half),
                (false, true) => (Side::Left, half..left.end),
                (true, false) => (Side::Left, left),
                (false, false) => (Side::Right, rows.within(top, bottom - m.corner_c)),
            };
            Port { strip, side, rows }
        };
        let wires: Vec<Wire> = (self.topo.edges.iter())
            .map(|&(src, dst, _)| Wire {
                from: port(src, false),
                to: port(dst, true),
            })
            .collect();
        let plan = wires::plan(&rows, &wires).ok_or(Short::OfRows)?;

        let taken = strips.iter().map(|strip| strip.width).sum::<f64>()
            + (plan.lanes.iter())
                .map(|&lanes| s.gutter(lanes))
                .sum::<f64>();
        if taken > self.width {
            if self.column {
                return Err(Short::OfLanes(plan.lanes.first().copied().unwrap_or(0)));
            }
            let short = (strips.windows(2).zip(plan.lanes.iter().skip(1)))
                .map(|(pair, &lanes)| lanes.saturating_sub(pair[0].lanes.1.max(pair[1].lanes.0)))
                .max();
            return Err(Short::OfLanes(short.unwrap_or(0)));
        }
        // Room left over spreads the strips, up to a point.
        let spread = if self.width.is_finite() {
            let inner = strips.len().saturating_sub(1).max(1) as f64;
            ((self.width - taken) / inner).min(6.0 * s.pitch).floor()
        } else {
            0.0
        };
        let mut lanes = Lanes {
            x: vec![],
            gutters: vec![],
        };
        let mut lefts = Vec::with_capacity(strips.len());
        let mut x = MARGIN;
        for (i, &n) in plan.lanes.iter().enumerate() {
            let spread = if i > 0 && i < strips.len() {
                spread
            } else {
                0.0
            };
            let first = lanes.x.len();
            let left = x + s.leave() + (spread / 2.0).floor();
            (lanes.x).extend((0..n).map(|lane| left + lane as f64 * s.pitch));
            lanes.gutters.push(first..lanes.x.len());
            x += s.gutter(n) + spread;
            if let Some(strip) = strips.get(i) {
                lefts.push(x);
                x += strip.width;
            }
        }
        let groups: Vec<GroupLayout> = (stands.iter().enumerate())
            .map(|(g, (strip, block, top))| self.group(g, block, lefts[*strip], *top))
            .collect();
        let ends: Vec<(f64, f64)> = (self.topo.edges.iter())
            .map(|&(src, dst, _)| {
                let right = if self.column { 0.0 } else { groups[src].w };
                (groups[src].x + right, groups[dst].x)
            })
            .collect();
        let routes = wires::route(&rows, &lanes, &wires, &plan, &ends);
        let lowest = (routes.iter().flatten()).map(|&(_, y)| y);
        let height = lowest.fold(MARGIN + height, f64::max) + MARGIN;
        let edges: Vec<RoutedEdge> = (self.topo.edges.iter().zip(routes))
            .map(|(&(src, dst, is_back_edge), points)| RoutedEdge {
                src,
                dst,
                is_back_edge,
                path_d: chamfered_svg_path(&points, s.chamfer),
                points,
            })
            .collect();
        Ok(GraphLayout {
            width: (x + MARGIN).ceil(),
            height: height.ceil(),
            chamfer: s.chamfer,
            tab_h: m.tab_h,
            label_h: m.label_h,
            corner_c: m.corner_c,
            edge_gap: m.edge_gap,
            cell_gap: m.cell_gap,
            min_target: m.min_target,
            list_pad_x: m.list_pad_x,
            groups,
            columns: self.topo.columns.clone(),
            edges,
            task_to_group: self.topo.task_to_group.clone(),
        })
    }

    /// How tall the frame's body of `g` is in `block`.
    fn body(&self, g: usize, block: &Block) -> f64 {
        block.h - self.m.above(&self.topo.groups[g]) - self.m.tab_h
    }

    /// Group `g` as `block`, its top left corner, title included, at `x`, `top`.
    fn group(&self, g: usize, block: &Block, x: f64, top: f64) -> GroupLayout {
        let (m, spec) = (self.m, &self.topo.groups[g]);
        let (y, h) = (top + m.above(spec), self.body(g, block));
        let (cw, ch) = block.tier.content(spec, m);
        // The frame hugs its squares, a little thicker where a title or wires made the group larger
        // than they are. Much larger, and there is black beside them instead.
        let hug = |size: f64, content: f64| {
            let spare = size - m.frame() - content;
            if spare <= 2.0 * m.frame_t && block.tier != Tier::List {
                let thick = m.frame_t + (spare / 2.0).floor();
                (thick, content + 2.0 * m.edge_gap)
            } else {
                (m.frame_t, size - 2.0 * m.frame_t)
            }
        };
        let ((left, iw), (upper, ih)) = (hug(block.w, cw), hug(h, ch));
        let titled = TITLE_X + spec.label_width + TITLE_END;
        let tab_x = (block.w * 0.64).max(if spec.label.is_some() { titled } else { 0.0 });
        GroupLayout {
            index: g,
            name: spec.name.clone(),
            label: spec.label.clone(),
            color: spec.color.clone(),
            tasks: spec.tasks.clone(),
            tier: block.tier,
            x,
            y,
            w: block.w,
            h,
            ix: x + left,
            iy: y + upper,
            iw,
            ih,
            tab_x: x + tab_x.ceil().min(block.w - m.tab_h - 4.0),
        }
    }
}

/// How much taller than what shows of the page the graph may be, least first: if its tasks can be
/// clicked one by one that way, a little scrolling is worth it. A phone scrolls anyway.
const TALLER: [f64; 4] = [1.0, 1.1, 1.2, 1.35];
const TALLER_ON_A_PHONE: f64 = 5.0;

/// The fewest tasks a group has to have for its squares to be too small to click one by one.
const FEWEST_DENSE: usize = 24;

/// All groups one under another, what is depended on first, their wires down the left: a phone's.
fn column(topo: &Topology, order: &Order, m: &Metrics, viewport: GraphViewport) -> GraphLayout {
    let places: Vec<usize> = order.layers.iter().flatten().copied().collect();
    let mut place = vec![0; places.len()];
    for (at, &g) in places.iter().enumerate() {
        place[g] = at;
    }
    // Wires side by side where the most go past, at the least.
    let past = |at: usize| {
        (topo.edges.iter())
            .filter(|&&(src, dst, _)| (place[src] < at) != (place[dst] < at))
            .count()
    };
    let least = (1..places.len()).map(past).max().unwrap_or(0);
    let size = |g: usize| topo.groups[g].tasks.len();
    let mut fit = Fit {
        topo,
        order,
        m,
        width: viewport.width - 2.0 * MARGIN,
        height: f64::INFINITY,
        s: Spacing::TIGHT,
        fills: vec![],
        extra: 0,
        mixed: true,
        column: true,
    };
    let click = m.min_target as usize;
    let most = viewport.height * TALLER_ON_A_PHONE;
    let mut lanes = least;
    loop {
        let room = fit.width - fit.s.gutter(lanes);
        let fills = |named: usize, cell: usize| -> Vec<Fill> {
            (0..topo.groups.len())
                .map(|g| {
                    let wide = topo.groups[g].names_width + 2.0 * m.list_pad_x + m.frame();
                    match size(g) {
                        n if n <= named && wide <= room => Fill::Names,
                        n if n >= FEWEST_DENSE => Fill::Squares(cell),
                        _ => Fill::Squares(click),
                    }
                })
                .collect()
        };
        // Names for the smaller groups and squares to click for the rest, as far as that is not too
        // long to scroll through.
        let ways = [12, 8, 5, 3, 0]
            .into_iter()
            .flat_map(|named| [click, 32, 28, 24, 20, 16, 14].map(|cell| (named, cell)));
        for (named, cell) in ways.chain([(0, 12), (0, 10), (0, 8)]) {
            fit.fills = fills(named, cell);
            if fit.stand(&places, 0..places.len(), room).height <= most {
                break;
            }
        }
        let strip = fit.stand(&places, 0..places.len(), room);
        match fit.place(&[strip]) {
            Ok(layout) => return layout,
            Err(Short::OfLanes(needed)) if needed > lanes => lanes = needed,
            Err(_) => break,
        }
    }
    // Too narrow for its wires and any group beside them.
    fit.width = f64::INFINITY;
    let strip = fit.stand(&places, 0..places.len(), viewport.width);
    fit.place(&[strip]).unwrap_or_default()
}

/// Compute the deterministic run graph layout for (pipeline, viewport).
pub fn layout_graph(pipeline: &Pipeline, viewport: GraphViewport) -> GraphLayout {
    let m = Metrics::for_viewport(viewport);
    let topo = build_topology(pipeline, m.longest_label);
    if topo.groups.is_empty() {
        return GraphLayout::default();
    }
    let order = Order::new(&topo);
    if viewport.narrow() {
        return column(&topo, &order, &m, viewport);
    }
    let size = |g: usize| topo.groups[g].tasks.len();
    let click = m.min_target as usize;
    let (width, height) = (viewport.width, viewport.height);
    // The sizes groups come in, largest first. Groups the same size show the same.
    let sizes: BTreeSet<usize> = (0..topo.groups.len()).map(size).collect();
    let sizes: Vec<usize> = sizes.into_iter().rev().collect();
    // Groups up to `named` tasks show names, ones from `small` tasks squares of `cell`, the rest
    // squares to click.
    let fills = |named: usize, small: usize, cell: usize| -> Vec<Fill> {
        (0..topo.groups.len())
            .map(|g| match size(g) {
                n if n <= named => Fill::Names,
                n if n >= small => Fill::Squares(cell),
                _ => Fill::Squares(click),
            })
            .collect()
    };
    let fit = |fills: Vec<Fill>, s: Spacing, mixed: bool, width: f64, height: f64| Fit {
        topo: &topo,
        order: &order,
        m: &m,
        width: width - 2.0 * MARGIN,
        height: height - 2.0 * MARGIN,
        s,
        fills,
        extra: 0,
        mixed,
        column: false,
    };
    let room = |fit: &Fit| !fit.hopeless() && fit.strips(0.0).is_some();
    // The best looking strips that fit, with as much more room for lanes as the wires need.
    let settle = |mut fit: Fit, looks: &[f64]| -> Option<GraphLayout> {
        if !room(&fit) {
            return None;
        }
        let mut tried: Vec<Vec<Strip>> = vec![];
        for &looks in looks {
            fit.extra = 0;
            while let Some(strips) = fit.strips(looks)
                && !tried.contains(&strips)
            {
                match fit.place(&strips) {
                    Ok(layout) => return Some(layout),
                    Err(Short::OfLanes(short)) if short > fit.extra => fit.extra = short,
                    Err(_) => {}
                }
                tried.push(strips);
            }
        }
        None
    };

    // Every task its own click target, the smaller groups' by name.
    for taller in TALLER {
        // If all that takes the least room does not fit, nothing does.
        let least = fills(0, usize::MAX, click);
        if !room(&fit(least, Spacing::TIGHT, true, width, height * taller)) {
            continue;
        }
        for looks in [&[4.0, 2.0, 1.0][..], &[0.5, 0.25, 0.0]] {
            for &named in sizes.iter().chain([&0]) {
                for mixed in [false, true] {
                    for s in Spacing::ALL {
                        let all = fills(named, usize::MAX, click);
                        let fit = fit(all, s, mixed, width, height * taller);
                        if let Some(layout) = settle(fit, looks) {
                            return layout;
                        }
                    }
                }
            }
        }
    }

    // Too many: the largest groups in smaller squares, as few of them and as large as they can be.
    let any = [4.0, 2.0, 1.0, 0.5, 0.25, 0.0];
    for least in [12, 8, 2] {
        for &small in sizes.iter().filter(|&&n| n >= FEWEST_DENSE) {
            let fewest = fills(0, small, least);
            if !room(&fit(fewest, Spacing::TIGHT, true, width, height)) {
                continue;
            }
            for &named in sizes.iter().filter(|&&n| n < small).chain([&0]) {
                for mixed in [false, true] {
                    let with = |cell: usize| {
                        let all = fills(named, small, cell);
                        fit(all, Spacing::TIGHT, mixed, width, height)
                    };
                    let fits = |cell: usize| room(&with(cell));
                    if !fits(least) {
                        continue;
                    }
                    let (mut cell, mut over) = (least, click);
                    while over - cell > 1 {
                        let half = (cell + over) / 2;
                        if fits(half) {
                            cell = half;
                        } else {
                            over = half;
                        }
                    }
                    for cell in (least..=cell).rev() {
                        if let Some(layout) = settle(with(cell), &any) {
                            return layout;
                        }
                    }
                }
            }
        }
    }

    // More than fits however small: as tall as it has to be, then as wide.
    let all = || fills(0, FEWEST_DENSE, 10);
    for taller in [2.0, 4.0, 8.0, 16.0, 32.0, 64.0] {
        let fit = fit(all(), Spacing::TIGHT, true, width, height * taller);
        if let Some(layout) = settle(fit, &any) {
            return layout;
        }
    }
    let mut free = fit(all(), Spacing::TIGHT, true, f64::INFINITY, f64::INFINITY);
    // Each group on a strip of its own is a way, if nothing else is.
    let tallest = (0..topo.groups.len()).map(|g| free.block(g, width).h);
    let around = 4.0 * free.s.clear + (topo.edges.len() + 1) as f64 * free.s.pitch;
    free.height = tallest.fold(height, f64::max) + around;
    let strips = free.strips(0.0).unwrap_or_default();
    // With two rows to spare for every wire, there always is a way for each.
    free.height = f64::INFINITY;
    free.place(&strips).unwrap_or_default()
}

/// Compute the active task indices and active group edges for a hovered task index:
/// all upstream dependencies, all downstream dependents, and the task itself.
pub fn hover_subgraph(
    pipeline: &Pipeline,
    task_to_group: &[usize],
    hovered: usize,
) -> (BTreeSet<usize>, BTreeSet<(usize, usize)>) {
    let n = pipeline.tasks.len();
    let mut name_to_idx: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, t) in pipeline.tasks.iter().enumerate() {
        name_to_idx.insert(t.name.as_str(), i);
    }

    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut rev_deps: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, t) in pipeline.tasks.iter().enumerate() {
        for dep in &t.needs {
            if let Some(&di) = name_to_idx.get(dep.as_str()) {
                deps[i].push(di);
                rev_deps[di].push(i);
            }
        }
    }

    let mut active_tasks: BTreeSet<usize> = BTreeSet::new();
    if hovered >= n {
        return (active_tasks, BTreeSet::new());
    }
    active_tasks.insert(hovered);

    let mut q = VecDeque::from([hovered]);
    while let Some(u) = q.pop_front() {
        for &p in &deps[u] {
            if active_tasks.insert(p) {
                q.push_back(p);
            }
        }
    }

    let mut q = VecDeque::from([hovered]);
    while let Some(u) = q.pop_front() {
        for &c in &rev_deps[u] {
            if active_tasks.insert(c) {
                q.push_back(c);
            }
        }
    }

    let mut active_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for &v in &active_tasks {
        for &u in &deps[v] {
            if active_tasks.contains(&u) {
                let gu = task_to_group[u];
                let gv = task_to_group[v];
                if gu != gv {
                    active_edges.insert((gu, gv));
                }
            }
        }
    }

    (active_tasks, active_edges)
}

fn state_class(tr: Option<&TaskRun>) -> &'static str {
    match tr.map(|t| t.state) {
        Some(TaskState::Pass) => "pass",
        Some(TaskState::Fail) => "fail",
        Some(TaskState::Running) => "running",
        Some(TaskState::Pending) | None => "pending",
        Some(TaskState::Skipped) if tr.is_some_and(|t| t.started.is_some()) => "cancelled",
        Some(TaskState::Skipped) => "skipped",
    }
}

fn xml_escape(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    xml_escape(&mut out, s);
    out
}

type Points = Vec<(f64, f64)>;

fn path(points: &[(f64, f64)]) -> String {
    let mut d = String::new();
    for (i, (x, y)) in points.iter().enumerate() {
        let _ = write!(d, "{}{x:.1},{y:.1}", if i == 0 { "M " } else { " L " });
    }
    d
}

/// A group's frame, clockwise from its top left corner: that corner and the bottom right one cut at 45
/// degrees, a tab raised at the top right and one dropped at the bottom left, so it reads as a part of a
/// machine and not as a folder.
fn frame(g: &GroupLayout, corner: f64, tab_h: f64) -> Points {
    let (left, top, right, bottom) = (g.x, g.y, g.x + g.w, g.y + g.h);
    let tab = right - g.tab_x;
    vec![
        (left, top + corner),
        (left + corner, top),
        (g.tab_x, top),
        (g.tab_x + tab_h, top - tab_h),
        (right, top - tab_h),
        (right, bottom - corner),
        (right - corner, bottom),
        (left + tab, bottom),
        (left + tab - tab_h, bottom + tab_h),
        (left, bottom + tab_h),
    ]
}

/// The outline around a group's title. It goes on from the frame's left side, over the text, and comes
/// down to the corner of the raised tab, so the two read as one shape.
fn outline(g: &GroupLayout, layout: &GraphLayout) -> Points {
    let top = g.y - layout.label_h;
    let tab_top = g.y - layout.tab_h;
    let cut = 7.0;
    // Half a pixel in, so a line a pixel wide fills one row of them rather than half of two. Its
    // corners too, so that a slope runs through the middle of its pixels, as bright as the rest.
    let (left, top, tab_top) = (g.x + 0.5, top + 0.5, tab_top + 0.5);
    let corner = g.tab_x + layout.tab_h + 0.5;
    vec![
        (left, g.y + layout.corner_c),
        (left, top + cut),
        (left + cut, top),
        (corner - (tab_top - top), top),
        (corner, tab_top),
    ]
}

/// Render the laid-out graph to a self-contained SVG string.
pub fn render_graph_svg(
    layout: &GraphLayout,
    pipeline: &Pipeline,
    run: &Run,
    hovered_task: Option<usize>,
) -> String {
    if layout.groups.is_empty() {
        return String::new();
    }
    let runs: HashMap<&str, &TaskRun> = (run.tasks.iter())
        .map(|task| (task.name.as_str(), task))
        .collect();
    let hover = hovered_task.map(|h| hover_subgraph(pipeline, &layout.task_to_group, h));
    let mut svg = String::with_capacity(8192);
    let _ = write!(
        svg,
        r#"<svg class="run-graph-svg{}" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.0} {h:.0}" xmlns="http://www.w3.org/2000/svg" role="group" aria-label="Task dependency graph">"#,
        if hover.is_some() { " has-hover" } else { "" },
        w = layout.width,
        h = layout.height,
    );

    let active = |edge: &RoutedEdge| {
        (hover.as_ref()).is_some_and(|(_, edges)| edges.contains(&(edge.src, edge.dst)))
    };
    // Wires a hovered task has something to do with go over the others where they cross.
    for edge in layout.edges.iter().filter(|edge| !active(edge)) {
        draw_edge(&mut svg, edge, if hover.is_some() { " dim" } else { "" });
    }
    for edge in layout.edges.iter().filter(|edge| active(edge)) {
        draw_edge(&mut svg, edge, " active");
    }

    let look = |ti: usize| {
        let task = &pipeline.tasks[ti];
        let run = runs.get(task.name.as_str()).copied();
        Look {
            name: &task.name,
            run,
            state: state_class(run),
            hover: match &hover {
                Some(_) if hovered_task == Some(ti) => " hovered",
                Some((active, _)) if !active.contains(&ti) => " dim",
                _ => "",
            },
        }
    };
    for g in &layout.groups {
        draw_group(&mut svg, g, layout, &look);
    }
    svg.push_str("</svg>");
    svg
}

/// A task as the graph draws it.
struct Look<'a> {
    name: &'a str,
    run: Option<&'a TaskRun>,
    state: &'static str,
    /// The class it has while a task is hovered.
    hover: &'static str,
}

fn draw_edge(svg: &mut String, edge: &RoutedEdge, look: &str) {
    let (Some(first), Some(last)) = (edge.points.first(), edge.points.last()) else {
        return;
    };
    let back = if edge.is_back_edge { " back-edge" } else { "" };
    // The arrow covers the wire's end, whose square end would blunt its tip.
    let mut wire = edge.path_d.clone();
    if let Some(end) = wire.rfind(" L ") {
        wire.truncate(end);
        let _ = write!(wire, " L {:.1},{:.1}", last.0 - ARROW / 2.0, last.1);
    }
    let _ = write!(
        svg,
        r#"<g class="pcb-edge{back}{look}" data-src="{}" data-dst="{}"><path class="pcb-wire" d="{wire}"/><circle class="pcb-pin" cx="{:.1}" cy="{:.1}" r="2.6"/><path class="pcb-arrow" d="{} Z"/></g>"#,
        edge.src,
        edge.dst,
        first.0,
        first.1,
        path(&[
            *last,
            (last.0 - ARROW, last.1 - 3.5),
            (last.0 - ARROW, last.1 + 3.5)
        ]),
    );
}

/// A group: its frame and title, one thing to click that lists its tasks, and the tasks in it. Those
/// too small to click are part of that one thing, all of it lighting up and answering as one.
fn draw_group<'a>(
    svg: &mut String,
    g: &GroupLayout,
    layout: &GraphLayout,
    look: &impl Fn(usize) -> Look<'a>,
) {
    let dense = matches!(g.tier, Tier::Dense { .. });
    let color = g.color.as_deref().unwrap_or("var(--muted)");
    let _ = write!(svg, r#"<g class="graph-group" style="--fill:{color}">"#);
    let tasks = match g.tasks.len() {
        1 => "1 task".to_string(),
        n => format!("{n} tasks"),
    };
    let says = match &g.name {
        Some(name) => format!("{}, {tasks}", escaped(name)),
        None => tasks,
    };
    // The frame of a task that stands alone has nothing to list.
    if g.name.is_some() || g.tasks.len() > 1 {
        let _ = write!(
            svg,
            r#"<g class="group-bar{}" data-group="{}" role="button" tabindex="0" aria-label="{says}"><title>{says}</title>"#,
            if dense { " dense" } else { "" },
            g.index
        );
    } else {
        svg.push_str("<g>");
    }

    let frame = frame(g, layout.corner_c, layout.tab_h);
    let hole = [
        (g.ix, g.iy),
        (g.ix, g.iy + g.ih),
        (g.ix + g.iw, g.iy + g.ih),
        (g.ix + g.iw, g.iy),
    ];
    let outline = g.label.as_ref().map(|_| outline(g, layout));
    if let Some(outline) = &outline {
        let _ = write!(
            svg,
            r#"<path class="group-label-frame" d="{}"/>"#,
            path(outline)
        );
    }
    let _ = write!(
        svg,
        r#"<path class="group-frame" fill-rule="evenodd" d="{} Z {} Z"/>"#,
        path(&frame),
        path(&hole)
    );
    if dense {
        draw_squares(svg, g, layout, look);
        // Over all of it, title included: transparent until it is hovered or pressed.
        let mut whole = outline.unwrap_or_default();
        whole.extend(frame.iter().skip(if g.label.is_some() { 4 } else { 0 }));
        let _ = write!(svg, r#"<path class="dense-hit" d="{} Z"/>"#, path(&whole));
    }
    if let Some(label) = &g.label {
        let _ = write!(
            svg,
            r#"<text class="group-label" x="{:.1}" y="{:.1}">{}</text>"#,
            g.x + TITLE_X,
            g.y - layout.label_h + TITLE_BASELINE,
            escaped(label)
        );
    }
    svg.push_str("</g>");
    match g.tier {
        Tier::List => draw_names(svg, g, layout, look),
        Tier::Grid24 { .. } => draw_squares(svg, g, layout, look),
        Tier::Dense { .. } => {}
    }
    svg.push_str("</g>");
}

/// From the top of a title's outline to its text's baseline: as much room over its tallest letters as
/// under its descenders.
const TITLE_BASELINE: f64 = 17.5;

fn draw_names<'a>(
    svg: &mut String,
    g: &GroupLayout,
    layout: &GraphLayout,
    look: &impl Fn(usize) -> Look<'a>,
) {
    let row = layout.min_target;
    let used = g.tasks.len() as f64 * row;
    let top = g.iy + ((g.ih - used) / 2.0).floor();
    for (i, &ti) in g.tasks.iter().enumerate() {
        let task = look(ti);
        let y = top + i as f64 * row;
        let (state, hover) = (task.state, task.hover);
        let close = match task.run {
            Some(run) => {
                let _ = write!(
                    svg,
                    r#"<a class="task-row {state}{hover}" href="/task/{}" data-task-idx="{ti}">"#,
                    run.id
                );
                "</a>"
            }
            None => {
                let _ = write!(
                    svg,
                    r#"<g class="task-row {state}{hover}" data-task-idx="{ti}">"#
                );
                "</g>"
            }
        };
        let _ = write!(
            svg,
            r#"<rect class="task-row-hit" x="{:.1}" y="{y:.1}" width="{:.1}" height="{row:.1}"/><text class="task-name {state}" x="{:.1}" y="{:.1}">{}</text>{close}"#,
            g.ix + layout.edge_gap,
            g.iw - 2.0 * layout.edge_gap,
            g.ix + layout.edge_gap + layout.list_pad_x,
            // Halfway down the row, by its capitals.
            y + row / 2.0 + TASK_NAME_PX * 0.36,
            escaped(task.name)
        );
    }
}

fn draw_squares<'a>(
    svg: &mut String,
    g: &GroupLayout,
    layout: &GraphLayout,
    look: &impl Fn(usize) -> Look<'a>,
) {
    let (cols, rows, cell, click) = match g.tier {
        Tier::Grid24 { cols, rows, cell } => (cols.max(1), rows, cell as f64, true),
        Tier::Dense { cols, rows, cell } => (cols.max(1), rows, cell as f64, false),
        Tier::List => return,
    };
    let gap = if click { layout.cell_gap } else { 0.0 };
    let step = cell + gap;
    // Hugged by the frame, or in the middle of what is left (see Fit::group).
    let start = |from: f64, room: f64, n: usize| {
        let spare = room - 2.0 * layout.edge_gap - (n as f64 * step - gap);
        from + layout.edge_gap + (spare / 2.0).floor().max(0.0)
    };
    let (left, top) = (start(g.ix, g.iw, cols), start(g.iy, g.ih, rows));
    for (k, &ti) in g.tasks.iter().enumerate() {
        let task = look(ti);
        let (x, y) = (
            left + (k % cols) as f64 * step,
            top + (k / cols) as f64 * step,
        );
        let (state, hover) = (task.state, task.hover);
        if !click {
            let _ = write!(
                svg,
                r#"<rect class="task-dense {state}{hover}" x="{x:.1}" y="{y:.1}" width="{cell:.1}" height="{cell:.1}"/>"#
            );
            continue;
        }
        let name = escaped(task.name);
        if let Some(run) = task.run {
            let _ = write!(
                svg,
                r#"<a class="task-cell-link" href="/task/{}" data-task-idx="{ti}" aria-label="{name}">"#,
                run.id
            );
        }
        // What takes the pointer reaches half the gap past each side, so it lands on a task between
        // two as well.
        let _ = write!(
            svg,
            r#"<rect class="task-cell {state}{hover}" x="{x:.1}" y="{y:.1}" width="{cell:.1}" height="{cell:.1}" data-task-idx="{ti}"/><rect class="task-cell-hit" x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}"><title>{name}</title></rect>"#,
            x - gap / 2.0,
            y - gap / 2.0,
            step,
            step
        );
        if task.run.is_some() {
            svg.push_str("</a>");
        }
    }
}

#[cfg(test)]
#[path = "../test/graph.rs"]
mod tests;
