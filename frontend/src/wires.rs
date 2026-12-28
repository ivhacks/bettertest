// Routes the run graph's wires, as a circuit board's are: along lanes, never through a group.
//
// The graph stands in strips of groups with a gutter between each two (see graph.rs). A wire goes up
// and down only in the vertical lanes of a gutter, and past a strip only on a row that is clear of all
// its groups. There is nowhere else for it to be, so no wire can touch a group it does not join.
//
// Two wires may cross, but never share a piece of lane. `plan` gives every wire a row wherever it
// meets a strip, then each gutter as many lanes as its wires need to change rows. That always works
// out, and says how wide the gutters are. `route` then takes each wire off the board in turn and puts
// it back the best way there is around the others, which undoes needless turns, detours and crossings.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::Range;

/// The rows wires may run on, a pitch apart, and where.
pub struct Rows {
    pub count: usize,
    pub top: f64,
    /// Between two rows, and between two lanes of a gutter.
    pub pitch: f64,
    /// By strip and row: whether the row is clear of every group in the strip.
    pub clear: Vec<Vec<bool>>,
}

impl Rows {
    pub fn y(&self, row: usize) -> f64 {
        self.top + row as f64 * self.pitch
    }

    /// The rows from `top` to `bottom`.
    pub fn within(&self, top: f64, bottom: f64) -> Range<usize> {
        let first = ((top - self.top) / self.pitch).ceil().max(0.0) as usize;
        let end = ((bottom - self.top) / self.pitch).floor() + 1.0;
        let end = (end.max(0.0) as usize).min(self.count);
        first.min(end)..end
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// A group's side a wire starts or ends on: its strip, and the rows that meet the group there.
#[derive(Clone)]
pub struct Port {
    pub strip: usize,
    pub side: Side,
    pub rows: Range<usize>,
}

impl Port {
    /// The gutter the side is on.
    fn gutter(&self) -> usize {
        match self.side {
            Side::Left => self.strip,
            Side::Right => self.strip + 1,
        }
    }

    fn middle(&self) -> f64 {
        (self.rows.start + self.rows.end).saturating_sub(1) as f64 / 2.0
    }
}

/// From one group to the left side of another.
pub struct Wire {
    pub from: Port,
    pub to: Port,
}

/// The vertical lanes, left to right.
pub struct Lanes {
    pub x: Vec<f64>,
    /// Each gutter's, by index. Gutter `s` is left of strip `s`; the last is right of them all.
    pub gutters: Vec<Range<usize>>,
}

/// A way for every wire, by gutter, lane in it and row.
pub struct Plan {
    /// How many lanes each gutter has to have.
    pub lanes: Vec<usize>,
    legs: Vec<Vec<Leg>>,
}

/// A wire's way through one gutter: the rows it enters and leaves on, and each vertical lane it takes
/// with the row it takes it to.
#[derive(Clone)]
struct Leg {
    gutter: usize,
    enters: (Side, usize),
    leaves: (Side, usize),
    lanes: Vec<(usize, usize)>,
}

/// Fewer rows than this between two turns, and their chamfers would meet; fewer lanes, too.
const RUN: usize = 2;

/// A way for every wire, or None where the rows are too few for them.
pub fn plan(rows: &Rows, wires: &[Wire]) -> Option<Plan> {
    let passing = passing(rows, wires)?;
    let ends = ends(wires, &passing)?;
    let mut legs: Vec<Vec<Leg>> = (wires.iter().zip(&passing).zip(&ends))
        .map(|((wire, passing), &ends)| legs(wire, passing, ends))
        .collect();
    let mut lanes = vec![0; rows.clear.len() + 1];
    for (gutter, lanes) in lanes.iter_mut().enumerate() {
        let mut here: Vec<&mut Leg> = (legs.iter_mut().flatten())
            .filter(|leg| leg.gutter == gutter)
            .collect();
        // A lane at least, for a wire that comes from one side and goes to the other to be on.
        let least = usize::from(!here.is_empty());
        *lanes = take_lanes(rows, &mut here)?.max(least);
    }
    Some(Plan { lanes, legs })
}

/// By wire: the strips it passes on its way, in order, and the row it passes each on. No two wires
/// pass a strip on the same row.
fn passing(rows: &Rows, wires: &[Wire]) -> Option<Vec<Vec<(usize, usize)>>> {
    let mut passing: Vec<Vec<(usize, usize)>> = (wires.iter())
        .map(|wire| {
            let (from, to) = (wire.from.strip, wire.to.strip);
            if wire.from.gutter() == wire.to.gutter() {
                vec![]
            } else if from < to {
                (from + 1..to).map(|strip| (strip, 0)).collect()
            } else {
                // A return wire goes back past both its own.
                (to..=from).rev().map(|strip| (strip, 0)).collect()
            }
        })
        .collect();
    for (strip, clear) in rows.clear.iter().enumerate() {
        let mut here: Vec<(usize, usize)> = (passing.iter().enumerate())
            .filter_map(|(w, strips)| Some((w, strips.iter().position(|&(at, _)| at == strip)?)))
            .collect();
        let toward = |w: usize| wires[w].from.middle() + wires[w].to.middle();
        here.sort_by(|a, b| toward(a.0).total_cmp(&toward(b.0)));
        // The clear rows nearest to where they come from, in the order of where they go, so they
        // do not cross here.
        let mut free: Vec<usize> = (0..rows.count).filter(|&row| clear[row]).collect();
        let mut taken = vec![];
        for &(w, _) in &here {
            let from = wires[w].from.middle();
            let far = |row: usize| (row as f64 - from).abs();
            let nearest = (0..free.len()).min_by(|&a, &b| far(free[a]).total_cmp(&far(free[b])))?;
            taken.push(free.remove(nearest));
        }
        taken.sort_unstable();
        for (&(w, at), row) in here.iter().zip(taken) {
            passing[w][at].1 = row;
        }
    }
    Some(passing)
}

/// By wire: the row it leaves its group on, and the one it arrives on. No two on a side of a group
/// share one, and wherever a group's row leads straight on, it is the one taken.
fn ends(wires: &[Wire], passing: &[Vec<(usize, usize)>]) -> Option<Vec<(usize, usize)>> {
    // By side of a group, which its rows and strip name.
    let mut leaving: Vec<Vec<usize>> = vec![];
    let mut arriving: Vec<Vec<usize>> = vec![];
    let same = |a: &Port, b: &Port| a.gutter() == b.gutter() && a.rows == b.rows;
    for (w, wire) in wires.iter().enumerate() {
        match (leaving.iter_mut()).find(|ws| same(&wires[ws[0]].from, &wire.from)) {
            Some(ws) => ws.push(w),
            None => leaving.push(vec![w]),
        }
        match (arriving.iter_mut()).find(|ws| same(&wires[ws[0]].to, &wire.to)) {
            Some(ws) => ws.push(w),
            None => arriving.push(vec![w]),
        }
    }
    let mut rows: Vec<(f64, f64)> = (wires.iter())
        .map(|wire| (wire.from.middle(), wire.to.middle()))
        .collect();
    let nested = |w: usize| wires[w].from.side == wires[w].to.side;
    for _ in 0..2 {
        for ws in &leaving {
            let next = |w: usize| passing[w].first().map_or(rows[w].1, |&(_, row)| row as f64);
            let spread = spread(&wires[ws[0]].from, ws, nested(ws[0]), next, |w| {
                wires[w].to.middle()
            })?;
            for (w, row) in spread {
                rows[w].0 = row as f64;
            }
        }
        for ws in &arriving {
            let next = |w: usize| passing[w].last().map_or(rows[w].0, |&(_, row)| row as f64);
            let spread = spread(&wires[ws[0]].to, ws, nested(ws[0]), next, |w| {
                wires[w].from.middle()
            })?;
            for (w, row) in spread {
                rows[w].1 = row as f64;
            }
        }
    }
    let whole = (rows.into_iter()).map(|(from, to)| (from as usize, to as usize));
    Some(whole.collect())
}

/// A row of `port` for each of these wires: the one each goes on to where it can be had, else near the
/// middle, in the order of where they go.
fn spread(
    port: &Port,
    wires: &[usize],
    nested: bool,
    next: impl Fn(usize) -> f64,
    beyond: impl Fn(usize) -> f64,
) -> Option<Vec<(usize, usize)>> {
    if port.rows.len() < wires.len() {
        return None;
    }
    let mut wires: Vec<usize> = wires.to_vec();
    wires.sort_by(|&a, &b| {
        let order = (next(a).total_cmp(&next(b)))
            .then(beyond(a).total_cmp(&beyond(b)))
            .then(a.cmp(&b));
        // Wires that turn back to the side they came from nest: the one that goes furthest is outside.
        if nested { order.reverse() } else { order }
    });
    // The rows closest to the ones wanted, one a wire and in order: where neighbours want too much of
    // the same, they share the middle of it (isotonic regression, by pooling neighbours).
    let mut pools: Vec<(f64, usize)> = vec![];
    for (i, &w) in wires.iter().enumerate() {
        let row = next(w);
        let inside = row >= port.rows.start as f64 && row < port.rows.end as f64;
        let want = if inside { row } else { port.middle() };
        let mut pool = (want - i as f64, 1);
        while let Some(&(sum, n)) = pools.last()
            && sum / n as f64 >= pool.0 / pool.1 as f64
        {
            pools.pop();
            pool = (pool.0 + sum, pool.1 + n);
        }
        pools.push(pool);
    }
    let (first, last) = (port.rows.start as f64, (port.rows.end - wires.len()) as f64);
    let rows = (pools.into_iter())
        .flat_map(|(sum, n)| {
            std::iter::repeat_n((sum / n as f64).round().clamp(first, last) as usize, n)
        })
        .enumerate()
        .map(|(i, row)| row + i);
    Some(wires.iter().copied().zip(rows).collect())
}

/// A wire's way, gutter by gutter, without lanes yet.
fn legs(wire: &Wire, passing: &[(usize, usize)], (leaves, arrives): (usize, usize)) -> Vec<Leg> {
    let mut legs = vec![];
    let mut gutter = wire.from.gutter();
    // A gutter has the right side of a group on its left.
    let mut enters = (wire.from.side.other(), leaves);
    let onward = wire.from.strip < wire.to.strip;
    for &(strip, row) in passing {
        let exit = if onward { Side::Right } else { Side::Left };
        legs.push(Leg {
            gutter,
            enters,
            leaves: (exit, row),
            lanes: vec![],
        });
        (gutter, enters) = if onward {
            (strip + 1, (Side::Left, row))
        } else {
            (strip, (Side::Right, row))
        };
    }
    legs.push(Leg {
        gutter,
        enters,
        leaves: (Side::Right, arrives),
        lanes: vec![],
    });
    legs
}

/// A piece of a wire on one lane, between two rows, each of which it reaches from a side.
struct Upright {
    leg: usize,
    /// The one of its leg's lanes it is, and its rows, in the wire's direction.
    nth: usize,
    ends: [(Side, usize); 2],
}

impl Upright {
    fn span(&self) -> (usize, usize) {
        let [(_, a), (_, b)] = self.ends;
        (a.min(b), a.max(b))
    }

    fn meets(&self, other: &Self) -> bool {
        let (a, b) = (self.span(), other.span());
        a.0 <= b.1 && b.0 <= a.1
    }

    fn on(&self, side: Side) -> impl Iterator<Item = usize> {
        (self.ends.into_iter()).filter_map(move |(at, row)| (at == side).then_some(row))
    }

    /// Whether they share a piece of a row unless this one is left of `other`.
    fn has_to_be_left_of(&self, other: &Self) -> bool {
        if self.leg == other.leg {
            return self.nth < other.nth;
        }
        (self.on(Side::Left)).any(|row| other.on(Side::Right).any(|right| right == row))
    }

    /// How often they cross with this one left of `other`.
    fn crossings_left_of(&self, other: &Self) -> usize {
        let within = |row: usize, (top, bottom): (usize, usize)| top <= row && row <= bottom;
        (self.on(Side::Right))
            .filter(|&row| within(row, other.span()))
            .count()
            + (other.on(Side::Left))
                .filter(|&row| within(row, self.span()))
                .count()
    }
}

/// Gives each of a gutter's legs that changes rows a lane, and says how many lanes that takes. A leg
/// takes two, by a free row between, where one lane cannot do: to the row beside its own, which is
/// too near for two turns, or where wires swap rows.
fn take_lanes(rows: &Rows, legs: &mut [&mut Leg]) -> Option<usize> {
    let mut used = vec![false; rows.count];
    for leg in legs.iter() {
        used[leg.enters.1] = true;
        used[leg.leaves.1] = true;
    }
    let mut via: Vec<Option<usize>> = vec![None; legs.len()];
    let mut around = |leg: &Leg| {
        let (from, to) = (leg.enters.1, leg.leaves.1);
        let row = (0..rows.count)
            .filter(|&row| !used[row] && row.abs_diff(from) >= RUN && row.abs_diff(to) >= RUN)
            .min_by_key(|&row| (row.abs_diff(from) + row.abs_diff(to), row))?;
        used[row] = true;
        Some(row)
    };
    for (leg, via) in legs.iter().zip(&mut via) {
        if leg.enters.1.abs_diff(leg.leaves.1) == 1 {
            *via = Some(around(leg)?);
        }
    }
    loop {
        let mut uprights: Vec<Upright> = vec![];
        for (l, (leg, via)) in legs.iter().zip(&via).enumerate() {
            let (enters, leaves) = (leg.enters, leg.leaves);
            let mut add = |nth: usize, ends| uprights.push(Upright { leg: l, nth, ends });
            if let Some(row) = *via {
                // Always from the left to the right: a return wire's come before its others.
                let (first, second) = if enters.0 == Side::Right && leaves.0 == Side::Left {
                    (leaves, enters)
                } else {
                    (enters, leaves)
                };
                add(0, [first, (Side::Right, row)]);
                add(1, [(Side::Left, row), second]);
            } else if enters.1 != leaves.1 {
                add(0, [enters, leaves]);
            }
        }
        match in_order(&uprights) {
            Ok(order) => {
                let mut lanes = vec![0; uprights.len()];
                let mut count = 0;
                for (i, &at) in order.iter().enumerate() {
                    let this = &uprights[at];
                    lanes[at] = (order[..i].iter())
                        .filter(|&&before| uprights[before].meets(this))
                        .map(|&before| {
                            let own = uprights[before].leg == this.leg;
                            lanes[before] + if own { RUN } else { 1 }
                        })
                        .max()
                        .unwrap_or(0);
                    count = count.max(lanes[at] + 1);
                }
                for (upright, lane) in uprights.iter().zip(lanes) {
                    let leg = &mut legs[upright.leg];
                    let to = match via[upright.leg] {
                        Some(row) if leg.lanes.is_empty() => row,
                        _ => leg.leaves.1,
                    };
                    leg.lanes.push((lane, to));
                }
                for leg in legs.iter_mut() {
                    // Made from the left to the right, but it goes the other way.
                    if leg.lanes.len() == 2 && leg.enters.0 == Side::Right {
                        let (left, right) = (leg.lanes[0], leg.lanes[1]);
                        leg.lanes = vec![(right.0, left.1), (left.0, right.1)];
                    }
                }
                return Some(count);
            }
            Err(stuck) => {
                let leg = stuck.into_iter().find(|&leg| via[leg].is_none())?;
                via[leg] = Some(around(legs[leg])?);
            }
        }
    }
}

/// These from left to right, so that none share a piece of a row and few cross. Or the legs that keep
/// each other from having an order.
fn in_order(uprights: &[Upright]) -> Result<Vec<usize>, Vec<usize>> {
    let n = uprights.len();
    // By how many that are not placed yet each has to come after, and how many crossings more there
    // are if it is next rather than after them.
    let (mut held, mut worse) = (vec![0usize; n], vec![0i64; n]);
    let pair = |a: usize, b: usize| {
        let (a, b) = (&uprights[a], &uprights[b]);
        if !a.meets(b) {
            return (false, 0);
        }
        let more = a.crossings_left_of(b) as i64 - b.crossings_left_of(a) as i64;
        (b.has_to_be_left_of(a), more.max(0))
    };
    for a in 0..n {
        for b in 0..n {
            if a != b {
                let (has_to, more) = pair(a, b);
                held[a] += usize::from(has_to);
                worse[a] += more;
            }
        }
    }
    let mut order = Vec::with_capacity(n);
    let mut left: Vec<usize> = (0..n).collect();
    while !left.is_empty() {
        let next = (left.iter().enumerate())
            .filter(|&(_, &a)| held[a] == 0)
            .min_by_key(|&(_, &a)| (worse[a], a))
            .map(|(i, _)| i);
        let Some(next) = next else {
            left.sort_by_key(|&a| (Reverse(held[a]), a));
            return Err(left.into_iter().map(|a| uprights[a].leg).collect());
        };
        let placed = left.swap_remove(next);
        order.push(placed);
        for &a in &left {
            let (has_to, more) = pair(a, placed);
            held[a] -= usize::from(has_to);
            worse[a] -= more;
        }
    }
    Ok(order)
}

const RIGHT: usize = 0;
const LEFT: usize = 1;
const DOWN: usize = 2;
const UP: usize = 3;

/// What a wire pays beside its length in px: for a turn, for crossing another wire, and for every
/// px between its end and the middle of the group's side.
const TURN: f64 = 24.0;
const CROSS: f64 = 60.0;
const OFF_CENTER: f64 = 0.15;
/// How often every wire is put back a better way, and how many lattice points the wires may have to
/// look at for that, all together. Hundreds of wires stay as planned: they are a tangle either way, and
/// the page should not wait for it.
const POLISH: usize = 8;
const PATIENCE: usize = 2_000_000;

/// Where a wire goes, by lane and row, each beside the one before it.
type Steps = Vec<(usize, usize)>;

struct Router<'a> {
    rows: &'a Rows,
    lanes: &'a Lanes,
    /// How many wires are on each piece of lane: from a lane to the next on a row, from a row to the
    /// next on a lane, and from a group's side to its gutter.
    across: Vec<u16>,
    down: Vec<u16>,
    leave: Vec<u16>,
    arrive: Vec<u16>,
    /// How many wires go straight through each lattice point sideways, and up or down.
    sideways: Vec<u16>,
    upright: Vec<u16>,
}

/// Every wire's corners, first to last. `ends` says where each leaves its group and arrives at the
/// other.
pub fn route(
    rows: &Rows,
    lanes: &Lanes,
    wires: &[Wire],
    plan: &Plan,
    ends: &[(f64, f64)],
) -> Vec<Vec<(f64, f64)>> {
    let points = lanes.x.len() * rows.count;
    let sides = rows.clear.len() * rows.count;
    let mut router = Router {
        rows,
        lanes,
        across: vec![0; points],
        down: vec![0; points],
        leave: vec![0; sides],
        arrive: vec![0; sides],
        sideways: vec![0; points],
        upright: vec![0; points],
    };
    let mut ways: Vec<Steps> = (wires.iter().zip(&plan.legs))
        .map(|(wire, legs)| router.steps(wire, legs))
        .collect();
    for (wire, way) in wires.iter().zip(&ways) {
        router.count(wire, way, true);
    }
    let affordable = PATIENCE / (points * wires.len()).max(1);
    for _ in 0..POLISH.min(affordable) {
        let mut better = false;
        for (wire, way) in wires.iter().zip(&mut ways) {
            router.count(wire, way, false);
            if let Some(best) = router.cheapest(wire)
                && best != *way
            {
                *way = best;
                better = true;
            }
            router.count(wire, way, true);
        }
        if !better {
            break;
        }
    }
    (ways.iter().zip(ends))
        .map(|(way, &ends)| router.corners(way, ends))
        .collect()
}

impl Router<'_> {
    fn point(&self, (lane, row): (usize, usize)) -> usize {
        lane * self.rows.count + row
    }

