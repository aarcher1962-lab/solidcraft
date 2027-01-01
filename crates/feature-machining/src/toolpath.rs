//! Toolpaths: the moves the cutter's tip makes, in the setup's own coordinates (mm, Z up). The post turns
//! them into G-code in the setup's work coordinates.

use cad_geom::det::{atan2, cos, hypot, sin};
use cavalier_contours::polyline::PlineVertex;
use cavalier_contours::polyline::{PlineSource, PlineSourceMut, Polyline, seg_arc_radius_and_center, seg_length};
use cavalier_contours::shape_algorithms::{Shape, ShapeOffsetOptions};
use serde::{Deserialize, Serialize};

use crate::operation::{Contour, Direction, Drill, Pocket, Side, Stepdown, TabShape, Tabs};
use crate::profile::{Hole, Profile};
use crate::tools::Tool;
use crate::{MachiningError, Result};

mod adaptive;
mod contour;
mod drill;
mod edges;
mod engrave;
mod facing;
mod finish;
mod linked;
mod pocket;
mod round;
mod slot;
mod surfacing;
mod tabs;
pub use adaptive::adaptive;
pub use contour::contour;
pub use drill::{PLUNGE_FIT, drill};
use drill::{helix_down, nearest_order};
pub use edges::{chamfer, trace};
pub use engrave::{Carving, engrave};
pub use facing::facing;
pub use linked::linked;
use pocket::rings;
pub use pocket::{MAX_ISLANDS, MAX_RINGS, pocket};
pub use round::{bore, circular, thread};
pub use slot::{is_slot, slot};
pub use surfacing::{Flow, surfacing};
pub use tabs::{TabPlan, shared_out};

/// Most depth passes one operation makes.
pub const MAX_PASSES: usize = 10_000;

/// Most moves one toolpath holds; bounds memory on hostile input.
pub const MAX_MOVES: usize = 2_000_000;

/// Rapid rate assumed for time estimates (mm/min); GRBL's own maximum rate decides the real one.
pub const RAPID_RATE: f64 = 3000.0;

/// How far above the stock top rapid moves stop before a plunge (mm).
pub const FEED_HEIGHT: f64 = 1.0;

/// One move of the cutter's tip.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Move {
    /// At the machine's rapid rate (G0).
    Rapid { to: [f64; 3] },
    /// A straight cut (G1) at `feed` mm/min.
    Line { to: [f64; 3], feed: f64 },
    /// A circular cut in the XY plane (G2 clockwise, G3 anticlockwise) about `centre`.
    Arc { to: [f64; 3], centre: [f64; 2], anticlockwise: bool, feed: f64 },
}

impl Move {
    /// The move as the design has it, for a flipped setup's toolpath (see [`crate::turned_over`]).
    pub fn turned_over(self, flip: bool) -> Self {
        let at = |p| crate::turned_over(p, flip);
        match self {
            Move::Rapid { to } => Move::Rapid { to: at(to) },
            Move::Line { to, feed } => Move::Line { to: at(to), feed },
            Move::Arc { to, centre: [x, y], anticlockwise, feed } => {
                // Seen from the other side, an arc runs the other way round.
                let [x, y, _] = at([x, y, 0.0]);
                Move::Arc { to: at(to), centre: [x, y], anticlockwise: anticlockwise != flip, feed }
            }
        }
    }

    /// Where the move ends.
    pub fn to(&self) -> [f64; 3] {
        match *self {
            Move::Rapid { to } | Move::Line { to, .. } | Move::Arc { to, .. } => to,
        }
    }
}

/// A computed toolpath and what it costs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Toolpath {
    pub moves: Vec<Move>,
    /// Depth passes.
    pub passes: usize,
    /// Distance cut at a feed (mm).
    pub cut_length: f64,
    /// Distance moved at the rapid rate (mm).
    pub rapid_length: f64,
    /// Estimated running time (minutes), with rapids at [`RAPID_RATE`].
    pub minutes: f64,
}

