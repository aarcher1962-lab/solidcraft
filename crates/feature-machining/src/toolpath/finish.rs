//! The finishing pass round walls and over floors, and the curves that lead onto a wall and off it.
//!
//! Roughing keeps the finish amount off everything. The finishing pass then takes it off in one go
//! at the full depth: the floor in rings from the middle out, then once round each wall. Where the
//! roughing could not reach (a neck only just wider than the cutter), one go would cut a full-width
//! slot, so there the wall is cut in the stepdown's passes instead.

use super::tabs::{nearest, turned_to};
use super::*;

const HALF_PI: f64 = std::f64::consts::FRAC_PI_2;

/// How much of the cutter's width may bite beyond the finish amount in one full-depth pass.
const BITE: f64 = 0.1;

/// The smallest lead worth making (mm).
const LEAST_LEAD: f64 = 0.1;

/// Most places tried for the start of a path that is led onto.
const PLACES: usize = 12;

/// The bottom and the roughing depths of a cut from `stock_top` to `bottom` that keeps `left` mm
/// off the floor; refused when the flutes are shorter than the whole cut.
pub(super) fn rough_depths(bottom: f64, left: f64, tool: &Tool, stock_top: f64, stepdown: &Stepdown) -> Result<(f64, Vec<f64>)> {
    let (bottom, depths) = cut_depths(bottom, tool, stock_top, stepdown)?;
    if left <= 0.0 {
        return Ok((bottom, depths));
    }
    let depth = stock_top - bottom - left;
    if depth <= 1e-6 {
        return Err(MachiningError::Invalid(format!("the finish amount ({left:.2} mm) is as much as the whole cut is deep: make it smaller")));
    }
    Ok((bottom, pass_depths(stock_top, bottom + left, stepdown.step(depth, tool.cutting.stepdown))?))
}

/// What is wrong when a tool fits with nothing left for the finishing pass, but not with it.
pub(super) fn no_room(e: MachiningError, left: f64) -> MachiningError {
    if left > 0.0 { MachiningError::Invalid(format!("{e} with {left:.2} mm left for the finishing pass")) } else { e }
}

/// Where the cutter's centre may be: at least `reach` from every wall.
pub(super) struct Room<'a> {
    pub walls: &'a [Vec<Seg>],
    pub reach: f64,
}

impl Room<'_> {
    fn at(&self, p: [f64; 2]) -> bool {
        self.walls.iter().filter_map(|w| nearest(w, p)).all(|(_, away)| away >= self.reach - 2e-3)
    }

    /// Whether all of `seg` is clear.
    fn along(&self, seg: &Seg) -> bool {
        let n = (seg.length / 0.25).ceil().clamp(1.0, 400.0) as usize;
        (0..=n).all(|i| self.at(seg.at(seg.length * i as f64 / n as f64)))
    }
}

fn straight(from: [f64; 2], to: [f64; 2]) -> Seg {
    Seg { from, to, arc: None, length: hypot(to[0] - from[0], to[1] - from[1]) }
}

/// The way a piece runs where it starts, or where it ends.
fn heading(seg: &Seg, end: bool) -> [f64; 2] {
    let p = if end { seg.to } else { seg.from };
    let d = match seg.arc {
        None => [seg.to[0] - seg.from[0], seg.to[1] - seg.from[1]],
        Some((c, sweep)) if sweep > 0.0 => [-(p[1] - c[1]), p[0] - c[0]],
        Some((c, _)) => [p[1] - c[1], -(p[0] - c[0])],
    };
    let l = hypot(d[0], d[1]).max(1e-12);
    [d[0] / l, d[1] / l]
}

/// A quarter circle onto the start of a path, and one off its end.
pub(super) struct Lead {
    on: Seg,
    off: Seg,
}

impl Lead {
    /// The lead of `radius` at the start of `segs`, on its left or right, when there is room.
    fn of(segs: &[Seg], radius: f64, left: bool, room: &Room<'_>) -> Option<Self> {
        let (first, last) = (segs.first()?, segs.last()?);
        let (s, p) = (if left { 1.0 } else { -1.0 }, first.from);
        let arc = |t: [f64; 2], end: bool| {
            let c = [p[0] - t[1] * s * radius, p[1] + t[0] * s * radius];
            let back = if end { 1.0 } else { -1.0 };
            let far = [c[0] + t[0] * radius * back, c[1] + t[1] * radius * back];
            let (from, to) = if end { (p, far) } else { (far, p) };
            Seg { from, to, arc: Some((c, s * HALF_PI)), length: radius * HALF_PI }
        };
        let lead = Lead { on: arc(heading(first, false), false), off: arc(heading(last, true), true) };
        let clear = room.along(&lead.on) && room.along(&lead.off) && room.along(&straight(lead.off.to, lead.on.from));
        clear.then_some(lead)
    }