    /// The lane beside the group a wire leaves.
    fn first_lane(&self, wire: &Wire) -> usize {
        let lanes = &self.lanes.gutters[wire.from.gutter()];
        match wire.from.side {
            Side::Left => lanes.end.saturating_sub(1),
            Side::Right => lanes.start,
        }
    }

    /// The way a wire was planned, step by step.
    fn steps(&self, wire: &Wire, legs: &[Leg]) -> Steps {
        let first = self.first_lane(wire);
        let last = (self.lanes.gutters[wire.to.gutter()].end).saturating_sub(1);
        let row = legs.first().map_or(0, |leg| leg.enters.1);
        let mut way = vec![(first, row)];
        let mut go = |to: (usize, usize)| {
            while let Some(&at) = way.last()
                && at != to
            {
                let toward = |at: usize, to: usize| match at.cmp(&to) {
                    std::cmp::Ordering::Less => at + 1,
                    std::cmp::Ordering::Equal => at,
                    std::cmp::Ordering::Greater => at - 1,
                };
                way.push((toward(at.0, to.0), toward(at.1, to.1)));
            }
        };
        let mut row = row;
        for leg in legs {
            for &(lane, to) in &leg.lanes {
                let lane = self.lanes.gutters[leg.gutter].start + lane;
                go((lane, row));
                go((lane, to));
                row = to;
            }
        }
        go((last, row));
        way
    }

