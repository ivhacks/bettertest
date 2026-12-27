// Deterministic 4-phase run graph layout & PCB bus SVG renderer.
//
// Phase 1 (Topology): pipedef only, completely independent of canvas (W, H).
//   - Canonical group order from pipedef declaration order (ungrouped tasks are 1-task groups).
//   - Cycle-safe longest-path column layering (back-edges ignored for layering, rendered as return wires).
//   - Vertical ordering within each column via declaration order + 2 deterministic barycenter passes.
// Phase 2 & 3 (Coordinated 3-tier crossover):
//   - Start optimistic with every group in Tier 1 (full-name vertical list, no blocks, no ellipsis).
//   - Downgrade largest overflowing Tier 1 -> Tier 2 (>=24px / >=44px square grid, any aspect ratio).
//   - Downgrade largest overflowing Tier 2 -> Tier 3 (<24px / <44px dense gapless grid, single group click target).
// Phase 4 (PCB Bus Routing):
//   - Strict horizontal (0 deg) and vertical (90 deg) segments only.
//   - Uniform 45 deg chamfer of identical length on every 90 deg turn.
//   - Dedicated side-by-side bus tracks in column gutters and horizontal corridors (zero overlapping wires).

use bettertest_shared::{Pipeline, Run, TaskRun, TaskState};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write;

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
}

/// The three density tiers for a task group block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Tier 1 (preferred): horizontal status-colored task names stacked vertically, no blocks, no ellipsis.
    List,
    /// Tier 2 (fallback 1): individually clickable square cells (>=24px desktop, >=44px touch) with 2px gaps.
    Grid24 {
        cols: usize,
        rows: usize,
        cell: usize,
    },
    /// Tier 3 (fallback 2): dense gapless cells (<24px desktop, <44px touch), 2px outer edge gap only,
    /// entire group is one click target.
    Dense {
        cols: usize,
        rows: usize,
        cell: usize,
    },
}

/// Layout metrics that scale cleanly between desktop (24px target) and phone/touch (44px target).
#[derive(Clone, Copy, Debug)]
struct Metrics {
    min_target: f64,
    frame_t: f64,
    tab_h: f64,
    corner_c: f64,
    edge_gap: f64,
    cell_gap: f64,
    chamfer: f64,
    bus_pitch: f64,
    row_gap: f64,
    pad_x: f64,
    pad_y: f64,
    list_pad_x: f64,
    list_pad_y: f64,
}

impl Metrics {
    fn for_viewport(vp: GraphViewport) -> Self {
        if vp.touch {
            Self {
                min_target: 44.0,
                frame_t: 8.0,
                tab_h: 6.0,
                corner_c: 8.0,
                edge_gap: 2.0,
                cell_gap: 2.0,
                chamfer: 6.0,
                bus_pitch: 10.0,
                row_gap: 16.0,
                pad_x: 10.0,
                pad_y: 12.0,
                list_pad_x: 10.0,
                list_pad_y: 4.0,
            }
        } else {
            Self {
                min_target: 24.0,
                frame_t: 10.0,
                tab_h: 8.0,
                corner_c: 11.0,
                edge_gap: 2.0,
                cell_gap: 2.0,
                chamfer: 8.0,
                bus_pitch: 12.0,
                row_gap: 22.0,
                pad_x: 16.0,
                pad_y: 16.0,
                list_pad_x: 10.0,
                list_pad_y: 4.0,
            }
        }
    }

    fn frame_overhead_w(&self) -> f64 {
        2.0 * (self.frame_t + self.edge_gap)
    }

    fn frame_overhead_h(&self) -> f64 {
        2.0 * (self.frame_t + self.edge_gap + self.tab_h)
    }
}

/// One group block in the laid-out graph.
#[derive(Clone, Debug)]
pub struct GroupLayout {
    /// Canonical index in pipedef declaration order.
    pub index: usize,
    /// Group name (None for a standalone ungrouped task).
    pub name: Option<String>,
    /// Safe hex color string (None falls back to var(--muted)).
    pub color: Option<String>,
    /// Indices into Pipeline::tasks, in declaration order.
    pub tasks: Vec<usize>,
    /// Topological column index (0-based, left to right).
    pub col: usize,
    /// Chosen density tier.
    pub tier: Tier,
    /// Outer frame top-left X.
    pub x: f64,
    /// Outer frame body top Y (top-right tab extends up to y - tab_h).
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
}

