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
pub fn surfacing(body: &Body, runs: &[Run], flow: &[Flow], op: &Surfacing, tool: &Tool, stock: &Bounds) -> Result<Toolpath> {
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

/// Clears the stock over and round the body in level layers, each everywhere the tip can be at that
/// height without cutting the body. Where it can be at one height it can be at every one above, so
/// each layer lies under what the one before cleared.
fn clear(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let (lo, hi) = (plan.stock.min, plan.stock.max);
    let (min, max) = ([lo[0], lo[1]], [hi[0], hi[1]]);
    let g = plan.grid(min, max, 0.0)?;
    let top = hi[2];
    let layers = plan.layers(top)?;
    if layers.is_empty() {
        return refuse("there is nothing to clear: the stock is no higher than the lowest cut");
    }
    let within =
        |p: P2| (min[0]..=max[0]).contains(&p[0]) && (min[1]..=max[1]).contains(&p[1]) && plan.picked.as_ref().is_none_or(|s| s.at(p).is_finite());
    let nodes = g.map(|p| if within(p) { plan.all.at(p) } else { f64::INFINITY })?;
    let regions = each(layers.len(), |i| {
        let z = layers.get(i).copied().unwrap_or(top) + 1e-4;
        let free = |p: P2| within(p) && plan.all.at(p) <= z;
        let on: Vec<bool> = nodes.iter().map(|h| *h <= z).collect();
        let loops = outlines(&g, &on, |a, b| edge_between(g.point(a), g.point(b), free), free);
        (on, worth(&g, loops.iter().map(|l| settle(l, g.h, &free))))
    })?;
    // Layers of one shape are planned once.
    let like = |(_, a): &(Vec<bool>, Vec<Vec<P2>>), (_, b): &(Vec<bool>, Vec<Vec<P2>>)| {
        a.len() == b.len() && a.iter().zip(b).all(|(p, q)| p.len() == q.len() && p.iter().zip(q).all(|(u, v)| hypot(u[0] - v[0], u[1] - v[1]) < 2e-3))
    };
    let mut kinds: Vec<usize> = Vec::new();
    let mut which: Vec<usize> = Vec::with_capacity(regions.len());
    for (i, r) in regions.iter().enumerate() {
        let same = kinds.last().and_then(|k| regions.get(*k)).is_some_and(|k| like(k, r));
        if !same {
            kinds.push(i);
        }
        which.push(kinds.len().saturating_sub(1));
    }
    let region = |k: usize| {
        let (on, loops) = kinds.get(k).and_then(|i| regions.get(*i))?;
        (!loops.is_empty()).then(|| Inset::new(&g, on, loops.clone()))
    };
    let mut b = Builder::new();
    let mut above = top;
    let mut cut = 0;
    if plan.op.strategy == Strategy::Adaptive3d {
        let d = plan.tool.diameter;
        let load = if plan.op.load == 0.0 { DEFAULT_LOAD * d } else { plan.op.load };
        if load < MIN_LOAD * d - 1e-9 || load > MAX_LOAD * d + 1e-9 {
            return refuse(format!("the load width must be between {:.3} and {:.3} mm for a {d:.3} mm tool", MIN_LOAD * d, MAX_LOAD * d));
        }
        let plans: Vec<Vec<Step>> = each(kinds.len(), |k| {
            let Some(area) = region(k) else { return Ok(Vec::new()) };
            let inside = |by: f64| worth(&g, area.at(by).into_iter()).iter().map(|l| pline(l)).collect::<Vec<_>>();
            super::adaptive::plan(&Area::Centres(&inside), d / 2.0, 0.0, load, plan.op.direction)
        })?
        .into_iter()
        .collect::<Result<_>>()?;
        for (z, k) in layers.iter().zip(&which) {
            if let Some(steps) = plans.get(*k).filter(|s| !s.is_empty()) {
                cut_level(&mut b, steps, above, *z, plan.op.direction, heights, plan.tool)?;
                cut += 1;
            }
            above = *z;
        }
    } else {
        let radius = plan.tool.diameter / 2.0;
        let sets: Vec<_> = each(kinds.len(), |k| region(k).map_or(Ok(Vec::new()), |a| rings_in(&g, &a, plan.step, 0.9 * radius)))?
            .into_iter()
            .collect::<Result<_>>()?;
        for (z, k) in layers.iter().zip(&which) {
            if let Some(set) = sets.get(*k).filter(|s| !s.is_empty()) {
                clear_rings(&mut b, set.clone(), plan.op.direction, &[*z], above, plan.step, heights, plan.tool, |a, b| plan.open(a, b))?;
                cut += 1;
            }
            above = *z;
        }
    }
    b.finish(heights, cut)
}

/// Rings without needless points, and without specks no bigger than a grid square, which clear
/// nothing worth a plunge.
fn worth(g: &Grid, loops: impl Iterator<Item = Vec<P2>>) -> Vec<Vec<P2>> {
    loops.map(|l| thin_ring(&l, 0.002)).filter(|l| l.len() > 2 && ring_area(l).abs() > g.h * g.h).collect()
}

/// The rings that clear an area: its outlines, then each `step` further in while any fit; the last
/// no more than `last` from the middle.
fn rings_in(g: &Grid, area: &Inset<'_>, step: f64, last: f64) -> Result<Vec<Vec<Polyline<f64>>>> {
    let at = |by: f64| worth(g, area.at(by).into_iter()).iter().map(|l| pline(l)).collect::<Vec<_>>();
    let mut levels = Vec::new();
    let mut by = 0.0;
    loop {
        let mut rings = at(by);
        if rings.is_empty() && step > last && by > 0.0 {
            by += last - step;
            rings = at(by);
        }
        if rings.is_empty() {
            return Ok(levels);
        }
        if levels.len() >= MAX_PASSES {
            return refuse("the area needs too many rings: use a larger stepover");
        }
        levels.push(rings);
        by += step;
    }
}

fn ring_area(l: &[P2]) -> f64 {
    l.iter().zip(l.iter().cycle().skip(1)).map(|(a, b)| (a[0] * b[1] - b[0] * a[1]) / 2.0).sum()
}

/// Cuts each level area at its own height, in rings: everywhere the flat of the cutter rests on it.
fn flat(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], plan.reach)?;
    let nodes = g.map(|p| plan.all.at(p))?;
    let levels: Vec<f64> = plan.body.levels().into_iter().map(|z| z + plan.op.floor_to_leave).filter(|z| *z >= plan.floor - 1e-6).collect();
    let sets: Vec<_> = each(levels.len(), |i| {
        let z = levels.get(i).copied().unwrap_or_default();
        let rests = |h: f64| (h - z).abs() < 1e-3;
        let on = |p: P2| rests(plan.all.at(p)) && plan.on_picked(p, z);
        let inside: Vec<bool> = nodes.iter().enumerate().map(|(k, h)| rests(*h) && plan.on_picked(g.point(k), z)).collect();
        let loops = outlines(&g, &inside, |a, b| edge_between(g.point(a), g.point(b), on), on);
        let area = Inset::new(&g, &inside, worth(&g, loops.iter().map(|l| settle(l, g.h, &on))));
        rings_in(&g, &area, plan.step, 0.45 * plan.tool.diameter)
    })?
    .into_iter()
    .collect::<Result<_>>()?;
    let mut b = Builder::new();
    let mut cut = 0;
    for (z, set) in levels.iter().zip(sets).filter(|(_, s)| !s.is_empty()) {
        clear_rings(&mut b, set, plan.op.direction, &[*z], heights.lift, plan.step, heights, plan.tool, |a, b| plan.open(a, b))?;
        cut += 1;
    }
    b.finish(heights, cut)
}

/// The walls as level passes, layer by layer from the top.
fn contours(plan: &Plan<'_>) -> Result<Vec<Vec<Pass>>> {
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], plan.reach)?;
    let nodes = g.map(|p| plan.all.at(p))?;
    let layers = plan.layers(plan.max[2] + plan.op.floor_to_leave)?;
    each(layers.len(), |i| {
        let z = layers.get(i).copied().unwrap_or(plan.floor);
        plan.walls(&g, &nodes, z).iter().flat_map(|l| broken(l, |p| [p[0], p[1], z], plan.op.direction)).collect()
    })
}

/// The stretches of a ring that are asked for, `at` giving each point's place.
fn broken(ring: &[(P2, bool)], at: impl Fn(P2) -> P3, direction: Direction) -> Vec<Pass> {
    let mut out: Vec<Pass> = if ring.iter().all(|(_, ok)| *ok) {
        vec![Pass { points: ring.iter().map(|(p, _)| at(*p)).collect(), closed: true }]
    } else {
        // Start just after a gap, so no stretch is cut in two.
        let gap = ring.iter().position(|(_, ok)| !ok).unwrap_or(0);
        let turned: Vec<_> = ring.iter().cycle().skip(gap).take(ring.len()).collect();
        turned.split(|(_, ok)| !ok).filter(|s| s.len() > 1).map(|s| Pass { points: s.iter().map(|(p, _)| at(*p)).collect(), closed: false }).collect()
    };
    // What blocks is on the right, which is climb milling.
    if direction == Direction::Conventional {
        out.iter_mut().for_each(|p| p.points.reverse());
    }
    out
}

/// Cuts layers one after another, each from the pass nearest to where the last ended.
fn layered(plan: &Plan<'_>, layers: Vec<Vec<Pass>>, heights: Heights, count: usize) -> Result<Toolpath> {
    let mut b = Builder::new();
    for passes in layers {
        level_passes(plan, &mut b, passes, heights)?;
    }
    b.finish(heights, count)
}

