//! Slots: the cutter runs along the slot's centre line, and round its wall when it is narrower.

use cad_geom::det::{atan2, hypot, tan};
use cavalier_contours::polyline::{PlineCreation, PlineSource, PlineSourceMut, Polyline};

use super::finish::rough_depths;
use super::{Builder, Heights, Seg, Toolpath, cut_round, segs_of};
use crate::operation::{Direction, Slot};
use crate::profile::Profile;
use crate::tools::Tool;
use crate::{MachiningError, Result};

/// How much narrower than the slot a cutter may be and still cut it in one go (mm).
const FIT: f64 = 0.02;

/// How far two sizes of a slot may differ and still be the same (mm, or radians).
const SAME: f64 = 1e-3;

const PI: f64 = std::f64::consts::PI;

/// A slot's middle: the line (or arc) from one end's centre to the other's, and its width.
struct Middle {
    from: [f64; 2],
    to: [f64; 2],
    /// The line's bulge, for a slot that is part of a ring.
    bulge: f64,
    width: f64,
    /// Its ends are square, so the line runs right up to them.
    square: bool,
}

fn not_a_slot() -> MachiningError {
    MachiningError::Invalid("this outline isn't a slot: a slot has two long sides a constant distance apart. Use a pocket for other shapes".into())
}

/// The outline's pieces with those that carry on from one another joined.
fn joined(outline: &Profile) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    let carries_on = |a: &Seg, b: &Seg| match (a.arc, b.arc) {
        (Some((c, s)), Some((d, t))) => s * t > 0.0 && hypot(c[0] - d[0], c[1] - d[1]) < SAME,
        (None, None) => {
            let (u, v) = ([a.to[0] - a.from[0], a.to[1] - a.from[1]], [b.to[0] - b.from[0], b.to[1] - b.from[1]]);
            (u[0] * v[1] - u[1] * v[0]).abs() < 1e-6 * a.length * b.length && u[0] * v[0] + u[1] * v[1] > 0.0
        }
        _ => false,
    };
    let join = |a: &mut Seg, b: &Seg| {
        a.to = b.to;
        a.length += b.length;
        if let (Some((_, s)), Some((_, t))) = (&mut a.arc, b.arc) {
            *s += t;
        }
    };
    for seg in segs_of(&outline.anticlockwise_pline()) {
        match out.last_mut() {
            Some(last) if carries_on(last, &seg) => join(last, &seg),
            _ => out.push(seg),
        }
    }
    // The first piece may carry on from the last.
    if out.len() > 4
        && let (Some(last), Some(first)) = (out.last().copied(), out.first().copied())
        && carries_on(&last, &first)
    {
        out.pop();
        if let Some(slot) = out.first_mut() {
            let mut whole = last;
            join(&mut whole, &first);
            *slot = whole;
        }
    }
    out
}

/// Whether an outline is a slot's: two round ends, or a rectangle.
pub fn is_slot(outline: &Profile) -> bool {
    middle(outline).is_ok()
}

/// Reads a slot's middle from its outline: two round ends, or a rectangle.
fn middle(outline: &Profile) -> Result<Middle> {
    let segs = joined(outline);
    let [a, b, c, d] = segs.as_slice() else { return Err(not_a_slot()) };
    let end = |s: &Seg| s.arc.filter(|(_, sweep)| (sweep - PI).abs() < SAME).map(|(c, _)| (c, hypot(s.from[0] - c[0], s.from[1] - c[1])));
    for (e1, side, e2, other) in [(a, b, c, d), (b, c, d, a)] {
        let (Some((from, r1)), Some((to, r2))) = (end(e1), end(e2)) else { continue };
        if (r1 - r2).abs() > SAME {
            continue;
        }
        let bulge = match (side.arc, other.arc) {
            (None, None) => 0.0,
            (Some((c1, s1)), Some((c2, s2))) if hypot(c1[0] - c2[0], c1[1] - c2[1]) < SAME && (s1 + s2).abs() < SAME => tan(s1 / 4.0),
            _ => continue,
        };
        return Ok(Middle { from, to, bulge, width: r1 + r2, square: false });
    }
    // A rectangle: four straight sides, square to each other.
    if segs.iter().any(|s| s.arc.is_some()) {
        return Err(not_a_slot());
    }
    let dir = |s: &Seg| atan2(s.to[1] - s.from[1], s.to[0] - s.from[0]);
    let square = |s: &Seg, t: &Seg| ((dir(t) - dir(s)).rem_euclid(2.0 * PI) - PI / 2.0).abs() < SAME;
    if !(square(a, b) && square(b, c) && square(c, d)) || (a.length - b.length).abs() < SAME {
        return Err(not_a_slot());
    }
    let (e1, e2) = if a.length < b.length { (a, c) } else { (b, d) };
    Ok(Middle { from: e1.at(e1.length / 2.0), to: e2.at(e2.length / 2.0), bulge: 0.0, width: e1.length, square: true })
}