impl GroupLayout {
    pub fn right_x(&self) -> f64 {
        self.x + self.w
    }
    pub fn center_y(&self) -> f64 {
        self.y + self.h * 0.5
    }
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
#[derive(Clone, Debug)]
pub struct GraphLayout {
    pub width: f64,
    pub height: f64,
    #[cfg_attr(not(test), allow(dead_code))]
    pub chamfer: f64,
    pub tab_h: f64,
    pub corner_c: f64,
    pub edge_gap: f64,
    pub cell_gap: f64,
    pub min_target: f64,
    pub list_pad_x: f64,
    pub list_pad_y: f64,
    pub groups: Vec<GroupLayout>,
    /// Group indices per column, ordered top-to-bottom.
    #[cfg_attr(not(test), allow(dead_code))]
    pub columns: Vec<Vec<usize>>,
    pub edges: Vec<RoutedEdge>,
    /// Task index -> group index.
    pub task_to_group: Vec<usize>,
}

/// Phase 1 output: pure topology derived solely from the pipedef.
#[derive(Clone, Debug)]
struct Topology {
    groups: Vec<GroupSpec>,
    edges: Vec<(usize, usize, bool)>, // (src, dst, is_back_edge)
    columns: Vec<Vec<usize>>,         // col -> ordered group indices
    col_of: Vec<usize>,               // group -> col
    task_to_group: Vec<usize>,
}

#[derive(Clone, Debug)]
struct GroupSpec {
    name: Option<String>,
    color: Option<String>,
    tasks: Vec<usize>,
    max_name_width: f64,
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

/// Phase 1: Build canonical group list, cycle-safe longest-path columns, and barycenter-ordered rows.
/// Depends ONLY on pipeline (never on viewport W x H).
fn build_topology(pipeline: &Pipeline) -> Topology {
    let mut groups: Vec<GroupSpec> = Vec::new();
    let mut group_by_name: BTreeMap<&str, usize> = BTreeMap::new();
    let mut task_to_group = vec![0usize; pipeline.tasks.len()];
    let mut name_to_task: BTreeMap<&str, usize> = BTreeMap::new();

    for (i, task) in pipeline.tasks.iter().enumerate() {
        name_to_task.insert(task.name.as_str(), i);
        let name_len = name_width(&task.name);
        match task.group.as_deref() {
            Some(gname) => {
                if let Some(&gi) = group_by_name.get(gname) {
                    groups[gi].tasks.push(i);
                    groups[gi].max_name_width = groups[gi].max_name_width.max(name_len);
                    task_to_group[i] = gi;
                } else {
                    let gi = groups.len();
                    group_by_name.insert(gname, gi);
                    let color = pipeline
                        .groups
                        .get(gname)
                        .and_then(|c| safe_hex(c))
                        .map(str::to_string);
                    groups.push(GroupSpec {
                        name: Some(gname.to_string()),
                        color,
                        tasks: vec![i],
                        max_name_width: name_len,
                    });
                    task_to_group[i] = gi;
                }
            }
            None => {
                let gi = groups.len();
                groups.push(GroupSpec {
                    name: None,
                    color: None,
                    tasks: vec![i],
                    max_name_width: name_len,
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

    let edges: Vec<(usize, usize, bool)> = raw_edges
        .into_iter()
        .map(|(u, v)| (u, v, back_edges.contains(&(u, v))))
        .collect();

    Topology {
        groups,
        edges,
        columns,
        col_of,
        task_to_group,
    }
}

/// Width of a task name in the UI font: Archivo, weight 700, 80% stretch, 12px.
/// Advances measured from the embedded font, in px, so a Tier 1 frame hugs the bold name.
fn name_width(name: &str) -> f64 {
    name.chars().map(glyph_width).sum()
}

fn glyph_width(c: char) -> f64 {
    match c {
        'i' | 'j' | 'l' => 2.78,
        'I' => 3.16,
        '.' | ',' | ':' | ';' | '\'' => 3.04,
        ' ' => 1.97,
        'f' => 3.41,
        't' => 3.48,
        'r' => 3.79,
        '-' => 3.41,
        '_' => 5.12,
        'm' => 8.92,
        'w' => 8.09,
        'M' => 9.11,
        'W' => 9.80,
        'A'..='Z' => 7.20,
        '0'..='9' => 5.95,
        'a'..='z' => 5.85,
        _ => 6.50,
    }
}

/// Inner content (width, height) for a group in a given tier.
fn tier_content_size(spec: &GroupSpec, tier: Tier, m: &Metrics) -> (f64, f64) {
    let n = spec.tasks.len().max(1);
    match tier {
        Tier::List => {
            let w = (spec.max_name_width + 2.0 * m.list_pad_x + 2.0).max(60.0);
            let h = n as f64 * m.min_target + 2.0 * m.list_pad_y;
            (w, h)
        }
        Tier::Grid24 { cols, rows, cell } => {
            let c = cell as f64;
            let w = cols as f64 * c + (cols.saturating_sub(1)) as f64 * m.cell_gap;
            let h = rows as f64 * c + (rows.saturating_sub(1)) as f64 * m.cell_gap;
            (w, h)
        }
        Tier::Dense { cols, rows, cell } => {
            let c = cell as f64;
            let min_inner = (m.min_target - m.frame_overhead_w()).max(4.0);
            let w = (cols as f64 * c).max(min_inner);
            let h = (rows as f64 * c).max(min_inner);
            (w, h)
        }
    }
}

/// Choose the best (cols, rows) for Tier 2 (square cells of size min_target with cell_gap)
/// given an available inner slot (avail_w, avail_h). No wider-than-tall constraint.
fn solve_tier2(n: usize, avail_w: f64, avail_h: f64, m: &Metrics) -> Tier {
    let cell = m.min_target.round() as usize;
    let c = cell as f64;
    let g = m.cell_gap;
    let max_cols = ((avail_w + g) / (c + g)).floor().max(1.0) as usize;
    let max_rows = ((avail_h + g) / (c + g)).floor().max(1.0) as usize;

    let mut best_fit: Option<(f64, usize, usize)> = None;
    let target_aspect = (avail_w / avail_h.max(1.0)).clamp(0.25, 4.0);

    for cols in 1..=n.min(max_cols) {
        let rows = n.div_ceil(cols);
        if rows <= max_rows {
            let aspect = cols as f64 / rows as f64;
            let aspect_err = (aspect / target_aspect).ln().abs();
            let waste = (cols * rows - n) as f64 / n as f64;
            let score = aspect_err + 0.35 * waste;
            if best_fit.is_none_or(|(bs, _, _)| score < bs) {
                best_fit = Some((score, cols, rows));
            }
        }
    }

    if let Some((_, cols, rows)) = best_fit {
        return Tier::Grid24 { cols, rows, cell };
    }

    let cols = max_cols.min(n).max(1);
    let rows = n.div_ceil(cols);
    Tier::Grid24 { cols, rows, cell }
}

/// Choose the largest integer cell size < min_target (down to 2px) for Tier 3 (gapless grid)
/// that fits (avail_w, avail_h). No wider-than-tall constraint.
fn solve_tier3(n: usize, avail_w: f64, avail_h: f64, m: &Metrics) -> Tier {
    let max_cell = (m.min_target.round() as usize).saturating_sub(1).max(2);
    let target_aspect = (avail_w / avail_h.max(1.0)).clamp(0.25, 4.0);

    for cell in (2..=max_cell).rev() {
        let c = cell as f64;
        let max_cols = (avail_w / c).floor().max(1.0) as usize;
        let max_rows = (avail_h / c).floor().max(1.0) as usize;
        if max_cols.saturating_mul(max_rows) < n {
            continue;
        }
        let min_cols = n.div_ceil(max_rows).max(1);
        let mut best: Option<(f64, usize, usize)> = None;
        for cols in min_cols..=max_cols.min(n) {
            let rows = n.div_ceil(cols);
            if rows <= max_rows {
                let aspect = cols as f64 / rows as f64;
                let aspect_err = (aspect / target_aspect).ln().abs();
                let waste = (cols * rows - n) as f64 / n as f64;
                let score = aspect_err + 0.25 * waste;
                if best.is_none_or(|(bs, _, _)| score < bs) {
                    best = Some((score, cols, rows));
                }
            }
        }
        if let Some((_, cols, rows)) = best {
            return Tier::Dense { cols, rows, cell };
        }
    }

    let cols = (avail_w / 2.0).floor().max(1.0) as usize;
    let cols = cols.min(n).max(1);
    let rows = n.div_ceil(cols);
    Tier::Dense {
        cols,
        rows,
        cell: 2,
    }
}

/// Compute the deterministic 4-phase run graph layout for (pipeline, viewport).
pub fn layout_graph(pipeline: &Pipeline, viewport: GraphViewport) -> GraphLayout {
    let m = Metrics::for_viewport(viewport);
    let topo = build_topology(pipeline);
    let num_groups = topo.groups.len();
    let num_cols = topo.columns.len();

    if num_groups == 0 || num_cols == 0 {
        return GraphLayout {
            width: 0.0,
            height: 0.0,
            chamfer: m.chamfer,
            tab_h: m.tab_h,
            corner_c: m.corner_c,
            edge_gap: m.edge_gap,
            cell_gap: m.cell_gap,
            min_target: m.min_target,
            list_pad_x: m.list_pad_x,
            list_pad_y: m.list_pad_y,
            groups: Vec::new(),
            columns: Vec::new(),
            edges: Vec::new(),
            task_to_group: Vec::new(),
        };
    }

    // Pre-calculate exact vertical track counts per gutter and corridor lane counts from topology.
    let mut gutter_tracks = vec![0usize; num_cols.saturating_sub(1)];
    let mut left_margin_tracks = 0usize;
    let mut right_margin_tracks = 0usize;
    let mut long_or_back_count = 0usize;

    for &(src, dst, is_back) in &topo.edges {
        let cs = topo.col_of[src];
        let cd = topo.col_of[dst];
        if !is_back && cd == cs + 1 {
            gutter_tracks[cs] += 1;
        } else {
            long_or_back_count += 1;
            if cs < gutter_tracks.len() {
                gutter_tracks[cs] += 1;
            } else {
                right_margin_tracks += 1;
            }
            if cd > 0 {
                gutter_tracks[cd - 1] += 1;
            } else {
                left_margin_tracks += 1;
            }
        }
    }

    let gutter_w: Vec<f64> = gutter_tracks
        .iter()
        .map(|&t| {
            let needed = 2.0 * (m.chamfer + 10.0) + (t.saturating_sub(1) as f64) * m.bus_pitch;
            needed.max(if viewport.touch { 34.0 } else { 52.0 })
        })
        .collect();
    let total_gutters_w: f64 = gutter_w.iter().sum();

    let left_corridor_w = if left_margin_tracks > 0 {
        2.0 * (m.chamfer + 8.0) + (left_margin_tracks.saturating_sub(1) as f64) * m.bus_pitch
    } else {
        0.0
    };
    let right_corridor_w = if right_margin_tracks > 0 {
        2.0 * (m.chamfer + 8.0) + (right_margin_tracks.saturating_sub(1) as f64) * m.bus_pitch
    } else {
        0.0
    };

    let top_lanes_est = long_or_back_count.div_ceil(2);
    let bot_lanes_est = long_or_back_count / 2;
    let top_corridor_h = if top_lanes_est > 0 {
        m.chamfer + 12.0 + top_lanes_est as f64 * m.bus_pitch
    } else {
        0.0
    };
    let bot_corridor_h = if bot_lanes_est > 0 {
        m.chamfer + 12.0 + bot_lanes_est as f64 * m.bus_pitch
    } else {
        0.0
    };

    // Phase 2 & 3: Optimistic Tier 1 start, coordinated largest-first downgrade loop.
    let mut tiers = vec![Tier::List; num_groups];

    let measure = |tiers: &[Tier]| -> (Vec<f64>, Vec<f64>, Vec<f64>, Vec<f64>, f64, f64) {
        let mut gw = vec![0.0; num_groups];
        let mut gh = vec![0.0; num_groups];
        for g in 0..num_groups {
            let (cw, ch) = tier_content_size(&topo.groups[g], tiers[g], &m);
            gw[g] = cw + m.frame_overhead_w();
            gh[g] = ch + m.frame_overhead_h();
        }
        let mut col_w = vec![0.0f64; num_cols];
        let mut col_h = vec![0.0f64; num_cols];
        for (c, col) in topo.columns.iter().enumerate() {
            for &g in col {
                col_w[c] = col_w[c].max(gw[g]);
                col_h[c] += gh[g];
            }
            if col.len() > 1 {
                col_h[c] += (col.len() - 1) as f64 * m.row_gap;
            }
        }
        let total_w = 2.0 * m.pad_x
            + left_corridor_w
            + right_corridor_w
            + col_w.iter().sum::<f64>()
            + total_gutters_w;
        let max_col_h = col_h.iter().copied().fold(0.0f64, f64::max);
        let total_h = 2.0 * m.pad_y + top_corridor_h + bot_corridor_h + max_col_h;
        (gw, gh, col_w, col_h, total_w, total_h)
    };

    let avail_inner_w_budget =
        (viewport.width - 2.0 * m.pad_x - left_corridor_w - right_corridor_w - total_gutters_w)
            .max(num_cols as f64 * m.min_target);
    let avail_col_h_budget =
        (viewport.height - 2.0 * m.pad_y - top_corridor_h - bot_corridor_h).max(m.min_target);

    let slot_for = |g: usize, gh: &[f64], col_w: &[f64]| -> (f64, f64) {
        let c = topo.col_of[g];
        let col = &topo.columns[c];
        let gaps = (col.len().saturating_sub(1)) as f64 * m.row_gap;
        let other_h: f64 = col.iter().filter(|&&o| o != g).map(|&o| gh[o]).sum();
        let remaining_h = avail_col_h_budget - gaps - other_h;
        let fair_h = (avail_col_h_budget - gaps) / col.len().max(1) as f64;
        let col_tasks: usize = col.iter().map(|&o| topo.groups[o].tasks.len().max(1)).sum();
        let weight = topo.groups[g].tasks.len().max(1) as f64 / col_tasks.max(1) as f64;
        let weighted_h = (avail_col_h_budget - gaps) * weight.clamp(0.25, 0.82);
        let outer_h = remaining_h
            .max(fair_h)
            .max(weighted_h)
            .min(avail_col_h_budget - gaps);
        let avail_h = (outer_h - m.frame_overhead_h()).max(m.min_target * 0.5);

        let other_cols_w: f64 = col_w
            .iter()
            .enumerate()
            .filter(|&(oc, _)| oc != c)
            .map(|(_, &w)| w)
            .sum();
        let rem_w = avail_inner_w_budget - other_cols_w;
        let fair_w = avail_inner_w_budget / num_cols.max(1) as f64;
        let col_max_tasks = col
            .iter()
            .map(|&o| topo.groups[o].tasks.len())
            .max()
            .unwrap_or(1);
        let bonus = if col_max_tasks >= 100 {
            1.45
        } else if col_max_tasks >= 20 {
            1.15
        } else {
            1.0
        };
        let outer_w = rem_w
            .max(fair_w * bonus)
            .min(avail_inner_w_budget * 0.55)
            .max(m.min_target + m.frame_overhead_w());
        let avail_w = (outer_w - m.frame_overhead_w()).max(m.min_target * 0.5);
        (avail_w, avail_h)
    };

    let max_iters = num_groups * 48 + 8;
    for _ in 0..max_iters {
        let (_gw, gh, col_w, col_h, total_w, _total_h) = measure(&tiers);
        let width_over = total_w > viewport.width + 0.5;
        let height_over_cols: Vec<bool> = col_h
            .iter()
            .map(|&h| h > avail_col_h_budget + 0.5)
            .collect();
        let any_height_over = height_over_cols.iter().any(|&b| b);

        if !width_over && !any_height_over {
            break;
        }

        // 1. Downgrade the largest Tier 1 group in an overflowing column (or any column on width overflow).
        let pick_tier1 = |allow_single: bool| -> Option<usize> {
            (0..num_groups)
                .filter(|&g| tiers[g] == Tier::List)
                .filter(|&g| allow_single || topo.groups[g].tasks.len() > 1)
                .filter(|&g| {
                    let c = topo.col_of[g];
                    if any_height_over && !width_over {
                        height_over_cols[c]
                    } else {
                        true
                    }
                })
                .max_by(|&a, &b| {
                    topo.groups[a]
                        .tasks
                        .len()
                        .cmp(&topo.groups[b].tasks.len())
                        .then_with(|| {
                            topo.groups[a]
                                .max_name_width
                                .total_cmp(&topo.groups[b].max_name_width)
                        })
                        .then_with(|| b.cmp(&a))
                })
        };

        if let Some(g) =
            pick_tier1(false).or_else(|| width_over.then(|| pick_tier1(true)).flatten())
        {
            let (aw, ah) = slot_for(g, &gh, &col_w);
            tiers[g] = solve_tier2(topo.groups[g].tasks.len(), aw, ah, &m);
            continue;
        }

        // 2. Downgrade the largest Tier 2 group in an overflowing column to Tier 3.
        let pick_tier2 = (0..num_groups)
            .filter(|&g| matches!(tiers[g], Tier::Grid24 { .. }))
            .filter(|&g| {
                let c = topo.col_of[g];
                if any_height_over && !width_over {
                    height_over_cols[c]
                } else {
                    true
                }
            })
            .max_by(|&a, &b| {
                topo.groups[a]
                    .tasks
                    .len()
                    .cmp(&topo.groups[b].tasks.len())
                    .then_with(|| b.cmp(&a))
            });

        if let Some(g) = pick_tier2 {
            let (aw, ah) = slot_for(g, &gh, &col_w);
            tiers[g] = solve_tier3(topo.groups[g].tasks.len(), aw, ah, &m);
            continue;
        }

        // 3. Still overflowing and nothing left to downgrade: shrink the largest dense group
        // in an overflowing column by one pixel of cell size, down to 2px.
        let shrinks = |g: usize| -> bool {
            let Tier::Dense { cols, rows, cell } = tiers[g] else {
                return false;
            };
            if cell <= 2 {
                return false;
            }
            let (w0, h0) = tier_content_size(&topo.groups[g], tiers[g], &m);
            let (w1, h1) = tier_content_size(
                &topo.groups[g],
                Tier::Dense {
                    cols,
                    rows,
                    cell: cell - 1,
                },
                &m,
            );
            w1 < w0 - 0.01 || h1 < h0 - 0.01
        };
        let pick_dense = (0..num_groups)
            .filter(|&g| shrinks(g))
            .filter(|&g| {
                let c = topo.col_of[g];
                if any_height_over && !width_over {
                    height_over_cols[c]
                } else {
                    true
                }
            })
            .max_by(|&a, &b| {
                topo.groups[a]
                    .tasks
                    .len()
                    .cmp(&topo.groups[b].tasks.len())
                    .then_with(|| b.cmp(&a))
            });
        if let Some(g) = pick_dense
            && let Tier::Dense { cols, rows, cell } = tiers[g]
        {
            tiers[g] = Tier::Dense {
                cols,
                rows,
                cell: cell - 1,
            };
            continue;
        }
        break;
    }

    // Final measurements & exact placement of every group block.
    let (gw, gh, col_w, col_h, total_w, total_h) = measure(&tiers);
    let max_col_h = col_h.iter().copied().fold(0.0f64, f64::max);

    let mut col_x = vec![0.0f64; num_cols];
    let mut cur_x = m.pad_x + left_corridor_w;
    for c in 0..num_cols {
        col_x[c] = cur_x;
        cur_x += col_w[c];
        if c < gutter_w.len() {
            cur_x += gutter_w[c];
        }
    }

    let content_top = m.pad_y + top_corridor_h;
    let mut groups: Vec<GroupLayout> = (0..num_groups)
        .map(|g| {
            let spec = &topo.groups[g];
            GroupLayout {
                index: g,
                name: spec.name.clone(),
                color: spec.color.clone(),
                tasks: spec.tasks.clone(),
                col: topo.col_of[g],
                tier: tiers[g],
                x: 0.0,
                y: 0.0,
                w: gw[g],
                h: gh[g] - 2.0 * m.tab_h,
                ix: 0.0,
                iy: 0.0,
                iw: 0.0,
                ih: 0.0,
            }
        })
        .collect();

    for (c, col) in topo.columns.iter().enumerate() {
        let mut cur_y = content_top + (max_col_h - col_h[c]) * 0.5;
        for &g in col {
            let x = (col_x[c] + (col_w[c] - gw[g]) * 0.5).round();
            let body_y = (cur_y + m.tab_h).round();
            let body_w = gw[g].round();
            let body_h = (gh[g] - 2.0 * m.tab_h).round();
            let gl = &mut groups[g];
            gl.x = x;
            gl.y = body_y;
            gl.w = body_w;
            gl.h = body_h;
            gl.ix = x + m.frame_t;
            gl.iy = body_y + m.frame_t;
            gl.iw = body_w - 2.0 * m.frame_t;
            gl.ih = body_h - 2.0 * m.frame_t;
            cur_y += gh[g] + m.row_gap;
        }
    }

    // Phase 4: PCB Bus Dependency Wires.
    let edges = route_pcb_edges(
        &topo,
        &groups,
        &col_x,
        &col_w,
        &gutter_w,
        content_top,
        max_col_h,
        total_w,
        &m,
    );

    GraphLayout {
        width: total_w.ceil(),
        height: total_h.ceil(),
        chamfer: m.chamfer,
        tab_h: m.tab_h,
        corner_c: m.corner_c,
        edge_gap: m.edge_gap,
        cell_gap: m.cell_gap,
        min_target: m.min_target,
        list_pad_x: m.list_pad_x,
        list_pad_y: m.list_pad_y,
        groups,
        columns: topo.columns,
        edges,
        task_to_group: topo.task_to_group,
    }
}

/// Phase 4: Route every group-level dependency edge as a non-overlapping orthogonal PCB bus trace
/// with uniform 45 deg chamfers on every 90 deg turn.
#[allow(clippy::too_many_arguments)]
fn route_pcb_edges(
    topo: &Topology,
    groups: &[GroupLayout],
    col_x: &[f64],
    col_w: &[f64],
    gutter_w: &[f64],
    content_top: f64,
    max_col_h: f64,
    total_w: f64,
    m: &Metrics,
) -> Vec<RoutedEdge> {
    let num_groups = groups.len();
    let num_edges = topo.edges.len();
    if num_edges == 0 {
        return Vec::new();
    }

    // 1. Assign evenly spaced output pins on each group's right edge (sorted by target center_y)
    //    and input pins on each group's left edge (sorted by source center_y).
    let mut out_edges: Vec<Vec<usize>> = vec![Vec::new(); num_groups];
    let mut in_edges: Vec<Vec<usize>> = vec![Vec::new(); num_groups];
    for (ei, &(src, dst, _)) in topo.edges.iter().enumerate() {
        out_edges[src].push(ei);
        in_edges[dst].push(ei);
    }

    let mut y_src = vec![0.0f64; num_edges];
    let mut y_dst = vec![0.0f64; num_edges];

    for g in 0..num_groups {
        out_edges[g].sort_by(|&a, &b| {
            let da = topo.edges[a].1;
            let db = topo.edges[b].1;
            groups[da]
                .center_y()
                .total_cmp(&groups[db].center_y())
                .then_with(|| da.cmp(&db))
        });
        let gl = &groups[g];
        let k = out_edges[g].len();
        let pad = (gl.h * 0.18).clamp(8.0, 20.0);
        let lo = gl.y + pad;
        let hi = (gl.y + gl.h - pad).max(lo);
        for (idx, &ei) in out_edges[g].iter().enumerate() {
            y_src[ei] = if k == 1 {
                gl.center_y().round()
            } else {
                (lo + (hi - lo) * (idx as f64 / (k - 1) as f64)).round()
            };
        }

        in_edges[g].sort_by(|&a, &b| {
            let sa = topo.edges[a].0;
            let sb = topo.edges[b].0;
            groups[sa]
                .center_y()
                .total_cmp(&groups[sb].center_y())
                .then_with(|| sa.cmp(&sb))
        });
        let k = in_edges[g].len();
        for (idx, &ei) in in_edges[g].iter().enumerate() {
            y_dst[ei] = if k == 1 {
                gl.center_y().round()
            } else {
                (lo + (hi - lo) * (idx as f64 / (k - 1) as f64)).round()
            };
        }
    }

    // Snap near-horizontal adjacent edges so we never get a tiny vertical jog < 2 * chamfer.
    // A pin may move onto the other end's y when that y sits on its group's edge and does not
    // land on a sibling pin, even if the group has several pins.
    let min_vert = 2.0 * m.chamfer;
    let pin_free = |pins: &[usize], ys: &[f64], ei: usize, y: f64| {
        pins.iter()
            .all(|&other| other == ei || (ys[other] - y).abs() >= 6.0)
    };
    for (ei, &(src, dst, is_back)) in topo.edges.iter().enumerate() {
        if !is_back && groups[dst].col == groups[src].col + 1 {
            let dy = (y_dst[ei] - y_src[ei]).abs();
            if dy > 0.0 && dy <= min_vert + m.chamfer {
                let d = &groups[dst];
                let s = &groups[src];
                if y_src[ei] >= d.y + 4.0
                    && y_src[ei] <= d.y + d.h - 4.0
                    && pin_free(&in_edges[dst], &y_dst, ei, y_src[ei])
                {
                    y_dst[ei] = y_src[ei];
                } else if y_dst[ei] >= s.y + 4.0
                    && y_dst[ei] <= s.y + s.h - 4.0
                    && pin_free(&out_edges[src], &y_src, ei, y_dst[ei])
                {
                    y_src[ei] = y_dst[ei];
                }
            }
        }
    }

    // 2. Partition long-span / back edges into top and bottom horizontal corridor lanes.
    let mid_y = content_top + max_col_h * 0.5;
    let mut top_corridor: Vec<usize> = Vec::new();
    let mut bot_corridor: Vec<usize> = Vec::new();

    for (ei, &(src, dst, is_back)) in topo.edges.iter().enumerate() {
        if is_back || groups[dst].col != groups[src].col + 1 {
            let avg_y = (y_src[ei] + y_dst[ei]) * 0.5;
            if avg_y <= mid_y {
                top_corridor.push(ei);
            } else {
                bot_corridor.push(ei);
            }
        }
    }

    let span_key = |ei: usize| -> (usize, usize) {
        let (s, d, _) = topo.edges[ei];
        (groups[s].col.abs_diff(groups[d].col), ei)
    };
    top_corridor.sort_by_key(|&ei| span_key(ei));
    bot_corridor.sort_by_key(|&ei| span_key(ei));

    let mut corridor_y: BTreeMap<usize, f64> = BTreeMap::new();
    for (idx, &ei) in top_corridor.iter().enumerate() {
        let y = (content_top - m.chamfer - 8.0 - idx as f64 * m.bus_pitch).max(m.pad_y * 0.5 + 2.0);
        corridor_y.insert(ei, y.round());
    }
    for (idx, &ei) in bot_corridor.iter().enumerate() {
        let y = content_top + max_col_h + m.chamfer + 8.0 + idx as f64 * m.bus_pitch;
        corridor_y.insert(ei, y.round());
    }

    // 3. Collect every vertical leg per gutter and assign each its own dedicated vertical x_track.
    #[derive(Clone, Copy)]
    struct VLeg {
        ei: usize,
        is_arrival: bool,
        y_from: f64,
        y_to: f64,
    }

    let mut gutter_legs: Vec<Vec<VLeg>> = vec![Vec::new(); gutter_w.len()];
    let mut left_margin_legs: Vec<VLeg> = Vec::new();
    let mut right_margin_legs: Vec<VLeg> = Vec::new();

    for (ei, &(src, dst, is_back)) in topo.edges.iter().enumerate() {
        let cs = groups[src].col;
        let cd = groups[dst].col;
        if !is_back && cd == cs + 1 {
            if (y_dst[ei] - y_src[ei]).abs() >= 1.0 {
                gutter_legs[cs].push(VLeg {
                    ei,
                    is_arrival: false,
                    y_from: y_src[ei],
                    y_to: y_dst[ei],
                });
            }
        } else {
            let cy = corridor_y[&ei];
            let dep = VLeg {
                ei,
                is_arrival: false,
                y_from: y_src[ei],
                y_to: cy,
            };
            if cs < gutter_legs.len() {
                gutter_legs[cs].push(dep);
            } else {
                right_margin_legs.push(dep);
            }
            let arr = VLeg {
                ei,
                is_arrival: true,
                y_from: cy,
                y_to: y_dst[ei],
            };
            if cd > 0 {
                gutter_legs[cd - 1].push(arr);
            } else {
                left_margin_legs.push(arr);
            }
        }
    }

    let mut track_x: BTreeMap<(usize, bool), f64> = BTreeMap::new();

    let assign_tracks = |legs: &mut [VLeg],
                         x_start: f64,
                         x_end: f64,
                         pitch: f64,
                         out: &mut BTreeMap<(usize, bool), f64>| {
        if legs.is_empty() {
            return;
        }
        legs.sort_by(|a, b| {
            let key = |l: &VLeg| -> (u8, i64, usize) {
                let going_up = l.y_to < l.y_from;
                if going_up {
                    (0, (l.y_from * 10.0) as i64, l.ei)
                } else {
                    (1, -((l.y_from * 10.0) as i64), l.ei)
                }
            };
            key(a).cmp(&key(b))
        });

        let k = legs.len();
        let usable = (x_end - x_start).max(0.0);
        let step = if k > 1 {
            pitch.min(usable / (k - 1) as f64).max(4.0)
        } else {
            0.0
        };
        let span = step * (k.saturating_sub(1)) as f64;
        let base = x_start + (usable - span) * 0.5;
        for (idx, leg) in legs.iter().enumerate() {
            out.insert((leg.ei, leg.is_arrival), (base + idx as f64 * step).round());
        }
    };

    for c in 0..gutter_legs.len() {
        let g_left = col_x[c] + col_w[c];
        let g_right = col_x[c + 1];
        let margin = m.chamfer + 8.0;
        assign_tracks(
            &mut gutter_legs[c],
            g_left + margin,
            (g_right - margin).max(g_left + margin),
            m.bus_pitch,
            &mut track_x,
        );
    }
    if !left_margin_legs.is_empty() {
        let x0 = m.pad_x + m.chamfer + 4.0;
        let x1 = (col_x[0] - m.chamfer - 8.0).max(x0);
        assign_tracks(&mut left_margin_legs, x0, x1, m.bus_pitch, &mut track_x);
    }
    if !right_margin_legs.is_empty() {
        let last = col_x.len() - 1;
        let x0 = col_x[last] + col_w[last] + m.chamfer + 8.0;
        let x1 = (total_w - m.pad_x - m.chamfer - 4.0).max(x0);
        assign_tracks(&mut right_margin_legs, x0, x1, m.bus_pitch, &mut track_x);
    }

    // 4. Build orthogonal polylines and apply uniform 45 deg chamfers on every 90 deg turn.
    let mut routed = Vec::with_capacity(num_edges);
    for (ei, &(src, dst, is_back)) in topo.edges.iter().enumerate() {
        let x1 = groups[src].right_x();
        let y1 = y_src[ei];
        let x2 = groups[dst].x;
        let y2 = y_dst[ei];

        let pts: Vec<(f64, f64)> = if !is_back && groups[dst].col == groups[src].col + 1 {
            if (y2 - y1).abs() < 1.0 {
                vec![(x1, y1), (x2, y1)]
            } else {
                let xt = track_x[&(ei, false)];
                if (y2 - y1).abs() >= min_vert {
                    vec![(x1, y1), (xt, y1), (xt, y2), (x2, y2)]
                } else {
                    // Too close for two full chamfers: stay straight instead of a tiny double jog.
                    let y = if y1 >= groups[dst].y && y1 <= groups[dst].y + groups[dst].h {
                        y1
                    } else {
                        y2
                    };
                    vec![(x1, y), (x2, y)]
                }
            }
        } else {
            let cy = corridor_y[&ei];
            let x_dep = track_x[&(ei, false)];
            let x_arr = track_x[&(ei, true)];
            vec![
                (x1, y1),
                (x_dep, y1),
                (x_dep, cy),
                (x_arr, cy),
                (x_arr, y2),
                (x2, y2),
            ]
        };

        let clean = simplify_orthogonal(&pts);
        let path_d = chamfered_svg_path(&clean, m.chamfer);
        routed.push(RoutedEdge {
            src,
            dst,
            is_back_edge: is_back,
            points: clean,
            path_d,
        });
    }

    routed
}

/// Remove zero-length steps and collinear intermediate vertices from an orthogonal polyline.
fn simplify_orthogonal(pts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut dedup: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
    for &p in pts {
        if dedup
            .last()
            .is_none_or(|&q| (p.0 - q.0).abs() > 0.01 || (p.1 - q.1).abs() > 0.01)
        {
            dedup.push(p);
        }
    }
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(dedup.len());
    for &p in &dedup {
        while out.len() >= 2 {
            let a = out[out.len() - 2];
            let b = out[out.len() - 1];
            let same_x = (a.0 - b.0).abs() < 0.01 && (b.0 - p.0).abs() < 0.01;
            let same_y = (a.1 - b.1).abs() < 0.01 && (b.1 - p.1).abs() < 0.01;
            if same_x || same_y {
                out.pop();
            } else {
                break;
            }
        }
        out.push(p);
    }
    out
}

/// Convert a simplified orthogonal polyline into an SVG path with an exact chamfer px 45 deg
/// bevel at every 90 deg turn.
pub fn chamfered_svg_path(pts: &[(f64, f64)], chamfer: f64) -> String {
    if pts.is_empty() {
        return String::new();
    }
    let mut d = String::new();
    let _ = write!(d, "M {:.1},{:.1}", pts[0].0, pts[0].1);
    if pts.len() == 2 {
        let _ = write!(d, " L {:.1},{:.1}", pts[1].0, pts[1].1);
        return d;
    }
    for i in 1..pts.len() - 1 {
        let prev = pts[i - 1];
        let cur = pts[i];
        let next = pts[i + 1];

        let dx1 = cur.0 - prev.0;
        let dy1 = cur.1 - prev.1;
        let dx2 = next.0 - cur.0;
        let dy2 = next.1 - cur.1;

        let u1 = (
            dx1.signum() * if dx1.abs() > 0.01 { 1.0 } else { 0.0 },
            dy1.signum() * if dy1.abs() > 0.01 { 1.0 } else { 0.0 },
        );
        let u2 = (
            dx2.signum() * if dx2.abs() > 0.01 { 1.0 } else { 0.0 },
            dy2.signum() * if dy2.abs() > 0.01 { 1.0 } else { 0.0 },
        );

        let p_in = (cur.0 - u1.0 * chamfer, cur.1 - u1.1 * chamfer);
        let p_out = (cur.0 + u2.0 * chamfer, cur.1 + u2.1 * chamfer);
        let _ = write!(
            d,
            " L {:.1},{:.1} L {:.1},{:.1}",
            p_in.0, p_in.1, p_out.0, p_out.1
        );
    }
    let last = pts[pts.len() - 1];
    let _ = write!(d, " L {:.1},{:.1}", last.0, last.1);
    d
}

/// Build the cyberpunk outer frame SVG path (with fill-rule="evenodd" inner transparent cutout):
/// - 45 deg chamfered top-left and bottom-right corners
/// - Raised top-right tab AND dropped bottom-left tab (so it never looks like a folder)
fn cyberpunk_frame_path(g: &GroupLayout, corner_c: f64, tab_h: f64) -> String {
    let ox = g.x;
    let oy = g.y;
    let ow = g.w;
    let oh = g.h;
    let c = corner_c.min(ow * 0.25).min(oh * 0.25);

    let max_tab_w = (ow - c - tab_h - 6.0).max(12.0);
    let tab_w = (ow * 0.36).clamp(16.0, max_tab_w);
    let top_tab_left = (ox + ow - tab_w).max(ox + c + 2.0);
    let top_tab_chamfer_end = (top_tab_left + tab_h).min(ox + ow - 6.0);

    let bot_tab_right = (ox + tab_w).min(ox + ow - c - 2.0);
    let bot_tab_chamfer_end = (bot_tab_right - tab_h).max(ox + 6.0);

    let mut d = String::new();
    let _ = write!(
        d,
        "M {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1}          L {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1} Z          M {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1} L {:.1},{:.1} Z",
        ox,
        oy + c,
        ox + c,
        oy,
        top_tab_left,
        oy,
        top_tab_chamfer_end,
        oy - tab_h,
        ox + ow,
        oy - tab_h,
        ox + ow,
        oy + oh - c,
        ox + ow - c,
        oy + oh,
        bot_tab_right,
        oy + oh,
        bot_tab_chamfer_end,
        oy + oh + tab_h,
        ox,
        oy + oh + tab_h,
        g.ix,
        g.iy,
        g.ix,
        g.iy + g.ih,
        g.ix + g.iw,
        g.iy + g.ih,
        g.ix + g.iw,
        g.iy,
    );
    d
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

    let hover_info = hovered_task.map(|h| hover_subgraph(pipeline, &layout.task_to_group, h));

    let mut svg = String::with_capacity(8192);
    let has_hover_cls = if hovered_task.is_some() {
        " has-hover"
    } else {
        ""
    };
    let _ = write!(
        svg,
        r#"<svg class="run-graph-svg{has_hover_cls}" width="{:.0}" height="{:.0}" viewBox="0 0 {:.0} {:.0}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="Task dependency graph">"#,
        layout.width, layout.height, layout.width, layout.height
    );

    // 1. PCB bus dependency wires (drawn behind group frames).
    let draw_edge = |svg: &mut String, edge: &RoutedEdge, active: bool, dimmed: bool| {
        let mut cls = String::from("pcb-edge");
        if edge.is_back_edge {
            cls.push_str(" back-edge");
        }
        if active {
            cls.push_str(" active");
        } else if dimmed {
            cls.push_str(" dim");
        }
        let _ = write!(
            svg,
            r#"<g class="{cls}" data-src="{}" data-dst="{}">"#,
            edge.src, edge.dst
        );
        let _ = write!(svg, r#"<path class="pcb-wire" d="{}"/>"#, edge.path_d);
        if let (Some(&first), Some(&last)) = (edge.points.first(), edge.points.last()) {
            let _ = write!(
                svg,
                r#"<circle class="pcb-pin" cx="{:.1}" cy="{:.1}" r="2.6"/>"#,
                first.0, first.1
            );
            let _ = write!(
                svg,
                r#"<polygon class="pcb-arrow" points="{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}"/>"#,
                last.0,
                last.1,
                last.0 - 6.0,
                last.1 - 3.5,
                last.0 - 6.0,
                last.1 + 3.5,
            );
        }
        svg.push_str("</g>");
    };

    for edge in &layout.edges {
        let (active, dimmed) = match &hover_info {
            Some((_, active_edges)) => {
                let is_act = active_edges.contains(&(edge.src, edge.dst));
                (is_act, !is_act)
            }
            None => (false, false),
        };
        if !active {
            draw_edge(&mut svg, edge, false, dimmed);
        }
    }
    if let Some((_, active_edges)) = &hover_info {
        for edge in &layout.edges {
            if active_edges.contains(&(edge.src, edge.dst)) {
                draw_edge(&mut svg, edge, true, false);
            }
        }
    }

    // 2. Cyberpunk group frames and task content (Tier 1 / Tier 2 / Tier 3).
    for g in &layout.groups {
        let fill = g.color.as_deref().unwrap_or("var(--muted)");
        let frame_d = cyberpunk_frame_path(g, layout.corner_c, layout.tab_h);
        let _ = write!(
            svg,
            r#"<g class="graph-group" data-group-idx="{}">"#,
            g.index
        );

        if let Some(gname) = &g.name {
            svg.push_str(r#"<path class="group-frame group-bar" d=""#);
            svg.push_str(&frame_d);
            svg.push_str(r#"" fill=""#);
            svg.push_str(fill);
            svg.push_str(r#"" fill-rule="evenodd" data-group=""#);
            xml_escape(&mut svg, gname);
            svg.push_str(r#"" aria-label=""#);
            xml_escape(&mut svg, gname);
            svg.push_str(r#""><title>"#);
            xml_escape(&mut svg, gname);
            svg.push_str("</title></path>");
        } else {
            let _ = write!(
                svg,
                r#"<path class="group-frame" d="{frame_d}" fill="{fill}" fill-rule="evenodd"/>"#
            );
        }

        let cx = g.ix + layout.edge_gap;
        let cy = g.iy + layout.edge_gap;
        let cw = (g.iw - 2.0 * layout.edge_gap).max(0.0);

        match g.tier {
            Tier::List => {
                let row_h = layout.min_target;
                let mut ry = cy + layout.list_pad_y;
                for &ti in &g.tasks {
                    let task = &pipeline.tasks[ti];
                    let tr = run.task(&task.name);
                    let st = state_class(tr);
                    let carried = if tr.and_then(|t| t.carried_from).is_some() {
                        " carried"
                    } else {
                        ""
                    };
                    let (is_hovered, is_dim) = match (&hover_info, hovered_task) {
                        (Some((active, _)), Some(h)) => (ti == h, !active.contains(&ti)),
                        _ => (false, false),
                    };
                    let hover_cls = if is_hovered {
                        " hovered"
                    } else if is_dim {
                        " dim"
                    } else {
                        ""
                    };

                    if let Some(tr) = tr {
                        let _ = write!(
                            svg,
                            r#"<a class="task-row {st}{carried}{hover_cls}" href="/task/{}" data-task-idx="{ti}">"#,
                            tr.id
                        );
                    } else {
                        let _ = write!(
                            svg,
                            r#"<g class="task-row {st}{carried}{hover_cls}" data-task-idx="{ti}">"#
                        );
                    }

                    let _ = write!(
                        svg,
                        r#"<rect class="task-row-hit" x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}"/>"#,
                        cx, ry, cw, row_h
                    );
                    let _ = write!(
                        svg,
                        r#"<text class="task-name {st}" x="{:.1}" y="{:.1}" dominant-baseline="central">"#,
                        cx + layout.list_pad_x,
                        ry + row_h * 0.5
                    );
                    xml_escape(&mut svg, &task.name);
                    svg.push_str("</text>");
                    if tr.is_some() {
                        svg.push_str("</a>");
                    } else {
                        svg.push_str("</g>");
                    }
                    ry += row_h;
                }
            }
            Tier::Grid24 {
                cols,
                rows: _,
                cell,
            } => {
                let c = cell as f64;
                let step = c + layout.cell_gap;
                for (k, &ti) in g.tasks.iter().enumerate() {
                    let task = &pipeline.tasks[ti];
                    let tr = run.task(&task.name);
                    let st = state_class(tr);
                    let carried = if tr.and_then(|t| t.carried_from).is_some() {
                        " carried"
                    } else {
                        ""
                    };
                    let (is_hovered, is_dim) = match (&hover_info, hovered_task) {
                        (Some((active, _)), Some(h)) => (ti == h, !active.contains(&ti)),
                        _ => (false, false),
                    };
                    let hover_cls = if is_hovered {
                        " hovered"
                    } else if is_dim {
                        " dim"
                    } else {
                        ""
                    };
                    let rx = cx + (k % cols) as f64 * step;
                    let ry = cy + (k / cols) as f64 * step;

                    if let Some(tr) = tr {
                        let _ = write!(
                            svg,
                            r#"<a class="task-cell-link" href="/task/{}" data-task-idx="{ti}" aria-label=""#,
                            tr.id
                        );
                        xml_escape(&mut svg, &task.name);
                        svg.push_str(r#"">"#);
                    }
                    let _ = write!(
                        svg,
                        r#"<rect class="task-cell {st}{carried}{hover_cls}" x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" data-task-idx="{ti}"><title>"#,
                        rx, ry, c, c
                    );
                    xml_escape(&mut svg, &task.name);
                    svg.push_str("</title></rect>");
                    if tr.is_some() {
                        svg.push_str("</a>");
                    }
                }
            }
            Tier::Dense {
                cols,
                rows: _,
                cell,
            } => {
                let c = cell as f64;
                let used_w = cols as f64 * c;
                let used_h = g.tasks.len().div_ceil(cols) as f64 * c;
                let dx = cx + ((cw - used_w).max(0.0) * 0.5).floor();
                let ch = (g.ih - 2.0 * layout.edge_gap).max(0.0);
                let dy = cy + ((ch - used_h).max(0.0) * 0.5).floor();

                let _ = write!(svg, r#"<g shape-rendering="crispEdges">"#);
                for (k, &ti) in g.tasks.iter().enumerate() {
                    let task = &pipeline.tasks[ti];
                    let tr = run.task(&task.name);
                    let st = state_class(tr);
                    let carried = if tr.and_then(|t| t.carried_from).is_some() {
                        " carried"
                    } else {
                        ""
                    };
                    let dim = match &hover_info {
                        Some((active, _)) if !active.contains(&ti) => " dim",
                        _ => "",
                    };
                    let rx = dx + (k % cols) as f64 * c;
                    let ry = dy + (k / cols) as f64 * c;
                    let _ = write!(
                        svg,
                        r#"<rect class="task-dense {st}{carried}{dim}" x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}"/>"#,
                        rx, ry, c, c
                    );
                }
                svg.push_str("</g>");

                if let Some(gname) = &g.name {
                    svg.push_str(r#"<rect class="group-bar dense-hit" x=""#);
                    let _ = write!(
                        svg,
                        r#"{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" data-group=""#,
                        g.x, g.y, g.w, g.h
                    );
                    xml_escape(&mut svg, gname);
                    svg.push_str(r#"" role="button" tabindex="0" aria-label=""#);
                    xml_escape(&mut svg, gname);
                    svg.push_str(r#""><title>"#);
                    xml_escape(&mut svg, gname);
                    let _ = write!(svg, " ({} tasks)</title></rect>", g.tasks.len());
                } else if let Some(&ti) = g.tasks.first()
                    && let Some(tr) = run.task(&pipeline.tasks[ti].name)
                {
                    let _ = write!(svg, r#"<a href="/task/{}" aria-label=""#, tr.id);
                    xml_escape(&mut svg, &pipeline.tasks[ti].name);
                    let _ = write!(
                        svg,
                        r#""><rect class="dense-hit" x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}"/></a>"#,
                        g.x, g.y, g.w, g.h
                    );
                }
            }
        }

        svg.push_str("</g>");
    }

    svg.push_str("</svg>");
    svg
}

#[cfg(test)]
#[path = "../test/graph.rs"]
mod tests;
