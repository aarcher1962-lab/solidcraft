//! 3D operations. Each strategy draws its pattern in plan; laying it over the [`Surface`] of the
//! body and the cutter gives the heights, so whatever the pattern, the cutter rests on the body
//! and never goes into it.
//!
//! - Clearing (adaptive, pocket) and the walls (contour, ramp) work in level layers: where the tip
//!   may be at a height is an outline round the grid's points, placed exactly between them.
//! - The rest drape lines, spirals, or rings of even distance along the surface.

use std::f64::consts::{PI, TAU};

use cad_geom::det::{atan, cos, hypot, sin};
use cavalier_contours::polyline::{PlineSourceMut, PlineVertex, Polyline};

use super::adaptive::{Area, DEFAULT_LOAD, MAX_LOAD, MIN_LOAD, Step, cut_level};
use super::edges::reaches;
use super::{Builder, Heights, MAX_PASSES, Seg, Toolpath, clear_rings};
use crate::operation::{Direction, Strategy, Surfacing};
use crate::profile::Run;
use crate::setup::Bounds;
use crate::surface::{Body, Cutter, Grid, Inset, P2, P3, Surface, distances, each, edge_between, outlines};
use crate::tools::{Shape as ToolShape, Tool};
use crate::{MachiningError, Result};

mod corners;
mod levels;
mod patterns;
mod rings;
use corners::{corner, pencil};
use levels::{broken, clear, contours, flat, layered, ramp, ring_area, steep_shallow};
use patterns::{between, count_of, curves, evenly, flow_lines, morphed_spiral, pair, parallel, project, project_layers, spiral, spokes};
use rings::{Ground, blend, geodesic, inner_lines, rings_along};

/// Most points a pattern has before it is laid over the surface.
const MAX_PATTERN: usize = 4_000_000;

/// Most passes joined up nearest first; more are cut in the order drawn.
const MAX_ORDERED: usize = 20_000;

/// How sharp an inside corner is for a pencil cut to follow it: the change of slope.
const PENCIL_BEND: f64 = 0.35;

/// How much further from the wall than the nearest place it may be, a pass at its foot runs (mm).
const PENCIL_GAP: f64 = 0.01;

/// A picked face's own lines: points of it in rows, for [`Strategy::Flow`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flow {
    pub rows: Vec<Vec<P3>>,
}

/// One pass over the surface.
#[derive(Debug, Clone, Default)]
struct Pass {
    points: Vec<P3>,
    closed: bool,
}

/// A line in plan, before it is laid over the surface.
#[derive(Debug, Clone, Default)]
struct Line {
    points: Vec<P2>,
    closed: bool,
}

fn refuse<T>(why: impl Into<String>) -> Result<T> {
    Err(MachiningError::Invalid(why.into()))
}

/// Everything the patterns are drawn with.
struct Plan<'a> {
    op: &'a Surfacing,
    tool: &'a Tool,
    body: &'a Body,
    stock: &'a Bounds,
    /// The cutter on the whole body, and on the picked faces alone.
    all: Surface<'a>,
    picked: Option<Surface<'a>>,
    /// The surface itself.
    line: Surface<'a>,
    /// The lowest the tip goes.
    floor: f64,
    min: P3,
    max: P3,
    /// The cutter's radius with the stock to leave.
    reach: f64,
    step: f64,
    /// Slopes cut, as angles from level (radians).
    slopes: (f64, f64),
}

impl<'a> Plan<'a> {
    fn new(op: &'a Surfacing, tool: &'a Tool, body: &'a Body, stock: &'a Bounds) -> Result<Self> {
        let cutter = Cutter::new(tool, op.stock_to_leave)?;
        let (min, max) = body.bounds();
        let floor = (min[2] + op.bottom_offset).max(stock.min[2] + op.bottom_offset.min(0.0));
        let picked = body.picked.iter().any(|p| *p).then(|| Surface::new(body, true, cutter, op.floor_to_leave)).transpose()?;
        let full = !op.strategy.slopes();
        let slopes = if full { (0.0, 90.0) } else { (op.slope_from, op.slope_to) };
        Ok(Self {
            op,
            tool,
            body,
            stock,
            all: Surface::new(body, false, cutter, op.floor_to_leave)?,
            picked,
            line: Surface::new(body, false, Cutter::line(), 0.0)?,
            floor,
            min,
            max,
            reach: cutter.radius(),
            step: op.step_over(tool),
            slopes: (slopes.0.to_radians(), slopes.1.to_radians()),
        })
    }