    /// The largest lead up to `radius` there is room for, if any.
    pub(super) fn fitted(segs: &[Seg], radius: f64, left: bool, room: &Room<'_>) -> Option<Self> {
        sizes(radius).find_map(|r| Lead::of(segs, r, left, room))
    }
}

fn sizes(radius: f64) -> impl Iterator<Item = f64> {
    (0..6).map(move |k| radius / f64::from(1 << k)).filter(|r| *r >= LEAST_LEAD)
}

/// `segs` started where the largest lead up to `radius` fits: where it starts now, else half way
/// along one of its longest pieces.
pub(super) fn turned_for_lead(segs: Vec<Seg>, radius: f64, left: bool, room: &Room<'_>) -> Vec<Seg> {
    let mut middles: Vec<(f64, f64)> = Vec::with_capacity(segs.len());
    let mut start = 0.0;
    for s in &segs {
        middles.push((s.length, start + s.length / 2.0));
        start += s.length;
    }
    // Of pieces as long as each other the first, so roughing and finishing start at the same place.
    let about = |l: f64| (l * 100.0).round();
    middles.sort_by(|a, b| about(b.0).total_cmp(&about(a.0)));
    middles.truncate(PLACES);
    for r in sizes(radius) {
        if Lead::of(&segs, r, left, room).is_some() {
            return segs;
        }
        for (_, at) in &middles {
            let turned = turned_to(&segs, *at);
            if Lead::of(&turned, r, left, room).is_some() {
                return turned;
            }
        }
    }
    segs
}

/// A closed path to cut round: where its holding tabs are, and how it is led onto.
pub(super) struct Round {
    pub segs: Vec<Seg>,
    pub tabs: Vec<f64>,
    pub lead: Option<Lead>,
}

impl Round {
    /// Where the cutter goes down.
    pub(super) fn start(&self) -> Option<[f64; 2]> {
        self.lead.as_ref().map(|l| l.on.from).or(self.segs.first().map(|s| s.from))
    }

    /// Cuts round at each of `depths`, from above its start; `over` says how a pass goes over the tabs.
    pub(super) fn cut(&self, b: &mut Builder, depths: &[f64], over: impl Fn(f64) -> Vec<Lift>, tool: &Tool) -> Result<()> {
        let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
        let Some([x, y]) = self.start() else { return Ok(()) };
        for (i, &z) in depths.iter().enumerate() {
            if i > 0
                && self.lead.is_some()
                && let Some(a) = b.at
            {
                b.line([x, y, a[2]], feed)?;
            }
            if b.at.is_none_or(|a| (a[2] - z).abs() > 1e-9) {
                b.line([x, y, z], plunge)?;
            }
            if let Some(lead) = &self.lead {
                cut_round(b, &[lead.on], &[], z, feed, plunge)?;
            }
            cut_round(b, &self.segs, &over(z), z, feed, plunge)?;
            if let Some(lead) = &self.lead {
                cut_round(b, &[lead.off], &[], z, feed, plunge)?;
            }
        }
        Ok(())
    }
}

/// How far the cutter may go at depth from a roughing pass's end to a finishing pass's start.
pub(super) fn beside(left: f64, lead: Option<f64>) -> f64 {
    3.0 * left + lead.map_or(0.0, |r| 2.5 * r)
}

/// To the start of a finishing pass at `z`: straight there when the cutter is at that depth no more
/// than `near` away with nothing between, else over the top, down at the plunge feed.
pub(super) fn arrive(b: &mut Builder, to: [f64; 2], z: f64, near: f64, room: &Room<'_>, heights: Heights, tool: &Tool) -> Result<()> {
    if let Some(a) = b.at
        && (a[2] - z).abs() < 1e-9
    {
        let way = straight([a[0], a[1]], to);
        if way.length <= near && room.along(&way) {
            return if way.length > 1e-9 { b.line([to[0], to[1], z], tool.cutting.feed) } else { Ok(()) };
        }
    }
    b.enter([to[0], to[1], z], heights, tool.cutting.plunge_feed)
}