/// The slot toolpath inside `outline`, from the stock top at `stock_top` down to the outline's
/// height plus the operation's bottom offset.
///
/// A cutter the slot's width goes along its middle; a narrower one, down to half the width, goes
/// along the middle and then round the wall, at each depth. It enters each depth in a ramp along
/// the slot, or straight down at an end.
pub fn slot(outline: &Profile, s: &Slot, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    outline.validate()?;
    s.validate()?;
    tool.validate()?;
    let mut m = middle(outline)?;
    let d = tool.diameter;
    if d > m.width + FIT {
        return Err(MachiningError::Invalid(format!("the {d:.3} mm tool is wider than this {:.3} mm slot: choose a smaller tool", m.width)));
    }
    if m.width > 2.0 * d + FIT {
        return Err(MachiningError::Invalid(format!(
            "this slot is {:.3} mm wide, more than twice the {d:.3} mm tool: choose a larger tool, or use a pocket",
            m.width
        )));
    }
    if m.square {
        let length = hypot(m.to[0] - m.from[0], m.to[1] - m.from[1]);
        let t = (d / 2.0 / length).min(0.5);
        let (a, b) = (m.from, m.to);
        m.from = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        m.to = [b[0] + (a[0] - b[0]) * t, b[1] + (a[1] - b[1]) * t];
    }
    let left = s.finishing.left();
    let (bottom, mut depths) = rough_depths(outline.z + s.bottom_offset, left, tool, stock_top, &s.stepdown)?;
    let mut line = Polyline::with_capacity(2, false);
    line.add(m.from[0], m.from[1], m.bulge);
    line.add(m.to[0], m.to[1], 0.0);
    let there = segs_of(&line);
    line.invert_direction_mut();
    let back = segs_of(&line);
    // The wall with `keep` left on it, unless one pass down the middle reaches it.
    let wall = |keep: f64| -> Vec<Vec<Seg>> {
        if m.width - d - 2.0 * keep <= FIT {
            return Vec::new();
        }
        let mut loops = outline.anticlockwise_pline().parallel_offset(d / 2.0 + keep);
        for pl in &mut loops {
            // Climb milling keeps the wall on the right, going round anticlockwise.
            if (pl.area() > 0.0) != (s.direction == Direction::Climb) {
                pl.invert_direction_mut();
            }
        }
        loops.iter().filter(|pl| pl.is_closed() && pl.area().abs() > 1e-9).map(segs_of).collect()
    };
    let (rough, last) = (wall(left), wall(0.0));
    let roughed = depths.len();
    if left > 0.0 {
        depths.push(bottom);
    }
    let heights = Heights::new(stock_top, s.clearance);
    let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
    let mut b = Builder::new();
    b.enter([m.from[0], m.from[1], stock_top], heights, plunge)?;
    let mut at_from = true;
    for (pass, &z) in depths.iter().enumerate() {
        let way = |from: bool| if from { &there } else { &back };
        if s.ramp {
            // Down along the slot, then back over what the ramp left.
            along(&mut b, way(at_from), z, plunge)?;
            along(&mut b, way(!at_from), z, feed)?;
        } else {
            if let Some(a) = b.at {
                b.line([a[0], a[1], z], plunge)?;
            }
            along(&mut b, way(at_from), z, feed)?;
            at_from = !at_from;
        }
        let home = b.at;
        for ring in if pass < roughed { &rough } else { &last } {
            if let (Some(first), Some(home)) = (ring.first(), home) {
                b.line([first.from[0], first.from[1], z], feed)?;
                cut_round(&mut b, ring, &[], z, feed, plunge)?;
                b.line(home, feed)?;
            }
        }
    }
    b.finish(heights, depths.len())
}

