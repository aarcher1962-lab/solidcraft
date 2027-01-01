//! 2D Pocket: rings from the wall in, round the islands.

use super::finish::{Cleared, finish_area};
use super::*;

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
///
/// With a finishing pass, all that keeps the finish amount off the floor and the walls, and the
/// last pass takes it off.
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
    let left = p.finishing.left();
    let (bottom, depths) = finish::rough_depths(outer.z + p.bottom_offset, left, tool, stock_top, &p.stepdown)?;

    // The region: the wall anticlockwise, each island clockwise (a hole in the shape).
    let mut plines = vec![outer.anticlockwise_pline()];
    for island in islands {
        let mut pl = island.anticlockwise_pline();
        pl.invert_direction_mut();
        plines.push(pl);
    }
    let walls: Vec<Vec<Seg>> = plines.iter().map(segs_of).collect();
    let shape = Shape::from_plines(plines);
    let step = (tool.diameter * tool.cutting.stepover).max(0.01);
    let radius = tool.diameter / 2.0;
    let levels = rings(&shape, radius + p.stock_to_leave + left, step, 0.9 * radius)?;
    if levels.is_empty() {
        let e = MachiningError::Invalid(format!("a {:.3} mm tool doesn't fit inside this pocket", tool.diameter));
        return Err(finish::no_room(e, left));
    }
    let mut b = Builder::new();
    let heights = Heights::new(stock_top, p.clearance);
    clear_rings(&mut b, levels, p.direction, &depths, stock_top, step, heights, tool, |_, _| true)?;
    if left <= 0.0 {
        return b.finish(heights, depths.len());
    }
    let cleared = Cleared {
        shape: &shape,
        walls: &walls,
        reach: radius + p.stock_to_leave,
        left,
        above: bottom + left,
        bottom,
        stock_top,
        direction: p.direction,
        lead: p.leads.wanted(),
        pass: p.stepdown.step(stock_top - bottom, tool.cutting.stepdown),
    };
    finish_area(&mut b, &cleared, heights, tool)?;
    b.finish(heights, depths.len() + 1)
}

/// The rings that clear `shape`: the first `first` mm inside its edges, each next one `step`
/// further in, until none fits. When a step is too long for a last ring to fit, one `last` mm
/// further in is tried (within the cutter's reach of the middle).
pub(super) fn rings(shape: &Shape<f64>, first: f64, step: f64, last: f64) -> Result<Vec<Vec<Polyline<f64>>>> {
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
pub(super) fn usable_rings(sh: &Shape<f64>) -> Vec<Polyline<f64>> {
    let usable = |pl: &Polyline<f64>| pl.is_closed() && pl.vertex_count() >= 2 && pl.area().abs() > 1e-9;
    sh.ccw_plines.iter().chain(sh.cw_plines.iter()).map(|ip| ip.polyline.clone()).filter(usable).collect()
}