/// Whether some of `path` is further from every roughing path than one full-depth pass may bite.
pub(super) fn unreached(path: &[Seg], rough: &[Vec<Seg>], left: f64, tool: &Tool) -> bool {
    let most = left + BITE * tool.diameter;
    let total: f64 = path.iter().map(|s| s.length).sum();
    let step = (total / 2000.0).max(0.25);
    path.iter().any(|s| {
        let n = (s.length / step).ceil().clamp(1.0, 2000.0) as usize;
        (0..n).map(|i| s.at(s.length * i as f64 / n as f64)).any(|p| !rough.iter().filter_map(|r| nearest(r, p)).any(|(_, away)| away <= most))
    })
}

/// A cleared area still to be finished.
pub(super) struct Cleared<'a> {
    /// The walls anticlockwise and the islands clockwise, as a shape and as the pieces of each.
    pub shape: &'a Shape<f64>,
    pub walls: &'a [Vec<Seg>],
    /// How far from a wall the cutter's centre ends up.
    pub reach: f64,
    /// What the roughing left, and the depth it got to.
    pub left: f64,
    pub above: f64,
    pub bottom: f64,
    pub stock_top: f64,
    pub direction: Direction,
    pub lead: Option<f64>,
    /// The deepest pass where the roughing didn't get to.
    pub pass: f64,
}

/// Takes what the roughing left off the floor, then off the walls.
pub(super) fn finish_area(b: &mut Builder, c: &Cleared<'_>, heights: Heights, tool: &Tool) -> Result<()> {
    let step = tool.stepover_mm().max(0.01);
    let floor = rings(c.shape, c.reach + c.left, step, 0.45 * tool.diameter)?;
    let rough: Vec<Vec<Seg>> = floor.first().map(|l| l.iter().map(segs_of).collect()).unwrap_or_default();
    clear_rings(b, floor, c.direction, &[c.bottom], c.above, step, heights, tool, |_, _| true)?;

    let climb = c.direction == Direction::Climb;
    let room = Room { walls: c.walls, reach: c.reach };
    let mut left: Vec<Vec<Seg>> = pocket::usable_rings(&c.shape.parallel_offset(c.reach, &ShapeOffsetOptions::new()))
        .into_iter()
        .map(|mut pl| {
            if !climb {
                pl.invert_direction_mut();
            }
            segs_of(&pl)
        })
        .collect();
    while !left.is_empty() {
        let here = b.at.unwrap_or([0.0; 3]);
        let (k, i, _) = (left.iter().enumerate())
            .flat_map(|(k, segs)| segs.iter().enumerate().map(move |(i, s)| (k, i, hypot(s.from[0] - here[0], s.from[1] - here[1]))))
            .fold((0, 0, f64::INFINITY), |best, c| if c.2 < best.2 { c } else { best });
        let mut segs = left.swap_remove(k);
        if segs.is_empty() {
            continue;
        }
        segs.rotate_left(i);
        let mut lead = None;
        if let Some(r) = c.lead {
            segs = turned_for_lead(segs, r, climb, &room);
            lead = Lead::fitted(&segs, r, climb, &room);
        }
        let deep = unreached(&segs, &rough, c.left, tool);
        let depths = if deep { pass_depths(c.stock_top, c.bottom, c.pass)? } else { vec![c.bottom] };
        let round = Round { segs, tabs: Vec::new(), lead };
        if let (Some(start), Some(first)) = (round.start(), depths.first()) {
            arrive(b, start, *first, beside(c.left, c.lead), &room, heights, tool)?;
            round.cut(b, &depths, |_| Vec::new(), tool)?;
        }
    }
    Ok(())
}

/// One toolpath after another, over the clearance height where each starts and ends.
pub(super) fn then(mut first: Toolpath, second: Toolpath) -> Result<Toolpath> {
    if first.moves.len().saturating_add(second.moves.len()) > MAX_MOVES {
        return Err(MachiningError::Invalid(format!("the toolpath needs more than {MAX_MOVES} moves")));
    }
    let over = match (first.moves.last(), second.moves.first()) {
        (Some(a), Some(b)) => hypot(hypot(b.to()[0] - a.to()[0], b.to()[1] - a.to()[1]), b.to()[2] - a.to()[2]),
        _ => 0.0,
    };
    first.passes = first.passes.saturating_add(1);
    first.cut_length += second.cut_length;
    first.rapid_length += second.rapid_length + over;
    first.minutes += second.minutes + over / RAPID_RATE;
    first.moves.extend(second.moves);
    Ok(first)
}

#[cfg(test)]
mod tests;