/// Along the pieces of a path, reaching height `z` evenly by its end.
fn along(b: &mut Builder, segs: &[Seg], z: f64, feed: f64) -> Result<()> {
    let from = b.at.map_or(z, |a| a[2]);
    let total: f64 = segs.iter().map(|s| s.length).sum();
    let mut gone = 0.0;
    for s in segs {
        gone += s.length;
        let height = if total > 0.0 { from + (z - from) * (gone / total).min(1.0) } else { z };
        let to = [s.to[0], s.to[1], height];
        match s.arc {
            None => b.line(to, feed)?,
            Some((centre, sweep)) => b.arc(to, centre, sweep, feed)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Vertex;
    use crate::setup::Bounds;
    use crate::sim::Simulation;
    use crate::tools::Library;

    fn v(x: f64, y: f64, bulge: f64) -> Vertex {
        Vertex { x, y, bulge }
    }

    /// 40 mm between centres, `w` wide, along X from (10, 20).
    fn straight(w: f64) -> Profile {
        let r = w / 2.0;
        // The right end in two quarter turns, as some designs give it.
        let q = tan(PI / 8.0);
        Profile {
            z: 4.0,
            vertices: vec![v(10.0, 20.0 - r, 0.0), v(50.0, 20.0 - r, q), v(50.0 + r, 20.0, q), v(50.0, 20.0 + r, 0.0), v(10.0, 20.0 + r, 1.0)],
        }
    }

    fn mill(d: f64) -> Tool {
        Tool { diameter: d, ..Library::starter().tool(2).cloned().expect("an end mill") }
    }

    fn cut(path: &Toolpath, t: &Tool) -> Simulation {
        let stock = Bounds { min: [0.0, 0.0, 0.0], max: [70.0, 60.0, 10.0] };
        let moves: Vec<_> = path.moves.iter().map(|m| (0, *m)).collect();
        let mut sim = Simulation::new(&stock, &[t], &moves, 400_000).expect("simulates");
        sim.run_to(f64::INFINITY);
        assert_eq!(sim.warnings().1, 0, "{:?}", sim.warnings().0);
        sim
    }

    #[test]
    fn slots_are_cleared_to_their_floor_and_no_wider() {
        for (width, d) in [(6.0, 6.0), (9.0, 6.0), (11.9, 6.0)] {
            for ramp in [true, false] {
                let t = mill(d);
                let path = slot(&straight(width), &Slot { ramp, ..Slot::default() }, &t, 10.0).expect("cuts");
                let sim = cut(&path, &t);
                let top = |x: f64, y: f64| sim.height_at(x, y).expect("on the stock");
                for x in [8.0, 10.0, 30.0, 50.0, 52.0] {
                    for y in [20.0, 20.0 + width / 2.0 - 1.3, 20.0 - width / 2.0 + 1.3] {
                        assert!((top(x, y) - 4.0).abs() < 1e-3, "{width} wide, ramp {ramp}: {} at {x}, {y}", top(x, y));
                    }
                }
                assert_eq!(top(30.0, 20.0 + width / 2.0 + 0.3), 10.0);
                assert_eq!(top(50.0 + width / 2.0 + 0.3, 20.0), 10.0);
            }
        }
    }

    #[test]
    fn a_curved_slot_follows_its_arc() {
        // A quarter ring about (10, 10): radius 30, 6 wide.
        let q = tan(PI / 8.0);
        let ring = Profile { z: 6.0, vertices: vec![v(43.0, 10.0, q), v(10.0, 43.0, 1.0), v(10.0, 37.0, -q), v(37.0, 10.0, 1.0)] };
        let t = mill(6.0);
        let sim = cut(&slot(&ring, &Slot::default(), &t, 10.0).expect("cuts"), &t);
        let at = 10.0 + 30.0 * std::f64::consts::FRAC_1_SQRT_2;
        assert!((sim.height_at(at, at).expect("there") - 6.0).abs() < 1e-3);
        assert_eq!(sim.height_at(at - 4.0, at - 4.0), Some(10.0));
    }

    #[test]
    fn a_rectangle_is_a_slot_with_square_ends() {
        let p = Profile { z: 6.0, vertices: vec![v(10.0, 10.0, 0.0), v(50.0, 10.0, 0.0), v(50.0, 16.0, 0.0), v(10.0, 16.0, 0.0)] };
        let t = mill(6.0);
        let sim = cut(&slot(&p, &Slot::default(), &t, 10.0).expect("cuts"), &t);
        assert_eq!(sim.height_at(9.7, 13.0), Some(10.0), "not past the end");
        assert!((sim.height_at(10.4, 13.0).expect("there") - 6.0).abs() < 1e-3);
    }

    #[test]
    fn other_shapes_and_wrong_tools_are_refused() {
        let square = Profile { z: 0.0, vertices: vec![v(0.0, 0.0, 0.0), v(9.0, 0.0, 0.0), v(9.0, 9.0, 0.0), v(0.0, 9.0, 0.0)] };
        let circle = Profile { z: 0.0, vertices: vec![v(5.0, 0.0, 1.0), v(-5.0, 0.0, 1.0)] };
        for shape in [square, circle] {
            assert!(slot(&shape, &Slot::default(), &mill(6.0), 5.0).is_err());
        }
        assert!(slot(&straight(6.0), &Slot::default(), &mill(8.0), 10.0).is_err());
        assert!(slot(&straight(16.0), &Slot::default(), &mill(6.0), 10.0).is_err());
    }
}