/// Cuts passes at one height, keeping the way each runs.
fn level_passes(plan: &Plan<'_>, b: &mut Builder, mut left: Vec<Pass>, heights: Heights) -> Result<()> {
    while !left.is_empty() {
        let here = b.at.unwrap_or([plan.min[0], plan.min[1], 0.0]);
        let (k, i, _) = (left.iter().enumerate())
            .flat_map(|(k, p)| {
                let starts = if p.closed { p.points.len() } else { 1 };
                p.points.iter().take(starts).enumerate().map(move |(i, q)| (k, i, hypot(q[0] - here[0], q[1] - here[1])))
            })
            .fold((0, 0, f64::INFINITY), |best, c| if c.2 < best.2 { c } else { best });
        let mut p = left.swap_remove(k);
        if p.closed {
            p.points.rotate_left(i);
        }
        follow(plan, b, &p, heights, 0.0)?;
    }
    Ok(())
}

/// The walls in one winding cut: once round for each layer, sinking all the way, against the wall
/// at every height on the way down. A level turn ends each one at a level area or the bottom.
fn ramp(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], plan.reach)?;
    let nodes = g.map(|p| plan.all.at(p))?;
    let top = plan.max[2] + plan.op.floor_to_leave;
    let layers = plan.layers(top)?;
    let rings = each(layers.len(), |i| plan.walls(&g, &nodes, layers.get(i).copied().unwrap_or(plan.floor)))?;
    let level: Vec<f64> = plan.body.levels().into_iter().map(|z| z + plan.op.floor_to_leave).chain([plan.floor]).collect();
    let mut b = Builder::new();
    let mut above = top;
    for (z, rings) in layers.iter().copied().zip(&rings) {
        let mut left: Vec<&Vec<(P2, bool)>> = rings.iter().filter(|r| r.len() > 2).collect();
        while !left.is_empty() {
            let here = b.at.unwrap_or([plan.min[0], plan.min[1], 0.0]);
            let (k, i, _) = (left.iter().enumerate())
                .flat_map(|(k, r)| r.iter().enumerate().map(move |(i, (q, _))| (k, i, hypot(q[0] - here[0], q[1] - here[1]))))
                .fold((0, 0, f64::INFINITY), |best, c| if c.2 < best.2 { c } else { best });
            let ring = left.swap_remove(k);
            if ring.iter().any(|(_, ok)| !ok) {
                // Only part of the way round is asked for: that is cut level.
                level_passes(plan, &mut b, broken(ring, |p| [p[0], p[1], z], plan.op.direction), heights)?;
                continue;
            }
            let mut points: Vec<P2> = ring.iter().map(|(p, _)| *p).collect();
            points.rotate_left(i);
            let conventional = plan.op.direction == Direction::Conventional;
            if conventional {
                points.reverse();
                points.rotate_right(1);
            }
            sink(plan, &mut b, &points, above, z, !conventional, heights)?;
            if level.iter().any(|l| (l - z).abs() < 1e-3) {
                follow(plan, &mut b, &Pass { points: points.iter().map(|p| [p[0], p[1], z]).collect(), closed: true }, heights, 0.0)?;
            }
        }
        above = z;
    }
    b.finish(heights, layers.len())
}

/// Once round `ring` sinking evenly from `above` to `z`, moved up against the wall at each height.
/// The wall is on the right when `wall_right`.
fn sink(plan: &Plan<'_>, b: &mut Builder, ring: &[P2], above: f64, z: f64, wall_right: bool, heights: Heights) -> Result<()> {
    let n = ring.len();
    let at = |i: usize| ring.get(i % n).copied().unwrap_or_default();
    // Fine enough along the ring for the height to change smoothly.
    let mut dense: Vec<(P2, P2)> = Vec::new();
    for i in 0..n {
        let (a, c) = (at(i), at(i + 1));
        let steps = (hypot(c[0] - a[0], c[1] - a[1]) / 0.5).ceil().clamp(1.0, 1e5) as usize;
        let side = right_of(at(i + n - 1), c);
        for k in 0..steps {
            let t = k as f64 / steps as f64;
            let side = if k == 0 { side } else { right_of(a, c) };
            dense.push(([a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t], side));
        }
    }
    if let Some(first) = dense.first().copied() {
        dense.push(first);
    }
    let total: f64 = dense.windows(2).map(|w| hypot(w[1].0[0] - w[0].0[0], w[1].0[1] - w[0].0[1])).sum();
    let mut gone = 0.0;
    let mut before: Option<P2> = None;
    let mut points: Vec<P3> = Vec::with_capacity(dense.len());
    for (p, side) in dense {
        gone += before.map_or(0.0, |q| hypot(p[0] - q[0], p[1] - q[1]));
        before = Some(p);
        let height = above + (z - above) * (gone / total.max(1e-9)).min(1.0);
        let s = if wall_right { 1.0 } else { -1.0 };
        let moved = |d: f64| [p[0] + side[0] * d * s, p[1] + side[1] * d * s];
        let free = |q: P2| plan.all.at(q) <= height + 1e-4;
        // How far the wall leans back between this height and the layer's bottom, up to 45°.
        let most = 1.5 * (above - z) + 0.02;
        let mut d = 0.0;
        while d < most && free(moved((d + 0.05).min(most))) {
            d = (d + 0.05).min(most);
        }
        // Gone all the way: there is no wall within reach, so stay by the one below.
        let q = if d >= most { p } else { edge_between(moved(d), moved(d + 0.05), free) };
        points.push([q[0], q[1], height]);
    }
    // Straight between them must not cut in where the wall bulges.
    let raised: Vec<P3> = points
        .windows(2)
        .flat_map(|w| {
            let m = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
            let line = (w[0][2] + w[1][2]) / 2.0;
            let stuck = plan.all.at(m) > line + 0.01;
            let below = right_of([w[0][0], w[0][1]], [w[1][0], w[1][1]]);
            let s = if wall_right { -1.0 } else { 1.0 };
            let off = (1..=20).map(|k| 0.01 * f64::from(k)).map(|d| [m[0] + below[0] * d * s, m[1] + below[1] * d * s]);
            let found = if stuck { off.into_iter().find(|q| plan.all.at(*q) <= line + 0.01) } else { None };
            [Some(w[0]), found.map(|q| [q[0], q[1], line])]
        })
        .flatten()
        .chain(points.last().copied())
        .collect();
    follow(plan, b, &Pass { points: thin(&raised, 0.002), closed: false }, heights, 0.0)
}

fn steep_shallow(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let op = plan.op;
    let part = |strategy: Strategy, from: f64, to: f64| Surfacing { strategy, slope_from: from, slope_to: to, ..op.clone() };
    let steep = part(Strategy::Contour3d, op.threshold, 90.0);
    let shallow = part(if op.shallow_lines { Strategy::Parallel } else { Strategy::Scallop }, 0.0, (op.threshold + op.overlap).min(90.0));
    let (walls, floors) = (Plan::new(&steep, plan.tool, plan.body, plan.stock)?, Plan::new(&shallow, plan.tool, plan.body, plan.stock)?);
    let mut b = Builder::new();
    let layers = contours(&walls)?;
    let count = layers.iter().filter(|l| !l.is_empty()).count();
    for passes in layers {
        level_passes(&walls, &mut b, passes, heights)?;
    }
    let passes = if op.shallow_lines { parallel(&floors)? } else { rings_along(&floors, &|p, z| floors.runs(p, z), false)? };
    cut(&floors, &mut b, passes, heights, 0.0)?;
    b.finish(heights, count + 1)
}

// ----- Lines in plan -----

fn count_of(n: f64, what: &str) -> Result<usize> {
    if n.is_finite() && n <= 200_000.0 { Ok(n.max(1.0) as usize) } else { refuse(format!("that needs too many {what}: use a larger stepover")) }
}

fn parallel(plan: &Plan<'_>) -> Result<Vec<Pass>> {
    let mut passes = Vec::new();
    let c = [(plan.min[0] + plan.max[0]) / 2.0, (plan.min[1] + plan.max[1]) / 2.0];
    let half = hypot(plan.max[0] - plan.min[0], plan.max[1] - plan.min[1]) / 2.0;
    for turn in [Some(0.0), plan.op.cross.then_some(90.0)].into_iter().flatten() {
        let a = (plan.op.angle + turn).to_radians();
        let (u, v) = ([cos(a), sin(a)], [-sin(a), cos(a)]);
        // As far across as the body's corners go.
        let across = (0..4).map(|k| {
            let x = if k % 2 == 0 { plan.min[0] } else { plan.max[0] };
            let y = if k < 2 { plan.min[1] } else { plan.max[1] };
            (x - c[0]) * v[0] + (y - c[1]) * v[1]
        });
        let (lo, hi) = across.fold((f64::INFINITY, f64::NEG_INFINITY), |b, w| (b.0.min(w), b.1.max(w)));
        // Just inside the first and last edges, evenly between.
        let (lo, hi) = (lo + 1e-3, hi - 1e-3);
        let n = count_of(((hi - lo) / plan.step).ceil(), "passes")?;
        let flip = plan.op.direction == Direction::Conventional;
        let line = |i: usize| {
            let w = lo + (hi - lo) * i as f64 / n as f64;
            let at = |s: f64| [c[0] + v[0] * w + u[0] * s, c[1] + v[1] * w + u[1] * s];
            let points = if flip { vec![at(half), at(-half)] } else { vec![at(-half), at(half)] };
            Line { points, closed: false }
        };
        passes.extend(plan.drape_all(&(0..=n).map(line).collect::<Vec<_>>(), |p, z| plan.runs(p, z))?);
    }
    Ok(passes)
}

