//! Facing: straight passes that level the top of the stock.

use cad_geom::det::{cos, sin};

use super::finish::rough_depths;
use super::{Builder, Heights, MAX_RINGS, Toolpath};
use crate::operation::{Direction, Facing};
use crate::tools::Tool;
use crate::{MachiningError, Result};

/// The facing toolpath over the rectangle from `min` to `max`, from the stock top at `stock_top`
/// down to `z` plus the operation's bottom offset.
///
/// The passes lie side by side a stepover apart, the first taking one stepover's width, and run on
/// past the rectangle by the cutter's radius and the extension, so the cutter goes down and turns
/// round clear of the material.
pub fn facing(min: [f64; 2], max: [f64; 2], z: f64, f: &Facing, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    f.validate()?;
    tool.validate()?;
    let usable = min.iter().chain(&max).all(|v| v.is_finite() && v.abs() <= crate::profile::MAX_COORD);
    if !usable || !(max[0] > min[0] && max[1] > min[1]) {
        return Err(MachiningError::Invalid("there is no area to face".into()));
    }
    if stock_top - (z + f.bottom_offset) < 1e-6 {
        return Err(MachiningError::Invalid(
            "nothing to face: the stock's top is already at this height. Give the stock some extra on top (Setup, Stock), or cut lower with the bottom offset"
                .into(),
        ));
    }
    let left = f.finishing.left();
    let (bottom, mut depths) = rough_depths(z + f.bottom_offset, left, tool, stock_top, &f.stepdown)?;
    if left > 0.0 {
        depths.push(bottom);
    }
    let r = tool.diameter / 2.0;
    let step = if f.stepover > 0.0 { f.stepover } else { tool.stepover_mm() }.clamp(0.01, tool.diameter);
    // `u` runs along a pass and `v` across them, to its left.
    let angle = f.angle.to_radians();
    let (u, v) = ([cos(angle), sin(angle)], [-sin(angle), cos(angle)]);
    let dot = |p: [f64; 2], d: [f64; 2]| p[0] * d[0] + p[1] * d[1];
    let corners = [min, [max[0], min[1]], max, [min[0], max[1]]].map(|p| [dot(p, u), dot(p, v)]);
    let low = corners.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min);
    let high = corners.iter().map(|c| c[1]).fold(f64::NEG_INFINITY, f64::max);
    let count = ((high - low) / step - 1e-9).ceil().max(1.0);
    if !(count <= MAX_RINGS as f64) {
        return Err(MachiningError::Invalid(format!("facing needs more than {MAX_RINGS} passes: use a larger tool or stepover")));
    }
    // Each pass: how far across it is, and where it starts and ends.
    let passes: Vec<(f64, f64, f64)> = (0..count as usize)
        .filter_map(|i| {
            let at = low + step * (i as f64 + 1.0) - r;
            let (from, to) = extent(&corners, at - r, at + r)?;
            Some((at, from - r - f.extension, to + r + f.extension))
        })
        .collect();
    let heights = Heights::new(stock_top, f.clearance);
    let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
    let point = |along: f64, across: f64, z: f64| [u[0] * along + v[0] * across, u[1] * along + v[1] * across, z];
    let mut b = Builder::new();
    for &z in &depths {
        for (i, &(across, from, to)) in passes.iter().enumerate() {
            // The material still to cut is on the left going along `u`: climb milling comes back.
            let back = if f.one_way { f.direction == Direction::Climb } else { i % 2 == 1 };
            let (from, to) = if back { (to, from) } else { (from, to) };
            let start = point(from, across, z);
            if i > 0 && !f.one_way {
                // Turn round clear of the material: out to the longer of the two passes, then across.
                if let Some(a) = b.at {
                    let here = dot([a[0], a[1]], u);
                    let out = if back { here.max(from) } else { here.min(from) };
                    b.line([a[0] + u[0] * (out - here), a[1] + u[1] * (out - here), z], feed)?;
                    b.line(point(out, across, z), feed)?;
                }
                b.line(start, feed)?;
            } else {
                b.enter(start, heights, plunge)?;
            }
            b.line(point(to, across, z), feed)?;
        }
    }
    b.finish(heights, depths.len())
}

