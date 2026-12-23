//! Adaptive clearing: clear a floor's area with the cutter never taking more than a narrow sideways
//! bite, so each level can be cut deep without slotting.
//!
//! The area is planned once, on a grid of cells over the floor that records what is still uncut,
//! and the plan is cut at every level:
//!
//! 1. Enter where the most room is: a helix down (or a plunge where there is no room for one),
//!    clearing a round hole.
//! 2. Walk along the edge of the uncut material in short steps. Before each step, try directions
//!    from the most into the material to the least, and take the first whose newly cut area, per
//!    millimetre moved, is no wider than the load width. The cutter's centre never leaves the
//!    region it may reach (the floor's outline offset in by the cutter's radius and the stock to
//!    leave), checked against the exact offset outline, so the walls are never cut into.
//! 3. When a walk runs out of material, or can't go on without biting too much, find the nearest
//!    spot where the cutter sits in cleared space next to material, by a search through cleared
//!    space, and go there at the cutting depth when the way is clear, else over the top.
//! 4. Enter again wherever material is left that no cleared space reaches.
//! 5. Finish with one pass round each wall and island at the offset outline, taking off what the
//!    walks' scallops left. A wall pass that would bite deeper than the walks (a channel too narrow
//!    for the walks) is cut in the tool's stepdown passes instead.

use cad_geom::det::{acos, cos, hypot, sin};
use cavalier_contours::core::math::Vector2;
use cavalier_contours::polyline::{PlineSource, PlineSourceMut, Polyline};
use cavalier_contours::shape_algorithms::{Shape, ShapeOffsetOptions};

use super::{Builder, Heights, MAX_ISLANDS, MAX_MOVES, MAX_PASSES, MAX_RINGS, Move, Seg, Toolpath, cut_depths, cut_round, pass_depths};
use crate::operation::{Adaptive, Direction, Stepdown};
use crate::profile::Profile;
use crate::tools::{Shape as ToolShape, Tool};
use crate::{MachiningError, Result};

/// Most grid cells one plan uses; bounds memory (a few bytes a cell) and time.
pub const MAX_CELLS: usize = 6_000_000;

/// Most walks one plan makes.
pub const MAX_WALKS: usize = 200_000;

/// The default load width, as a share of the tool's diameter.
pub const DEFAULT_LOAD: f64 = 0.1;

/// Load widths allowed, as shares of the tool's diameter.
pub const MIN_LOAD: f64 = 0.02;
pub const MAX_LOAD: f64 = 0.5;

/// How far the cut path may stray from the planned points when straight runs are merged (mm).
const MERGE_TOLERANCE: f64 = 0.002;

fn sq(v: f64) -> f64 {
    v * v
}

/// A grid of square cells over the floor, row by row from the bottom left.
#[derive(Debug, Clone, Copy)]
struct Grid {
    x0: f64,
    y0: f64,
    h: f64,
    nx: usize,
    ny: usize,
}

impl Grid {
    fn len(&self) -> usize {
        self.nx * self.ny
    }

    fn centre(&self, k: usize) -> [f64; 2] {
        let (i, j) = (k % self.nx, k / self.nx);
        [self.x0 + (i as f64 + 0.5) * self.h, self.y0 + (j as f64 + 0.5) * self.h]
    }

    /// The cell holding `p`, if it is on the grid.
    fn cell(&self, p: [f64; 2]) -> Option<usize> {
        let fi = ((p[0] - self.x0) / self.h).floor();
        let fj = ((p[1] - self.y0) / self.h).floor();
        if !(fi >= 0.0 && fj >= 0.0 && fi < self.nx as f64 && fj < self.ny as f64) {
            return None;
        }
        Some(fj as usize * self.nx + fi as usize)
    }

    /// The columns whose centres lie in `[a, b]`, clipped to the grid.
    fn columns(&self, a: f64, b: f64) -> Option<(usize, usize)> {
        let lo = ((a - self.x0) / self.h - 0.5).ceil().max(0.0);
        let hi = ((b - self.x0) / self.h - 0.5).floor().min(self.nx as f64 - 1.0);
        (lo <= hi && lo.is_finite() && hi.is_finite()).then_some((lo as usize, hi as usize))
    }

    /// The rows whose centres lie in `[a, b]`, clipped to the grid.
    fn rows(&self, a: f64, b: f64) -> Option<(usize, usize)> {
        let lo = ((a - self.y0) / self.h - 0.5).ceil().max(0.0);
        let hi = ((b - self.y0) / self.h - 0.5).floor().min(self.ny as f64 - 1.0);
        (lo <= hi && lo.is_finite() && hi.is_finite()).then_some((lo as usize, hi as usize))
    }

    fn row_y(&self, j: usize) -> f64 {
        self.y0 + (j as f64 + 0.5) * self.h
    }
}

/// A closed polyline as points, arcs split into chords no more than `sag` off.
fn flatten(pl: &Polyline<f64>, sag: f64) -> Vec<[f64; 2]> {
    let v: Vec<_> = pl.iter_vertexes().collect();
    let mut out = Vec::with_capacity(v.len());
    for (i, v1) in v.iter().enumerate() {
        let Some(v2) = v.get(i + 1).or(v.first()) else { continue };
        let seg = Seg::new(*v1, *v2);
        out.push(seg.from);
        if let Some((c, sweep)) = seg.arc {
            let r = hypot(seg.from[0] - c[0], seg.from[1] - c[1]);
            let step = if r > sag { 2.0 * acos(1.0 - sag / r) } else { std::f64::consts::FRAC_PI_2 };
            let n = (sweep.abs() / step.max(1e-4)).ceil().clamp(1.0, 4096.0) as usize;
            for k in 1..n {
                out.push(seg.at(seg.length * k as f64 / n as f64));
            }
        }
    }
    out
}