fn turning(plan: &Plan<'_>, turns: f64, radius: impl Fn(f64) -> f64) -> Result<Vec<Line>> {
    let c = plan.centre();
    let way = if plan.op.direction == Direction::Climb { 1.0 } else { -1.0 };
    let mut points = Vec::new();
    let mut a = 0.0;
    while a <= turns * TAU {
        let r = radius(a);
        points.push([c[0] + r * cos(a), c[1] + r * sin(a) * way]);
        // Short enough that the straight way between is as close as the pass is asked to be.
        a += (0.5 / r.max(0.5)).min(0.2);
        if points.len() > MAX_PATTERN {
            return refuse("that needs too many turns: use a larger stepover");
        }
    }
    Ok(vec![Line { points, closed: false }])
}

fn spiral(plan: &Plan<'_>) -> Result<Vec<Line>> {
    let far = plan.furthest(plan.centre());
    let from = plan.op.inner_radius;
    if from >= far {
        return refuse("the inner radius is past the edge of the body");
    }
    let turns = (far - from) / plan.step + 1.0;
    turning(plan, turns, |a| from + plan.step * a / TAU)
}

/// A spiral whose turns go from a point to the shape of the boundary.
fn morphed_spiral(plan: &Plan<'_>) -> Result<Vec<Line>> {
    const WAYS: usize = 1440;
    let c = plan.centre();
    let far = plan.furthest(c);
    let way = if plan.op.direction == Direction::Climb { 1.0 } else { -1.0 };
    // The furthest there is anything to cut, each way from the centre.
    let edge = each(WAYS, |k| {
        let a = TAU * k as f64 / WAYS as f64;
        let mut r = far;
        while r > 0.0 {
            let p = [c[0] + r * cos(a), c[1] + r * sin(a) * way];
            if plan.runs(p, plan.height(p)) {
                return r;
            }
            r -= plan.pace();
        }
        0.0
    })?;
    let widest = edge.iter().copied().fold(0.0, f64::max);
    if widest <= 0.0 {
        return Ok(Vec::new());
    }
    let turns = (widest / plan.step).ceil();
    let boundary = |a: f64| {
        let x = a / TAU * WAYS as f64;
        let at = |i: usize| edge.get(i % WAYS).copied().unwrap_or(0.0);
        at(x as usize) + (at(x as usize + 1) - at(x as usize)) * x.fract()
    };
    // A last turn right along the boundary.
    turning(plan, turns + 1.0, |a| boundary(a) * (a / (turns * TAU)).min(1.0))
}

/// Lines out from the centre. Every other one starts further out, as they would crowd together near
/// the middle.
fn spokes(plan: &Plan<'_>) -> Result<Vec<Line>> {
    let c = plan.centre();
    let far = plan.furthest(c);
    let n = count_of((TAU * far / plan.step / 16.0).ceil() * 16.0, "lines")?;
    let line = |i: usize| {
        let halved = if i == 0 { 30 } else { i.trailing_zeros().min(30) };
        // With only the lines that start nearer, they are a stepover apart here.
        let from = (plan.step * n as f64 / (2.0 * TAU) / cad_geom::det::powi(2.0, i32::try_from(halved).unwrap_or(30))).max(plan.op.inner_radius);
        let a = TAU * i as f64 / n as f64;
        let at = |r: f64| [c[0] + r * cos(a), c[1] + r * sin(a)];
        let ends = if plan.op.direction == Direction::Climb { [at(from), at(far)] } else { [at(far), at(from)] };
        (from < far).then(|| Line { points: ends.to_vec(), closed: false })
    };
    Ok((0..n).filter_map(line).collect())
}

// ----- Picked curves -----

/// A run as points in plan, arcs in short pieces.
fn flattened(run: &Run) -> Line {
    let last = if run.closed { run.points.first() } else { None };
    let mut points: Vec<P2> = run.points.first().map(|p| [p.at[0], p.at[1]]).into_iter().collect();
    for (i, p) in run.points.iter().enumerate() {
        let Some(q) = run.points.get(i + 1).or(last) else { break };
        let seg = Seg::new(PlineVertex::new(p.at[0], p.at[1], p.bulge), PlineVertex::new(q.at[0], q.at[1], 0.0));
        let n = if seg.arc.is_some() { (seg.length / 0.1).ceil().clamp(1.0, 1e5) as usize } else { 1 };
        points.extend((1..=n).map(|k| seg.at(seg.length * k as f64 / n as f64)));
    }
    if run.closed {
        points.pop();
    }
    Line { points, closed: run.closed }
}

/// The curves `runs` make: those that meet end to end become one.
fn curves(runs: &[Run]) -> Vec<Line> {
    let meet = |a: Option<&P2>, b: Option<&P2>| a.zip(b).is_some_and(|(a, b)| hypot(a[0] - b[0], a[1] - b[1]) < 0.005);
    let mut left: Vec<Line> = runs.iter().map(flattened).filter(|l| !l.points.is_empty()).collect();
    let mut out = Vec::new();
    while !left.is_empty() {
        let mut now = left.remove(0);
        while !now.closed {
            let (first, last) = (now.points.first(), now.points.last());
            if now.points.len() > 2 && meet(first, last) {
                now.points.pop();
                now.closed = true;
                break;
            }
            let next = left.iter().position(|l| !l.closed && [l.points.first(), l.points.last()].iter().any(|p| meet(*p, first) || meet(*p, last)));
            let Some(mut next) = next.map(|i| left.remove(i)) else { break };
            if !(meet(next.points.first(), last) || meet(next.points.last(), last)) {
                now.points.reverse();
            }
            if !meet(next.points.first(), now.points.last()) {
                next.points.reverse();
            }
            now.points.extend(next.points.into_iter().skip(1));
        }
        out.push(now);
    }
    out
}

/// `n + 1` points evenly along a line.
fn evenly(l: &Line, n: usize) -> Vec<P2> {
    let mut points = l.points.clone();
    if l.closed {
        points.extend(l.points.first().copied());
    }
    let total: f64 = points.windows(2).map(|w| hypot(w[1][0] - w[0][0], w[1][1] - w[0][1])).sum();
    let mut out = Vec::with_capacity(n + 1);
    let (mut i, mut gone) = (0, 0.0);
    for k in 0..=n {
        let want = total * k as f64 / n.max(1) as f64;
        while let (Some(a), Some(b)) = (points.get(i), points.get(i + 1)) {
            let l = hypot(b[0] - a[0], b[1] - a[1]);
            if gone + l >= want || i + 2 >= points.len() {
                let t = if l > 0.0 { ((want - gone) / l).clamp(0.0, 1.0) } else { 0.0 };
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                break;
            }
            gone += l;
            i += 1;
        }
    }
    out
}

/// The two curves picked, running the same way, as as many points each.
fn pair(plan: &Plan<'_>, runs: &[Run]) -> Result<(Vec<P2>, Vec<P2>, bool)> {
    let made = curves(runs);
    let [a, b] = made.as_slice() else {
        return refuse(format!("pick two separate curves to go between: these edges make {}", made.len()));
    };
    let (a, mut b) = (a.clone(), b.clone());
    if a.closed != b.closed {
        return refuse("one of the curves is closed and the other isn't: pick two alike");
    }
    let long = line_length(&a).max(line_length(&b));
    let n = count_of((long / plan.pace()).ceil(), "points")?;
    let d = |p: &P2, q: &P2| hypot(p[0] - q[0], p[1] - q[1]);
    if a.closed {
        if (ring_area(&a.points) > 0.0) != (ring_area(&b.points) > 0.0) {
            b.points.reverse();
        }
        if let Some(from) = a.points.first() {
            let near = b.points.iter().enumerate().fold((0, f64::INFINITY), |best, (i, q)| if d(from, q) < best.1 { (i, d(from, q)) } else { best });
            b.points.rotate_left(near.0);
        }
    } else if let (Some(a0), Some(a1), Some(b0), Some(b1)) = (a.points.first(), a.points.last(), b.points.first(), b.points.last())
        && d(a0, b1) + d(a1, b0) < d(a0, b0) + d(a1, b1)
    {
        b.points.reverse();
    }
    Ok((evenly(&a, n), evenly(&b, n), a.closed))
}

/// Lines between the two curves picked: along them, each a little more like the second, or straight
/// across from one to the other.
fn between(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Line>> {
    let (a, b, closed) = pair(plan, runs)?;
    let d = |p: &P2, q: &P2| hypot(p[0] - q[0], p[1] - q[1]);
    if plan.op.strategy == Strategy::Blend {
        let long = |l: &[P2]| l.windows(2).map(|w| d(&w[0], &w[1])).sum::<f64>();
        let n = count_of((long(&a).max(long(&b)) / plan.step).ceil(), "passes")?;
        let ends = if closed { n } else { n + 1 };
        let at = |l: &[P2], i: usize| l.get(((l.len() - 1) as f64 * i as f64 / n as f64).round() as usize).copied();
        return Ok((0..ends).filter_map(|i| Some(Line { points: vec![at(&a, i)?, at(&b, i)?], closed: false })).collect());
    }
    let widest = a.iter().zip(&b).map(|(p, q)| d(p, q)).fold(0.0, f64::max);
    let n = count_of((widest / plan.step).ceil(), "passes")?;
    if n.saturating_mul(a.len()) > MAX_PATTERN {
        return refuse("the passes are too close together for an area this big: use a larger stepover");
    }
    let mix = |t: f64| a.iter().zip(&b).map(|(p, q)| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]).collect::<Vec<P2>>();
    Ok((0..=n)
        .map(|i| {
            let mut points = mix(i as f64 / n as f64);
            if closed {
                points.pop();
            }
            Line { points, closed }
        })
        .collect())
}