    /// The tip's height at `p`, resting on the body or at the lowest it goes.
    fn height(&self, p: P2) -> f64 {
        self.all.at(p).max(self.floor)
    }

    /// Whether what stops the tip at `p`, `z` is a picked face, or any when none are picked.
    fn on_picked(&self, p: P2, z: f64) -> bool {
        self.picked.as_ref().is_none_or(|s| s.at(p) >= z - 0.002)
    }

    /// How steep the way of the tip is at `p` (radians).
    fn slope(&self, p: P2) -> f64 {
        const D: f64 = 0.04;
        let along = |x: f64, y: f64| (self.height([p[0] + x, p[1] + y]) - self.height([p[0] - x, p[1] - y])) / (2.0 * D);
        atan(hypot(along(D, 0.0), along(0.0, D)))
    }

    fn slope_fits(&self, slope: f64) -> bool {
        let (lo, hi) = self.slopes;
        (lo..=hi).contains(&slope)
    }

    /// Whether a pass over the surface runs at `p`, where the tip is at `z`: over the body, on a
    /// face picked, where the slope is one asked for.
    fn runs(&self, p: P2, z: f64) -> bool {
        let every_slope = self.slopes.0 <= 0.0 && self.slopes.1 >= PI / 2.0 - 1e-9;
        self.line.at(p).is_finite() && self.on_picked(p, z) && (every_slope || self.slope_fits(self.slope(p)))
    }

    /// The grid patterns are worked out on: over the body and `beyond` it.
    fn grid(&self, min: P2, max: P2, beyond: f64) -> Result<Grid> {
        let d = self.tool.diameter;
        let h = (d / 12.0).clamp(0.05, (d / 40.0).max(0.3));
        Grid::over([min[0] - beyond, min[1] - beyond], [max[0] + beyond, max[1] + beyond], h)
    }

    /// The depth of a layer for a cut `total` deep.
    fn layer(&self, total: f64) -> Result<f64> {
        let layer = self.op.stepdown.step(total, self.op.auto_layer(self.tool));
        if layer > self.tool.flute_length + 1e-9 {
            return refuse(format!("the stepdown ({layer:.2} mm) is more than the tool's {:.2} mm flutes", self.tool.flute_length));
        }
        Ok(layer)
    }

    /// The heights of level layers from `top` down to the lowest, each no more than the stepdown
    /// below the last, and one at each level area, so none is left with a step on it.
    fn layers(&self, top: f64) -> Result<Vec<f64>> {
        let total = top - self.floor;
        if total <= 1e-6 {
            return Ok(Vec::new());
        }
        let layer = self.layer(total)?;
        let count = (total / layer - 1e-9).ceil();
        if !(count >= 1.0 && count <= MAX_PASSES as f64) {
            return refuse(format!("the cut needs more than {MAX_PASSES} layers"));
        }
        let mut z: Vec<f64> = (1..=count as usize).map(|i| top - total * i as f64 / count).collect();
        z.extend(self.body.levels().into_iter().map(|l| l + self.op.floor_to_leave).filter(|l| *l < top - 1e-6 && *l > self.floor));
        z.push(self.floor);
        z.sort_by(|a, b| b.total_cmp(a));
        // Of two all but together, the lower: the one on the level area, or the bottom.
        let mut out: Vec<f64> = Vec::new();
        for v in z {
            match out.last_mut() {
                Some(last) if *last - v < 1e-4 => *last = v,
                _ => out.push(v),
            }
        }
        Ok(out)
    }

    /// The centre spirals and spokes run round.
    fn centre(&self) -> P2 {
        if self.op.own_centre { [self.op.centre_x, self.op.centre_y] } else { [(self.min[0] + self.max[0]) / 2.0, (self.min[1] + self.max[1]) / 2.0] }
    }