/// Which cells' centres lie inside `loops` (closed point lists; even-odd, so holes are holes).
fn fill(g: &Grid, loops: &[Vec<[f64; 2]>]) -> Vec<bool> {
    let mut crossings: Vec<Vec<f64>> = vec![Vec::new(); g.ny];
    for pts in loops {
        for (i, a) in pts.iter().enumerate() {
            let Some(b) = pts.get(i + 1).or(pts.first()) else { continue };
            if a[1] == b[1] {
                continue;
            }
            let (lo, hi) = if a[1] < b[1] { (a[1], b[1]) } else { (b[1], a[1]) };
            // Half open, [lo, hi): a vertex on a row counts once.
            let j0 = ((lo - g.y0) / g.h - 0.5).ceil().max(0.0);
            let j1 = ((hi - g.y0) / g.h - 0.5).ceil().min(g.ny as f64);
            if !(j0 < j1) {
                continue;
            }
            for j in j0 as usize..j1 as usize {
                let y = g.row_y(j);
                if let Some(row) = crossings.get_mut(j) {
                    row.push(a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
                }
            }
        }
    }
    let mut inside = vec![false; g.len()];
    for (j, row) in crossings.iter_mut().enumerate() {
        row.sort_by(f64::total_cmp);
        for pair in row.as_chunks::<2>().0 {
            let lo = ((pair[0] - g.x0) / g.h - 0.5).ceil().max(0.0);
            let hi = ((pair[1] - g.x0) / g.h - 0.5).ceil().min(g.nx as f64);
            if lo < hi {
                let base = j * g.nx;
                for cell in inside.iter_mut().take(base + hi as usize).skip(base + lo as usize) {
                    *cell = true;
                }
            }
        }
    }
    inside
}

/// Squared distance (in cells) from each cell to the nearest cell where `feature` is true;
/// a large number where there is none. Exact Euclidean (Felzenszwalb and Huttenlocher's method).
fn distance_sq(g: &Grid, feature: &[bool]) -> Vec<f64> {
    const FAR: f64 = 1e20;
    let n = g.nx.max(g.ny);
    let mut f = vec![0.0; n];
    let mut d = vec![0.0; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0; n + 1];
    let mut out: Vec<f64> = feature.iter().map(|&on| if on { 0.0 } else { FAR }).collect();
    let mut pass = |len: usize, get: &dyn Fn(usize) -> usize, out: &mut Vec<f64>| {
        for (q, fq) in f.iter_mut().enumerate().take(len) {
            *fq = out.get(get(q)).copied().unwrap_or(FAR);
        }
        // The lower envelope of the parabolas rooted at feature cells only.
        let mut top: Option<usize> = None;
        for (q, &fq) in f.iter().enumerate().take(len) {
            if fq >= FAR {
                continue;
            }
            let qf = q as f64;
            let mut s = f64::NEG_INFINITY;
            while let Some(k) = top {
                let vk = v[k] as f64;
                s = ((fq + qf * qf) - (f[v[k]] + vk * vk)) / (2.0 * qf - 2.0 * vk);
                if s <= z[k] {
                    top = k.checked_sub(1);
                    s = f64::NEG_INFINITY;
                } else {
                    break;
                }
            }
            let k = top.map_or(0, |k| k + 1);
            v[k] = q;
            z[k] = s;
            z[k + 1] = f64::INFINITY;
            top = Some(k);
        }
        if top.is_none() {
            d[..len].fill(FAR);
        } else {
            let mut k = 0;
            for (q, dq_out) in d.iter_mut().enumerate().take(len) {
                while z[k + 1] < q as f64 {
                    k += 1;
                }
                let dq = q as f64 - v[k] as f64;
                *dq_out = (dq * dq + f[v[k]]).min(FAR);
            }
        }
        for (q, &dq) in d.iter().enumerate().take(len) {
            if let Some(cell) = out.get_mut(get(q)) {
                *cell = dq;
            }
        }
    };
    let nx = g.nx;
    for j in 0..g.ny {
        pass(g.nx, &|i| j * nx + i, &mut out);
    }
    for i in 0..g.nx {
        pass(g.ny, &|j| j * nx + i, &mut out);
    }
    out
}

/// The span of x a capsule (every point within `r` of the segment `a`–`b`) covers at height `y`.
fn capsule_span(a: [f64; 2], b: [f64; 2], r: f64, y: f64) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for c in [a, b] {
        let dy = y - c[1];
        if dy.abs() <= r {
            let w = (r * r - dy * dy).max(0.0).sqrt();
            lo = lo.min(c[0] - w);
            hi = hi.max(c[0] + w);
        }
    }
    let len = hypot(b[0] - a[0], b[1] - a[1]);
    if len > 1e-12 {
        let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
        let dy = y - a[1];
        // Points a + (dx, dy) with 0 <= along <= len and |across| <= r; both linear in dx.
        let band = |coef: f64, rest: f64, min: f64, max: f64| -> Option<(f64, f64)> {
            if coef.abs() < 1e-12 {
                return (rest >= min && rest <= max).then_some((f64::NEG_INFINITY, f64::INFINITY));
            }
            let (p, q) = ((min - rest) / coef, (max - rest) / coef);
            Some((p.min(q), p.max(q)))
        };
        if let (Some(s), Some(t)) = (band(ux, uy * dy, 0.0, len), band(-uy, ux * dy, -r, r)) {
            let (l, h) = (s.0.max(t.0), s.1.min(t.1));
            if l <= h {
                lo = lo.min(a[0] + l);
                hi = hi.max(a[0] + h);
            }
        }
    }
    (lo <= hi).then_some((lo, hi))
}

/// One step of the plan, cut the same way at every level.
#[derive(Debug, Clone)]
pub(super) enum Step {
    /// Enter: a helix of `radius` about `centre` from the level above down to the level (a plunge
    /// when the radius is 0), ending at `centre + (radius, 0)`.
    Enter { centre: [f64; 2], radius: f64 },
    /// Cut through these points at the cutting feed.
    Cut(Vec<[f64; 2]>),
    /// Lift, move over, and plunge at `to`. `clear` when the cutter's whole footprint there is
    /// already cleared down to the level, so it may drop fast to just above it; `low` when the
    /// straight way there keeps the cutter's centre where it may go, so it need only lift clear
    /// of the level being cut rather than of the whole stock.
    Hop { to: [f64; 2], clear: bool, low: bool },
    /// One pass round a wall or island, in the tool's stepdown passes when `deep`.
    Ring { segs: Vec<Seg>, deep: bool },
}

/// The planner's state: what is still uncut, and where the cutter's centre may go.
struct Planner {
    g: Grid,
    /// The cutter's radius.
    r: f64,
    /// Walk step (mm).
    step: f64,
    /// The load width (mm).
    load: f64,
    /// How far inside the exact reach outline a step's ends must stay, so the straight step
    /// between them does too (mm).
    margin: f64,
    /// 1 where material is still uncut.
    material: Vec<u8>,
    /// Whether each cell's centre is inside the reach outline.
    in_reach: Vec<bool>,
    /// Squared distance (cells) to the nearest cell outside the reach outline.
    clear_sq: Vec<f64>,
    /// Squared distance (cells) to the nearest cell inside it.
    out_sq: Vec<f64>,
    /// The exact reach outline: anticlockwise round the outside, clockwise round islands.
    outline: Vec<Polyline<f64>>,
    /// Material the walks go after: all but a load-wide strip along the walls, which the wall
    /// passes take.
    target: Vec<bool>,
    /// The coarse grid's cell size in fine cells (0 until it is set up) and its row length.
    cc: usize,
    cnx: usize,
    /// Per coarse cell, how many fine cells hold material, and material still wanted.
    any: Vec<u32>,
    want: Vec<u32>,
    /// Material keeps to the cutter's right (climb) or left.
    side: f64,
    steps: usize,
}

impl Planner {
    /// Whether the cutter's centre may stand at `p`.
    fn may_stand(&self, p: [f64; 2]) -> bool {
        let Some(k) = self.g.cell(p) else { return false };
        let h = self.g.h;
        let (Some(&inside), Some(&clear), Some(&out)) = (self.in_reach.get(k), self.clear_sq.get(k), self.out_sq.get(k)) else { return false };
        if inside && clear.sqrt() * h > self.margin + 2.3 * h {
            return true;
        }
        if !inside && out.sqrt() * h > 2.3 * h {
            return false;
        }
        let v = Vector2::new(p[0], p[1]);
        let winding: i32 = self.outline.iter().map(|pl| pl.winding_number(v)).sum();
        winding != 0 && self.outline.iter().all(|pl| pl.closest_point(v, 1e-9).is_none_or(|c| c.distance >= self.margin))
    }

    /// Whether the grid alone shows the cutter's centre may stand at cell `k`.
    fn surely_stands(&self, k: usize) -> bool {
        let h = self.g.h;
        self.in_reach.get(k).copied().unwrap_or(false) && self.clear_sq.get(k).is_some_and(|c| c.sqrt() * h > self.margin + 2.3 * h)
    }

    /// The uncut cells the cutter passes over moving from `a` to `b`, cleared when `cut`.
    fn sweep(&mut self, a: [f64; 2], b: [f64; 2], cut: bool) -> usize {
        let g = self.g;
        let Some((j0, j1)) = g.rows(a[1].min(b[1]) - self.r, a[1].max(b[1]) + self.r) else { return 0 };
        let mut count = 0;
        for j in j0..=j1 {
            let Some((lo, hi)) = capsule_span(a, b, self.r, g.row_y(j)) else { continue };
            let Some((i0, i1)) = g.columns(lo, hi) else { continue };
            let base = j * g.nx;
            if let Some(cells) = self.material.get_mut(base + i0..=base + i1) {
                if !cut {
                    count += cells.iter().map(|&c| usize::from(c)).sum::<usize>();
                    continue;
                }
                for (i, c) in cells.iter_mut().enumerate() {
                    if *c == 1 {
                        *c = 0;
                        count += 1;
                        if let (Some(cj), Some(ci)) = (j.checked_div(self.cc), (i0 + i).checked_div(self.cc)) {
                            let kc = cj * self.cnx + ci;
                            if let Some(n) = self.any.get_mut(kc) {
                                *n = n.saturating_sub(1);
                            }
                            if self.target.get(base + i0 + i).copied().unwrap_or(false)
                                && let Some(n) = self.want.get_mut(kc)
                            {
                                *n = n.saturating_sub(1);
                            }
                        }
                    }
                }
            }
        }
        count
    }