/// How far below the surface each go along projected curves is.
fn project_layers(plan: &Plan<'_>) -> Result<Vec<f64>> {
    let depth = plan.op.depth;
    if depth <= 0.0 {
        return Ok(vec![0.0]);
    }
    Ok(super::pass_depths(0.0, -depth, plan.layer(depth)?)?.into_iter().map(|z| -z).collect())
}

fn project(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Pass>> {
    if runs.is_empty() {
        return refuse("pick the edges to project onto the surface");
    }
    plan.drape_all(&curves(runs), |p, _| plan.all.at(p).is_finite())
}

/// Lines along the picked faces, or across them, from the points in rows of each.
fn flow_lines(plan: &Plan<'_>, flow: &[Flow]) -> Result<Vec<Line>> {
    if flow.is_empty() {
        return refuse("pick the faces whose shape the passes follow");
    }
    let ball = if plan.tool.shape == ToolShape::BallEndMill { plan.reach } else { 0.0 };
    let mut out = Vec::new();
    for f in flow {
        let (n, m) = (f.rows.len(), f.rows.first().map_or(0, Vec::len));
        if n < 2 || m < 2 || n.saturating_mul(m) > MAX_PATTERN || f.rows.iter().any(|r| r.len() != m || r.iter().flatten().any(|v| !v.is_finite())) {
            return refuse("a picked face's shape could not be read");
        }
        let at = |i: usize, j: usize| f.rows.get(i).and_then(|r| r.get(j)).copied().unwrap_or_default();
        // The tip's place for the cutter to touch the face there: a ball sits off along the face's normal.
        let tip = |i: usize, j: usize| {
            let diff = |a: P3, b: P3| [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let u = diff(at(i.saturating_sub(1), j), at((i + 1).min(n - 1), j));
            let v = diff(at(i, j.saturating_sub(1)), at(i, (j + 1).min(m - 1)));
            let k = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let l = hypot(hypot(k[0], k[1]), k[2]);
            let s = if l > 1e-12 { ball / l * if k[2] < 0.0 { -1.0 } else { 1.0 } } else { 0.0 };
            let p = at(i, j);
            [p[0] + k[0] * s, p[1] + k[1] * s]
        };
        // Passes run along the rows, or across them.
        let (lines, along) = if plan.op.across { (m, n) } else { (n, m) };
        let pick = |line: usize, k: usize| if plan.op.across { (k, line) } else { (line, k) };
        let space = |k: usize| -> f64 {
            (1..lines)
                .map(|l| {
                    let ((a, b), (c, d)) = (pick(l - 1, k), pick(l, k));
                    apart(at(a, b), at(c, d))
                })
                .sum()
        };
        let widest = (0..along).map(space).fold(0.0, f64::max);
        let count = count_of((widest / plan.step).ceil(), "passes")?;
        if count.saturating_mul(along) > MAX_PATTERN {
            return refuse("the passes are too close together for faces this big: use a larger stepover");
        }
        for c in 0..=count {
            let x = (lines - 1) as f64 * c as f64 / count as f64;
            let (l, t) = ((x as usize).min(lines - 2), x - (x as usize).min(lines - 2) as f64);
            let points = (0..along)
                .map(|k| {
                    let ((a, b), (c, d)) = (pick(l, k), pick(l + 1, k));
                    let (p, q) = (tip(a, b), tip(c, d));
                    [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
                })
                .collect();
            out.push(Line { points, closed: false });
        }
    }
    Ok(out)
}

// ----- Even distances along the surface -----

/// The grid over the body with the tip's height at each point and whether passes run there.
struct Ground {
    g: Grid,
    z: Vec<f64>,
    on: Vec<bool>,
}

impl Ground {
    fn new(plan: &Plan<'_>, runs: &(impl Fn(P2, f64) -> bool + Sync)) -> Result<Self> {
        let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], 0.0)?;
        let all = g.map(|p| {
            let z = plan.height(p);
            (z, runs(p, z))
        })?;
        Ok(Self { z: all.iter().map(|a| a.0).collect(), on: all.iter().map(|a| a.1).collect(), g })
    }

    fn is(&self, k: usize) -> bool {
        self.on.get(k).copied().unwrap_or(false)
    }

    /// The points at the edge of where passes run, half a square from it.
    fn rim(&self) -> Vec<(usize, f64)> {
        (0..self.g.count())
            .filter(|k| self.is(*k) && self.g.round(*k).iter().any(|n| n.is_none_or(|n| !self.is(n))))
            .map(|k| (k, self.g.h / 2.0))
            .collect()
    }

    /// The points near `lines`, with how far along the surface they are from them.
    fn near(&self, plan: &Plan<'_>, lines: &[Line]) -> Vec<(usize, f64)> {
        let mut best: std::collections::BTreeMap<usize, f64> = std::collections::BTreeMap::new();
        for l in lines {
            let n = (line_length(l) / (self.g.h / 2.0)).ceil().clamp(1.0, 1e6) as usize;
            for p in evenly(l, n) {
                let Some(k) = self.g.nearest(p) else { continue };
                let z = plan.height(p);
                for k in self.g.round(k).into_iter().flatten().chain([k]) {
                    let q = self.g.point(k);
                    let d = apart([p[0], p[1], z], [q[0], q[1], self.z.get(k).copied().unwrap_or(z)]);
                    let had = best.entry(k).or_insert(f64::INFINITY);
                    *had = had.min(d);
                }
            }
        }
        best.into_iter().collect()
    }

    /// The outlines round where `far` is more than `d`, each point with whether it lies between two
    /// places passes run rather than at their edge.
    fn further(&self, far: &[f64], d: f64) -> Vec<Vec<(P2, bool)>> {
        let at = |k: usize| far.get(k).copied().filter(|f| f.is_finite());
        let inside: Vec<bool> = (0..self.g.count()).map(|k| at(k).is_some_and(|f| f > d)).collect();
        let cross = |a: usize, b: usize| {
            let (p, q) = (self.g.point(a), self.g.point(b));
            let (fa, fb) = (at(a).unwrap_or(d), at(b).unwrap_or(-self.g.h / 2.0));
            let t = if fa - fb > 1e-12 { ((fa - d) / (fa - fb)).clamp(0.0, 1.0) } else { 0.0 };
            ([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t], at(b).is_some())
        };
        outlines(&self.g, &inside, cross, |p| self.g.nearest(p).is_some_and(|k| inside.get(k).copied().unwrap_or(false)))
    }

    /// Which separate area of the points `inside` each belongs to, from 1, and how far the furthest
    /// point of each is.
    fn areas(&self, far: &[f64], d: f64) -> (Vec<u32>, Vec<f64>) {
        let more = |k: usize| far.get(k).is_some_and(|f| f.is_finite() && *f > d);
        let mut label = vec![0_u32; self.g.count()];
        let mut most = vec![0.0];
        for k in 0..self.g.count() {
            if !more(k) || label.get(k).is_none_or(|l| *l != 0) {
                continue;
            }
            let id = u32::try_from(most.len()).unwrap_or(u32::MAX);
            let mut furthest = 0.0_f64;
            let mut stack = vec![k];
            while let Some(k) = stack.pop() {
                let Some(l) = label.get_mut(k).filter(|l| **l == 0) else { continue };
                *l = id;
                furthest = furthest.max(far.get(k).copied().unwrap_or(0.0));
                stack.extend(self.g.round(k).into_iter().flatten().filter(|n| more(*n) && label.get(*n) == Some(&0)));
            }
            most.push(furthest);
        }
        (label, most)
    }
}

/// Rings in from the edge of where `runs` lets passes go, a stepover apart along the surface, and
/// one more in any middle the last ring leaves too wide. With `snug` the first runs right along the edge itself, a hair inside.
fn rings_along(plan: &Plan<'_>, runs: &(impl Fn(P2, f64) -> bool + Sync), snug: bool) -> Result<Vec<Pass>> {
    let ground = Ground::new(plan, runs)?;
    let far = distances(&ground.g, &ground.z, &ground.on, &ground.rim());
    let deepest = far.iter().copied().filter(|f| f.is_finite()).fold(0.0, f64::max);
    let n = count_of((deepest / plan.step).floor() + 1.0, "passes")?;
    let rings = each(2 * n, |i| {
        let whole = i % 2 == 0;
        let d = (i / 2) as f64 * plan.step
            + if whole && i == 0 && snug {
                ground.g.h * 0.55
            } else if whole {
                1e-3
            } else {
                plan.step / 2.0
            };
        let next = ((i / 2) + 1) as f64 * plan.step + 1e-3;
        let loops = ground.further(&far, d);
        if whole {
            return loops;
        }
        // Between two rings only where the next one never comes.
        let (label, most) = ground.areas(&far, d);
        let ends = |l: &Vec<(P2, bool)>| {
            let near = l.first().and_then(|(p, _)| ground.g.nearest(*p));
            let all = near.into_iter().flat_map(|k| ground.g.round(k).into_iter().flatten().chain([k]));
            let id = all.filter_map(|k| label.get(k)).copied().find(|id| *id != 0);
            id.and_then(|id| most.get(id as usize)).is_some_and(|m| *m <= next)
        };
        loops.into_iter().filter(ends).collect()
    })?;
    let turn = plan.op.direction == Direction::Conventional;
    // A hair clear of the edge all round, so rounding and thinning never put a point over it.
    let free = |p: P2| {
        [[0.0, 0.0], [PENCIL_GAP, 0.0], [-PENCIL_GAP, 0.0], [0.0, PENCIL_GAP], [0.0, -PENCIL_GAP]].iter().all(|d| {
            let q = [p[0] + d[0], p[1] + d[1]];
            runs(q, plan.height(q))
        })
    };
    let lines: Vec<Line> = rings
        .into_iter()
        .enumerate()
        .flat_map(|(i, all)| all.into_iter().map(move |l| (i, l)))
        .map(|(i, l)| {
            let ring: Vec<P2> = l.iter().map(|(p, _)| *p).collect();
            let ring = if i == 0 && snug { settle(&to_edge(&ring, ground.g.h, &free), ground.g.h, &free) } else { ring };
            let mut points = thin_ring(&ring, 0.002);
            if turn {
                points.reverse();
            }
            Line { points, closed: true }
        })
        .filter(|l| l.points.len() > 2 && line_length(l) > 2.0 * ground.g.h)
        .collect();
    plan.drape_all(&lines, |p, _| plan.line.at(p).is_finite())
}

/// The stretches of outlines that don't run along the edge of where passes go.
fn inner_lines(loops: Vec<Vec<(P2, bool)>>, h: f64) -> Vec<Line> {
    (loops.iter())
        .flat_map(|l| broken(l, |p| [p[0], p[1], 0.0], Direction::Climb))
        .map(|p| Line { closed: p.closed, points: thin(&p.points, 0.005).iter().map(|q| [q[0], q[1]]).collect() })
        .filter(|l| l.points.len() > 1 && line_length(l) > h)
        .collect()
}

/// Passes at even distances along the surface from the curves picked, or from the boundary.
fn geodesic(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Pass>> {
    if runs.is_empty() {
        return rings_along(plan, &|p, z| plan.runs(p, z), false);
    }
    let from = curves(runs);
    let ground = Ground::new(plan, &|p, z| plan.runs(p, z))?;
    let far = distances(&ground.g, &ground.z, &ground.on, &ground.near(plan, &from));
    let deepest = far.iter().copied().filter(|f| f.is_finite()).fold(0.0, f64::max);
    let n = count_of((deepest / plan.step).floor(), "passes")?;
    let mut lines = from;
    lines.extend(each(n, |i| inner_lines(ground.further(&far, (i + 1) as f64 * plan.step), ground.g.h))?.into_iter().flatten());
    plan.drape_all(&lines, |p, z| plan.runs(p, z))
}

/// Passes from the first curve to the second, evenly spaced along the surface between them.
fn blend(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Pass>> {
    let (a, b, closed) = pair(plan, runs)?;
    // Between them: inside one but not the other when closed, else inside the shape the two make.
    let odd = |ring: &[P2], p: P2| {
        let crossings = ring
            .iter()
            .zip(ring.iter().cycle().skip(1))
            .filter(|(u, v)| (u[1] > p[1]) != (v[1] > p[1]) && p[0] < u[0] + (p[1] - u[1]) / (v[1] - u[1]) * (v[0] - u[0]));
        crossings.count() % 2 == 1
    };
    let coarse = |l: &[P2]| thin(&l.iter().map(|p| [p[0], p[1], 0.0]).collect::<Vec<_>>(), 0.01).iter().map(|p| [p[0], p[1]]).collect::<Vec<P2>>();
    let (ca, cb) = (coarse(&a), coarse(&b));
    let whole: Vec<P2> = ca.iter().chain(cb.iter().rev()).copied().collect();
    let inside = |p: P2| if closed { odd(&ca, p) != odd(&cb, p) } else { odd(&whole, p) };
    let ground = Ground::new(plan, &|p, z| inside(p) && plan.runs(p, z))?;
    let line = |l: &[P2]| Line { points: l.to_vec(), closed: false };
    let (la, lb) = (line(&a), line(&b));
    let from = |l: &Line| distances(&ground.g, &ground.z, &ground.on, &ground.near(plan, std::slice::from_ref(l)));
    let (da, db) = (from(&la), from(&lb));
    let widest = da.iter().zip(&db).filter(|(p, q)| p.is_finite() && q.is_finite()).map(|(p, q)| p + q).fold(0.0, f64::max);
    let n = count_of((widest / plan.step).ceil(), "passes")?;
    let share: Vec<f64> =
        da.iter().zip(&db).map(|(p, q)| if p.is_finite() && q.is_finite() { p / (p + q).max(1e-9) } else { f64::INFINITY }).collect();
    let mut lines = vec![la];
    lines.extend(each(n.saturating_sub(1), |i| inner_lines(ground.further(&share, (i + 1) as f64 / n as f64), ground.g.h))?.into_iter().flatten());
    lines.push(lb);
    plan.drape_all(&lines, |p, z| plan.runs(p, z))
}

// ----- Corners -----

/// Rings over only what a larger tool left: where this one, resting on the body, is below the
/// lowest surface that one could make.
fn corner(plan: &Plan<'_>) -> Result<Vec<Pass>> {
    let d = plan.op.previous_diameter;
    let d = if d > 0.0 { d } else { 2.0 * plan.tool.diameter };
    if d <= plan.tool.diameter + 1e-6 {
        return refuse(format!("the previous tool must be larger than this one ({:.3} mm)", plan.tool.diameter));
    }
    let before = Tool { diameter: d, ..plan.tool.clone() };
    let (small, large) = (Cutter::new(plan.tool, plan.op.stock_to_leave)?, Cutter::new(&before, plan.op.stock_to_leave)?);
    let on_body = Surface::new(plan.body, false, large, plan.op.floor_to_leave)?;
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], 2.0 * large.radius())?;
    let kernel = |c: &Cutter| -> Vec<(isize, isize, f64)> {
        let n = (c.radius() / g.h).floor() as isize;
        let all = (-n..=n).flat_map(|j| (-n..=n).map(move |i| (i, j)));
        all.map(|(i, j)| (i, j, hypot(i as f64 * g.h, j as f64 * g.h)))
            .filter(|(_, _, r)| *r <= c.radius())
            .map(|(i, j, r)| (i, j, c.height(r)))
            .collect()
    };
    let (ks, kl) = (kernel(&small), kernel(&large));
    let tips = g.map(|p| on_body.at(p).max(plan.floor))?;
    let at = |v: &[f64], k: usize, i: isize, j: isize| {
        let (x, y) = ((k % g.nx).checked_add_signed(i)?, (k / g.nx).checked_add_signed(j)?);
        if x < g.nx && y < g.ny { v.get(y * g.nx + x).copied() } else { None }
    };
    // The lowest the larger cutter's surface comes over each point.
    let rows = |f: &(dyn Fn(usize) -> f64 + Sync)| -> Result<Vec<f64>> {
        Ok(each(g.ny, |j| (0..g.nx).map(|i| f(j * g.nx + i)).collect::<Vec<_>>())?.into_iter().flatten().collect())
    };
    let left = rows(&|k| kl.iter().filter_map(|(i, j, up)| Some(at(&tips, k, *i, *j)? + up)).fold(f64::INFINITY, f64::min))?;
    // Steps of the grid blur how far each reached by about this much on a slope.
    let least = 0.05_f64.max(g.h * 0.25);
    // On a slope that goes on to both sides, by its rise over a square: at the foot of a wall one
    // side is level, and what is left there counts.
    let blur = |p: P2, z: f64| {
        let off = |d: P2| (plan.height([p[0] + d[0], p[1] + d[1]]) - z).abs();
        let both = |d: P2| off(d).min(off([-d[0], -d[1]]));
        both([g.h, 0.0]).max(both([0.0, g.h]))
    };
    let bites = |p: P2, z: f64| {
        plan.runs(p, z)
            && g.nearest(p).is_some_and(|k| {
                let deep = ks.iter().filter_map(|(i, j, up)| Some(at(&left, k, *i, *j)? - z - up)).filter(|v| v.is_finite());
                let deep = deep.fold(0.0, f64::max);
                deep > least && deep > 2.0 * blur(p, z)
            })
    };
    rings_along(plan, &bites, true)
}

/// Along inside corners: where the way of the tip bends sharply up, which is where the cutter
/// touches the body in two places.
fn pencil(plan: &Plan<'_>) -> Result<Vec<Pass>> {
    let ground = Ground::new(plan, &|p, z| plan.line.at(p).is_finite() && plan.all.at(p) >= plan.floor - 1e-9 && plan.on_picked(p, z))?;
    let g = &ground.g;
    let z = |k: Option<usize>| k.and_then(|k| ground.z.get(k)).copied();
    // How sharply the way bends up at a point, along each of four lines through it.
    let bends: Vec<Option<(f64, usize)>> = (0..g.count())
        .map(|k| {
            if !ground.is(k) {
                return None;
            }
            let ring = g.round(k);
            let here = z(Some(k))?;
            (0..4)
                .filter_map(|d| {
                    let l = if d % 2 == 0 { g.h } else { g.h * std::f64::consts::SQRT_2 };
                    let (p, q) = (z(*ring.get(d)?)?, z(*ring.get(d + 4)?)?);
                    Some(((p + q - 2.0 * here) / l, d))
                })
                .fold(None, |best: Option<(f64, usize)>, b| if best.is_none_or(|a| b.0 > a.0) { Some(b) } else { best })
                .filter(|(b, _)| *b > PENCIL_BEND)
        })
        .collect();
    let bend = |k: usize| bends.get(k).copied().flatten();
    // Only the sharpest of neighbours across the corner.
    let mut on: Vec<bool> = (0..g.count())
        .map(|k| {
            bend(k).is_some_and(|(b, d)| {
                let ring = g.round(k);
                let beside = |s: usize| ring.get(s).copied().flatten().and_then(bend).map_or(0.0, |(b, _)| b);
                b >= beside(d) && b > beside(d + 4)
            })
        })
        .collect();
    let mut lines = Vec::new();
    // From the ends of each chain first, then what is left goes round.
    for ends in [true, false] {
        for k in 0..g.count() {
            let is = |on: &[bool], k: usize| on.get(k).copied().unwrap_or(false);
            let count = g.round(k).into_iter().flatten().filter(|n| is(&on, *n)).count();
            if !is(&on, k) || (ends && count > 1) {
                continue;
            }
            let mut chain = Vec::new();
            let mut now = Some(k);
            while let Some(k) = now {
                chain.push(k);
                if let Some(o) = on.get_mut(k) {
                    *o = false;
                }
                let ring = g.round(k);
                // Straight neighbours before corner ones, then across a gap of one.
                let near = [0, 2, 4, 6, 1, 3, 5, 7].into_iter().filter_map(|s| ring.get(s).copied().flatten()).find(|n| is(&on, *n));
                now = near.or_else(|| {
                    let back = chain.len().checked_sub(4).and_then(|i| chain.get(i))?;
                    let (a, b) = (g.point(*back), g.point(k));
                    let ahead = |n: usize| (g.point(n)[0] - b[0]) * (b[0] - a[0]) + (g.point(n)[1] - b[1]) * (b[1] - a[1]) > 0.0;
                    ring.into_iter().flatten().flat_map(|n| g.round(n).into_iter().flatten()).find(|n| is(&on, *n) && ahead(*n))
                });
            }
            if chain.len() < 4 {
                continue;
            }
            let closed = chain.len() > 8
                && chain.first().zip(chain.last()).is_some_and(|(a, b)| {
                    let (a, b) = (g.point(*a), g.point(*b));
                    hypot(a[0] - b[0], a[1] - b[1]) < 2.5 * g.h
                });
            lines.push(Line { points: chain.into_iter().map(|k| g.point(k)).collect(), closed });
        }
    }
    let placed: Vec<Line> = each(lines.len(), |i| lines.get(i).map(|l| in_corner(plan, l, g.h)).unwrap_or_default())?;
    let slope_ok = |p: P2, side: P2| {
        // The corner's own slope: along it.
        let d = 0.1;
        let rise = plan.height([p[0] - side[1] * d, p[1] + side[0] * d]) - plan.height([p[0] + side[1] * d, p[1] - side[0] * d]);
        plan.slope_fits(atan((rise / (2.0 * d)).abs()))
    };
    let mut passes: Vec<Pass> = Vec::new();
    for l in &placed {
        let n = l.points.len();
        let ring: Vec<(P2, bool)> = (0..n)
            .filter_map(|i| {
                let before = if l.closed { (i + n - 1) % n } else { i.saturating_sub(1) };
                let after = if l.closed { (i + 1) % n } else { (i + 1).min(n - 1) };
                Some((*l.points.get(i)?, right_of(*l.points.get(before)?, *l.points.get(after)?)))
            })
            .map(|(p, side)| (p, slope_ok(p, side)))
            .collect();
        let place = |p: P2| [p[0], p[1], plan.height(p)];
        let mut made = if l.closed {
            broken(&ring, place, Direction::Climb)
        } else {
            ring.split(|(_, ok)| !ok)
                .filter(|s| s.len() > 1)
                .map(|s| Pass { points: s.iter().map(|(p, _)| place(*p)).collect(), closed: false })
                .collect()
        };
        made.iter_mut().for_each(|p| p.points = rested(plan, &p.points, p.closed));
        passes.extend(made);
    }
    if plan.op.side_passes > 0 && !placed.is_empty() {
        let far = distances(&ground.g, &ground.z, &ground.on, &ground.near(plan, &placed));
        let beside = each(plan.op.side_passes as usize, |i| inner_lines(ground.further(&far, (i + 1) as f64 * plan.step), g.h))?;
        // The corner itself last, when what is beside it is gone.
        let lines: Vec<Line> = beside.into_iter().rev().flatten().collect();
        let mut all = plan.drape_all(&lines, |p, z| plan.runs(p, z))?;
        all.extend(passes);
        passes = all;
    }
    Ok(passes)
}

/// Moves each point of a chain of grid points across it into the corner itself.
fn in_corner(plan: &Plan<'_>, l: &Line, h: f64) -> Line {
    let n = l.points.len();
    let at = |i: isize| {
        let i = if l.closed { i.rem_euclid(n as isize) } else { i.clamp(0, n as isize - 1) };
        l.points.get(i as usize).copied().unwrap_or_default()
    };
    let points: Vec<P2> = (0..n as isize)
        .map(|i| {
            let side = right_of(at(i - 3), at(i + 3));
            let p = at(i);
            let to = |s: f64| [p[0] + side[0] * s, p[1] + side[1] * s];
            let height = |s: f64| plan.height(to(s));
            let bend = |s: f64, d: f64| (height(s + d) + height(s - d) - 2.0 * height(s)) / d;
            let (mut s, mut d) = (0.0, h);
            for _ in 0..8 {
                d /= 2.0;
                let best =
                    [s, s - d, s + d].into_iter().map(|c| (c, bend(c, d))).fold((s, f64::NEG_INFINITY), |b, c| if c.1 > b.1 + 1e-9 { c } else { b });
                s = best.0;
            }
            // Beside a wall, a hair off it, so going straight between points doesn't climb it.
            let up = |way: f64| height(s + way * 2.0 * d) - height(s);
            let off = if up(1.0) > 20.0 * d {
                -PENCIL_GAP
            } else if up(-1.0) > 20.0 * d {
                PENCIL_GAP
            } else {
                0.0
            };
            to(s + off)
        })
        .collect();
    // Out of line by a square or more: the corner turned away there.
    let smooth: Vec<P2> = (0..points.len())
        .filter(|i| {
            let (a, b) = (at(*i as isize), points.get(*i).copied().unwrap_or_default());
            hypot(a[0] - b[0], a[1] - b[1]) < 0.98 * h
        })
        .filter_map(|i| points.get(i).copied())
        .collect();
    Line { points: smooth, closed: l.closed }
}

/// `points` with more between where the straight way would go into the body: beside it if there is
/// room within a hair, else over.
fn rested(plan: &Plan<'_>, points: &[P3], closed: bool) -> Vec<P3> {
    let mut out: Vec<P3> = Vec::with_capacity(points.len());
    let close = if closed { points.first() } else { None };
    for (i, a) in points.iter().enumerate() {
        out.push(*a);
        let Some(b) = points.get(i + 1).or(close) else { continue };
        let side = right_of([a[0], a[1]], [b[0], b[1]]);
        for t in [0.25, 0.5, 0.75] {
            let m = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let line = a[2] + (b[2] - a[2]) * t;
            let z = plan.height(m);
            if z <= line + plan.op.tolerance {
                continue;
            }
            let near = [0.01, -0.01, 0.02, -0.02, 0.04, -0.04, 0.08, -0.08].into_iter().map(|d| [m[0] + side[0] * d, m[1] + side[1] * d]);
            let found = near.map(|q| [q[0], q[1], plan.height(q)]).find(|q| q[2] <= line + plan.op.tolerance);
            out.push(found.unwrap_or([m[0], m[1], z]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{STRATEGIES, StepMode, Stepdown};
    use crate::profile::RunPoint;
    use crate::toolpath::Move;

    type Quad = [P3; 4];

    fn body(quads: Vec<Quad>, picked: impl Fn(&Quad) -> bool) -> Body {
        let mut b = Body::default();
        for q in quads {
            let [p, r, s, t] = q;
            for tri in [[p, r, s], [p, s, t]] {
                b.triangles.push(tri);
                b.picked.push(picked(&q));
            }
        }
        b
    }

    /// The upper side of a shape `f` over 40 × 30 mm, in squares, with sides down to 0.
    fn land(f: impl Fn(f64, f64) -> f64) -> Vec<Quad> {
        let (nx, ny) = (80, 60);
        let at = |i: usize, j: usize| {
            let (x, y) = (i as f64 * 0.5, j as f64 * 0.5);
            [x, y, f(x, y)]
        };
        let mut q = Vec::new();
        for j in 0..ny {
            for i in 0..nx {
                q.push([at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        let foot = |p: P3| [p[0], p[1], 0.0];
        for i in 0..nx {
            q.push([foot(at(i, 0)), foot(at(i + 1, 0)), at(i + 1, 0), at(i, 0)]);
            q.push([foot(at(i + 1, ny)), foot(at(i, ny)), at(i, ny), at(i + 1, ny)]);
        }
        for j in 0..ny {
            q.push([foot(at(0, j + 1)), foot(at(0, j)), at(0, j), at(0, j + 1)]);
            q.push([foot(at(nx, j)), foot(at(nx, j + 1)), at(nx, j + 1), at(nx, j)]);
        }
        q
    }

    /// A dome of radius 12 standing 8 mm out of a floor at 4 mm.
    fn dome(x: f64, y: f64) -> f64 {
        let r = hypot(x - 20.0, y - 15.0);
        4.0 + ((169.0 - r * r).max(0.0).sqrt() - 5.0).max(0.0)
    }

    /// A step: 10 mm high left of x = 20, 4 mm right of it, with an upright wall between.
    fn step() -> Vec<Quad> {
        let wall = |x: f64, lo: f64, hi: f64| [[x, 0.0, lo], [x, 30.0, lo], [x, 30.0, hi], [x, 0.0, hi]];
        let top = |a: f64, b: f64, z: f64| [[a, 0.0, z], [b, 0.0, z], [b, 30.0, z], [a, 30.0, z]];
        let side = |y: f64, a: f64, b: f64, z: f64| [[a, y, 0.0], [b, y, 0.0], [b, y, z], [a, y, z]];
        vec![
            top(0.0, 20.0, 10.0),
            top(20.0, 40.0, 4.0),
            wall(20.0, 4.0, 10.0),
            wall(0.0, 0.0, 10.0),
            wall(40.0, 0.0, 4.0),
            side(0.0, 0.0, 20.0, 10.0),
            side(0.0, 20.0, 40.0, 4.0),
            side(30.0, 0.0, 20.0, 10.0),
            side(30.0, 20.0, 40.0, 4.0),
        ]
    }

    fn stock() -> Bounds {
        Bounds { min: [-4.0, -4.0, 0.0], max: [44.0, 34.0, 13.0] }
    }

    fn tool(shape: ToolShape) -> Tool {
        let mut t = Tool { diameter: 4.0, flute_length: 20.0, ..Tool::template(shape) };
        t.stickout = t.stickout.max(30.0);
        t
    }

    fn ball() -> Tool {
        tool(ToolShape::BallEndMill)
    }

    fn mill() -> Tool {
        tool(ToolShape::FlatEndMill)
    }

    fn curve(points: &[P2]) -> Run {
        let points = points.iter().map(|p| RunPoint { at: [p[0], p[1], 0.0], bulge: 0.0 }).collect();
        Run { points, closed: false, chamfer: 0.0, chamfer_slope: 0.0, sided: false }
    }

    fn two_curves() -> Vec<Run> {
        vec![curve(&[[2.0, 3.0], [20.0, 1.0], [38.0, 3.0]]), curve(&[[38.0, 27.0], [2.0, 27.0]])]
    }

    fn flow(f: impl Fn(f64, f64) -> f64) -> Vec<Flow> {
        let row = |i: usize| (0..=60).map(|j| [i as f64 * 0.5, j as f64 * 0.5, f(i as f64 * 0.5, j as f64 * 0.5)]).collect();
        vec![Flow { rows: (0..=80).map(row).collect() }]
    }

    fn run(b: &Body, op: &Surfacing, t: &Tool) -> Result<Toolpath> {
        let all = two_curves();
        let runs: &[Run] = if op.strategy.needs_picks() && op.strategy != Strategy::Flow { &all } else { &[] };
        surfacing(b, runs, &flow(dome), op, t, &stock())
    }

    /// Every place along the cuts, no more than 0.1 mm apart, each with whether it is a rapid.
    fn along(path: &Toolpath) -> Vec<(P3, bool)> {
        let mut out = Vec::new();
        let mut at: Option<P3> = None;
        for m in &path.moves {
            let to = m.to();
            let from = at.unwrap_or(to);
            let rapid = matches!(m, Move::Rapid { .. });
            // Arcs lie in the level clearing, where their ends and chords are looked at.
            let n = (apart(from, to) / 0.1).ceil().max(1.0) as usize;
            if matches!(m, Move::Arc { .. }) {
                out.push((to, false));
            } else {
                out.extend((1..=n).map(|k| {
                    let t = k as f64 / n as f64;
                    ([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, from[2] + (to[2] - from[2]) * t], rapid)
                }));
            }
            at = Some(to);
        }
        out
    }

    /// The deepest any part of the path cuts into the body (mm).
    fn gouge(b: &Body, op: &Surfacing, t: &Tool, path: &Toolpath) -> f64 {
        let s = Surface::new(b, false, Cutter::new(t, op.stock_to_leave).unwrap(), op.floor_to_leave).unwrap();
        let places = along(path);
        let worst = each(places.len(), |i| {
            let p = places[i].0;
            // Beside an upright wall a hair sideways counts for a hair, not for the wall's height.
            [[0.0, 0.0], [0.015, 0.0], [-0.015, 0.0], [0.0, 0.015], [0.0, -0.015]]
                .iter()
                .map(|d| s.at([p[0] + d[0], p[1] + d[1]]) - p[2])
                .fold(f64::INFINITY, f64::min)
        });
        worst.unwrap().into_iter().fold(0.0, f64::max)
    }

    /// The most left standing over the surface at places where `f` says to look, sampled 1 mm apart.
    fn left(b: &Body, t: &Tool, path: &Toolpath, look: impl Fn(P2) -> bool) -> f64 {
        let c = Cutter::new(t, 0.0).unwrap();
        let line = Surface::new(b, false, Cutter::line(), 0.0).unwrap();
        let places: Vec<P3> = along(path).into_iter().filter(|(_, rapid)| !rapid).map(|(p, _)| p).collect();
        let spots: Vec<P2> = (1..40).flat_map(|i| (1..30).map(move |j| [f64::from(i) + 0.03, f64::from(j) + 0.04])).filter(|p| look(*p)).collect();
        assert!(!spots.is_empty());
        let over = each(spots.len(), |i| {
            let p = spots[i];
            let near = places.iter().map(|q| (hypot(q[0] - p[0], q[1] - p[1]), q[2])).filter(|(d, _)| *d <= c.radius());
            near.map(|(d, z)| z + c.height(d)).fold(f64::INFINITY, f64::min) - line.at(p)
        });
        over.unwrap().into_iter().fold(0.0, f64::max)
    }

    fn setting(strategy: Strategy) -> Surfacing {
        Surfacing { stepover: 0.8, stock_to_leave: 0.0, floor_to_leave: 0.0, ..Surfacing::new(strategy) }
    }

    /// The tool each strategy is tried with.
    fn suited(s: Strategy) -> Tool {
        if s.clears() || s == Strategy::Flat { mill() } else { ball() }
    }

    #[test]
    fn no_strategy_cuts_into_the_body() {
        let shapes = [("dome", body(land(dome), |_| false)), ("step", body(step(), |_| false))];
        for (name, b) in &shapes {
            for s in STRATEGIES.iter().copied() {
                let (op, t) = (setting(s), suited(s));
                match run(b, &op, &t) {
                    Ok(path) => {
                        let g = gouge(b, &op, &t, &path);
                        assert!(g < 0.03, "{} cuts {g} mm into the {name}", s.id());
                        assert!(path.cut_length > 10.0, "{} on the {name}", s.id());
                    }
                    Err(e) => panic!("{} on the {name}: {e}", s.id()),
                }
            }
        }
    }

    #[test]
    fn stock_left_is_left() {
        let b = body(land(dome), |_| false);
        for s in STRATEGIES.iter().copied() {
            let op = Surfacing { stock_to_leave: 0.4, floor_to_leave: 0.2, ..setting(s) };
            let t = suited(s);
            let path = run(&b, &op, &t).unwrap_or_else(|e| panic!("{}: {e}", s.id()));
            assert!(gouge(&b, &op, &t, &path) < 0.03, "{}", s.id());
        }
    }

    #[test]
    fn passes_over_a_surface_leave_only_low_ridges() {
        let b = body(land(dome), |_| false);
        // Not in the corner round the dome, which a ball can't reach into.
        let reached = |p: P2| {
            let r = hypot(p[0] - 20.0, p[1] - 15.0);
            !(9.0..16.0).contains(&r)
        };
        for s in [
            Strategy::Parallel,
            Strategy::Scallop,
            Strategy::Spiral,
            Strategy::Radial,
            Strategy::MorphedSpiral,
            Strategy::Flow,
            Strategy::Geodesic,
            Strategy::SteepShallow,
        ] {
            let path = run(&b, &setting(s), &ball()).unwrap();
            let most = left(&b, &ball(), &path, reached);
            assert!(most < 0.12, "{} leaves {most}", s.id());
        }
        // The ones between two curves reach as far as the curves.
        let within = |p: P2| reached(p) && (4.0..36.0).contains(&p[0]) && (4.0..26.0).contains(&p[1]);
        for s in [Strategy::Blend, Strategy::Morph] {
            for across in [false, true] {
                let path = run(&b, &Surfacing { across, ..setting(s) }, &ball()).unwrap();
                let most = left(&b, &ball(), &path, within);
                assert!(most < 0.12, "{} across {across} leaves {most}", s.id());
            }
        }
    }

    #[test]
    fn clearing_takes_every_layer_down_to_the_level_areas() {
        let b = body(step(), |_| false);
        for s in [Strategy::Adaptive3d, Strategy::Pocket3d] {
            let path = run(&b, &setting(s), &mill()).unwrap();
            let most = left(&b, &mill(), &path, |p| (p[0] - 20.0).abs() > 1.5);
            assert!(most < 0.01, "{} leaves {most}", s.id());
        }
        let path = run(&b, &setting(Strategy::Flat), &mill()).unwrap();
        assert!(left(&b, &mill(), &path, |p| (p[0] - 20.0).abs() > 1.5) < 0.01);
        assert_eq!(path.passes, 2, "one go at each of the two level areas");
    }

    #[test]
    fn no_rapid_goes_below_the_stock_top() {
        let b = body(land(dome), |_| false);
        for s in STRATEGIES.iter().copied() {
            let path = run(&b, &setting(s), &suited(s)).unwrap();
            let mut at = f64::INFINITY;
            for m in &path.moves {
                let z = m.to()[2];
                if matches!(m, Move::Rapid { .. }) && !s.clears() {
                    // Straight up is always free.
                    assert!(z >= stock().max[2] - 1e-9 || z >= at, "{}", s.id());
                }
                at = z;
            }
        }
    }

    #[test]
    fn walls_are_cut_layer_by_layer_and_a_ramp_never_rises() {
        let b = body(land(dome), |_| false);
        let stepdown = Stepdown { mode: StepMode::Depth, depth: 1.0, ..Stepdown::default() };
        let contour = run(&b, &Surfacing { stepdown, ..setting(Strategy::Contour3d) }, &ball()).unwrap();
        let mut last = f64::INFINITY;
        let mut heights = 0;
        for m in &contour.moves {
            if let Move::Line { to, .. } = m
                && (to[2] - last).abs() > 1e-6
                && to[2] < last
            {
                assert!(last - to[2] <= 1.0 + 1e-6 || last > 12.0, "from {last} to {}", to[2]);
                last = to[2];
                heights += 1;
            }
        }
        assert!(heights >= 12, "{heights}");
        let ramp = run(&b, &Surfacing { stepdown, ..setting(Strategy::Ramp) }, &ball()).unwrap();
        let cuts: Vec<f64> = ramp.moves.iter().filter(|m| matches!(m, Move::Line { .. })).map(|m| m.to()[2]).collect();
        assert!(cuts.windows(2).all(|w| w[1] <= w[0] + 1e-3), "it only ever sinks");
        assert!((cuts.last().unwrap()).abs() < 1e-6, "to the bottom");
    }

    #[test]
    fn steep_and_shallow_slopes_are_kept_apart() {
        let b = body(land(dome), |_| false);
        let op = Surfacing { slope_from: 0.0, slope_to: 20.0, ..setting(Strategy::Parallel) };
        let path = run(&b, &op, &ball()).unwrap();
        let whole = run(&b, &setting(Strategy::Parallel), &ball()).unwrap();
        assert!(path.cut_length < 0.95 * whole.cut_length);
        // On the ball's way over the dome, 20° is this far from the middle.
        let edge = 15.0 * sin(20f64.to_radians());
        let cuts = along(&path).into_iter().filter(|(p, r)| !r && p[2] < 12.5 && p[2] > 4.5);
        let stray = cuts.filter(|(p, _)| hypot(p[0] - 20.0, p[1] - 15.0) > edge + 0.3).count();
        assert!(stray < along(&path).len() / 10, "{stray} places on the steep part");
    }

    #[test]
    fn picked_faces_bound_the_passes() {
        let low = body(step(), |q| q.iter().all(|p| p[2] == 4.0));
        for s in [Strategy::Parallel, Strategy::Scallop, Strategy::Flat, Strategy::Geodesic, Strategy::Spiral] {
            let path = run(&low, &setting(s), &suited(s)).unwrap();
            let cuts: Vec<P3> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(|m| m.to()).filter(|p| p[2] < 12.0).collect();
            assert!(!cuts.is_empty());
            // Past the ends of the wall the cutter goes round its corners.
            let clear = |p: &P3| p[0] > 21.9 || !(0.0..=30.0).contains(&p[1]);
            assert!(cuts.iter().all(|p| clear(p) && p[2] > 4.0 - 1e-6 && (p[2] < 4.0 + 1e-6 || s == Strategy::Flat)), "{}", s.id());
        }
    }

    #[test]
    fn a_pencil_cut_runs_along_the_inside_corner() {
        let b = body(step(), |_| false);
        let path = run(&b, &setting(Strategy::Pencil), &ball()).unwrap();
        let cuts: Vec<P3> = along(&path).into_iter().filter(|(p, r)| !r && (p[2] - 4.0).abs() < 1e-3).map(|(p, _)| p).collect();
        assert!(cuts.iter().all(|p| (p[0] - 22.0).abs() < 0.05), "a radius from the wall");
        let (lo, hi) = cuts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |b, p| (b.0.min(p[1]), b.1.max(p[1])));
        assert!(lo < 0.6 && hi > 29.4, "{lo} to {hi}");
        let wide = run(&b, &Surfacing { side_passes: 3, ..setting(Strategy::Pencil) }, &ball()).unwrap();
        assert!(wide.cut_length > 2.0 * path.cut_length);
    }

    #[test]
    fn corners_are_cut_only_where_the_larger_tool_left_some() {
        let b = body(step(), |_| false);
        let op = Surfacing { previous_diameter: 12.0, stepover: 0.4, ..setting(Strategy::Corner) };
        let path = run(&b, &op, &ball()).unwrap();
        for (p, _) in along(&path).into_iter().filter(|(p, r)| !r && (p[2] - 4.0).abs() < 1e-3) {
            assert!((21.9..27.0).contains(&p[0]), "{p:?}");
        }
        assert!(run(&b, &Surfacing { previous_diameter: 3.0, ..op }, &ball()).is_err());
    }

    #[test]
    fn corner_passes_stay_at_the_foot_of_a_round_wall() {
        let rim = |i: i32, z: f64| {
            let turn = f64::from(i) / 48.0 * TAU;
            [20.0 + 8.0 * cos(turn), 15.0 + 8.0 * sin(turn), z]
        };
        let mut quads = land(|_, _| 4.0);
        for i in 0..48 {
            quads.push([rim(i, 4.0), rim(i + 1, 4.0), rim(i + 1, 12.0), rim(i, 12.0)]);
            quads.push([rim(i, 12.0), rim(i + 1, 12.0), [20.0, 15.0, 12.0], [20.0, 15.0, 12.0]]);
        }
        let b = body(quads, |_| false);
        let op = Surfacing { previous_diameter: 12.0, ..setting(Strategy::Corner) };
        let path = run(&b, &op, &ball()).unwrap();
        let places = along(&path);
        let sideways = places.windows(2).filter(|w| !w[1].1 && hypot(w[1].0[0] - w[0].0[0], w[1].0[1] - w[0].0[1]) > 1e-6);
        let highest = sideways.map(|w| w[1].0[2]).fold(0.0, f64::max);
        assert!((4.0..6.5).contains(&highest), "{highest}");
    }

    #[test]
    fn rings_are_not_joined_across_a_corner() {
        // A block with a strip round it no wider than the cutter's radius: at its corners the strip
        // leaves four specks, each with an arc the straight way back would cross.
        let b = body(step(), |_| false);
        let t = mill();
        let (min, max) = b.bounds();
        let r = t.diameter / 2.0;
        let round = Bounds { min: [min[0] - r, min[1] - r, min[2]], max: [max[0] + r, max[1] + r, max[2] + 1.0] };
        let op = Surfacing { stepover: 1.6, ..setting(Strategy::Pocket3d) };
        let path = surfacing(&b, &[], &[], &op, &t, &round).unwrap();
        assert!(gouge(&b, &op, &t, &path) < 0.02);
    }

    #[test]
    fn picked_edges_that_meet_make_one_curve() {
        let runs =
            [curve(&[[0.0, 0.0], [5.0, 0.0]]), curve(&[[9.0, 9.0], [9.0, 5.0]]), curve(&[[5.0, 5.0], [5.0, 0.0]]), curve(&[[5.0, 5.0], [0.0, 0.0]])];
        let made = curves(&runs);
        assert_eq!(made.iter().map(|l| (l.points.len(), l.closed)).collect::<Vec<_>>(), [(3, true), (2, false)]);
    }

    #[test]
    fn projected_curves_are_cut_to_their_depth() {
        let b = body(land(dome), |_| false);
        let stepdown = Stepdown { mode: StepMode::Passes, passes: 2, ..Stepdown::default() };
        let op = Surfacing { depth: 0.5, stepdown, ..setting(Strategy::Project) };
        let path = run(&b, &op, &ball()).unwrap();
        assert_eq!(path.passes, 2);
        let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        assert!((low - 3.5).abs() < 1e-6, "{low}");
        assert!(surfacing(&b, &[], &[], &op, &ball(), &stock()).is_err(), "nothing picked");
    }

    #[test]
    fn unusable_input_is_refused_not_a_crash() {
        let b = body(step(), |_| false);
        for s in STRATEGIES.iter().copied() {
            let t = suited(s);
            for bad in [
                Surfacing { stepover: f64::NAN, ..setting(s) },
                Surfacing { stepover: 1e-9, ..setting(s) },
                Surfacing { stock_to_leave: f64::INFINITY, ..setting(s) },
                Surfacing { slope_from: 50.0, slope_to: 10.0, ..setting(s) },
                Surfacing { tolerance: 0.0, ..setting(s) },
                Surfacing { side_passes: u32::MAX, ..setting(s) },
            ] {
                assert!(run(&b, &bad, &t).is_err(), "{} {bad:?}", s.id());
            }
            // Odd but allowed: an answer or a refusal, never a crash.
            for odd in [
                Surfacing { own_centre: true, centre_x: 9e4, inner_radius: 9e3, ..setting(s) },
                Surfacing { bottom_offset: 50.0, ..setting(s) },
                Surfacing { stock_to_leave: 9.0, stepover: 50.0, ..setting(s) },
            ] {
                let _ = run(&b, &odd, &t);
            }
            assert!(surfacing(&Body::default(), &[], &[], &setting(s), &t, &stock()).is_err());
            let _ = surfacing(
                &b,
                &[curve(&[[5.0, 5.0]]), curve(&[[5.0, 5.0], [5.0, 5.0]])],
                &[Flow { rows: vec![vec![[0.0; 3]; 2]; 2] }],
                &setting(s),
                &t,
                &stock(),
            );
            assert!(
                surfacing(&b, &two_curves(), &flow(dome), &setting(s), &Tool { stickout: 5.0, flute_length: 4.0, ..t }, &stock()).is_err(),
                "{} deeper than the tool",
                s.id()
            );
        }
    }
}