    fn count(&mut self, wire: &Wire, way: &Steps, here: bool) {
        let put = |of: &mut Vec<u16>, i: usize| {
            of[i] = if here {
                of[i] + 1
            } else {
                of[i].saturating_sub(1)
            };
        };
        let (Some(&(_, leaves)), Some(&(_, arrives))) = (way.first(), way.last()) else {
            return;
        };
        put(&mut self.leave, wire.from.strip * self.rows.count + leaves);
        put(&mut self.arrive, wire.to.strip * self.rows.count + arrives);
        let mut sideways = true;
        for (i, &at) in way.iter().enumerate() {
            let next = way.get(i + 1);
            let on = next.is_none_or(|next| next.1 == at.1);
            if on == sideways {
                let point = self.point(at);
                put(
                    if on {
                        &mut self.sideways
                    } else {
                        &mut self.upright
                    },
                    point,
                );
            }
            if let Some(&next) = next {
                let piece = self.point((at.0.min(next.0), at.1.min(next.1)));
                put(if on { &mut self.across } else { &mut self.down }, piece);
            }
            sideways = on;
        }
    }

    /// Where a wire starts, turns and ends.
    fn corners(&self, way: &Steps, (from, to): (f64, f64)) -> Vec<(f64, f64)> {
        let (Some(&(_, leaves)), Some(&(_, arrives))) = (way.first(), way.last()) else {
            return vec![];
        };
        let mut corners = vec![(from, self.rows.y(leaves))];
        let mut sideways = true;
        for (i, &at) in way.iter().enumerate() {
            let on = way.get(i + 1).is_none_or(|next| next.1 == at.1);
            if on != sideways {
                corners.push((self.lanes.x[at.0], self.rows.y(at.1)));
            }
            sideways = on;
        }
        corners.push((to, self.rows.y(arrives)));
        corners
    }