    /// The width of the bite moving from `a` to `b`: area newly cut per millimetre moved.
    fn bite(&mut self, a: [f64; 2], b: [f64; 2]) -> f64 {
        let len = hypot(b[0] - a[0], b[1] - a[1]).max(1e-9);
        self.sweep(a, b, false) as f64 * self.g.h * self.g.h / len
    }

    /// Clears every cell within `radius` of `c`.
    fn clear_disc(&mut self, c: [f64; 2], radius: f64) {
        let saved = self.r;
        self.r = radius;
        self.sweep(c, c, true);
        self.r = saved;
    }

    /// The direction `turn` radians from `heading` towards the material.
    fn turned(&self, heading: [f64; 2], turn: f64) -> [f64; 2] {
        let a = -self.side * turn;
        let (s, c) = (sin(a), cos(a));
        [heading[0] * c - heading[1] * s, heading[0] * s + heading[1] * c]
    }

    /// Walks along the material's edge from `start`, heading `heading`, until it runs out of
    /// material or can't go on without biting too much. Returns the points cut through and the
    /// area cut (mm²).
    fn walk(&mut self, start: [f64; 2], heading: [f64; 2], first_turn: f64) -> Result<(Vec<[f64; 2]>, f64)> {
        let mut at = start;
        let mut heading = heading;
        let mut points = Vec::new();
        let mut kept = 0;
        let mut area = 0.0;
        let mut air = 0.0;
        let mut widest = first_turn;
        let air_limit = 2.0 * self.r;
        let quiet = 0.1 * self.load;
        let coarse = std::f64::consts::PI / 12.0;
        loop {
            self.steps += 1;
            if self.steps > MAX_MOVES {
                return Err(MachiningError::Invalid(format!("adaptive clearing needs more than {MAX_MOVES} steps: use a larger load width or tool")));
            }
            // From the most into the material to the least: the first turn that bites no wider
            // than the load, refined between it and the turn before.
            let ok = |pl: &mut Self, turn: f64| -> Option<([f64; 2], f64)> {
                let d = pl.turned(heading, turn);
                let to = [at[0] + d[0] * pl.step, at[1] + d[1] * pl.step];
                if !pl.may_stand(to) {
                    return None;
                }
                let w = pl.bite(at, to);
                (w <= 0.9 * pl.load).then_some((to, w))
            };
            let mut found: Option<(f64, [f64; 2], f64)> = None;
            let mut turn = widest;
            let mut before: Option<f64> = None;
            while turn >= -widest - 1e-9 {
                if let Some((to, w)) = ok(self, turn) {
                    found = Some((turn, to, w));
                    break;
                }
                before = Some(turn);
                turn -= coarse;
            }
            if found.is_none() {
                // Hemmed in: try turning further, back the way it came.
                let mut t = turn;
                while t >= -std::f64::consts::PI - 1e-9 {
                    if let Some((to, w)) = ok(self, t) {
                        found = Some((t, to, w));
                        break;
                    }
                    before = Some(t);
                    t -= coarse;
                }
            }
            let Some((mut good, mut to, mut w)) = found else {
                break;
            };
            if let Some(mut bad) = before {
                for _ in 0..6 {
                    let mid = (good + bad) / 2.0;
                    match ok(self, mid) {
                        Some((t, wm)) => {
                            good = mid;
                            to = t;
                            w = wm;
                        }
                        None => bad = mid,
                    }
                }
            } else {
                // Even the turn furthest into the material bites less than the load: the edge has
                // fallen away. Take the turn that bites most.
                let mut t = turn - coarse;
                while t >= -widest - 1e-9 {
                    if let Some((tt, wt)) = ok(self, t)
                        && wt > w + 1e-12
                    {
                        to = tt;
                        w = wt;
                    }
                    t -= coarse;
                }
            }
            let cut = self.sweep(at, to, true) as f64 * self.g.h * self.g.h;
            area += cut;
            heading = [(to[0] - at[0]) / self.step, (to[1] - at[1]) / self.step];
            at = to;
            points.push(to);
            if w < quiet {
                air += self.step;
                if air > air_limit {
                    break;
                }
            } else {
                air = 0.0;
                kept = points.len();
            }
            widest = std::f64::consts::FRAC_PI_2;
        }
        points.truncate(kept);
        Ok((points, area))
    }

    /// The nearest uncut cell to `p` within `reach` mm.
    fn nearest_material(&self, p: [f64; 2], reach: f64) -> Option<[f64; 2]> {
        let g = self.g;
        let (j0, j1) = g.rows(p[1] - reach, p[1] + reach)?;
        let (i0, i1) = g.columns(p[0] - reach, p[0] + reach)?;
        let mut best: Option<([f64; 2], f64)> = None;
        for j in j0..=j1 {
            for i in i0..=i1 {
                let k = j * g.nx + i;
                if self.material.get(k).copied() == Some(1) && self.target.get(k).copied().unwrap_or(false) {
                    let c = g.centre(k);
                    let d = hypot(c[0] - p[0], c[1] - p[1]);
                    if best.is_none_or(|b| d < b.1) {
                        best = Some((c, d));
                    }
                }
            }
        }
        best.map(|b| b.0)
    }

    /// Whether the cutter's centre stays where it may all the way straight from `a` to `b`.
    fn inside_way(&self, a: [f64; 2], b: [f64; 2]) -> bool {
        let len = hypot(b[0] - a[0], b[1] - a[1]);
        let n = (len / (self.step / 2.0)).ceil().clamp(1.0, 1e7) as usize;
        (0..=n).all(|k| {
            let t = k as f64 / n as f64;
            self.may_stand([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
        })
    }

    /// Whether the cutter can move straight from `a` to `b` at the cutting depth: its centre stays
    /// where it may, and it cuts no more than scraps on the way.
    fn clear_way(&mut self, a: [f64; 2], b: [f64; 2]) -> bool {
        let len = hypot(b[0] - a[0], b[1] - a[1]);
        let n = (len / (self.step / 2.0)).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            if !self.may_stand([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]) {
                return false;
            }
        }
        self.sweep(a, b, false) as f64 * self.g.h * self.g.h <= 0.1 * self.load * len.max(self.step)
    }

    /// A way through cleared space from `from` to the nearest spot next to material, with the spot,
    /// searched on the coarse grid. `None` when no such spot is reachable in cleared space.
    fn find_next(&self, from: [f64; 2], c: &Coarse, material_sq: &[f64], target_sq: &[f64], tried: &[bool]) -> Option<(Vec<[f64; 2]>, [f64; 2])> {
        let g = c.g;
        let start = g.cell(from)?;
        let mut parent = vec![u32::MAX; g.len()];
        let mut queue = std::collections::VecDeque::new();
        *parent.get_mut(start)? = start as u32;
        queue.push_back(start);
        let mut goal = None;
        while let Some(k) = queue.pop_front() {
            if k != start && c.near(self, target_sq, k) && !tried.get(k).copied().unwrap_or(true) {
                goal = Some(k);
                break;
            }
            let (i, j) = ((k % g.nx) as isize, (k / g.nx) as isize);
            for (di, dj) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let (ni, nj) = (i + di, j + dj);
                if ni < 0 || nj < 0 || ni >= g.nx as isize || nj >= g.ny as isize {
                    continue;
                }
                let nk = nj as usize * g.nx + ni as usize;
                if parent.get(nk).copied() == Some(u32::MAX) && c.free(self, material_sq, nk) {
                    if let Some(p) = parent.get_mut(nk) {
                        *p = k as u32;
                    }
                    queue.push_back(nk);
                }
            }
        }
        let goal = goal?;
        let mut cells = vec![goal];
        let mut k = goal;
        while k != start {
            k = *parent.get(k)? as usize;
            cells.push(k);
            if cells.len() > g.len() {
                return None;
            }
        }
        cells.reverse();
        let mut path: Vec<[f64; 2]> = vec![from];
        path.extend(cells.iter().skip(1).map(|&k| g.centre(k)));
        Some((path, g.centre(goal)))
    }

