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

use super::finish::{Cleared, finish_area, no_room};
use super::{Builder, Heights, MAX_ISLANDS, MAX_MOVES, MAX_PASSES, MAX_RINGS, Move, Seg, Toolpath, cut_depths, cut_round, pass_depths, segs_of};
use crate::operation::{Adaptive, Direction, Stepdown};
use crate::profile::Profile;
use crate::tools::{Shape as ToolShape, Tool};
use crate::{MachiningError, Result};

mod grid;
mod walks;
use grid::{Grid, capsule_span, distance_sq, fill, flatten};
use walks::{Coarse, Planner, merge};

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
    let left = a.finishing.left();
    if left > 0.0 && stock_top - bottom - left <= 1e-6 {
        return Err(MachiningError::Invalid(format!("the finish amount ({left:.2} mm) is as much as the whole cut is deep: make it smaller")));
    }
    let level = chosen.stepdown.step(stock_top - bottom - left, (2.0 * d).min(tool.flute_length));
    if level > tool.flute_length + 1e-9 {
        return Err(MachiningError::Invalid(format!("the level depth ({level:.2} mm) is more than the tool's {:.2} mm flutes", tool.flute_length)));
    }
    let depths = pass_depths(stock_top, bottom + left, level)?;

    let mut plines = vec![outer.anticlockwise_pline()];
    for island in islands {
        let mut pl = island.anticlockwise_pline();
        pl.invert_direction_mut();
        plines.push(pl);
    }
    let r = d / 2.0;
    let steps = plan(&Area::Walls(plines.clone()), r, a.stock_to_leave + left, load, a.direction).map_err(|e| no_room(e, left))?;

    let heights = Heights::new(stock_top, a.clearance);
    let mut b = Builder::new();
    let mut above = stock_top;
    for &z in &depths {
        cut_level(&mut b, &steps, above, z, a.direction, heights, tool)?;
        above = z;
    }
    if left <= 0.0 {
        return b.finish(heights, depths.len());
    }
    let walls: Vec<Vec<Seg>> = plines.iter().map(segs_of).collect();
    let cleared = Cleared {
        shape: &Shape::from_plines(plines),
        walls: &walls,
        reach: r + a.stock_to_leave,
        left,
        above,
        bottom,
        stock_top,
        direction: a.direction,
        lead: a.leads.wanted(),
        pass: tool.cutting.stepdown,
    };
    finish_area(&mut b, &cleared, heights, tool)?;
    b.finish(heights, depths.len() + 1)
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
                        cut_round(b, segs, &[], sub, feed, plunge)?;
                    }
                } else {
                    cut_round(b, segs, &[], z, feed, plunge)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