/// One toolpath that cuts each of `shapes` with `cut`, one after another: the highest first, and of
/// those at one height the nearest next. `outline` gives a shape's outline. The cutter goes from one
/// to the next at the clearance height, where every toolpath starts and ends.
pub fn in_turn<T>(shapes: &[T], outline: impl Fn(&T) -> &Profile, cut: impl Fn(&T) -> Result<Toolpath>) -> Result<Toolpath> {
    let centre = |s: &T| outline(s).bounds().map_or([0.0, 0.0], |(a, b)| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]);
    let mut left: Vec<(&T, f64, [f64; 2])> = shapes.iter().map(|s| (s, outline(s).z, centre(s))).collect();
    let mut here = left.first().map_or([0.0, 0.0], |(_, _, c)| *c);
    let mut all = Toolpath::default();
    while !left.is_empty() {
        let highest = left.iter().map(|(_, z, _)| *z).fold(f64::NEG_INFINITY, f64::max);
        let far = |c: [f64; 2]| hypot(c[0] - here[0], c[1] - here[1]);
        let next = (left.iter().enumerate().filter(|(_, (_, z, _))| *z >= highest - 1e-6))
            .min_by(|(_, (_, _, p)), (_, (_, _, q))| far(*p).total_cmp(&far(*q)))
            .map_or(0, |(i, _)| i);
        let (shape, z, at) = left.swap_remove(next);
        let path = cut(shape).map_err(|e| match shapes.len() {
            0 | 1 => e,
            _ => MachiningError::Invalid(format!("the face round X {:.1} Y {:.1}, at height {z:.2}: {e}", at[0], at[1])),
        })?;
        if all.moves.len().saturating_add(path.moves.len()) > MAX_MOVES {
            return Err(MachiningError::Invalid(format!("the toolpath needs more than {MAX_MOVES} moves")));
        }
        let over = match (all.moves.last(), path.moves.first()) {
            (Some(a), Some(b)) => hypot(hypot(b.to()[0] - a.to()[0], b.to()[1] - a.to()[1]), b.to()[2] - a.to()[2]),
            _ => 0.0,
        };
        all.passes = all.passes.max(path.passes);
        all.cut_length += path.cut_length;
        all.rapid_length += path.rapid_length + over;
        all.minutes += path.minutes + over / RAPID_RATE;
        all.moves.extend(path.moves);
        here = at;
    }
    Ok(all)
}

/// The depths of each pass, from just below `top` down to `bottom`, equal steps no deeper than `stepdown`.
pub fn pass_depths(top: f64, bottom: f64, stepdown: f64) -> Result<Vec<f64>> {
    if !(top.is_finite() && bottom.is_finite() && stepdown > 0.0 && stepdown.is_finite()) {
        return Err(MachiningError::Invalid("the cut's heights or stepdown are not usable numbers".into()));
    }
    let depth = top - bottom;
    if !(depth > 1e-6) {
        return Err(MachiningError::Invalid(format!("nothing to cut: the bottom ({bottom:.3} mm) is not below the stock top ({top:.3} mm)")));
    }
    let steps = (depth / stepdown - 1e-9).ceil();
    if !(steps >= 1.0 && steps <= MAX_PASSES as f64) {
        return Err(MachiningError::Invalid(format!("the cut needs more than {MAX_PASSES} passes")));
    }
    // Checked to lie in 1..=MAX_PASSES above, so the conversion is exact.
    let n = steps as usize;
    Ok((1..=n).map(|i| if i == n { bottom } else { top - depth * i as f64 / n as f64 }).collect())
}

fn sq(v: f64) -> f64 {
    v * v
}

/// Builds moves while counting their lengths.
struct Builder {
    moves: Vec<Move>,
    at: Option<[f64; 3]>,
    cut: f64,
    rapid: f64,
    minutes: f64,
}

impl Builder {
    fn new() -> Self {
        Builder { moves: Vec::new(), at: None, cut: 0.0, rapid: 0.0, minutes: 0.0 }
    }

    /// Lifts to the clearance height and closes the toolpath.
    fn finish(mut self, heights: Heights, passes: usize) -> Result<Toolpath> {
        if let Some(a) = self.at {
            self.rapid([a[0], a[1], heights.clear])?;
        }
        Ok(Toolpath { moves: self.moves, passes, cut_length: self.cut, rapid_length: self.rapid, minutes: self.minutes })
    }

    /// Lifts clear of the stock, moves over `to` and plunges there, unless the cutter is there.
    fn enter(&mut self, to: [f64; 3], heights: Heights, plunge: f64) -> Result<()> {
        if self.at.is_some_and(|a| hypot(a[0] - to[0], a[1] - to[1]) < 1e-3 && (a[2] - to[2]).abs() < 1e-3) {
            return Ok(());
        }
        match self.at {
            None => self.rapid([to[0], to[1], heights.clear])?,
            Some(a) if a[2] < heights.lift => self.rapid([a[0], a[1], heights.lift])?,
            Some(_) => {}
        }
        self.rapid([to[0], to[1], heights.lift])?;
        self.line(to, plunge)
    }

