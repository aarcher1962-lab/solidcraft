//! Drilling: plunges, pecks and bored holes.

use super::*;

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
pub(super) fn nearest_order(holes: &[Hole]) -> Vec<Hole> {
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
pub(super) fn helix_down(b: &mut Builder, centre: [f64; 2], r: f64, bottom: f64, pitch: f64, anticlockwise: bool, feed: f64) -> Result<usize> {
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