    /// How far the body's box goes from `c`.
    fn furthest(&self, c: P2) -> f64 {
        let x = (self.max[0] - c[0]).abs().max((c[0] - self.min[0]).abs());
        let y = (self.max[1] - c[1]).abs().max((c[1] - self.min[1]).abs());
        hypot(x, y)
    }

    /// How far apart a pattern's points are looked at.
    fn pace(&self) -> f64 {
        (self.tool.diameter / 12.0).clamp(0.05, 0.25)
    }

    /// Lays `line` over the surface: the passes it makes where `runs` lets it, each point followed
    /// by more wherever the surface bends between.
    fn drape(&self, line: &Line, runs: &(impl Fn(P2, f64) -> bool + Sync)) -> Vec<Pass> {
        let pace = self.pace();
        let mut out: Vec<Pass> = Vec::new();
        let mut now: Vec<P3> = Vec::new();
        let n = line.points.len();
        let pieces = if line.closed { n } else { n.saturating_sub(1) };
        let mut whole = true;
        let mut look = |p: P2, now: &mut Vec<P3>, out: &mut Vec<Pass>| {
            let z = self.height(p);
            if runs(p, z) {
                let to = [p[0], p[1], z];
                match now.last().copied() {
                    Some(from) => self.bend(now, from, to, 0),
                    None => now.push(to),
                }
            } else {
                whole = false;
                if now.len() > 1 {
                    out.push(Pass { points: std::mem::take(now), closed: false });
                }
                now.clear();
            }
        };
        if let Some(first) = line.points.first() {
            look(*first, &mut now, &mut out);
        }
        for i in 0..pieces {
            let (Some(a), Some(b)) = (line.points.get(i), line.points.get((i + 1) % n)) else { continue };
            let steps = (hypot(b[0] - a[0], b[1] - a[1]) / pace).ceil().clamp(1.0, 1e6) as usize;
            for k in 1..=steps {
                let t = k as f64 / steps as f64;
                look([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], &mut now, &mut out);
            }
        }
        if now.len() > 1 {
            if whole && line.closed {
                now.pop();
                out.push(Pass { points: now, closed: true });
            } else {
                // A closed line that breaks elsewhere goes on through where it was started.
                let joins = line.closed && out.first().and_then(|p| p.points.first()).zip(now.last()).is_some_and(|(a, b)| apart(*a, *b) < 1e-6);
                if joins && !out.is_empty() {
                    let first = out.remove(0);
                    now.extend(first.points.into_iter().skip(1));
                }
                out.push(Pass { points: now, closed: false });
            }
        }
        for p in &mut out {
            p.points = thin(&p.points, self.op.tolerance / 2.0);
        }
        out
    }

    /// Goes on to `b`, by way of the surface between.
    fn bend(&self, out: &mut Vec<P3>, a: P3, b: P3, depth: usize) {
        let l = hypot(b[0] - a[0], b[1] - a[1]);
        if l < 0.02 || depth > 8 {
            // Up a wall before going over it, and off it before going down.
            if (b[2] - a[2]).abs() > 2.0 * l + 1e-9 {
                out.push(if b[2] > a[2] { [a[0], a[1], b[2]] } else { [b[0], b[1], a[2]] });
            }
            out.push(b);
            return;
        }
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let z = self.height(mid);
        let m = [mid[0], mid[1], z];
        if (z - (a[2] + b[2]) / 2.0).abs() <= self.op.tolerance / 2.0 && (b[2] - a[2]).abs() <= 3.0 * l {
            out.push(b);
            return;
        }
        self.bend(out, a, m, depth + 1);
        self.bend(out, m, b, depth + 1);
    }

    fn drape_all(&self, lines: &[Line], runs: impl Fn(P2, f64) -> bool + Sync) -> Result<Vec<Pass>> {
        let points: usize = lines.iter().map(|l| line_length(l) / self.pace()).map(|n| n.min(1e9) as usize).sum();
        if points > MAX_PATTERN {
            return refuse("the passes are too close together for an area this big: use a larger stepover");
        }
        Ok(each(lines.len(), |i| lines.get(i).map(|l| self.drape(l, &runs)).unwrap_or_default())?.into_iter().flatten().collect())
    }