    /// The strip a wire passes going from lane `lane` to the next, None within a gutter.
    fn passes(&self, lane: usize) -> Option<usize> {
        (self.lanes.gutters.iter().take(self.rows.clear.len()))
            .position(|lanes| !lanes.is_empty() && lanes.end == lane + 1)
    }

    /// The best way for a wire around all the others (A*, over lane, row, direction and rows or lanes
    /// since the last turn).
    fn cheapest(&self, wire: &Wire) -> Option<Steps> {
        let (rows, x) = (self.rows, &self.lanes.x);
        let (from, to) = (
            self.lanes.gutters.get(wire.from.gutter())?,
            self.lanes.gutters.get(wire.to.gutter())?,
        );
        if from.is_empty() || to.is_empty() || wire.to.rows.is_empty() {
            return None;
        }
        let (first, last) = (self.first_lane(wire), to.end - 1);
        let out = match wire.from.side {
            Side::Left => LEFT,
            Side::Right => RIGHT,
        };
        // The gutters between the two groups: no way there is shorter outside them.
        let lanes = from.start.min(to.start)..from.end.max(to.end);
        let strips: Vec<Option<usize>> = lanes.clone().map(|lane| self.passes(lane)).collect();
        let state = |(lane, row): (usize, usize), dir: usize, run: usize| {
            (((lane - lanes.start) * rows.count + row) * 4 + dir) * RUN + run - 1
        };
        let place = |at: usize| {
            let cell = at / RUN / 4;
            (cell / rows.count + lanes.start, cell % rows.count)
        };
        let off_center =
            |port: &Port, row: usize| (row as f64 - port.middle()).abs() * rows.pitch * OFF_CENTER;
        // What is left to pay at the least, on a board without another wire: the way to the last lane,
        // and to the nearest of the group's rows and the turns that takes.
        let ahead = |(lane, row): (usize, usize), dir: usize| {
            let nearest = row.clamp(wire.to.rows.start, wire.to.rows.end - 1);
            let down = row.abs_diff(nearest) as f64 * rows.pitch;
            let turns = match (dir == RIGHT || dir == LEFT, row == nearest) {
                (true, true) => 0.0,
                (true, false) => 2.0,
                (false, _) => 1.0,
            };
            (x[last] - x[lane]).abs() + down + off_center(&wire.to, nearest) + turns * TURN
        };
        // Whole numbers order in a heap; a sixteenth of a px is finer than any choice here. Of two as
        // promising, the one further along first.
        let key = |cost: f64, ahead: f64| {
            let whole = |px: f64| (px * 16.0).round() as u64;
            (whole(cost + ahead), Reverse(whole(cost)))
        };

        let states = lanes.len() * rows.count * 4 * RUN;
        let mut costs = vec![f64::INFINITY; states];
        let mut before = vec![usize::MAX; states];
        let mut open = BinaryHeap::new();
        for row in wire.from.rows.clone() {
            if self.leave[wire.from.strip * rows.count + row] > 0 {
                continue;
            }
            let at = state((first, row), out, RUN);
            costs[at] = off_center(&wire.from, row);
            open.push(Reverse((key(costs[at], ahead((first, row), out)), at)));
        }

        let mut end: Option<(f64, usize)> = None;
        while let Some(Reverse((k, at))) = open.pop() {
            let cost = costs[at];
            let (lane, row) = place(at);
            let (run, dir) = (at % RUN + 1, at / RUN % 4);
            let least = ahead((lane, row), dir);
            if k != key(cost, least) {
                continue;
            }
            if end.is_some_and(|(best, _)| cost + least >= best) {
                break;
            }

            // Off the last lane, onto the group.
            if lane == last
                && wire.to.rows.contains(&row)
                && (dir == RIGHT || (dir != LEFT && run == RUN))
                && self.arrive[wire.to.strip * rows.count + row] == 0
            {
                let turn = if dir == RIGHT { 0.0 } else { TURN };
                let total = cost + turn + off_center(&wire.to, row);
                if end.is_none_or(|(best, _)| total < best) {
                    end = Some((total, at));
                }
            }

            for next in [RIGHT, LEFT, DOWN, UP] {
                let turns = next != dir;
                let back = next / 2 == dir / 2 && turns;
                if back || (turns && run < RUN) {
                    continue;
                }
                let Some(to) = (match next {
                    RIGHT => (lane + 1 < lanes.end).then_some((lane + 1, row)),
                    LEFT => (lane > lanes.start).then(|| (lane - 1, row)),
                    DOWN => (row + 1 < rows.count).then_some((lane, row + 1)),
                    _ => (row > 0).then(|| (lane, row - 1)),
                }) else {
                    continue;
                };
                let here = self.point((lane, row));
                let piece = self.point((lane.min(to.0), row.min(to.1)));
                let sideways = next == RIGHT || next == LEFT;
                let strip = sideways
                    .then(|| strips[lane.min(to.0) - lanes.start])
                    .flatten();
                let (taken, crosses) = if sideways {
                    let shut = strip.is_some_and(|strip| !rows.clear[strip][row]);
                    (shut || self.across[piece] > 0, self.upright[here])
                } else {
                    (self.down[piece] > 0, self.sideways[here])
                };
                if taken {
                    continue;
                }
                let length = if sideways {
                    (x[to.0] - x[lane]).abs()
                } else {
                    rows.pitch
                };
                let bend = if turns {
                    TURN
                } else {
                    f64::from(crosses) * CROSS
                };
                let total = cost + length + bend;
                // Past a strip, a wire has gone far enough to turn.
                let run = if strip.is_some() {
                    RUN
                } else if turns {
                    1
                } else {
                    (run + 1).min(RUN)
                };
                let then = state(to, next, run);
                if total < costs[then] {
                    costs[then] = total;
                    before[then] = at;
                    open.push(Reverse((key(total, ahead(to, next)), then)));
                }
            }
        }

        let (_, mut at) = end?;
        let mut way = vec![place(at)];
        while before[at] != usize::MAX {
            at = before[at];
            way.push(place(at));
        }
        way.reverse();
        Some(way)
    }
}

