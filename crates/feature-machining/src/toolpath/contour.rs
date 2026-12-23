//! 2D Contour: round a face's outline, with holding tabs.

use super::*;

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