    /// An arc about `centre` to `to`, turning by `sweep` radians, its height changing evenly.
    fn arc(&mut self, to: [f64; 3], centre: [f64; 2], sweep: f64, feed: f64) -> Result<()> {
        let (r, rise) = self.at.map_or((0.0, 0.0), |a| (hypot(a[0] - centre[0], a[1] - centre[1]), a[2] - to[2]));
        self.push(Move::Arc { to, centre, anticlockwise: sweep > 0.0, feed }, hypot(r * sweep.abs(), rise))
    }

    fn push(&mut self, m: Move, length: f64) -> Result<()> {
        if self.moves.len() >= MAX_MOVES {
            return Err(MachiningError::Invalid(format!("the toolpath needs more than {MAX_MOVES} moves")));
        }
        match m {
            Move::Rapid { .. } => {
                self.rapid += length;
                self.minutes += length / RAPID_RATE;
            }
            Move::Line { feed, .. } | Move::Arc { feed, .. } => {
                self.cut += length;
                self.minutes += length / feed;
            }
        }
        self.at = Some(m.to());
        self.moves.push(m);
        Ok(())
    }

    fn straight(&self, to: [f64; 3]) -> f64 {
        self.at.map_or(0.0, |a| (sq(to[0] - a[0]) + sq(to[1] - a[1]) + sq(to[2] - a[2])).sqrt())
    }

    fn rapid(&mut self, to: [f64; 3]) -> Result<()> {
        let l = self.straight(to);
        self.push(Move::Rapid { to }, l)
    }

    fn line(&mut self, to: [f64; 3], feed: f64) -> Result<()> {
        let l = self.straight(to);
        self.push(Move::Line { to, feed }, l)
    }
}

/// One piece of a closed path: a line, or an arc about `centre` turning `sweep` radians
/// (positive anticlockwise).
#[derive(Debug, Clone, Copy)]
struct Seg {
    from: [f64; 2],
    to: [f64; 2],
    arc: Option<([f64; 2], f64)>,
    length: f64,
}

impl Seg {
    fn new(v1: PlineVertex<f64>, v2: PlineVertex<f64>) -> Self {
        let length = seg_length(v1, v2);
        let arc = (!v1.bulge_is_zero()).then(|| {
            let (r, centre) = seg_arc_radius_and_center(v1, v2);
            let sweep = if r > 0.0 { length / r } else { 0.0 };
            ([centre.x, centre.y], if v1.bulge > 0.0 { sweep } else { -sweep })
        });
        Seg { from: [v1.x, v1.y], to: [v2.x, v2.y], arc, length }
    }

    /// The point `d` mm along the piece.
    fn at(&self, d: f64) -> [f64; 2] {
        if self.length <= 0.0 {
            return self.from;
        }
        let t = (d / self.length).clamp(0.0, 1.0);
        match self.arc {
            None => [self.from[0] + (self.to[0] - self.from[0]) * t, self.from[1] + (self.to[1] - self.from[1]) * t],
            Some(_) if t >= 1.0 => self.to,
            Some((c, sweep)) => {
                let r = hypot(self.from[0] - c[0], self.from[1] - c[1]);
                let a = atan2(self.from[1] - c[1], self.from[0] - c[0]) + sweep * t;
                [c[0] + r * cos(a), c[1] + r * sin(a)]
            }
        }
    }
}

/// The pieces of a path, the last joining the first when it is closed.
fn segs_of(pl: &Polyline<f64>) -> Vec<Seg> {
    let v: Vec<_> = pl.iter_vertexes().collect();
    let last = if pl.is_closed() { v.first() } else { None };
    v.iter().enumerate().filter_map(|(i, a)| v.get(i + 1).or(last).map(|b| Seg::new(*a, *b))).filter(|s| s.length > 1e-9).collect()
}

/// Where one pass goes over a holding tab: from `from` to `to` along the path (mm), rising to `top`
/// over the first `ramp` mm and falling again over the last; with no ramp, straight up and down.
#[derive(Debug, Clone, Copy)]
struct Lift {
    from: f64,
    to: f64,
    ramp: f64,
    top: f64,
}

impl Lift {
    /// The cutter's height `d` mm along the path, in a pass at `z`.
    fn height(&self, d: f64, z: f64) -> f64 {
        if self.ramp <= 0.0 {
            return self.top;
        }
        let up = ((d - self.from).min(self.to - d) / self.ramp).clamp(0.0, 1.0);
        z + (self.top - z) * up
    }
}