    /// Straightens a way found cell by cell into the fewest clear straight moves; `None` when a
    /// piece of it isn't clear at the cutting depth.
    fn straighten(&mut self, path: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 1 < path.len() {
            // Grow the reach while clear, then narrow down to the furthest clear point.
            let mut good = i;
            let mut jump = 1;
            let mut bad = path.len();
            while i + jump < path.len() {
                if self.clear_way(*path.get(i)?, *path.get(i + jump)?) {
                    good = i + jump;
                    jump *= 2;
                } else {
                    bad = i + jump;
                    break;
                }
            }
            while bad > good + 1 {
                let mid = (good + bad) / 2;
                if self.clear_way(*path.get(i)?, *path.get(mid)?) {
                    good = mid;
                } else {
                    bad = mid;
                }
            }
            if good == i {
                return None;
            }
            out.push(*path.get(good)?);
            i = good;
        }
        Some(out)
    }

    /// Where to enter next: the spot with the most room around it whose cutter would sit over
    /// material still wanted, and the helix radius that fits there.
    fn entry(&self, c: &Coarse, target_sq: &[f64]) -> Option<([f64; 2], f64)> {
        let reach_sq = sq((self.r + 0.71 * c.g.h) / c.g.h);
        let (k, clear) = (0..c.g.len())
            .filter(|&k| c.stands.get(k).copied().unwrap_or(false) && target_sq.get(k).is_some_and(|d| *d <= reach_sq))
            .filter_map(|k| c.clear.get(k).map(|cl| (k, *cl)))
            .fold(None, |best: Option<(usize, f64)>, x| if best.is_none_or(|b| x.1 > b.1) { Some(x) } else { best })?;
        let room = clear - self.margin - 2.3 * self.g.h;
        let radius = (0.9 * self.r).min(room);
        Some((c.g.centre(k), if radius >= 0.1 * self.r { radius } else { 0.0 }))
    }
}

/// A coarser grid over the fine one for finding where to go next: each coarse cell is `c` fine
/// cells square, holds material if any of its fine cells does, and may hold the cutter's centre
/// only if all its fine cells surely may. Distances measured on it are allowed a cell's
/// half-diagonal of slack.
struct Coarse {
    g: Grid,
    c: usize,
    /// Whether the cutter's centre surely may stand anywhere in the cell.
    stands: Vec<bool>,
    /// Room round the cell's centre to the edge of where the centre may go (mm).
    clear: Vec<f64>,
}

impl Coarse {
    fn new(pl: &Planner, c: usize) -> Self {
        let f = pl.g;
        let g = Grid { x0: f.x0, y0: f.y0, h: f.h * c as f64, nx: f.nx.div_ceil(c), ny: f.ny.div_ceil(c) };
        let mut stands = vec![true; g.len()];
        for k in 0..f.len() {
            let (i, j) = (k % f.nx / c, k / f.nx / c);
            if !pl.surely_stands(k)
                && let Some(s) = stands.get_mut(j * g.nx + i)
            {
                *s = false;
            }
        }
        // Cells that run off the fine grid's edge can't hold the centre.
        for (kc, s) in stands.iter_mut().enumerate() {
            let (i, j) = (kc % g.nx, kc / g.nx);
            if (i + 1) * c > f.nx || (j + 1) * c > f.ny {
                *s = false;
            }
        }
        let clear = (0..g.len()).map(|kc| f.cell(g.centre(kc)).and_then(|k| pl.clear_sq.get(k)).map_or(0.0, |d| d.sqrt() * f.h)).collect();
        Coarse { g, c, stands, clear }
    }

    /// Starts the planner's counts of material per coarse cell.
    fn count(&self, pl: &mut Planner) {
        let f = pl.g;
        pl.cc = self.c;
        pl.cnx = self.g.nx;
        pl.any = vec![0; self.g.len()];
        pl.want = vec![0; self.g.len()];
        for (k, m) in pl.material.iter().enumerate() {
            if *m == 1 {
                let kc = (k / f.nx / self.c) * self.g.nx + k % f.nx / self.c;
                if let Some(n) = pl.any.get_mut(kc) {
                    *n += 1;
                }
                if pl.target.get(k).copied().unwrap_or(false)
                    && let Some(n) = pl.want.get_mut(kc)
                {
                    *n += 1;
                }
            }
        }
    }

    /// The coarse cells holding material still uncut, and holding material still wanted.
    fn occupancy(&self, pl: &Planner) -> (Vec<bool>, Vec<bool>) {
        (pl.any.iter().map(|n| *n > 0).collect(), pl.want.iter().map(|n| *n > 0).collect())
    }

    /// Whether the cutter at cell `k`'s centre is surely clear of all material.
    fn free(&self, pl: &Planner, material_sq: &[f64], k: usize) -> bool {
        self.stands.get(k).copied().unwrap_or(false) && material_sq.get(k).is_some_and(|d| d.sqrt() * self.g.h - 0.71 * self.g.h > pl.r)
    }

    /// Whether wanted material lies close enough to cell `k` for a walk from there to reach it.
    fn near(&self, pl: &Planner, target_sq: &[f64], k: usize) -> bool {
        target_sq.get(k).is_some_and(|d| d.sqrt() * self.g.h <= pl.r + 1.5 * pl.step + 0.71 * self.g.h)
    }
}

