//! Toolpaths: the moves the cutter's tip makes, in design coordinates (mm, Z up). The post turns
//! them into G-code in the setup's work coordinates.

use cad_geom::det::{atan2, cos, hypot, sin};
use cavalier_contours::polyline::PlineVertex;
use cavalier_contours::polyline::{PlineSource, PlineSourceMut, Polyline, seg_arc_radius_and_center, seg_length};
use cavalier_contours::shape_algorithms::{Shape, ShapeOffsetOptions};
use serde::{Deserialize, Serialize};

use crate::operation::{Contour, Direction, Drill, Pocket, Side, Stepdown};
use crate::profile::{Hole, Profile};
use crate::tools::Tool;
use crate::{MachiningError, Result};

mod adaptive;
mod edges;
mod engrave;
mod facing;
mod round;
mod slot;
mod surfacing;
pub use adaptive::adaptive;
pub use edges::{chamfer, trace};
pub use engrave::{Carving, engrave};
pub use facing::facing;
pub use round::{bore, circular, thread};
pub use slot::{is_slot, slot};
pub use surfacing::{Flow, surfacing};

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

/// Where the cutter goes over each tab, as distances along the path: `count` spans of `span` mm
/// spread evenly, none at the start (where the cutter plunges).
fn tab_spans(segs: &[Seg], count: u32, span: f64) -> Result<Vec<(f64, f64)>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let total: f64 = segs.iter().map(|s| s.length).sum();
    let n = f64::from(count);
    if !(span * n < total * 0.8) {
        return Err(MachiningError::Invalid(format!("{count} tabs of this width don't fit round a {total:.1} mm path: use fewer or narrower tabs")));
    }
    Ok((0..count)
        .map(|i| {
            let centre = total * (f64::from(i) + 0.5) / n;
            (centre - span / 2.0, centre + span / 2.0)
        })
        .collect())
}