/// The middle of each of `count` tabs, as distances along the path: spread evenly, none at the
/// start (where the cutter plunges). Refused when `span` mm for each doesn't fit.
fn tab_centres(segs: &[Seg], count: u32, span: f64) -> Result<Vec<f64>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let total: f64 = segs.iter().map(|s| s.length).sum();
    let n = f64::from(count);
    if !(span * n < total * 0.8) {
        return Err(MachiningError::Invalid(format!("{count} tabs of this width don't fit round a {total:.1} mm path: use fewer or narrower tabs")));
    }
    Ok((0..count).map(|i| total * (f64::from(i) + 0.5) / n).collect())
}

/// How a pass at `z` goes over the tabs centred at `centres`, which stand on `bottom`. The cutter
/// is `diameter` wide, so it stays up that much longer than the tab is: what is left is the size asked for.
fn lifts(centres: &[f64], tabs: &Tabs, diameter: f64, bottom: f64, z: f64) -> Vec<Lift> {
    let top = bottom + tabs.height;
    if z >= top - 1e-9 {
        return Vec::new();
    }
    // Every pass follows the same slope, so a higher one meets it further in.
    let (half, ramp) = match tabs.shape {
        TabShape::Rectangular => ((tabs.width + diameter) / 2.0, 0.0),
        TabShape::Triangular => {
            let ramp = tabs.width / 2.0 * (top - z) / tabs.height;
            (diameter / 2.0 + ramp, ramp)
        }
    };
    centres.iter().map(|c| Lift { from: c - half, to: c + half, ramp, top }).collect()
}

/// One pass round the path at `z`, going up over each of `lifts`.
fn cut_round(b: &mut Builder, segs: &[Seg], lifts: &[Lift], z: f64, feed: f64, plunge: f64) -> Result<()> {
    let mut start = 0.0;
    for seg in segs {
        let end = start + seg.length;
        // Where this piece crosses a tab's edge, or the end of its slope, in order.
        let edges = lifts.iter().flat_map(|l| [l.from, l.from + l.ramp, l.to - l.ramp, l.to]);
        let mut cuts: Vec<f64> = edges.filter(|d| *d > start + 1e-9 && *d < end - 1e-9).collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        cuts.push(end);
        let mut from = start;
        for to in cuts {
            let mid = (from + to) / 2.0;
            let lift = lifts.iter().find(|l| mid > l.from && mid < l.to);
            let height = |d: f64| lift.map_or(z, |l| l.height(d, z));
            // Step up onto a rectangular tab, or back down after one, where the piece starts.
            if let Some(at) = b.at
                && (at[2] - height(from)).abs() > 1e-6
            {
                b.line([at[0], at[1], height(from)], plunge)?;
            }
            let p = if to >= end { seg.to } else { seg.at(to - start) };
            let target = [p[0], p[1], height(to)];
            // Down a slope the cutter goes no faster into the material than it plunges.
            let run = (to - from).max(0.0);
            let drop = height(from) - height(to);
            let length = hypot(run, drop);
            let feed = if drop > 1e-6 { feed.min(plunge * length / drop) } else { feed };
            match seg.arc {
                None => b.line(target, feed)?,
                Some((centre, sweep)) => b.push(Move::Arc { to: target, centre, anticlockwise: sweep > 0.0, feed }, length)?,
            }
            from = to;
        }
        start = end;
    }
    Ok(())
}

/// The bottom and the pass depths of a cut from `stock_top` down to `bottom`, split as
/// `stepdown` says (automatic: the tool's stepdown), refused when the tool's flutes are shorter
/// than the cut is deep.
fn cut_depths(bottom: f64, tool: &Tool, stock_top: f64, stepdown: &Stepdown) -> Result<(f64, Vec<f64>)> {
    if !stock_top.is_finite() {
        return Err(MachiningError::Invalid("the stock top is not a usable number".into()));
    }
    let depth = stock_top - bottom;
    if depth > tool.flute_length + 1e-9 {
        return Err(MachiningError::Invalid(format!(
            "the cut is {depth:.2} mm deep but the tool's flutes are only {:.2} mm long: choose a longer tool, or cut less deep",
            tool.flute_length
        )));
    }
    Ok((bottom, pass_depths(stock_top, bottom, stepdown.step(depth, tool.cutting.stepdown))?))
}

/// The heights rapid moves run at: across at `clear`, down to `lift` before a plunge.
#[derive(Debug, Clone, Copy)]
struct Heights {
    clear: f64,
    lift: f64,
}

impl Heights {
    fn new(stock_top: f64, clearance: f64) -> Self {
        Self { clear: stock_top + clearance, lift: stock_top + FEED_HEIGHT.min(clearance) }
    }
}

