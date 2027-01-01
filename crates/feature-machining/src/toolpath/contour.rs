//! 2D Contour: round a face's outline, with holding tabs.

use super::finish::{Lead, Room, Round, turned_for_lead};
use super::*;

/// The closed paths the cutter's centre takes round `profile`, each the way it is cut.
pub(super) fn cutter_paths(profile: &Profile, c: &Contour, tool: &Tool) -> Result<Vec<Vec<Seg>>> {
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
    let run = |mut path: Polyline<f64>| {
        if (path.area() > 0.0) != anticlockwise {
            path.invert_direction_mut();
        }
        segs_of(&path)
    };
    Ok(loops.into_iter().map(run).filter(|segs| !segs.is_empty()).collect())
}

/// The 2D contour toolpath round `profile`, from the stock top at `stock_top` down to the
/// profile's height plus the contour's bottom offset, with `tool`'s feeds and stepdown. Tabs placed
/// by hand are in the profile's coordinates here (see [`shared_out`]).
pub fn contour(profile: &Profile, c: &Contour, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    profile.validate()?;
    c.validate()?;
    tool.validate()?;
    if !stock_top.is_finite() {
        return Err(MachiningError::Invalid("the stock top is not a usable number".into()));
    }
    let (bottom, depths) = cut_depths(profile.z + c.bottom_offset, tool, stock_top, &c.stepdown)?;
    let depth = stock_top - bottom;

    // Tabs stand on the cut's bottom; passes below their top go over them.
    let tab_top = bottom + c.tabs.height;
    let any = c.tab_spots.as_ref().map_or(c.tabs.count > 0, |spots| !spots.is_empty());
    if any && tab_top >= stock_top - 1e-9 {
        return Err(MachiningError::Invalid(format!(
            "the tabs ({:.2} mm) are as tall as the whole cut ({depth:.2} mm): make them lower",
            c.tabs.height
        )));
    }

    let heights = Heights::new(stock_top, c.clearance);
    let outline = [segs_of(&profile.anticlockwise_pline())];
    let over = |r: &Round, z: f64| lifts(&r.tabs, &c.tabs, tool.diameter, bottom, z);
    let left = c.finishing.left();
    let last = rounds(profile, &outline, c, tool, c.tab_spots.as_deref())?;
    let mut b = Builder::new();
    if left <= 0.0 {
        cut_each(&mut b, &last, &depths, over, heights, tool)?;
        return b.finish(heights, depths.len());
    }

    // The roughing keeps off the wall, its tabs at the same places.
    let spots: Vec<[f64; 3]> =
        last.iter().flat_map(|r| r.tabs.iter().map(|along| tabs::point_at(&r.segs, *along))).map(|[x, y]| [x, y, bottom]).collect();
    let keep = Contour { stock_to_leave: c.stock_to_leave + left, ..c.clone() };
    let rough = rounds(profile, &outline, &keep, tool, Some(&spots)).map_err(|e| finish::no_room(e, left))?;
    cut_each(&mut b, &rough, &depths, over, heights, tool)?;

    // Then once round at the finished size, all the way down.
    let paths: Vec<Vec<Seg>> = rough.into_iter().map(|r| r.segs).collect();
    let room = Room { walls: &outline, reach: tool.diameter / 2.0 + c.stock_to_leave };
    for r in &last {
        let own = if finish::unreached(&r.segs, &paths, left, tool) { depths.clone() } else { vec![bottom] };
        if let (Some(start), Some(first)) = (r.start(), own.first()) {
            finish::arrive(&mut b, start, *first, finish::beside(left, c.leads.wanted()), &room, heights, tool)?;
            r.cut(&mut b, &own, |z| over(r, z), tool)?;
        }
    }
    b.finish(heights, depths.len() + 1)
}

/// The paths round the outline, each with its tabs (at `spots` when they are placed) and its lead.
fn rounds(profile: &Profile, outline: &[Vec<Seg>], c: &Contour, tool: &Tool, spots: Option<&[[f64; 3]]>) -> Result<Vec<Round>> {
    let room = Room { walls: outline, reach: tool.diameter / 2.0 + c.stock_to_leave };
    let wanted = c.leads.wanted().filter(|_| c.side != Side::On);
    // With a clockwise spindle, what is cut away is on the left when climb milling.
    let on_left = c.direction == Direction::Climb;
    let mut paths = cutter_paths(profile, c, tool)?;
    if let Some(r) = wanted {
        paths = paths.into_iter().map(|p| turned_for_lead(p, r, on_left, &room)).collect();
    }
    let span = c.tabs.width + tool.diameter;
    let placed = spots.map(|s| tabs::placed(&paths, s, span)).transpose()?;
    let mut out = Vec::with_capacity(paths.len());
    for (i, segs) in paths.into_iter().enumerate() {
        let (segs, tabs) = match &placed {
            None => {
                let centres = tab_centres(&segs, c.tabs.count, span)?;
                (segs, centres)
            }
            Some(centres) => {
                let clear = span + 2.0 * wanted.unwrap_or(0.0);
                tabs::started_clear(segs, centres.get(i).cloned().unwrap_or_default(), clear)
            }
        };
        // A lead mustn't cut into the tabs to either side of it.
        let total: f64 = segs.iter().map(|s| s.length).sum();
        let free = tabs.iter().map(|t| t.min(total - t) - span / 2.0).fold(f64::INFINITY, f64::min);
        let lead = wanted.and_then(|r| Lead::fitted(&segs, r.min(free), on_left, &room));
        out.push(Round { segs, tabs, lead });
    }
    Ok(out)
}

/// Each path cut all the way down before the next, over the top at the clearance height between.
fn cut_each(b: &mut Builder, all: &[Round], depths: &[f64], over: impl Fn(&Round, f64) -> Vec<Lift>, heights: Heights, tool: &Tool) -> Result<()> {
    for r in all {
        let Some([x, y]) = r.start() else { continue };
        if let Some(a) = b.at {
            b.rapid([a[0], a[1], heights.clear])?;
        }
        b.rapid([x, y, heights.clear])?;
        b.rapid([x, y, heights.lift])?;
        r.cut(b, depths, |z| over(r, z), tool)?;
    }
    Ok(())
}