    /// The outlines at `z` round where the tip can't go, running with that on the right, and
    /// whether each point of them is on a wall asked for.
    fn walls(&self, g: &Grid, heights: &[f64], z: f64) -> Vec<Vec<(P2, bool)>> {
        let above = z + 1e-4;
        let blocked: Vec<bool> = heights.iter().map(|h| *h > above).collect();
        let free = |p: P2| self.all.at(p) <= above;
        // Anticlockwise round what blocks; the points themselves are on the free side.
        let loops = outlines(g, &blocked, |inside, outside| edge_between(g.point(outside), g.point(inside), free), |p| !free(p));
        loops
            .into_iter()
            .map(|mut l| {
                l.reverse();
                let l = settle(&l, g.h, &free);
                let l = thin_ring(&l, 0.002);
                let n = l.len();
                (0..n)
                    .filter_map(|i| Some((*l.get((i + n - 1) % n)?, *l.get(i)?, *l.get((i + 1) % n)?)))
                    .map(|(a, p, b)| (p, self.wall_asked(p, right_of(a, b), z)))
                    .collect()
            })
            .collect()
    }

    /// Whether the tip can go straight and level from `a` to `b` without cutting the body.
    fn open(&self, a: P3, b: P3) -> bool {
        let n = (hypot(b[0] - a[0], b[1] - a[1]) / 0.05).ceil().clamp(1.0, 1e4) as usize;
        (0..=n).map(|i| i as f64 / n as f64).all(|t| self.all.at([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]) <= a[2] + 0.002)
    }

    /// Whether the wall to the `side` of `p` at `z` is of a picked face and a slope asked for.
    fn wall_asked(&self, p: P2, side: P2, z: f64) -> bool {
        let by = |d: f64| [p[0] + side[0] * d, p[1] + side[1] * d];
        let (up, down) = (self.height(by(0.04)), self.height(by(-0.04)));
        self.slope_fits(atan(((up - down) / 0.08).max(0.0))) && self.on_picked(by(0.02), z)
    }
}

fn apart(a: P3, b: P3) -> f64 {
    hypot(hypot(a[0] - b[0], a[1] - b[1]), a[2] - b[2])
}

fn line_length(l: &Line) -> f64 {
    let close = if l.closed { l.points.first().zip(l.points.last()).map_or(0.0, |(a, b)| hypot(a[0] - b[0], a[1] - b[1])) } else { 0.0 };
    close + l.points.windows(2).map(|w| hypot(w[1][0] - w[0][0], w[1][1] - w[0][1])).sum::<f64>()
}

/// The way to the right of someone going from `a` to `b`.
fn right_of(a: P2, b: P2) -> P2 {
    let l = hypot(b[0] - a[0], b[1] - a[1]).max(1e-12);
    [(b[1] - a[1]) / l, -(b[0] - a[0]) / l]
}

/// Adds points to a ring where the straight way between two of its points isn't free, moved off to
/// the left until it is.
fn settle(ring: &[P2], h: f64, free: &impl Fn(P2) -> bool) -> Vec<P2> {
    fn between(a: P2, b: P2, h: f64, free: &impl Fn(P2) -> bool, depth: usize, out: &mut Vec<P2>) {
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        if depth > 4 || hypot(b[0] - a[0], b[1] - a[1]) < 0.01 || free(mid) {
            return;
        }
        let side = right_of(b, a);
        // The nearest free place found going out in steps that grow, then closing in.
        let mut d = 0.002;
        while d < h && !free([mid[0] + side[0] * d, mid[1] + side[1] * d]) {
            d *= 2.0;
        }
        let far = [mid[0] + side[0] * d, mid[1] + side[1] * d];
        if !free(far) {
            return;
        }
        let m = edge_between(far, mid, free);
        between(a, m, h, free, depth + 1, out);
        out.push(m);
        between(m, b, h, free, depth + 1, out);
    }
    let mut out = Vec::with_capacity(ring.len());
    for (i, a) in ring.iter().enumerate() {
        out.push(*a);
        if let Some(b) = ring.get((i + 1) % ring.len()) {
            between(*a, *b, h, free, 0, &mut out);
        }
    }
    out
}