/// Cuts [`rings`] at each of `depths`, from the middle out.
#[allow(clippy::too_many_arguments)]
fn clear_rings(
    b: &mut Builder,
    levels: Vec<Vec<Polyline<f64>>>,
    direction: Direction,
    depths: &[f64],
    top: f64,
    step: f64,
    heights: Heights,
    tool: &Tool,
    open: impl Fn([f64; 3], [f64; 3]) -> bool,
) -> Result<()> {
    // Rings keep the shape's turning: anticlockwise round the walls, clockwise round islands. That
    // is climb milling with a clockwise spindle; conventional turns them all round.
    let turn = direction == Direction::Conventional;
    let levels: Vec<Vec<Vec<Seg>>> = levels
        .into_iter()
        .map(|rings| {
            rings
                .into_iter()
                .map(|mut pl| {
                    if turn {
                        pl.invert_direction_mut();
                    }
                    segs_of(&pl)
                })
                .collect()
        })
        .collect();

    let Heights { clear, lift } = heights;
    let feed = tool.cutting.feed;
    let plunge = tool.cutting.plunge_feed;
    let reach = 1.5 * step;
    let mut above = top;
    for &z in depths {
        // Just above the depth already cleared: rapids may drop this far inside the pocket.
        let drop_to = (above + 0.5).min(lift);
        let mut last_level: Option<usize> = None;
        for (level, rings) in levels.iter().enumerate().rev() {
            let mut left: Vec<&Vec<Seg>> = rings.iter().collect();
            while !left.is_empty() {
                let here = b.at.map_or([0.0, 0.0], |a| [a[0], a[1]]);
                // The nearest ring next, started at its nearest corner.
                let (pick, start, gap) = left
                    .iter()
                    .enumerate()
                    .flat_map(|(k, segs)| segs.iter().enumerate().map(move |(i, sg)| (k, i, hypot(sg.from[0] - here[0], sg.from[1] - here[1]))))
                    .fold((0, 0, f64::INFINITY), |best, c| if c.2 < best.2 { c } else { best });
                let segs = left.swap_remove(pick);
                let mut ring: Vec<Seg> = segs[start..].to_vec();
                ring.extend_from_slice(&segs[..start]);
                let Some(first) = ring.first().map(|sg| sg.from) else { continue };
                let joins = b.at.is_some_and(|a| (a[2] - z).abs() < 1e-9)
                    && last_level.is_some_and(|l| l == level + 1 || l == level)
                    && gap <= reach
                    && b.at.is_some_and(|a| open(a, [first[0], first[1], z]));
                if joins {
                    b.line([first[0], first[1], z], feed)?;
                } else {
                    if let Some(a) = b.at
                        && a[2] < lift
                    {
                        b.rapid([a[0], a[1], lift])?;
                    }
                    if b.at.is_none() {
                        b.rapid([first[0], first[1], clear])?;
                    }
                    b.rapid([first[0], first[1], lift])?;
                    if drop_to < lift {
                        b.rapid([first[0], first[1], drop_to])?;
                    }
                    b.line([first[0], first[1], z], plunge)?;
                }
                cut_round(b, &ring, &[], z, feed, plunge)?;
                last_level = Some(level);
            }
        }
        above = z;
    }
    Ok(())
}

/// Points along the toolpath for drawing it: arcs become chords no more than `sag` mm off.
/// Each run is one stroke, and whether it is a rapid.
pub fn preview(path: &Toolpath, sag: f64) -> Vec<(bool, Vec<[f64; 3]>)> {
    let sag = if sag > 1e-4 && sag.is_finite() { sag } else { 0.05 };
    let mut out: Vec<(bool, Vec<[f64; 3]>)> = Vec::new();
    let mut at: Option<[f64; 3]> = None;
    for m in &path.moves {
        let rapid = matches!(m, Move::Rapid { .. });
        let mut points = Vec::new();
        match (m, at) {
            // A helix descends evenly as it turns.
            (Move::Arc { to, centre, anticlockwise, .. }, Some(from)) => {
                points.extend(crate::sim::arc_points(from, *to, *centre, *anticlockwise, sag))
            }
            _ => points.push(m.to()),
        }
        match out.last_mut() {
            Some((was_rapid, run)) if *was_rapid == rapid => run.extend(points),
            _ => {
                let mut run: Vec<[f64; 3]> = at.into_iter().collect();
                run.extend(points);
                out.push((rapid, run));
            }
        }
        at = Some(m.to());
    }
    out
}

#[cfg(test)]
mod tests;