/// How far the convex outline `corners` reaches along the first axis between `low` and `high` on
/// the second.
fn extent(corners: &[[f64; 2]; 4], low: f64, high: f64) -> Option<(f64, f64)> {
    let mut found: Option<(f64, f64)> = None;
    let mut add = |x: f64| found = Some(found.map_or((x, x), |(a, b)| (a.min(x), b.max(x))));
    for (i, a) in corners.iter().enumerate() {
        let b = corners.get(i + 1).or(corners.first())?;
        if (low..=high).contains(&a[1]) {
            add(a[0]);
        }
        for edge in [low, high] {
            let t = (edge - a[1]) / (b[1] - a[1]);
            if t.is_finite() && (0.0..=1.0).contains(&t) {
                add(a[0] + (b[0] - a[0]) * t);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::Bounds;
    use crate::sim::Simulation;
    use crate::tools::Library;

    fn tool() -> Tool {
        Library::starter().tool(2).cloned().expect("the 6 mm end mill")
    }

    /// The stock left after `path`, sampled over the whole top.
    fn tops(path: &Toolpath, t: &Tool) -> Vec<f64> {
        let stock = Bounds { min: [0.0, 0.0, 0.0], max: [60.0, 40.0, 12.0] };
        let moves: Vec<_> = path.moves.iter().map(|m| (0, *m)).collect();
        let mut sim = Simulation::new(&stock, &[t], &moves, 100_000).expect("simulates");
        sim.run_to(f64::INFINITY);
        assert_eq!(sim.warnings().1, 0, "{:?}", sim.warnings().0);
        (1..60).flat_map(|x| (1..40).map(move |y| (x, y))).filter_map(|(x, y)| sim.height_at(f64::from(x), f64::from(y))).collect()
    }

    #[test]
    fn every_way_of_facing_levels_the_whole_top() {
        let t = tool();
        for angle in [0.0, 30.0, 90.0, 135.0, 180.0] {
            for one_way in [false, true] {
                let f = Facing { angle, one_way, ..Facing::default() };
                let path = facing([0.0, 0.0], [60.0, 40.0], 10.0, &f, &t, 12.0).expect("faces");
                assert_eq!(path.passes, 2, "2 mm at 1.5 mm a pass");
                assert!(tops(&path, &t).iter().all(|z| (z - 10.0).abs() < 1e-3), "angle {angle}, one way {one_way}");
            }
        }
    }

    #[test]
    fn climb_and_conventional_run_opposite_ways() {
        let t = tool();
        let first_cut = |direction| {
            let f = Facing { one_way: true, direction, ..Facing::default() };
            let path = facing([0.0, 0.0], [60.0, 40.0], 11.0, &f, &t, 12.0).expect("faces");
            let ends: Vec<_> = path.moves.iter().map(|m| m.to()).collect();
            ends[3][0] - ends[2][0]
        };
        // The uncut stock is on the +Y side, so climbing (stock on the right) runs towards X-.
        assert!(first_cut(Direction::Climb) < -60.0);
        assert!(first_cut(Direction::Conventional) > 60.0);
    }

    #[test]
    fn facing_with_nothing_above_the_face_says_so() {
        let e = facing([0.0, 0.0], [60.0, 40.0], 12.0, &Facing::default(), &tool(), 12.0).expect_err("nothing there");
        assert!(e.to_string().contains("nothing to face"), "{e}");
        assert!(facing([0.0, f64::NAN], [60.0, 40.0], 10.0, &Facing::default(), &tool(), 12.0).is_err());
        assert!(facing([0.0, 0.0], [1e5, 1e5], 10.0, &Facing { stepover: 0.01, ..Facing::default() }, &tool(), 12.0).is_err());
    }
}