/// One pass round the path at `z`, lifting to `tab_top` over each span in `tabs`.
fn cut_round(b: &mut Builder, segs: &[Seg], tabs: &[(f64, f64)], z: f64, tab_top: f64, feed: f64, plunge: f64) -> Result<()> {
    let mut start = 0.0;
    for seg in segs {
        let end = start + seg.length;
        // Where this piece crosses a tab's edge, in order.
        let mut cuts: Vec<f64> = tabs.iter().flat_map(|&(a, b)| [a, b]).filter(|d| *d > start + 1e-9 && *d < end - 1e-9).collect();
        cuts.push(end);
        let mut from = start;
        for to in cuts {
            let mid = (from + to) / 2.0;
            let on_tab = tabs.iter().any(|&(a, b)| mid > a && mid < b);
            let height = if on_tab { tab_top } else { z };
            // Step up onto a tab, or back down after one, where the piece starts.
            if let Some(at) = b.at
                && (at[2] - height).abs() > 1e-9
            {
                b.line([at[0], at[1], height], plunge)?;
            }
            let p = if to >= end { seg.to } else { seg.at(to - start) };
            let target = [p[0], p[1], height];
            match seg.arc {
                None => b.line(target, feed)?,
                Some((centre, sweep)) => {
                    let length = (to - from).max(0.0);
                    b.push(Move::Arc { to: target, centre, anticlockwise: sweep > 0.0, feed }, length)?;
                }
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

/// Most rings one pocket level is cleared in; bounds work on hostile input.
pub const MAX_RINGS: usize = 20_000;

/// Most islands a pocket leaves.
pub const MAX_ISLANDS: usize = 1000;

/// The pocket toolpath inside `outer` (the floor's outline), leaving `islands`, from the stock
/// top at `stock_top` down to the floor plus the pocket's bottom offset.
///
/// The area is cleared in rings: the first one a tool radius (plus stock to leave) inside the wall
/// and outside each island, then each next one a stepover further in, until nothing is left. Each
/// depth pass cuts the rings from the middle out, so the last ring of each pass is the wall's.
/// Rings are joined by a short cut when the next one starts within one and a half stepovers;
/// otherwise the cutter lifts above the stock, moves, drops to just above the last pass's depth
/// (already cleared) and plunges.
pub fn pocket(outer: &Profile, islands: &[Profile], p: &Pocket, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    outer.validate()?;
    if islands.len() > MAX_ISLANDS {
        return Err(MachiningError::Invalid(format!("a pocket can leave at most {MAX_ISLANDS} islands")));
    }
    for island in islands {
        island.validate()?;
    }
    p.validate()?;
    tool.validate()?;
    let (_, depths) = cut_depths(outer.z + p.bottom_offset, tool, stock_top, &p.stepdown)?;

    // The region: the wall anticlockwise, each island clockwise (a hole in the shape).
    let mut plines = vec![outer.anticlockwise_pline()];
    for island in islands {
        let mut pl = island.anticlockwise_pline();
        pl.invert_direction_mut();
        plines.push(pl);
    }
    let shape = Shape::from_plines(plines);
    let step = (tool.diameter * tool.cutting.stepover).max(0.01);
    let radius = tool.diameter / 2.0;
    let levels = rings(&shape, radius + p.stock_to_leave, step, 0.9 * radius)?;
    if levels.is_empty() {
        return Err(MachiningError::Invalid(format!("a {:.3} mm tool doesn't fit inside this pocket", tool.diameter)));
    }
    let mut b = Builder::new();
    let heights = Heights::new(stock_top, p.clearance);
    clear_rings(&mut b, levels, p.direction, &depths, stock_top, step, heights, tool, |_, _| true)?;
    b.finish(heights, depths.len())
}

/// The rings that clear `shape`: the first `first` mm inside its edges, each next one `step`
/// further in, until none fits. When a step is too long for a last ring to fit, one `last` mm
/// further in is tried (within the cutter's reach of the middle).
fn rings(shape: &Shape<f64>, first: f64, step: f64, last: f64) -> Result<Vec<Vec<Polyline<f64>>>> {
    let options = ShapeOffsetOptions::new();
    let rings_of = usable_rings;
    // Each level's rings, wall first. A level ends the clearing when no ring fits a further `last`
    // in: then every point inside the last rings is within the cutter's reach.
    let mut levels: Vec<Vec<Polyline<f64>>> = Vec::new();
    let mut current = shape.parallel_offset(first, &options);
    let mut rings_total = 0;
    loop {
        let rings = rings_of(&current);
        if rings.is_empty() {
            break;
        }
        rings_total += rings.len();
        if rings_total > MAX_RINGS {
            return Err(MachiningError::Invalid(format!("the pocket needs more than {MAX_RINGS} rings: use a larger tool or stepover")));
        }
        levels.push(rings);
        let mut next = current.parallel_offset(step, &options);
        if rings_of(&next).is_empty() && step > last {
            next = current.parallel_offset(last, &options);
        }
        current = next;
    }
    Ok(levels)
}

/// The outlines of a shape that are worth cutting along.
fn usable_rings(sh: &Shape<f64>) -> Vec<Polyline<f64>> {
    let usable = |pl: &Polyline<f64>| pl.is_closed() && pl.vertex_count() >= 2 && pl.area().abs() > 1e-9;
    sh.ccw_plines.iter().chain(sh.cw_plines.iter()).map(|ip| ip.polyline.clone()).filter(usable).collect()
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
                cut_round(b, &ring, &[], z, z, feed, plunge)?;
                last_level = Some(level);
            }
        }
        above = z;
    }
    Ok(())
}

/// How close a tool must be to a hole's size to plunge it rather than bore it (mm of radius).
pub const PLUNGE_FIT: f64 = 0.05;

/// The drilling toolpath for `holes`, from the stock top at `stock_top` down to each hole's bottom
/// plus the operation's bottom offset, nearest hole next.
///
/// A drill, or a tool within [`PLUNGE_FIT`] of the hole's radius, plunges at the plunge feed,
/// lifting clear of the stock after each peck when pecking. A smaller end mill bores: a helix
/// down at the cutting feed (descending one stepdown a turn), a flat turn at the bottom, then out
/// through the centre. A hole wider than about twice the tool is bored in rings from the middle
/// out, a stepover apart, so no loose slug is left. A tool wider than the hole is refused.
pub fn drill(holes: &[Hole], d: &Drill, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    if holes.is_empty() {
        return Err(MachiningError::Invalid("drilling needs at least one hole".into()));
    }
    if holes.len() > crate::operation::MAX_HOLES {
        return Err(MachiningError::Invalid(format!("one drilling operation cuts at most {} holes", crate::operation::MAX_HOLES)));
    }
    for h in holes {
        h.validate()?;
    }
    if !(d.peck >= 0.0 && d.peck <= 100.0) {
        return Err(MachiningError::Invalid("the peck depth must be between 0 and 100 mm".into()));
    }
    d.stepdown.validate()?;
    if !d.bottom_offset.is_finite() || d.bottom_offset.abs() > 1000.0 || !(d.clearance >= 0.5 && d.clearance <= 500.0) {
        return Err(MachiningError::Invalid("the bottom offset or clearance is out of range".into()));
    }
    tool.validate()?;
    let tr = tool.diameter / 2.0;
    let is_drill = matches!(tool.shape, crate::tools::Shape::Drill { .. });
    for h in holes {
        if tr > h.radius + PLUNGE_FIT {
            return Err(MachiningError::Invalid(format!(
                "the {:.3} mm tool is wider than a {:.3} mm hole: choose a smaller tool",
                tool.diameter,
                h.radius * 2.0
            )));
        }
        if is_drill && h.radius - tr > PLUNGE_FIT {
            return Err(MachiningError::Invalid(format!(
                "a {:.3} mm drill can't bore a {:.3} mm hole: choose a drill that size, or an end mill",
                tool.diameter,
                h.radius * 2.0
            )));
        }
        cut_depths(h.bottom + d.bottom_offset, tool, stock_top, &Stepdown::default())?;
    }

    let order = nearest_order(holes);
    let clear = stock_top + d.clearance;
    let lift = stock_top + FEED_HEIGHT.min(d.clearance);
    let feed = tool.cutting.feed;
    let plunge = tool.cutting.plunge_feed;
    let step = (tool.diameter * tool.cutting.stepover).max(0.01);
    let anticlockwise = d.direction == Direction::Climb;
    let mut b = Builder::new();
    let mut deepest_passes = 0;
    for h in &order {
        let bottom = h.bottom + d.bottom_offset;
        let rc = h.radius - tr;
        if b.at.is_none() {
            b.rapid([h.x, h.y, clear])?;
        }
        // Boring radii, outermost first; 0 plunges at the centre.
        let mut radii: Vec<f64> = Vec::new();
        if rc > PLUNGE_FIT {
            radii.push(rc);
            while let Some(&last) = radii.last()
                && last > 0.9 * tr
            {
                let next = last - step;
                radii.push(if next > PLUNGE_FIT { next } else { 0.0 });
                if next <= PLUNGE_FIT || radii.len() > MAX_RINGS {
                    break;
                }
            }
        } else {
            radii.push(0.0);
        }
        for &r in radii.iter().rev() {
            let start = [h.x + r, h.y];
            if let Some(a) = b.at
                && a[2] < lift
            {
                b.rapid([a[0], a[1], lift])?;
            }
            b.rapid([start[0], start[1], lift])?;
            if r <= 0.0 {
                // Plunge, pecking when asked: lift clear after each peck, drop back just above it.
                let auto = if d.peck > 0.0 { d.peck } else { stock_top - bottom };
                let peck = d.stepdown.step(stock_top - bottom, auto);
                let mut z = stock_top;
                let mut pecks = 0;
                while z > bottom + 1e-9 {
                    if z < stock_top {
                        b.rapid([h.x, h.y, (z + 0.5).min(lift)])?;
                    }
                    let next = (z - peck).max(bottom);
                    b.line([h.x, h.y, next], plunge)?;
                    pecks += 1;
                    if pecks > MAX_PASSES {
                        return Err(MachiningError::Invalid(format!("the hole needs more than {MAX_PASSES} pecks")));
                    }
                    if next > bottom + 1e-9 {
                        b.rapid([h.x, h.y, lift])?;
                    }
                    z = next;
                }
                deepest_passes = deepest_passes.max(pecks);
            } else {
                let pitch = d.stepdown.step(stock_top - bottom, tool.cutting.stepdown);
                b.line([start[0], start[1], stock_top], plunge)?;
                let turns = helix_down(&mut b, [h.x, h.y], r, bottom, pitch, anticlockwise, feed)?;
                b.line([h.x, h.y, bottom], feed)?;
                deepest_passes = deepest_passes.max(turns);
            }
        }
        b.rapid([h.x, h.y, lift])?;
    }
    if let Some(a) = b.at {
        b.rapid([a[0], a[1], clear])?;
    }
    Ok(Toolpath { moves: b.moves, passes: deepest_passes, cut_length: b.cut, rapid_length: b.rapid, minutes: b.minutes })
}

/// The holes in the order they are cut: the nearest next, from the first.
fn nearest_order(holes: &[Hole]) -> Vec<Hole> {
    let mut order: Vec<Hole> = Vec::with_capacity(holes.len());
    let mut left: Vec<Hole> = holes.to_vec();
    let mut here = holes.first().map_or([0.0, 0.0], |h| [h.x, h.y]);
    while !left.is_empty() {
        let (k, _) = left.iter().enumerate().fold((0, f64::INFINITY), |best, (k, h)| {
            let dist = hypot(h.x - here[0], h.y - here[1]);
            if dist < best.1 { (k, dist) } else { best }
        });
        let h = left.swap_remove(k);
        here = [h.x, h.y];
        order.push(h);
    }
    order
}

/// From where the cutter is, a helix about `centre` down to `bottom`, half a turn at a time and
/// at most `pitch` mm a turn, then a flat turn there. The cutter starts at `centre` + (`r`, 0).
/// Returns the turns made.
fn helix_down(b: &mut Builder, centre: [f64; 2], r: f64, bottom: f64, pitch: f64, anticlockwise: bool, feed: f64) -> Result<usize> {
    let top = b.at.map_or(bottom, |a| a[2]);
    let halves = ((top - bottom) / (pitch / 2.0) - 1e-9).ceil().max(1.0);
    if !(halves <= (2 * MAX_PASSES) as f64) {
        return Err(MachiningError::Invalid(format!("the hole needs more than {MAX_PASSES} turns")));
    }
    let n = halves as usize;
    let dz = (top - bottom) / n as f64;
    let sweep = if anticlockwise { std::f64::consts::PI } else { -std::f64::consts::PI };
    let mut side = 1.0;
    for i in 1..=n + 2 {
        side = -side;
        let z = if i >= n { bottom } else { top - dz * i as f64 };
        b.arc([centre[0] + side * r, centre[1], z], centre, sweep, feed)?;
    }
    Ok(n.div_ceil(2))
}

/// The 2D contour toolpath round `profile`, from the stock top at `stock_top` down to the
/// profile's height plus the contour's bottom offset, with `tool`'s feeds and stepdown.
pub fn contour(profile: &Profile, c: &Contour, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    profile.validate()?;
    c.validate()?;
    tool.validate()?;
    if !stock_top.is_finite() {
        return Err(MachiningError::Invalid("the stock top is not a usable number".into()));
    }
    let (bottom, depths) = cut_depths(profile.z + c.bottom_offset, tool, stock_top, &c.stepdown)?;
    let depth = stock_top - bottom;

    // The anticlockwise outline offsets to its left (inward) for a positive distance.
    let base = profile.anticlockwise_pline();
    let radius = tool.diameter / 2.0;
    let loops: Vec<Polyline<f64>> = match c.side {
        Side::On => vec![base],
        Side::Outside => base.parallel_offset(-(radius + c.stock_to_leave)),
        Side::Inside => base.parallel_offset(radius + c.stock_to_leave),
    };
    let loops: Vec<Polyline<f64>> = loops.into_iter().filter(|p| p.is_closed() && p.vertex_count() >= 2 && p.area().abs() > 1e-9).collect();
    if loops.is_empty() {
        return Err(MachiningError::Invalid(match c.side {
            Side::Inside => format!("a {:.3} mm tool doesn't fit inside this outline", tool.diameter),
            _ => "the outline could not be offset for this tool".into(),
        }));
    }
    // With a clockwise spindle, climb milling keeps the material on the cutter's right going
    // round the outside (clockwise) and on its right going round an inside (anticlockwise).
    let anticlockwise = matches!((c.side, c.direction), (Side::Inside, Direction::Climb) | (Side::Outside | Side::On, Direction::Conventional));

    // Tabs stand on the cut's bottom; passes below their top go over them.
    let tab_top = bottom + c.tabs.height;
    if c.tabs.count > 0 && tab_top >= stock_top - 1e-9 {
        return Err(MachiningError::Invalid(format!(
            "the tabs ({:.2} mm) are as tall as the whole cut ({depth:.2} mm): make them lower",
            c.tabs.height
        )));
    }

    let clear = stock_top + c.clearance;
    let feed_height = stock_top + FEED_HEIGHT.min(c.clearance);
    let feed = tool.cutting.feed;
    let plunge = tool.cutting.plunge_feed;
    let mut b = Builder::new();
    for mut path in loops {
        if (path.area() > 0.0) != anticlockwise {
            path.invert_direction_mut();
        }
        let vertices: Vec<_> = path.iter_vertexes().collect();
        let Some(first) = vertices.first().copied() else { continue };
        let segs: Vec<Seg> = vertices.iter().enumerate().map(|(i, v1)| Seg::new(*v1, vertices.get(i + 1).copied().unwrap_or(first))).collect();
        let tabs = tab_spans(&segs, c.tabs.count, c.tabs.width + tool.diameter)?;
        b.rapid([first.x, first.y, clear])?;
        b.rapid([first.x, first.y, feed_height])?;
        for &z in &depths {
            b.line([first.x, first.y, z], plunge)?;
            let over_tabs = if z < tab_top - 1e-9 { tabs.as_slice() } else { &[] };
            cut_round(&mut b, &segs, over_tabs, z, tab_top, feed, plunge)?;
        }
        b.rapid([first.x, first.y, clear])?;
    }
    Ok(Toolpath { moves: b.moves, passes: depths.len(), cut_length: b.cut, rapid_length: b.rapid, minutes: b.minutes })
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
mod tests {
    use super::*;
    use crate::operation::Contour;
    use crate::profile::Vertex;
    use crate::tools::Library;

    fn tool() -> Tool {
        // The starter kit's 3.175 mm flat end mill: 12 mm flutes, 1 mm stepdown, 800/300 mm/min.
        Library::starter().tools.first().cloned().expect("starter tool")
    }

    fn rect(w: f64, h: f64) -> Profile {
        let v = |x, y| Vertex { x, y, bulge: 0.0 };
        Profile { z: 0.0, vertices: vec![v(0.0, 0.0), v(w, 0.0), v(w, h), v(0.0, h)] }
    }

    /// The XY box of the cutting moves at their deepest pass.
    fn cut_box(path: &Toolpath) -> [f64; 4] {
        let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for m in &path.moves {
            if !matches!(m, Move::Rapid { .. }) && (m.to()[2] - low).abs() < 1e-9 {
                let [x, y, _] = m.to();
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        b
    }

    /// The signed area of the deepest pass's corner points: negative when it runs clockwise.
    fn deepest_area(path: &Toolpath) -> f64 {
        let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        let pts: Vec<[f64; 3]> =
            path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. }) && (m.to()[2] - low).abs() < 1e-9).map(Move::to).collect();
        let n = pts.len();
        (0..n)
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % n]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f64>()
            / 2.0
    }

    /// Cutting moves' ends at the deepest Z, and at the tab top.
    fn heights(path: &Toolpath) -> Vec<f64> {
        path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(|m| m.to()[2]).collect()
    }

    #[test]
    fn shapes_are_cut_highest_first_then_nearest_at_the_clearance_height() {
        let at = |x: f64, z: f64| {
            let mut p = rect(20.0, 20.0);
            p.vertices.iter_mut().for_each(|v| v.x += x);
            Profile { z, ..p }
        };
        let shapes = [at(0.0, 1.0), at(200.0, 4.0), at(40.0, 4.0), at(100.0, 4.0)];
        let c = Contour::default();
        let one = |p: &Profile| contour(p, &c, &tool(), 8.0);
        let path = in_turn(&shapes, |p| p, one).expect("toolpath");
        // Where each begins, from its first move: each starts and ends at the clearance height.
        let mut starts = Vec::new();
        for w in path.moves.windows(2) {
            if let [Move::Rapid { to: a }, Move::Rapid { to: b }] = w
                && a[2] == 13.0
                && b[2] == 13.0
            {
                starts.push(b[0]);
            }
        }
        assert_eq!(starts.len(), 3, "{starts:?}");
        assert!(starts[0] > 90.0 && starts[1] > 190.0 && starts[2] < 25.0, "40, then 100, 200, and the low one last: {starts:?}");
        let alone: Vec<Toolpath> = shapes.iter().map(|p| one(p).expect("one")).collect();
        assert!((path.cut_length - alone.iter().map(|p| p.cut_length).sum::<f64>()).abs() < 1e-6);
        assert!(path.rapid_length > alone.iter().map(|p| p.rapid_length).sum::<f64>() + 200.0);
        assert_eq!(path.passes, alone.iter().map(|p| p.passes).max().unwrap());
        // One that can't be cut is named by where it is.
        let e = in_turn(&[at(0.0, 1.0), at(50.0, 9.0)], |p| p, one).expect_err("above the stock").to_string();
        assert!(e.contains("height 9.00"), "{e}");
    }

    #[test]
    fn tabs_lift_the_deepest_passes_over_even_bridges() {
        use crate::operation::Tabs;
        let t = tool();
        // 80 x 50 plate, 8 mm deep in 1 mm passes from a stock top at 8 to a bottom at -0.3.
        let c = Contour { bottom_offset: -0.3, tabs: Tabs { count: 4, width: 6.0, height: 1.5 }, ..Contour::default() };
        let path = contour(&rect(80.0, 50.0), &c, &t, 8.0).expect("toolpath");
        let plain = contour(&rect(80.0, 50.0), &Contour { tabs: Tabs::default(), ..c.clone() }, &t, 8.0).expect("plain");
        let tab_top = -0.3 + 1.5;
        // Only the passes below the tab top change; each goes over every tab once.
        let deep = path.moves.iter().filter(|m| matches!(m, Move::Line { to, .. } if (to[2] - tab_top).abs() < 1e-9)).count();
        assert!(deep > 0);
        let passes_below = pass_depths(8.0, -0.3, t.cutting.stepdown).expect("depths").into_iter().filter(|z| *z < tab_top - 1e-9).count();
        assert_eq!(passes_below, 2, "passes at 0.71 and -0.3 go under the tab top 1.2");
        // Each tab adds a step up and a step down per deep pass.
        let steps = |p: &Toolpath| {
            p.moves
                .windows(2)
                .filter(|w| matches!(w[1], Move::Line { to, .. } if to[0] == w[0].to()[0] && to[1] == w[0].to()[1] && to[2] != w[0].to()[2]))
                .count()
        };
        assert_eq!(steps(&path) - steps(&plain), 4 * 2 * passes_below);
        // The cut never goes below the bottom, and the same XY ground is covered.
        assert!(heights(&path).iter().all(|z| *z >= -0.3 - 1e-9));
        assert_eq!(cut_box(&path), cut_box(&plain));
        // The length cut over the tabs at the tab top: tab width plus the cutter's diameter each.
        let over: f64 = path
            .moves
            .windows(2)
            .filter_map(|w| match w[1] {
                Move::Line { to, .. } if (to[2] - tab_top).abs() < 1e-9 && (w[0].to()[2] - tab_top).abs() < 1e-9 => {
                    Some(hypot(to[0] - w[0].to()[0], to[1] - w[0].to()[1]))
                }
                _ => None,
            })
            .sum();
        assert!((over - 4.0 * (6.0 + t.diameter) * passes_below as f64).abs() < 1e-6, "over tabs {over}");
    }

    #[test]
    fn tabs_on_arcs_keep_the_arc_and_bad_tabs_are_refused() {
        use crate::operation::Tabs;
        let t = tool();
        let circle = Profile { z: 0.0, vertices: vec![Vertex { x: -20.0, y: 0.0, bulge: 1.0 }, Vertex { x: 20.0, y: 0.0, bulge: 1.0 }] };
        let c = Contour { tabs: Tabs { count: 3, ..Tabs::default() }, ..Contour::default() };
        let path = contour(&circle, &c, &t, 5.0).expect("toolpath");
        let r = 20.0 + t.diameter / 2.0;
        for m in &path.moves {
            if let Move::Arc { to, centre, .. } = m {
                assert!((hypot(to[0] - centre[0], to[1] - centre[1]) - r).abs() < 1e-6, "split arcs stay on the circle");
            }
        }
        let too_many = Contour { tabs: Tabs { count: 40, width: 6.0, height: 1.5 }, ..Contour::default() };
        assert!(contour(&circle, &too_many, &t, 5.0).is_err(), "40 tabs don't fit round a 136 mm path");
        let too_tall = Contour { tabs: Tabs { count: 2, width: 6.0, height: 6.0 }, ..Contour::default() };
        assert!(contour(&circle, &too_tall, &t, 5.0).is_err());
        for bad in [Tabs { count: 65, ..Tabs::default() }, Tabs { width: f64::NAN, ..Tabs::default() }, Tabs { height: 0.0, ..Tabs::default() }] {
            assert!(Contour { tabs: bad, ..Contour::default() }.validate().is_err(), "{bad:?}");
        }
    }

    /// The grid points inside `outer` and away from `holes` (rectangles [x0, y0, x1, y1]) that the
    /// deepest pass never brings within the cutter's radius, leaving out the square inside corners
    /// a round cutter can't reach; and the closest a cut comes to a hole.
    fn coverage(path: &Toolpath, r: f64, outer: [f64; 4], holes: &[[f64; 4]]) -> (Vec<[f64; 2]>, f64) {
        let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        let mut pts: Vec<[f64; 2]> = Vec::new();
        for (rapid, run) in preview(path, 0.01) {
            if rapid {
                continue;
            }
            for w in run.windows(2) {
                if (w[0][2] - low).abs() > 1e-9 || (w[1][2] - low).abs() > 1e-9 {
                    continue;
                }
                let n = (hypot(w[1][0] - w[0][0], w[1][1] - w[0][1]) / 0.1).ceil().max(1.0) as usize;
                for i in 0..=n {
                    let t = i as f64 / n as f64;
                    pts.push([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t]);
                }
            }
        }
        let inside = |p: [f64; 2], b: [f64; 4]| p[0] > b[0] && p[0] < b[2] && p[1] > b[1] && p[1] < b[3];
        let mut missed = Vec::new();
        let mut x = outer[0] + 0.25;
        while x < outer[2] {
            let mut y = outer[1] + 0.25;
            while y < outer[3] {
                let q = [x, y];
                let near_hole = holes.iter().any(|h| inside(q, [h[0] - 0.3, h[1] - 0.3, h[2] + 0.3, h[3] + 0.3]));
                let corner = (x - outer[0]).min(outer[2] - x) < r && (y - outer[1]).min(outer[3] - y) < r;
                if !near_hole && !corner && !pts.iter().any(|p| hypot(p[0] - x, p[1] - y) <= r + 1e-6) {
                    missed.push(q);
                }
                y += 0.5;
            }
            x += 0.5;
        }
        let closest = pts
            .iter()
            .flat_map(|p| holes.iter().map(move |h| hypot((h[0] - p[0]).max(p[0] - h[2]).max(0.0), (h[1] - p[1]).max(p[1] - h[3]).max(0.0))))
            .fold(f64::INFINITY, f64::min);
        (missed, closest)
    }

    #[test]
    fn a_pocket_clears_everything_inside_its_walls() {
        let t = tool();
        let r = t.diameter / 2.0;
        let p = Pocket { bottom_offset: 0.0, ..Pocket::default() };
        let path = pocket(&rect(40.0, 25.0), &[], &p, &t, 3.0).expect("pocket");
        assert_eq!(path.passes, 3);
        let (missed, _) = coverage(&path, r, [0.0, 0.0, 40.0, 25.0], &[]);
        assert!(missed.is_empty(), "floor points never under the cutter: {missed:?}");
        // Never outside the wall: cuts stay a radius inside.
        let [x0, y0, x1, y1] = cut_box(&path);
        assert!(x0 >= r - 1e-6 && y0 >= r - 1e-6 && x1 <= 40.0 - r + 1e-6 && y1 <= 25.0 - r + 1e-6, "{x0} {y0} {x1} {y1}");
        // The floor is the deepest cut; rapids inside the pocket never go below the last pass.
        let lowest = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        assert!(lowest.abs() < 1e-9);
        assert_eq!(path.moves.last().map(|m| m.to()[2]), Some(8.0), "ends clear");
    }

    #[test]
    fn a_pocket_leaves_its_islands_and_turns_climb() {
        let t = tool();
        let r = t.diameter / 2.0;
        let v = |x: f64, y: f64| Vertex { x, y, bulge: 0.0 };
        let island = Profile { z: 0.0, vertices: vec![v(15.0, 10.0), v(25.0, 10.0), v(25.0, 15.0), v(15.0, 15.0)] };
        let path = pocket(&rect(40.0, 25.0), &[island], &Pocket::default(), &t, 2.0).expect("pocket");
        let (missed, closest) = coverage(&path, r, [0.0, 0.0, 40.0, 25.0], &[[15.0, 10.0, 25.0, 15.0]]);
        assert!(missed.is_empty(), "missed round the island: {missed:?}");
        assert!(closest >= r - 0.011, "the cutter's centre stays a radius off the island (chords sag 0.01 mm): {closest}");
        // Climb: the last (wall) ring of the deepest pass runs anticlockwise.
        let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        let wall: Vec<[f64; 3]> = path
            .moves
            .iter()
            .rev()
            .skip(1)
            .take_while(|m| !matches!(m, Move::Rapid { .. }) && (m.to()[2] - low).abs() < 1e-9)
            .map(Move::to)
            .collect();
        let n = wall.len();
        let area: f64 = (0..n).map(|i| wall[i][0] * wall[(i + 1) % n][1] - wall[(i + 1) % n][0] * wall[i][1]).sum::<f64>() / 2.0;
        assert!(area < 0.0, "reversed list: the wall ring runs anticlockwise");
    }

    #[test]
    fn pockets_too_small_or_too_deep_are_refused() {
        let t = tool();
        assert!(pocket(&rect(2.0, 2.0), &[], &Pocket::default(), &t, 2.0).is_err(), "a 3.175 mm cutter doesn't fit a 2 mm pocket");
        assert!(pocket(&rect(40.0, 25.0), &[], &Pocket::default(), &t, 20.0).is_err(), "deeper than the flutes");
        assert!(pocket(&rect(40.0, 25.0), &[], &Pocket { stock_to_leave: -1.0, ..Pocket::default() }, &t, 2.0).is_err());
        let bad = Profile { z: f64::NAN, vertices: rect(4.0, 4.0).vertices };
        assert!(pocket(&rect(40.0, 25.0), &[bad], &Pocket::default(), &t, 2.0).is_err());
    }

    fn drill_bit(diameter: f64) -> Tool {
        let mut t = Library::starter().tools.into_iter().find(|t| matches!(t.shape, crate::tools::Shape::Drill { .. })).expect("starter drill");
        t.diameter = diameter;
        t
    }

    #[test]
    fn a_drill_plunges_each_hole_pecking_nearest_next() {
        let t = drill_bit(3.0);
        let holes = [
            Hole { x: 50.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 },
            Hole { x: 0.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 },
            Hole { x: 10.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 },
        ];
        let d = Drill { peck: 4.0, bottom_offset: -0.5, ..Drill::default() };
        let path = drill(&holes, &d, &t, 10.0).expect("drills");
        // Cuts only straight down, at the plunge feed, at the holes' centres.
        let cuts: Vec<[f64; 3]> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(Move::to).collect();
        assert!(path.moves.iter().all(|m| match m {
            Move::Line { feed, .. } => *feed == t.cutting.plunge_feed,
            Move::Arc { .. } => false,
            Move::Rapid { .. } => true,
        }));
        // 10.5 mm in 4 mm pecks: 3 pecks a hole, to 6, 2 and -0.5.
        assert_eq!(cuts.len(), 9);
        assert_eq!(cuts.iter().filter(|p| (p[2] + 0.5).abs() < 1e-9).count(), 3);
        let xs: Vec<f64> = cuts.iter().map(|p| p[0]).collect();
        assert_eq!(xs, vec![50.0, 50.0, 50.0, 10.0, 10.0, 10.0, 0.0, 0.0, 0.0], "nearest next");
        // Each peck lifts clear of the stock before the next one.
        let lifts = path.moves.iter().filter(|m| matches!(m, Move::Rapid { to } if (to[2] - 11.0).abs() < 1e-9)).count();
        assert!(lifts >= 3 * 3);
        // A drill can't bore, and no tool cuts a hole narrower than itself.
        assert!(drill(&[Hole { radius: 3.0, ..holes[0] }], &d, &t, 10.0).is_err());
        assert!(drill(&[Hole { radius: 1.0, ..holes[0] }], &d, &t, 10.0).is_err());
    }

    #[test]
    fn an_end_mill_bores_a_hole_in_a_helix_and_rings() {
        let t = tool();
        let tr = t.diameter / 2.0;
        // A 6 mm hole: one helix of radius 3 - 1.5875.
        let small = Hole { x: 20.0, y: 10.0, radius: 3.0, top: 5.0, bottom: 0.0 };
        let path = drill(&[small], &Drill::default(), &t, 5.0).expect("bores");
        let arcs: Vec<&Move> = path.moves.iter().filter(|m| matches!(m, Move::Arc { .. })).collect();
        // 5 mm at 1 mm a turn: 10 half turns down, then a flat turn.
        assert_eq!(arcs.len(), 12);
        for m in &arcs {
            if let Move::Arc { to, centre, anticlockwise, .. } = m {
                assert!((hypot(to[0] - centre[0], to[1] - centre[1]) - (3.0 - tr)).abs() < 1e-9);
                assert!(*anticlockwise, "climb inside a hole turns anticlockwise");
            }
        }
        let zs: Vec<f64> = arcs.iter().map(|m| m.to()[2]).collect();
        assert!(zs.windows(2).all(|w| w[1] <= w[0] + 1e-12), "always descending: {zs:?}");
        assert!(zs.iter().all(|z| *z >= -1e-9) && (zs[11]).abs() < 1e-9);
        // Each half turn drops no more than half a stepdown.
        assert!(zs.windows(2).all(|w| w[0] - w[1] <= t.cutting.stepdown / 2.0 + 1e-9));
        // The preview's helix descends along the way.
        let strokes = preview(&path, 0.05);
        assert!(
            strokes
                .iter()
                .any(|(rapid, pts)| !rapid && pts.windows(2).any(|w| w[1][2] < w[0][2] && w[1][2] > 0.0 && (w[0][0] - w[1][0]).abs() > 1e-6))
        );

        // A 20 mm hole: rings from the middle out, the outermost at 10 - r, the middle reached.
        let wide = Hole { radius: 10.0, ..small };
        let path = drill(&[wide], &Drill::default(), &t, 5.0).expect("bores");
        let radii: Vec<f64> = path
            .moves
            .iter()
            .filter_map(|m| match m {
                Move::Arc { to, centre, .. } => Some((hypot(to[0] - centre[0], to[1] - centre[1]) * 1e6).round() / 1e6),
                _ => None,
            })
            .collect();
        let mut distinct = radii.clone();
        distinct.dedup();
        assert!(distinct.windows(2).all(|w| w[1] > w[0]), "middle out: {distinct:?}");
        assert!((distinct.last().copied().unwrap_or(0.0) - (10.0 - tr)).abs() < 1e-6);
        let inner = distinct.first().copied().unwrap_or(f64::INFINITY);
        let plunged = path.moves.iter().any(|m| matches!(m, Move::Line { to, .. } if to[0] == 20.0 && to[1] == 10.0 && to[2] < 5.0));
        assert!(inner <= tr || plunged, "the middle is cut: innermost ring {inner}");
        assert!(distinct.windows(2).all(|w| w[1] - w[0] <= t.diameter * t.cutting.stepover + 1e-6), "rings a stepover apart");
    }

    #[test]
    fn bad_holes_are_refused() {
        let t = tool();
        let ok = Hole { x: 0.0, y: 0.0, radius: 3.0, top: 5.0, bottom: 0.0 };
        assert!(drill(&[], &Drill::default(), &t, 5.0).is_err());
        assert!(drill(&[Hole { x: f64::NAN, ..ok }], &Drill::default(), &t, 5.0).is_err());
        assert!(drill(&[Hole { top: -1.0, ..ok }], &Drill::default(), &t, 5.0).is_err());
        assert!(drill(&[ok], &Drill { peck: -1.0, ..Drill::default() }, &t, 5.0).is_err());
        assert!(drill(&[Hole { bottom: -50.0, ..ok }], &Drill::default(), &t, 5.0).is_err(), "deeper than the flutes");
    }

    #[test]
    fn passes_are_equal_and_end_on_the_bottom() {
        let d = pass_depths(10.0, -0.3, 1.0).expect("depths");
        assert_eq!(d.len(), 11);
        assert_eq!(d.last().copied(), Some(-0.3));
        let step = 10.3 / 11.0;
        assert!((d[0] - (10.0 - step)).abs() < 1e-9);
        assert!(d.windows(2).all(|w| ((w[0] - w[1]) - step).abs() < 1e-9));
        assert_eq!(pass_depths(10.0, 7.0, 1.0).expect("depths"), vec![9.0, 8.0, 7.0], "a whole number of steps");
        assert!(pass_depths(5.0, 5.0, 1.0).is_err(), "nothing to cut");
        assert!(pass_depths(5.0, 0.0, 0.0).is_err());
        assert!(pass_depths(1e9, -1e9, 1e-3).is_err(), "too many passes");
    }

    #[test]
    fn an_outside_contour_runs_a_tool_radius_outside_the_part() {
        let c = Contour { bottom_offset: -0.3, ..Contour::default() };
        let path = contour(&rect(80.0, 50.0), &c, &tool(), 10.0).expect("toolpath");
        let r = 3.175 / 2.0;
        let [x0, y0, x1, y1] = cut_box(&path);
        assert!((x0 + r).abs() < 1e-6 && (y0 + r).abs() < 1e-6, "{x0} {y0}");
        assert!((x1 - 80.0 - r).abs() < 1e-6 && (y1 - 50.0 - r).abs() < 1e-6, "{x1} {y1}");
        assert_eq!(path.passes, 11);
        let lowest = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        assert!((lowest + 0.3).abs() < 1e-9, "cuts through to -0.3: {lowest}");
        // Outside corners are rounded by the tool: arcs of the tool's radius about the part's corners.
        assert!(path.moves.iter().any(|m| matches!(m, Move::Arc { centre, .. } if centre[0].abs() < 1e-6 && centre[1].abs() < 1e-6)));
        // Starts and ends clear of the stock.
        assert_eq!(path.moves.first().map(|m| m.to()[2]), Some(15.0));
        assert_eq!(path.moves.last().map(|m| m.to()[2]), Some(15.0));
    }

    #[test]
    fn each_operation_takes_a_number_of_passes_or_a_pass_depth() {
        use crate::operation::{StepMode, Stepdown};
        let t = tool();
        let passes = |n| Stepdown { mode: StepMode::Passes, passes: n, depth: 0.0 };
        let depth = |d| Stepdown { mode: StepMode::Depth, passes: 0, depth: d };
        let levels = |path: &Toolpath| {
            let mut z: Vec<f64> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(|m| m.to()[2]).collect();
            z.sort_by(|a, b| b.total_cmp(a));
            z.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            z
        };
        // A contour 10.3 deep (10 of stock, 0.3 through): 4 equal passes, or passes of at most 2.5.
        let c = Contour { bottom_offset: -0.3, stepdown: passes(4), ..Contour::default() };
        let path = contour(&rect(80.0, 50.0), &c, &t, 10.0).expect("four passes");
        assert_eq!(path.passes, 4);
        let z = levels(&path);
        assert!(z.windows(2).all(|w| ((w[0] - w[1]) - 10.3 / 4.0).abs() < 1e-9), "{z:?}");
        assert_eq!(z.last().copied(), Some(-0.3));
        let c = Contour { bottom_offset: -0.3, stepdown: depth(2.5), ..Contour::default() };
        assert_eq!(contour(&rect(80.0, 50.0), &c, &t, 10.0).expect("2.5 mm").passes, 5);
        // Switching back to automatic forgets nothing typed, and cuts at the tool's stepdown.
        let c = Contour { bottom_offset: -0.3, stepdown: Stepdown { mode: StepMode::Auto, passes: 4, depth: 2.5 }, ..Contour::default() };
        assert_eq!(contour(&rect(80.0, 50.0), &c, &t, 10.0).expect("auto").passes, 11);
        // A pocket 3 deep in one pass.
        let p = Pocket { stepdown: passes(1), ..Pocket::default() };
        assert_eq!(pocket(&rect(40.0, 25.0), &[], &p, &t, 3.0).expect("one pass").passes, 1);
        // Drilling: the passes are pecks; boring: they are helix turns.
        let bit = drill_bit(3.0);
        let hole = Hole { x: 0.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 };
        let d = Drill { peck: 4.0, stepdown: passes(2), ..Drill::default() };
        let plunges = drill(&[hole], &d, &bit, 10.0).expect("two pecks");
        assert_eq!(plunges.passes, 2);
        let d = Drill { peck: 4.0, stepdown: depth(6.0), ..Drill::default() };
        assert_eq!(drill(&[hole], &d, &bit, 10.0).expect("6 mm pecks").passes, 2);
        let wide = Hole { radius: 4.0, ..hole };
        let d = Drill { stepdown: passes(3), ..Drill::default() };
        assert_eq!(drill(&[wide], &d, &t, 10.0).expect("three turns").passes, 3);
        // A count or depth that can't be cut is refused.
        for bad in [passes(0), passes(20_000), depth(0.0), depth(-1.0), depth(f64::NAN), depth(1e9)] {
            assert!(Contour { stepdown: bad, ..Contour::default() }.validate().is_err(), "{bad:?}");
            assert!(contour(&rect(80.0, 50.0), &Contour { stepdown: bad, ..Contour::default() }, &t, 10.0).is_err(), "{bad:?}");
            assert!(drill(&[hole], &Drill { stepdown: bad, ..Drill::default() }, &bit, 10.0).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn climb_runs_clockwise_outside_and_anticlockwise_inside() {
        let t = tool();
        let outside = contour(&rect(80.0, 50.0), &Contour::default(), &t, 5.0).expect("outside");
        assert!(deepest_area(&outside) < 0.0, "climb outside is clockwise");
        let conv = contour(&rect(80.0, 50.0), &Contour { direction: Direction::Conventional, ..Contour::default() }, &t, 5.0).expect("conventional");
        assert!(deepest_area(&conv) > 0.0);
        let inside = contour(&rect(80.0, 50.0), &Contour { side: Side::Inside, ..Contour::default() }, &t, 5.0).expect("inside");
        assert!(deepest_area(&inside) > 0.0, "climb inside is anticlockwise");
    }

    #[test]
    fn inside_and_on_contours() {
        let t = tool();
        let r = 3.175 / 2.0;
        let inside = contour(&rect(80.0, 50.0), &Contour { side: Side::Inside, stock_to_leave: 0.5, ..Contour::default() }, &t, 5.0).expect("inside");
        let [x0, y0, x1, y1] = cut_box(&inside);
        assert!((x0 - r - 0.5).abs() < 1e-6 && (y1 - 50.0 + r + 0.5).abs() < 1e-6, "{x0} {y0} {x1} {y1}");
        let on = contour(&rect(80.0, 50.0), &Contour { side: Side::On, ..Contour::default() }, &t, 5.0).expect("on");
        let [x0, y0, x1, y1] = cut_box(&on);
        assert!(x0.abs() < 1e-9 && y0.abs() < 1e-9 && (x1 - 80.0).abs() < 1e-9 && (y1 - 50.0).abs() < 1e-9);
        let small = contour(&rect(2.0, 2.0), &Contour { side: Side::Inside, ..Contour::default() }, &t, 5.0);
        assert!(small.is_err(), "the tool can't fit in a 2 mm square");
    }

    #[test]
    fn a_round_outline_is_cut_with_arcs_one_radius_out() {
        let circle = Profile { z: 0.0, vertices: vec![Vertex { x: 10.0, y: 0.0, bulge: 1.0 }, Vertex { x: -10.0, y: 0.0, bulge: 1.0 }] };
        let path = contour(&circle, &Contour::default(), &tool(), 3.0).expect("toolpath");
        let r = 10.0 + 3.175 / 2.0;
        let arcs: Vec<_> = path.moves.iter().filter_map(|m| if let Move::Arc { to, centre, .. } = m { Some((*to, *centre)) } else { None }).collect();
        assert!(!arcs.is_empty());
        for (to, centre) in arcs {
            assert!((hypot(to[0] - centre[0], to[1] - centre[1]) - r).abs() < 1e-6);
        }
        // Three passes round, plus the plunges from 1 mm above the stock down to the bottom (4 mm).
        assert!((path.cut_length - (3.0 * std::f64::consts::TAU * r + 4.0)).abs() < 1e-6, "{}", path.cut_length);
    }

    #[test]
    fn a_cut_deeper_than_the_flutes_is_refused() {
        let e = contour(&rect(80.0, 50.0), &Contour::default(), &tool(), 23.0).expect_err("23 mm with 12 mm flutes");
        assert!(e.to_string().contains("flutes"), "{e}");
    }

    #[test]
    fn hostile_outlines_never_panic() {
        let t = tool();
        let v = |x, y, bulge| Vertex { x, y, bulge };
        let shapes = [
            vec![v(0.0, 0.0, 0.0), v(10.0, 10.0, 0.0), v(10.0, 0.0, 0.0), v(0.0, 10.0, 0.0)],
            vec![v(0.0, 0.0, 0.0), v(0.0, 0.0, 0.0), v(0.0, 0.0, 0.0)],
            vec![v(0.0, 0.0, 5.0), v(1e-9, 0.0, -5.0), v(0.0, 1e-9, 0.0)],
            vec![v(0.0, 0.0, 0.999), v(1.0, 0.0, 0.999), v(0.5, 1.0, 0.999)],
        ];
        for vertices in shapes {
            for side in [Side::Outside, Side::Inside, Side::On] {
                let _ = contour(&Profile { z: 0.0, vertices: vertices.clone() }, &Contour { side, ..Contour::default() }, &t, 2.0);
            }
        }
    }

    #[test]
    fn the_preview_bends_arcs_and_separates_rapids() {
        let circle = Profile { z: 0.0, vertices: vec![Vertex { x: 10.0, y: 0.0, bulge: 1.0 }, Vertex { x: -10.0, y: 0.0, bulge: 1.0 }] };
        let path = contour(&circle, &Contour::default(), &tool(), 1.0).expect("toolpath");
        let runs = preview(&path, 0.05);
        assert!(runs.first().is_some_and(|(rapid, _)| *rapid));
        let cut: Vec<_> = runs.iter().filter(|(rapid, _)| !rapid).flat_map(|(_, p)| p.iter().copied()).collect();
        let r = 10.0 + 3.175 / 2.0;
        let deep: Vec<_> = cut.iter().filter(|p| p[2] < 0.5).collect();
        assert!(deep.iter().all(|p| (hypot(p[0], p[1]) - r).abs() < 1e-6), "every point is on the arc");
        // No chord strays more than the sag from the arc: its midpoint is within 0.05 mm.
        for w in deep.windows(2) {
            let mid = hypot((w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0);
            assert!(r - mid <= 0.05 + 1e-9, "{}", r - mid);
        }
        assert!(deep.len() > 30, "{}", deep.len());
    }
}