/// Points dropped from a run of straight moves where the run stays within `tol` of them.
fn merge(points: &[[f64; 2]], from: [f64; 2], tol: f64) -> Vec<[f64; 2]> {
    let mut all = Vec::with_capacity(points.len() + 1);
    all.push(from);
    all.extend_from_slice(points);
    let n = all.len();
    if n <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (all[a], all[b]);
        let len = hypot(pb[0] - pa[0], pb[1] - pa[1]);
        let (mut far, mut at) = (0.0, a);
        for (k, p) in all.iter().enumerate().take(b).skip(a + 1) {
            let d = if len < 1e-12 {
                hypot(p[0] - pa[0], p[1] - pa[1])
            } else {
                ((pb[0] - pa[0]) * (pa[1] - p[1]) - (pa[0] - p[0]) * (pb[1] - pa[1])).abs() / len
            };
            if d > far {
                far = d;
                at = k;
            }
        }
        if far > tol {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    all.iter().zip(&keep).skip(1).filter(|(_, k)| **k).map(|(p, _)| *p).collect()
}

/// The region a plan clears: outlines anticlockwise, the islands in them clockwise.
pub(super) enum Area<'a> {
    /// Walls, the cutter kept off them.
    Walls(Vec<Polyline<f64>>),
    /// Outlines of where the cutter's centre may go, a distance inside the furthest it can.
    Centres(&'a dyn Fn(f64) -> Vec<Polyline<f64>>),
}

/// Plans the clearing of `area` for a cutter of radius `r` leaving `leave`.
pub(super) fn plan(area: &Area<'_>, r: f64, leave: f64, load: f64, direction: Direction) -> Result<Vec<Step>> {
    let from_walls = matches!(area, Area::Walls(_));
    // The outlines `distance` inside the walls.
    let within = |distance: f64| -> Vec<Polyline<f64>> {
        match area {
            Area::Walls(plines) => {
                let shape = Shape::from_plines(plines.clone()).parallel_offset(distance, &ShapeOffsetOptions::new());
                shape.ccw_plines.into_iter().chain(shape.cw_plines).map(|ip| ip.polyline).collect()
            }
            Area::Centres(inside) => inside((distance - r - leave).max(0.0)),
        }
    };
    let outline: Vec<Polyline<f64>> =
        within(r + leave).into_iter().filter(|pl| pl.is_closed() && pl.vertex_count() >= 2 && pl.area().abs() > 1e-9).collect();
    if outline.is_empty() {
        return Err(MachiningError::Invalid(format!("a {:.3} mm tool doesn't fit inside this area", 2.0 * r)));
    }
    if outline.len() > MAX_RINGS {
        return Err(MachiningError::Invalid(format!("the area splits into more than {MAX_RINGS} parts")));
    }

    // The grid: fine enough to see a tenth of the load, and a 24th of the tool.
    let wall: Vec<Vec<[f64; 2]>> = if let Area::Walls(plines) = area { plines } else { &outline }.iter().map(|pl| flatten(pl, 0.005)).collect();
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in wall.iter().flatten() {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    if !(x1 > x0 && y1 > y0) {
        return Err(MachiningError::Invalid("the area has no size".into()));
    }
    if !from_walls {
        (x0, y0, x1, y1) = (x0 - r, y0 - r, x1 + r, y1 + r);
    }
    let mut h = (2.0 * r / 24.0).min(load / 6.0);
    let size = (x1 - x0 + 4.0 * h) * (y1 - y0 + 4.0 * h);
    if size / (h * h) > MAX_CELLS as f64 {
        h = (size / MAX_CELLS as f64).sqrt() * 1.01;
    }
    if !(h > 1e-4 && h <= r / 6.0) {
        return Err(MachiningError::Invalid("the area is too big to plan for this small a tool: use a larger tool, or clear it in parts".into()));
    }
    let g = Grid { x0: x0 - 2.0 * h, y0: y0 - 2.0 * h, h, nx: ((x1 - x0) / h).ceil() as usize + 5, ny: ((y1 - y0) / h).ceil() as usize + 5 };
    if g.len() > MAX_CELLS + MAX_CELLS / 10 {
        return Err(MachiningError::Invalid("the area is too big to plan".into()));
    }

    let reach_pts: Vec<Vec<[f64; 2]>> = outline.iter().map(|pl| flatten(pl, h / 8.0)).collect();
    let in_reach = fill(&g, &reach_pts);
    let outside: Vec<bool> = in_reach.iter().map(|b| !b).collect();
    let clear_sq = distance_sq(&g, &outside);
    let out_sq = distance_sq(&g, &in_reach);
    // Material: inside the walls less the stock to leave, and within a cell of the cutter's reach
    // from the allowed centres the grid holds (which may stop up to a cell short of the outline).
    let kept: Vec<Vec<[f64; 2]>> = if let Area::Walls(plines) = area
        && leave > 0.0
    {
        let shape = Shape::from_plines(plines.clone()).parallel_offset(leave, &ShapeOffsetOptions::new());
        shape.ccw_plines.iter().chain(shape.cw_plines.iter()).map(|ip| flatten(&ip.polyline, h / 8.0)).collect()
    } else {
        wall.clone()
    };
    let inside = if from_walls { fill(&g, &kept) } else { vec![true; g.len()] };
    let material: Vec<u8> = out_sq.iter().zip(&inside).map(|(d, i)| u8::from(*i && *d <= sq(r / h + 1.5))).collect();
    let edge: Vec<bool> = material.iter().map(|m| *m == 0).collect();
    let band = load;
    let target: Vec<bool> = distance_sq(&g, &edge).iter().map(|d| *d > sq(band / h)).collect();
    let step = (2.0 * r / 8.0).max(2.0 * h);
    let mut pl = Planner {
        g,
        r,
        step,
        load,
        margin: sq(step) / (8.0 * (r + leave)) + MERGE_TOLERANCE + 1e-4,
        target,
        cc: 0,
        cnx: 0,
        any: Vec::new(),
        want: Vec::new(),
        material,
        in_reach,
        clear_sq,
        out_sq,
        outline: outline.clone(),
        side: if direction == Direction::Climb { 1.0 } else { -1.0 },
        steps: 0,
    };

    let mut steps: Vec<Step> = Vec::new();
    let mut at: Option<[f64; 2]> = None;
    let scraps = 3.0 * 0.1 * load * step;
    // Spots a walk started from and found only scraps; not tried again.
    // The coarse grid: cells about an eighth of the tool across.
    let coarse = Coarse::new(&pl, (step / h).floor().max(1.0) as usize);
    coarse.count(&mut pl);
    let mut tried = vec![false; coarse.g.len()];
    // Material an entry was made for but no walk from it could reach; the rings round the walls take it.
    let mut barren = vec![false; coarse.g.len()];
    for _ in 0..MAX_WALKS {
        let (remaining, mut wanted) = coarse.occupancy(&pl);
        wanted.iter_mut().zip(&barren).for_each(|(w, b)| *w &= !b);
        if !wanted.iter().any(|&m| m) {
            break;
        }
        let material_sq = distance_sq(&coarse.g, &remaining);
        let target_sq = distance_sq(&coarse.g, &wanted);
        // Next to material through cleared space, else over the top, else a new entry.
        let next = at.and_then(|a| pl.find_next(a, &coarse, &material_sq, &target_sq, &tried));
        let mark = steps.len();
        let snapshot = (pl.material.clone(), pl.any.clone(), pl.want.clone());
        let mut entered = false;
        let (start, heading, turn) = if let (Some((way, spot)), Some(a)) = (next, at) {
            match pl.straighten(&way) {
                Some(moves) => steps.push(Step::Cut(merge(&moves, a, MERGE_TOLERANCE))),
                None => steps.push(Step::Hop { to: spot, clear: true, low: pl.inside_way(a, spot) }),
            }
            let towards = pl.nearest_material(spot, r + 2.0 * step).unwrap_or([spot[0] + 1.0, spot[1]]);
            let n = hypot(towards[0] - spot[0], towards[1] - spot[1]).max(1e-9);
            let n = [(towards[0] - spot[0]) / n, (towards[1] - spot[1]) / n];
            // Material on the cutter's right when climbing: head a quarter turn from it.
            (spot, pl.turned(n, -std::f64::consts::FRAC_PI_2), std::f64::consts::FRAC_PI_2)
        } else {
            // A spot next to material reached over the top, if cleared space has any.
            let here = at.unwrap_or([g.x0, g.y0]);
            let spot = (0..coarse.g.len())
                .filter(|&k| !tried.get(k).copied().unwrap_or(true) && coarse.free(&pl, &material_sq, k) && coarse.near(&pl, &target_sq, k))
                .map(|k| coarse.g.centre(k))
                .fold(None, |best: Option<([f64; 2], f64)>, c| {
                    let d = hypot(c[0] - here[0], c[1] - here[1]);
                    if best.is_none_or(|b| d < b.1) { Some((c, d)) } else { best }
                })
                .map(|b| b.0);
            if let Some(spot) = spot {
                steps.push(Step::Hop { to: spot, clear: true, low: at.is_some_and(|a| pl.inside_way(a, spot)) });
                let towards = pl.nearest_material(spot, r + 2.0 * step).unwrap_or([spot[0] + 1.0, spot[1]]);
                let n = hypot(towards[0] - spot[0], towards[1] - spot[1]).max(1e-9);
                let n = [(towards[0] - spot[0]) / n, (towards[1] - spot[1]) / n];
                (spot, pl.turned(n, -std::f64::consts::FRAC_PI_2), std::f64::consts::FRAC_PI_2)
            } else if let Some((centre, radius)) = pl.entry(&coarse, &target_sq) {
                steps.push(Step::Enter { centre, radius });
                entered = true;
                pl.clear_disc(centre, radius + r);
                let start = [centre[0] + radius, centre[1]];
                if radius > 0.0 { (start, [0.0, pl.side], std::f64::consts::FRAC_PI_2) } else { (start, [1.0, 0.0], std::f64::consts::PI) }
            } else {
                break;
            }
        };
        let (points, area) = pl.walk(start, heading, turn)?;
        if area < scraps {
            // Only scraps from here: don't start here again, and unless it was an entry (which
            // did cut), take the way here and the walk back out of the plan.
            let cg = coarse.g;
            if let Some((j0, j1)) = cg.rows(start[1] - step, start[1] + step)
                && let Some((i0, i1)) = cg.columns(start[0] - step, start[0] + step)
            {
                for j in j0..=j1 {
                    if let Some(row) = tried.get_mut(j * cg.nx + i0..=j * cg.nx + i1) {
                        row.fill(true);
                    }
                }
            }
            if let Some(k) = cg.cell(start)
                && let Some(t) = tried.get_mut(k)
            {
                *t = true;
            }
            if entered {
                let spread = r + 2.0 * step;
                for (k, b) in barren.iter_mut().enumerate() {
                    let c = cg.centre(k);
                    *b |= hypot(c[0] - start[0], c[1] - start[1]) <= spread;
                }
            } else {
                (pl.material, pl.any, pl.want) = snapshot;
                steps.truncate(mark);
                continue;
            }
        }
        let end = points.last().copied().unwrap_or(start);
        if !points.is_empty() {
            steps.push(Step::Cut(merge(&points, start, MERGE_TOLERANCE)));
        }
        at = Some(end);
    }

    // Round each wall and island. Where that would bite wider than the load (corners the walks
    // couldn't reach into), first go round rings a load width further in, outermost last.
    let ring_set = |distance: f64| -> Vec<Polyline<f64>> {
        let mut rings: Vec<Polyline<f64>> =
            within(distance).into_iter().filter(|pl| pl.is_closed() && pl.vertex_count() >= 2 && pl.area().abs() > 1e-9).collect();
        if direction == Direction::Conventional {
            for ring in &mut rings {
                ring.invert_direction_mut();
            }
        }
        rings
    };
    let base = ring_set(r + leave);
    // Where the walks left the strip along the walls thicker than a load, first go round rings a
    // load further in, innermost first.
    let saved = (pl.material.clone(), pl.any.clone(), pl.want.clone());
    let widest = cut_rings(&mut pl, base.clone(), &mut None, &mut Vec::new());
    (pl.material, pl.any, pl.want) = saved;
    if widest > 1.2 * load {
        let extra = ((widest / load).ceil() - 1.0).clamp(1.0, 20.0) as usize;
        for m in (1..=extra).rev() {
            cut_rings(&mut pl, ring_set(r + leave + m as f64 * load), &mut at, &mut steps);
        }
    }
    cut_rings(&mut pl, base, &mut at, &mut steps);
    Ok(steps)
}

/// Plans one pass round each of `rings`, nearest first, cutting the grid as it goes; a ring that
/// bites wider than one and a half loads is cut in stepdown passes. Returns the widest bite.
fn cut_rings(pl: &mut Planner, mut rings: Vec<Polyline<f64>>, at: &mut Option<[f64; 2]>, steps: &mut Vec<Step>) -> f64 {
    let h = pl.g.h;
    let mut widest_all: f64 = 0.0;
    while !rings.is_empty() {
        let here = at.unwrap_or([0.0, 0.0]);
        let (pick, start, _) = rings
            .iter()
            .enumerate()
            .flat_map(|(k, ring)| ring.iter_vertexes().enumerate().map(move |(i, v)| (k, i, hypot(v.x - here[0], v.y - here[1]))))
            .fold((0, 0, f64::INFINITY), |best, c| if c.2 < best.2 { c } else { best });
        let ring = rings.swap_remove(pick);
        let v: Vec<_> = ring.iter_vertexes().collect();
        let segs: Vec<Seg> =
            (0..v.len()).filter_map(|i| Some(Seg::new(*v.get((start + i) % v.len())?, *v.get((start + i + 1) % v.len())?))).collect();
        let Some(first) = segs.first().map(|s| s.from) else { continue };
        let mut widest: f64 = 0.0;
        let mut prev = first;
        for s in &segs {
            let n = (s.length / pl.step).ceil().clamp(1.0, 1e6) as usize;
            for k in 1..=n {
                let p = s.at(s.length * k as f64 / n as f64);
                let len = hypot(p[0] - prev[0], p[1] - prev[1]).max(1e-9);
                widest = widest.max(pl.sweep(prev, p, true) as f64 * h * h / len);
                prev = p;
            }
        }
        widest_all = widest_all.max(widest);
        let deep = widest > 1.5 * pl.load;
        // A wall ring lies on the reach outline itself: check the way to just inside it.
        let joins = at.is_some_and(|a| {
            let gap = hypot(a[0] - first[0], a[1] - first[1]);
            let t = if gap > 0.0 { (4.0 * pl.margin / gap).min(1.0) } else { 1.0 };
            let near = [first[0] + (a[0] - first[0]) * t, first[1] + (a[1] - first[1]) * t];
            !deep && (gap <= 4.0 * pl.margin || pl.clear_way(a, near))
        });
        let low = at.is_some_and(|a| pl.inside_way(a, first));
        steps.push(if joins { Step::Cut(vec![first]) } else { Step::Hop { to: first, clear: false, low } });
        steps.push(Step::Ring { segs, deep });
        *at = Some(first);
    }
    widest_all
}

/// The adaptive clearing toolpath inside `outer` (the floor's outline), leaving `islands`, from
/// the stock top at `stock_top` down to the floor plus the bottom offset, in levels no deeper
/// than the level depth.
pub fn adaptive(outer: &Profile, islands: &[Profile], a: &Adaptive, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    outer.validate()?;
    if islands.len() > MAX_ISLANDS {
        return Err(MachiningError::Invalid(format!("adaptive clearing can leave at most {MAX_ISLANDS} islands")));
    }
    for island in islands {
        island.validate()?;
    }
    a.validate()?;
    tool.validate()?;
    if matches!(tool.shape, ToolShape::Drill { .. } | ToolShape::VBit { .. }) {
        return Err(MachiningError::Invalid("adaptive clearing cuts sideways: choose an end mill".into()));
    }
    let d = tool.diameter;
    let load = if a.load == 0.0 { DEFAULT_LOAD * d } else { a.load };
    if load < MIN_LOAD * d - 1e-9 || load > MAX_LOAD * d + 1e-9 {
        return Err(MachiningError::Invalid(format!(
            "the load width must be between {:.3} and {:.3} mm for a {d:.3} mm tool (wider bites: use a pocket)",
            MIN_LOAD * d,
            MAX_LOAD * d
        )));
    }
    let (bottom, _) = cut_depths(outer.z + a.bottom_offset, tool, stock_top, &Stepdown::default())?;
    let mut chosen = a.clone();
    chosen.upgrade();
    let level = chosen.stepdown.step(stock_top - bottom, (2.0 * d).min(tool.flute_length));
    if level > tool.flute_length + 1e-9 {
        return Err(MachiningError::Invalid(format!("the level depth ({level:.2} mm) is more than the tool's {:.2} mm flutes", tool.flute_length)));
    }
    let depths = pass_depths(stock_top, bottom, level)?;

    let mut plines = vec![outer.anticlockwise_pline()];
    for island in islands {
        let mut pl = island.anticlockwise_pline();
        pl.invert_direction_mut();
        plines.push(pl);
    }
    let r = d / 2.0;
    let steps = plan(&Area::Walls(plines), r, a.stock_to_leave, load, a.direction)?;

    let heights = Heights::new(stock_top, a.clearance);
    let mut b = Builder::new();
    let mut above = stock_top;
    for &z in &depths {
        cut_level(&mut b, &steps, above, z, a.direction, heights, tool)?;
        above = z;
    }
    b.finish(heights, depths.len())
}

/// Cuts a plan at the level `z`; everything it covers is already cleared down to `above`.
pub(super) fn cut_level(b: &mut Builder, steps: &[Step], above: f64, z: f64, direction: Direction, heights: Heights, tool: &Tool) -> Result<()> {
    let Heights { clear, lift } = heights;
    let feed = tool.cutting.feed;
    let plunge = tool.cutting.plunge_feed;
    let pitch = tool.cutting.stepdown;
    let anticlockwise = direction == Direction::Climb;
    // Over the top to `p`, down to just above `above` (cleared), then plunge to `z`.
    // Up to `travel` (no lower than the cutter is), over to `p`, down to `drop`, plunge to `z`.
    let hop = |b: &mut Builder, p: [f64; 2], travel: f64, drop: f64, z: f64| -> Result<()> {
        let height = match b.at {
            None => {
                b.rapid([p[0], p[1], clear])?;
                clear
            }
            Some(at) => {
                let height = at[2].max(travel);
                if at[2] < height {
                    b.rapid([at[0], at[1], height])?;
                }
                b.rapid([p[0], p[1], height])?;
                height
            }
        };
        let drop = drop.min(height);
        if drop < height {
            b.rapid([p[0], p[1], drop])?;
        }
        if z < drop {
            b.line([p[0], p[1], z], plunge)?;
        }
        Ok(())
    };
    for step in steps {
        match step {
            Step::Enter { centre, radius } => {
                let (c, rad) = (*centre, *radius);
                if rad <= 0.0 {
                    hop(b, c, lift, above + 0.5, z)?;
                    continue;
                }
                hop(b, [c[0] + rad, c[1]], lift, above + 0.5, above)?;
                let turns = ((above - z) / pitch - 1e-9).ceil().max(1.0);
                if turns > MAX_PASSES as f64 {
                    return Err(MachiningError::Invalid(format!("an entry needs more than {MAX_PASSES} turns")));
                }
                let halves = 2 * turns as usize;
                let dz = (above - z) / halves as f64;
                let half = std::f64::consts::PI * rad;
                let mut side = 1.0;
                for i in 1..=halves + 2 {
                    side = -side;
                    let zi = if i >= halves { z } else { above - dz * i as f64 };
                    let to = [c[0] + side * rad, c[1], zi];
                    let fall = b.at.map_or(0.0, |p| p[2] - zi);
                    b.push(Move::Arc { to, centre: c, anticlockwise, feed }, hypot(half, fall))?;
                }
            }
            Step::Cut(points) => {
                for p in points {
                    b.line([p[0], p[1], z], feed)?;
                }
            }
            Step::Hop { to, clear: fast, low } => {
                let travel = if *low { (above + 0.5).min(lift) } else { lift };
                let drop = if *fast { z + 0.5 } else { above + 0.5 };
                hop(b, *to, travel, drop, z)?;
            }
            Step::Ring { segs, deep } => {
                if *deep {
                    let Some(first) = segs.first().map(|s| s.from) else { continue };
                    hop(b, first, lift, above + 0.5, above)?;
                    for sub in pass_depths(above, z, pitch)? {
                        b.line([first[0], first[1], sub], plunge)?;
                        cut_round(b, segs, &[], sub, sub, feed, plunge)?;
                    }
                } else {
                    cut_round(b, segs, &[], z, z, feed, plunge)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Vertex;
    use crate::toolpath::preview;
    use crate::tools::Library;

    fn tool() -> Tool {
        // The starter kit's 3.175 mm flat end mill: 12 mm flutes, 1 mm stepdown.
        Library::starter().tools.first().cloned().expect("starter tool")
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Profile {
        let v = |x, y| Vertex { x, y, bulge: 0.0 };
        Profile { z: 0.0, vertices: vec![v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1)] }
    }

    /// Distance from `p` to the box [x0, y0, x1, y1] (0 inside).
    fn to_box(p: [f64; 2], b: [f64; 4]) -> f64 {
        hypot((b[0] - p[0]).max(p[0] - b[2]).max(0.0), (b[1] - p[1]).max(p[1] - b[3]).max(0.0))
    }

    /// What cutting `path` does to a fine height map of the floor `outer` less the `islands`
    /// (boxes), starting at `top`.
    struct Sim {
        /// The widest bite (area cut per mm, over pieces of at most 0.5 mm) of a straight cut
        /// taking more than `shallow` mm of depth.
        widest: f64,
        /// The widest bite of a cut no deeper than `shallow`.
        widest_shallow: f64,
        /// Floor points the cutter could reach but left material on.
        missed: Vec<[f64; 2]>,
        /// The closest the cutter's centre came to a wall or island.
        closest_wall: f64,
        /// Rapid moves that ran the cutter into material.
        crashes: usize,
    }

    fn simulate(path: &Toolpath, r: f64, leave: f64, outer: [f64; 4], islands: &[[f64; 4]], top: f64, shallow: f64) -> Sim {
        let h = 0.05;
        let nx = ((outer[2] - outer[0]) / h).ceil() as usize;
        let ny = ((outer[3] - outer[1]) / h).ceil() as usize;
        let centre = |i: usize, j: usize| [outer[0] + (i as f64 + 0.5) * h, outer[1] + (j as f64 + 0.5) * h];
        let mut height = vec![top; nx * ny];
        let floor = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        // The cutter at height `z` moving from `a` to `b`: the area cut and its deepest bite.
        let cut = |height: &mut [f64], a: [f64; 2], b: [f64; 2], z: f64| -> (f64, f64) {
            let (lx, ly) = ((a[0].min(b[0]) - r - outer[0]) / h, (a[1].min(b[1]) - r - outer[1]) / h);
            let (hx, hy) = ((a[0].max(b[0]) + r - outer[0]) / h, (a[1].max(b[1]) + r - outer[1]) / h);
            let len2 = (b[0] - a[0]) * (b[0] - a[0]) + (b[1] - a[1]) * (b[1] - a[1]);
            let (mut area, mut deepest) = (0.0, 0.0f64);
            for j in (ly.floor().max(0.0) as usize)..(hy.ceil().max(0.0) as usize).min(ny) {
                for i in (lx.floor().max(0.0) as usize)..(hx.ceil().max(0.0) as usize).min(nx) {
                    let q = centre(i, j);
                    let t = if len2 > 0.0 { (((q[0] - a[0]) * (b[0] - a[0]) + (q[1] - a[1]) * (b[1] - a[1])) / len2).clamp(0.0, 1.0) } else { 0.0 };
                    let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    let cell = &mut height[j * nx + i];
                    if hypot(q[0] - p[0], q[1] - p[1]) <= r && *cell > z + 1e-9 {
                        deepest = deepest.max(*cell - z);
                        area += h * h;
                        *cell = z;
                    }
                }
            }
            (area, deepest)
        };
        let (mut widest, mut widest_shallow) = (0.0f64, 0.0f64);
        let mut closest_wall = f64::INFINITY;
        let mut at: Option<[f64; 3]> = None;
        let mut crashes = 0;
        for m in &path.moves {
            let to = m.to();
            if let (Some(from), Move::Rapid { .. }) = (at, m) {
                let n = (hypot(to[0] - from[0], to[1] - from[1]) / 0.2).ceil().max(1.0) as usize;
                for k in 0..=n {
                    let t = k as f64 / n as f64;
                    let p = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
                    let z = from[2] + (to[2] - from[2]) * t;
                    if z >= top - 1e-9 {
                        continue;
                    }
                    let walls = to_box(p, [outer[0] + r, outer[1] + r, outer[2] - r, outer[3] - r]) > 1e-6;
                    let island = islands.iter().any(|b| to_box(p, *b) < r - 1e-6);
                    let (i0, j0) = (((p[0] - r - outer[0]) / h).floor().max(0.0) as usize, ((p[1] - r - outer[1]) / h).floor().max(0.0) as usize);
                    let (i1, j1) = ((((p[0] + r - outer[0]) / h).ceil().max(0.0)) as usize, (((p[1] + r - outer[1]) / h).ceil().max(0.0)) as usize);
                    let mut hit = walls || island;
                    for j in j0..j1.min(ny) {
                        for i in i0..i1.min(nx) {
                            let q = centre(i, j);
                            if hypot(q[0] - p[0], q[1] - p[1]) <= r - 0.06 && height[j * nx + i] > z + 1e-6 {
                                hit = true;
                            }
                        }
                    }
                    if hit {
                        crashes += 1;
                        break;
                    }
                }
            }
            if let (Some(from), false) = (at, matches!(m, Move::Rapid { .. })) {
                // The way it goes, arcs as fine chords; descending moves cut at their lower end.
                let mut pts = vec![[from[0], from[1]]];
                if let Move::Arc { .. } = m {
                    let one = Toolpath { moves: vec![Move::Rapid { to: from }, *m], ..Toolpath::default() };
                    pts.extend(
                        preview(&one, 0.002).into_iter().filter(|(rapid, _)| !rapid).flat_map(|(_, run)| run.into_iter().map(|p| [p[0], p[1]])),
                    );
                } else {
                    pts.push([to[0], to[1]]);
                }
                let flat = (from[2] - to[2]).abs() < 1e-9;
                for w in pts.windows(2) {
                    let len = hypot(w[1][0] - w[0][0], w[1][1] - w[0][1]);
                    let n = (len / 0.5).ceil().max(1.0) as usize;
                    for k in 0..n {
                        let a = [w[0][0] + (w[1][0] - w[0][0]) * k as f64 / n as f64, w[0][1] + (w[1][1] - w[0][1]) * k as f64 / n as f64];
                        let b =
                            [w[0][0] + (w[1][0] - w[0][0]) * (k + 1) as f64 / n as f64, w[0][1] + (w[1][1] - w[0][1]) * (k + 1) as f64 / n as f64];
                        let (area, deepest) = cut(&mut height, a, b, to[2].max(floor));
                        let piece = len / n as f64;
                        if flat && matches!(m, Move::Line { .. }) && piece > 0.05 {
                            if deepest > shallow + 1e-6 {
                                widest = widest.max(area / piece);
                            } else {
                                widest_shallow = widest_shallow.max(area / piece);
                            }
                        }
                        let wall = (b[0] - outer[0]).min(outer[2] - b[0]).min(b[1] - outer[1]).min(outer[3] - b[1]);
                        let island = islands.iter().map(|i| to_box(b, *i)).fold(f64::INFINITY, f64::min);
                        closest_wall = closest_wall.min(wall.min(island));
                    }
                }
            }
            at = Some(to);
        }
        // Reachable: within r of where the centre may go (r + leave in from the walls and off the
        // islands).
        let d = r + leave;
        let reach = [outer[0] + d, outer[1] + d, outer[2] - d, outer[3] - d];
        let mut missed = Vec::new();
        for j in 0..ny {
            for i in 0..nx {
                let q = centre(i, j);
                let in_island = islands.iter().any(|b| to_box(q, *b) < leave + 0.06);
                if height[j * nx + i] > floor + 1e-6 && !in_island && to_box(q, reach) < r - 0.06 {
                    missed.push(q);
                }
            }
        }
        Sim { widest, widest_shallow, missed, closest_wall, crashes }
    }

    #[test]
    fn adaptive_clears_a_box_without_wide_bites() {
        let t = tool();
        let r = t.diameter / 2.0;
        let path = adaptive(&rect(0.0, 0.0, 30.0, 20.0), &[], &Adaptive::default(), &t, 3.0).expect("adaptive");
        assert_eq!(path.passes, 1, "3 mm deep in one level of up to 6.35 mm");
        let load = DEFAULT_LOAD * t.diameter;
        let sim = simulate(&path, r, 0.0, [0.0, 0.0, 30.0, 20.0], &[], 3.0, t.cutting.stepdown);
        assert_eq!(sim.crashes, 0, "rapids into material");
        assert!(sim.missed.len() < 5, "{} floor points never cut: {:?}", sim.missed.len(), &sim.missed[..sim.missed.len().min(10)]);
        assert!(sim.widest <= 1.25 * load, "widest full-depth bite {:.3} mm for a {load:.3} mm load", sim.widest);
        assert!(sim.widest_shallow <= t.stepover_mm(), "stepdown passes bite {:.3} mm, over the tool's stepover", sim.widest_shallow);
        assert!(sim.closest_wall >= r - 1e-6, "the cutter's centre came within {} of a wall", sim.closest_wall);
        let lowest = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        assert!(lowest.abs() < 1e-9);
        assert_eq!(path.moves.last().map(|m| m.to()[2]), Some(8.0), "ends clear");
    }

    #[test]
    fn adaptive_leaves_islands_and_stock_and_cuts_in_levels() {
        let t = tool();
        let r = t.diameter / 2.0;
        let island = rect(12.0, 8.0, 20.0, 13.0);
        let a = Adaptive { stock_to_leave: 0.3, level_depth: 4.0, direction: Direction::Conventional, ..Adaptive::default() };
        let path = adaptive(&rect(0.0, 0.0, 32.0, 21.0), std::slice::from_ref(&island), &a, &t, 7.0).expect("adaptive");
        assert_eq!(path.passes, 2, "7 mm in levels of at most 4");
        // The same as a chosen pass depth, and three levels when asked for three.
        let chosen = Adaptive { level_depth: 0.0, stepdown: Stepdown { mode: crate::StepMode::Depth, passes: 0, depth: 4.0 }, ..a.clone() };
        assert_eq!(adaptive(&rect(0.0, 0.0, 32.0, 21.0), std::slice::from_ref(&island), &chosen, &t, 7.0).expect("4 mm").passes, 2);
        let three = Adaptive { level_depth: 0.0, stepdown: Stepdown { mode: crate::StepMode::Passes, passes: 3, depth: 0.0 }, ..a.clone() };
        assert_eq!(adaptive(&rect(0.0, 0.0, 32.0, 21.0), std::slice::from_ref(&island), &three, &t, 7.0).expect("3 levels").passes, 3);
        let sim = simulate(&path, r, 0.3, [0.0, 0.0, 32.0, 21.0], &[[12.0, 8.0, 20.0, 13.0]], 7.0, t.cutting.stepdown);
        assert_eq!(sim.crashes, 0, "rapids into material");
        let load = DEFAULT_LOAD * t.diameter;
        assert!(sim.widest <= 1.25 * load, "widest full-depth bite {:.3} mm for a {load:.3} mm load", sim.widest);
        assert!(sim.widest_shallow <= t.stepover_mm(), "{}", sim.widest_shallow);
        assert!(sim.closest_wall >= r + 0.3 - 1e-6, "{}", sim.closest_wall);
        assert!(sim.missed.len() < 5, "{} missed: {:?}", sim.missed.len(), &sim.missed[..sim.missed.len().min(10)]);
        // Every level is reached by a helix: arcs that descend.
        assert!(path.moves.iter().any(|m| matches!(m, Move::Arc { to, .. } if to[2] < 3.0 && to[2] > 0.0)));
    }

    #[test]
    fn adaptive_refuses_what_it_cannot_cut() {
        let t = tool();
        let lib = Library::starter();
        let drill = lib.tools.iter().find(|t| matches!(t.shape, ToolShape::Drill { .. })).cloned().expect("drill");
        let area = rect(0.0, 0.0, 30.0, 20.0);
        assert!(adaptive(&area, &[], &Adaptive::default(), &drill, 3.0).is_err(), "a drill can't clear sideways");
        assert!(adaptive(&area, &[], &Adaptive { load: 2.0, ..Adaptive::default() }, &t, 3.0).is_err(), "over half the tool");
        assert!(adaptive(&area, &[], &Adaptive { level_depth: 20.0, ..Adaptive::default() }, &t, 3.0).is_err(), "deeper than the flutes");
        assert!(adaptive(&rect(0.0, 0.0, 3.0, 3.0), &[], &Adaptive::default(), &t, 3.0).is_err(), "the tool doesn't fit");
        assert!(adaptive(&area, &[], &Adaptive::default(), &t, 30.0).is_err(), "30 mm deep, 12 mm flutes");
        for bad in [Adaptive { load: -1.0, ..Adaptive::default() }, Adaptive { level_depth: f64::NAN, ..Adaptive::default() }] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_distance_transform_is_exact() {
        let g = Grid { x0: 0.0, y0: 0.0, h: 1.0, nx: 9, ny: 7 };
        let mut on = vec![false; g.len()];
        on[3 * 9 + 4] = true;
        on[0] = true;
        let d = distance_sq(&g, &on);
        for (k, got) in d.iter().enumerate() {
            let (i, j) = ((k % 9) as f64, (k / 9) as f64);
            let want = ((i - 4.0) * (i - 4.0) + (j - 3.0) * (j - 3.0)).min(i * i + j * j);
            assert!((got - want).abs() < 1e-9, "cell {k}: {got} vs {want}");
        }
        assert!(distance_sq(&g, &vec![false; g.len()]).iter().all(|v| *v >= 1e19));
    }
}
