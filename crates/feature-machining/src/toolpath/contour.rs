//! 2D Contour: round a face's outline, with holding tabs.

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

    let clear = stock_top + c.clearance;
    let feed_height = stock_top + FEED_HEIGHT.min(c.clearance);
    let feed = tool.cutting.feed;
    let plunge = tool.cutting.plunge_feed;
    let paths = cutter_paths(profile, c, tool)?;
    let span = c.tabs.width + tool.diameter;
    let placed = c.tab_spots.as_ref().map(|spots| tabs::placed(&paths, spots, span)).transpose()?;
    let mut b = Builder::new();
    for (i, segs) in paths.into_iter().enumerate() {
        let (segs, tabs) = match &placed {
            None => {
                let centres = tab_centres(&segs, c.tabs.count, span)?;
                (segs, centres)
            }
            Some(centres) => tabs::started_clear(segs, centres.get(i).cloned().unwrap_or_default(), span),
        };
        let Some([x, y]) = segs.first().map(|s| s.from) else { continue };
        b.rapid([x, y, clear])?;
        b.rapid([x, y, feed_height])?;
        for &z in &depths {
            b.line([x, y, z], plunge)?;
            cut_round(&mut b, &segs, &lifts(&tabs, &c.tabs, tool.diameter, bottom, z), z, feed, plunge)?;
        }
        b.rapid([x, y, clear])?;
    }
    Ok(Toolpath { moves: b.moves, passes: depths.len(), cut_length: b.cut, rapid_length: b.rapid, minutes: b.minutes })
}