/// A ring's points moved out to the right, no more than two squares, to the edge of where it
/// may go.
fn to_edge(ring: &[P2], h: f64, free: &impl Fn(P2) -> bool) -> Vec<P2> {
    let n = ring.len();
    let near = |i: usize| Some((*ring.get((i + n - 1) % n)?, *ring.get(i)?, *ring.get((i + 1) % n)?));
    (0..n)
        .filter_map(near)
        .map(|(a, p, b)| {
            let side = right_of(a, b);
            let out = |d: f64| [p[0] + side[0] * d, p[1] + side[1] * d];
            match (1..=8).map(|k| out(f64::from(k) * h / 4.0)).find(|q| !free(*q)) {
                Some(past) if free(p) => edge_between(p, past, free),
                _ => p,
            }
        })
        .collect()
}

/// `points` without those within `tol` of the straight way past them. The ends stay.
fn thin(points: &[P3], tol: f64) -> Vec<P3> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; n];
    let mut stack = vec![(0, n - 1)];
    while let Some((i, j)) = stack.pop() {
        let (Some(a), Some(b)) = (points.get(i), points.get(j)) else { continue };
        for k in [i, j] {
            if let Some(kept) = keep.get_mut(k) {
                *kept = true;
            }
        }
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let l2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        let (mut far, mut at) = (tol, None);
        for (k, p) in points.iter().enumerate().take(j).skip(i + 1) {
            let v = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let t = if l2 > 0.0 { ((v[0] * d[0] + v[1] * d[1] + v[2] * d[2]) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let off = hypot(hypot(v[0] - d[0] * t, v[1] - d[1] * t), v[2] - d[2] * t);
            if off > far {
                (far, at) = (off, Some(k));
            }
        }
        if let Some(k) = at {
            stack.push((i, k));
            stack.push((k, j));
        }
    }
    points.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect()
}

fn thin_ring(ring: &[P2], tol: f64) -> Vec<P2> {
    // Split at the point furthest from the first, so a ring keeps its shape.
    let Some(a) = ring.first().copied() else { return Vec::new() };
    let far = (ring.iter().enumerate()).fold((0, 0.0), |best, (i, p)| {
        let d = hypot(p[0] - a[0], p[1] - a[1]);
        if d > best.1 { (i, d) } else { best }
    });
    let flat = |s: &[P2]| s.iter().map(|p| [p[0], p[1], 0.0]).collect::<Vec<P3>>();
    let (one, two) = ring.split_at(far.0);
    let (Some(b), mut first, mut second) = (two.first(), flat(one), flat(two)) else { return ring.to_vec() };
    first.push([b[0], b[1], 0.0]);
    second.push([a[0], a[1], 0.0]);
    let (first, second) = (thin(&first, tol), thin(&second, tol));
    let whole = first.iter().take(first.len().saturating_sub(1)).chain(second.iter().take(second.len().saturating_sub(1)));
    whole.map(|p| [p[0], p[1]]).collect()
}

fn pline(ring: &[P2]) -> Polyline<f64> {
    let mut p = Polyline::new_closed();
    for v in ring {
        p.add(v[0], v[1], 0.0);
    }
    p
}

/// The toolpath of a 3D operation over `body` in `stock`. `runs` are the edges picked, `flow` the
/// picked faces' own lines.
///
/// With a finishing pass it is worked out twice: keeping the finish amount off the surface, then at
/// the finished size. Clearing leaves steps, so its finishing pass goes over the surface instead:
/// level passes down the steep parts and rings over the rest.
pub fn surfacing(body: &Body, runs: &[Run], flow: &[Flow], op: &Surfacing, tool: &Tool, stock: &Bounds) -> Result<Toolpath> {
    op.validate()?;
    let left = op.finishing.left();
    if left <= 0.0 || !op.strategy.finishes() {
        return once(body, runs, flow, op, tool, stock);
    }
    let rough =
        Surfacing { stock_to_leave: op.stock_to_leave + left, floor_to_leave: op.floor_to_leave + left, finishing: Default::default(), ..op.clone() };
    let mut last = Surfacing { finishing: Default::default(), ..op.clone() };
    if op.strategy.clears() {
        last = Surfacing { strategy: Strategy::SteepShallow, stepdown: Default::default(), stepover: 0.0, ..last };
    }
    super::finish::then(once(body, runs, flow, &rough, tool, stock)?, once(body, runs, flow, &last, tool, stock)?)
}

fn once(body: &Body, runs: &[Run], flow: &[Flow], op: &Surfacing, tool: &Tool, stock: &Bounds) -> Result<Toolpath> {
    body.validate()?;
    op.validate()?;
    tool.validate()?;
    for r in runs {
        r.validate()?;
    }
    if !op.suits(tool) {
        return refuse(if op.strategy == Strategy::Flat { "level areas need a flat end mill" } else { "this needs a flat or ball end mill" });
    }
    if !stock.min.iter().chain(&stock.max).all(|v| v.is_finite() && v.abs() < 1e6) {
        return refuse("the stock is not usable numbers");
    }
    let plan = Plan::new(op, tool, body, stock)?;
    if op.strategy.clears() {
        // Known before the long part of the work.
        reaches(tool, stock.max[2], plan.floor, plan.floor)?;
    }
    let heights = Heights::new(stock.max[2].max(plan.max[2]), op.clearance);
    let path = match op.strategy {
        Strategy::Adaptive3d | Strategy::Pocket3d => clear(&plan, heights)?,
        Strategy::Flat => flat(&plan, heights)?,
        Strategy::Contour3d => {
            let layers = contours(&plan)?;
            let count = layers.len();
            layered(&plan, layers, heights, count)?
        }
        Strategy::Ramp => ramp(&plan, heights)?,
        Strategy::SteepShallow => steep_shallow(&plan, heights)?,
        _ => {
            let passes = match op.strategy {
                Strategy::Scallop => rings_along(&plan, &|p, z| plan.runs(p, z), false)?,
                Strategy::Pencil => pencil(&plan)?,
                Strategy::Corner => corner(&plan)?,
                Strategy::Project => project(&plan, runs)?,
                Strategy::Geodesic => geodesic(&plan, runs)?,
                Strategy::Blend if !op.across => blend(&plan, runs)?,
                Strategy::Blend | Strategy::Morph => {
                    let lines = between(&plan, runs)?;
                    plan.drape_all(&lines, |p, z| plan.runs(p, z))?
                }
                Strategy::Flow => {
                    let lines = flow_lines(&plan, flow)?;
                    plan.drape_all(&lines, |p, z| plan.runs(p, z))?
                }
                Strategy::Spiral => plan.drape_all(&spiral(&plan)?, |p, z| plan.runs(p, z))?,
                Strategy::Radial => plan.drape_all(&spokes(&plan)?, |p, z| plan.runs(p, z))?,
                Strategy::MorphedSpiral => plan.drape_all(&morphed_spiral(&plan)?, |p, z| plan.runs(p, z))?,
                _ => parallel(&plan)?,
            };
            let mut b = Builder::new();
            let layers = if op.strategy == Strategy::Project { project_layers(&plan)? } else { vec![0.0] };
            for down in &layers {
                let lowered = passes.iter().map(|p| Pass { points: p.points.iter().map(|q| [q[0], q[1], q[2] - down]).collect(), closed: p.closed });
                cut(&plan, &mut b, lowered.collect(), heights, *down)?;
            }
            b.finish(heights, layers.len())?
        }
    };
    let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    if !low.is_finite() {
        return refuse(if op.faces.is_empty() {
            "there is nothing for it to cut: no part of the body fits its settings"
        } else {
            "there is nothing for it to cut on the faces picked"
        });
    }
    reaches(tool, stock.max[2], low, low)?;
    Ok(path)
}

/// Cuts `passes`, the nearest next; `down` is how far below the surface they are.
fn cut(plan: &Plan<'_>, b: &mut Builder, passes: Vec<Pass>, heights: Heights, down: f64) -> Result<()> {
    let one_way = plan.op.strategy == Strategy::Parallel && plan.op.one_way;
    let mut left: Vec<Pass> = passes.into_iter().filter(|p| p.points.len() > 1).collect();
    if left.len() > MAX_ORDERED {
        for p in left {
            follow(plan, b, &p, heights, down)?;
        }
        return Ok(());
    }
    left.reverse();
    while !left.is_empty() {
        let here = b.at;
        let far = |p: Option<&P3>| here.zip(p).map_or(0.0, |(a, p)| hypot(p[0] - a[0], p[1] - a[1]) + (p[2] - a[2]).abs() * 0.2);
        // Of the same distance, the one drawn first.
        let (k, _, back) = left.iter().enumerate().rev().fold((left.len() - 1, f64::INFINITY, false), |best, (k, p)| {
            let from = far(p.points.first());
            let back = if p.closed || one_way { f64::INFINITY } else { far(p.points.last()) };
            if from.min(back) < best.1 - 1e-9 { (k, from.min(back), back < from) } else { best }
        });
        let mut p = left.remove(k);
        if back {
            p.points.reverse();
        }
        if p.closed
            && let Some(at) = here
        {
            let near = (p.points.iter().enumerate()).fold((0, f64::INFINITY), |best, (i, q)| {
                let d = apart(at, *q);
                if d < best.1 { (i, d) } else { best }
            });
            p.points.rotate_left(near.0);
        }
        follow(plan, b, &p, heights, down)?;
    }
    Ok(())
}

/// Goes to the start of `pass` and along it.
fn follow(plan: &Plan<'_>, b: &mut Builder, pass: &Pass, heights: Heights, down: f64) -> Result<()> {
    let Some(first) = pass.points.first() else { return Ok(()) };
    go_to(plan, b, *first, heights, down)?;
    let close = if pass.closed { pass.points.first() } else { None };
    for p in pass.points.iter().skip(1).chain(close) {
        feed_to(plan, b, *p)?;
    }
    Ok(())
}

/// A straight cut; steeply down at the plunge feed.
fn feed_to(plan: &Plan<'_>, b: &mut Builder, p: P3) -> Result<()> {
    let c = &plan.tool.cutting;
    let steep = b.at.is_some_and(|a| a[2] - p[2] > hypot(p[0] - a[0], p[1] - a[1]));
    b.line(p, if steep { c.plunge_feed } else { c.feed })
}

/// Moves over to `to`: along the surface at the cutting feed when it is near, as what earlier
/// operations left there isn't known, else up over the stock.
fn go_to(plan: &Plan<'_>, b: &mut Builder, to: P3, heights: Heights, down: f64) -> Result<()> {
    let plunge = plan.tool.cutting.plunge_feed;
    if let Some(at) = b.at {
        let d = hypot(to[0] - at[0], to[1] - at[1]);
        if d < 1e-6 && (at[2] - to[2]).abs() < 1e-6 {
            return Ok(());
        }
        if at[2] < heights.lift && d <= (3.0 * plan.step).max(2.0 * plan.tool.diameter) {
            let n = (d / 0.1).ceil().max(1.0) as usize;
            let way = |i: usize| {
                let t = i as f64 / n as f64;
                plan.height([at[0] + (to[0] - at[0]) * t, at[1] + (to[1] - at[1]) * t]) - down
            };
            let over = (0..=n).map(way).fold(at[2].max(to[2]), f64::max);
            if over < heights.lift {
                for p in [[at[0], at[1], over], [to[0], to[1], over]] {
                    if b.at.is_some_and(|a| apart(a, p) > 1e-6) {
                        b.line(p, plan.tool.cutting.feed)?;
                    }
                }
                if over - to[2] > 1e-6 {
                    b.line(to, plunge)?;
                }
                return Ok(());
            }
        }
    }
    b.enter(to, heights, plunge)
}

// ----- Level layers -----

#[cfg(test)]
mod tests;