/// The corners of a wire as an SVG path: every turn cut at 45 degrees, `chamfer` px off each side.
pub fn chamfered_svg_path(pts: &[(f64, f64)], chamfer: f64) -> String {
    use std::fmt::Write;
    let (Some(first), Some(last)) = (pts.first(), pts.last()) else {
        return String::new();
    };
    let mut d = format!("M {:.1},{:.1}", first.0, first.1);
    let toward = |from: (f64, f64), to: (f64, f64)| {
        let sign = |v: f64| if v.abs() > 0.01 { v.signum() } else { 0.0 };
        (sign(to.0 - from.0), sign(to.1 - from.1))
    };
    for corner in pts.windows(3) {
        let (before, at, after) = (corner[0], corner[1], corner[2]);
        let (came, goes) = (toward(before, at), toward(at, after));
        let _ = write!(
            d,
            " L {:.1},{:.1} L {:.1},{:.1}",
            at.0 - came.0 * chamfer,
            at.1 - came.1 * chamfer,
            at.0 + goes.0 * chamfer,
            at.1 + goes.1 * chamfer,
        );
    }
    let _ = write!(d, " L {:.1},{:.1}", last.0, last.1);
    d
}

#[cfg(test)]
#[path = "../test/wires.rs"]
mod tests;
