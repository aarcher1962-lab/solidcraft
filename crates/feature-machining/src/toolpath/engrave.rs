//! Engraving with a V-bit: the tip rides down the middle of each shape, as deep as the shape is
//! wide there, so the cone's sides just meet the outline.

use cad_geom::det::{atan2, cos, hypot, sin};
use cavalier_contours::polyline::PlineSourceMut;
use cavalier_contours::shape_algorithms::Shape;

use super::edges::{cone, reaches};
use super::{Builder, Heights, Seg, Toolpath, clear_rings, pass_depths, rings, segs_of};
use crate::operation::{Direction, Engrave};
use crate::profile::Profile;
use crate::tools::Tool;
use crate::{MachiningError, Result};

/// The most points the outlines are looked at from. Every pair is compared.
const MAX_SAMPLES: usize = 12_000;
/// How far apart they are (mm), when that is few enough.
const SPACING: f64 = 0.1;
/// A corner sharper than this (radians) is a corner, not two pieces of a smooth curve.
const CORNER: f64 = 0.02;
/// The fan round a corner that points into the shape turns this much at a time (radians).
const FAN: f64 = 0.1;

const PI: f64 = std::f64::consts::PI;

/// A shape to engrave: its outline with what stands inside it, at the height of its top.
#[derive(Debug, Clone, PartialEq)]
pub struct Carving {
    pub outer: Profile,
    pub islands: Vec<Profile>,
    /// The height the outline is cut to its full width at.
    pub top: f64,
    /// The modelled floor, when it has one.
    pub floor: Option<f64>,
}

/// A place on an outline, looking into the shape along `n`.
#[derive(Debug, Clone, Copy)]
struct Look {
    p: [f64; 2],
    n: [f64; 2],
    /// A corner the shape narrows into: the cut comes up to nothing here.
    corner: bool,
}

/// The engraving toolpath for `shapes`.
pub fn engrave(shapes: &[Carving], e: &Engrave, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    e.validate()?;
    tool.validate()?;
    let (slope, tip) = cone(tool, "engraving")?;
    if shapes.is_empty() {
        return Err(MachiningError::Invalid("there is nothing to engrave".into()));
    }
    let heights = Heights::new(stock_top, e.clearance);
    let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
    let mut b = Builder::new();
    let mut passes = 0;
    for shape in shapes {
        shape.outer.validate()?;
        for i in &shape.islands {
            i.validate()?;
        }
        if !shape.top.is_finite() {
            return Err(MachiningError::Invalid("the shape's top is not a usable number".into()));
        }
        // As deep as asked, as the floor, and as the bit's cone and flutes reach.
        let reach = ((tool.diameter / 2.0 - tip) / slope).min(tool.flute_length);
        let wanted = if e.max_depth > 0.0 { Some(e.max_depth) } else { shape.floor.map(|f| shape.top - f).filter(|d| *d > 1e-6) };
        let deepest = wanted.unwrap_or(reach).min(reach);
        if !(deepest > 1e-3) {
            return Err(MachiningError::Invalid("the V-bit's flutes don't reach this shape: choose a longer one".into()));
        }
        reaches(tool, stock_top, shape.top, shape.top - deepest)?;
        let loops = outlines(shape);
        let paths = middles(&loops, tip + deepest * slope)?;
        // How deep the shape really needs to go, so a thin one takes no needless passes.
        let widest = paths.iter().flatten().map(|m| m.2).fold(0.0, f64::max);
        let deep = ((widest - tip) / slope).clamp(0.0, deepest);
        if !(deep > 1e-6) {
            return Err(MachiningError::Invalid("the V-bit's tip is wider than this shape: choose a sharper one".into()));
        }
        let levels = pass_depths(0.0, -deep, e.stepdown.step(deep, tool.cutting.stepdown))?;
        passes = passes.max(levels.len());
        for z in &levels {
            let limit = tip - z * slope;
            for path in &paths {
                let at = |m: &Middle| {
                    let r = m.2.min(limit);
                    [m.0[0] + m.1[0] * r, m.0[1] + m.1[1] * r, shape.top - ((r - tip) / slope).max(0.0)]
                };
                let Some(first) = path.first().map(at) else { continue };
                b.enter(first, heights, plunge)?;
                let mut kept: Vec<[f64; 3]> = vec![first];
                for m in path.iter().skip(1).chain(path.first()) {
                    add_straight(&mut kept, at(m));
                }
                for p in kept.iter().skip(1) {
                    b.line(*p, feed)?;
                }
            }
        }
        // The middle of what is wider than the cone, at the floor.
        let across = tip + deep * slope;
        if e.clear_middle && widest >= across - 1e-9 {
            let whole = Shape::from_plines(loops);
            // The ridge between passes of a pointed bit is as high as the step is wide.
            let step = tool.stepover_mm().min(across).max(0.02);
            let clear = rings(&whole, across + step, step, 0.9 * step)?;
            let floors: Vec<f64> = levels.iter().map(|z| shape.top + z).collect();
            let deepest = floors.last().copied().map(|z| vec![z]).unwrap_or_default();
            // Each depth in turn when the walls took several.
            let depths = if clear.is_empty() {
                Vec::new()
            } else if floors.len() > 1 {
                floors
            } else {
                deepest
            };
            if !depths.is_empty() {
                clear_rings(&mut b, clear, Direction::Climb, &depths, shape.top, step, heights, tool, |_, _| true)?;
            }
        }
    }
    b.finish(heights, passes)
}

/// Adds `p` to a path of straight cuts, dropping the last point when it lies on the way to `p`.
fn add_straight(path: &mut Vec<[f64; 3]>, p: [f64; 3]) {
    let len = |a: [f64; 3], b: [f64; 3]| hypot(hypot(b[0] - a[0], b[1] - a[1]), b[2] - a[2]);
    if let [.., a, m] = path.as_slice() {
        let (whole, first) = (len(*a, p), len(*a, *m));
        if whole > 1e-9 && first <= whole {
            let t = first / whole;
            let on = [0, 1, 2].map(|i| a[i] + (p[i] - a[i]) * t);
            if len(on, *m) < 5e-4 {
                path.pop();
            }
        }
    }
    if path.last().is_none_or(|l| len(*l, p) > 1e-4) {
        path.push(p);
    }
}

/// The shape's outlines with its inside on their left: the outer one anticlockwise, islands clockwise.
fn outlines(shape: &Carving) -> Vec<cavalier_contours::polyline::Polyline<f64>> {
    let mut out = vec![shape.outer.anticlockwise_pline()];
    for i in &shape.islands {
        let mut pl = i.anticlockwise_pline();
        pl.invert_direction_mut();
        out.push(pl);
    }
    out
}

/// A place on an outline, the way into the shape, and the radius of the largest circle that
/// touches the outline there and fits inside the shape.
type Middle = ([f64; 2], [f64; 2], f64);

/// Goes round each outline and finds, at every place on it, the largest circle inside the shape
/// that touches the outline there, no larger than `most`. The circles' centres run along the
/// shape's middle and out into its corners.
fn middles(loops: &[cavalier_contours::polyline::Polyline<f64>], most: f64) -> Result<Vec<Vec<Middle>>> {
    let segs: Vec<Vec<Seg>> = loops.iter().map(segs_of).collect();
    let total: f64 = segs.iter().flatten().map(|s| s.length).sum();
    let pieces = segs.iter().map(Vec::len).sum::<usize>();
    if pieces * 2 > MAX_SAMPLES {
        return Err(MachiningError::Invalid("this shape is too detailed to engrave in one piece: pick fewer faces".into()));
    }
    let spacing = SPACING.max(total / (MAX_SAMPLES - pieces * 2).max(1) as f64);
    let looks: Vec<Vec<Look>> = segs.iter().map(|s| look_in(s, spacing)).collect();
    let all: Vec<[f64; 2]> = looks.iter().flatten().map(|l| l.p).collect();
    let largest = |l: &Look| {
        if l.corner {
            return 0.0;
        }
        let mut r = most;
        for q in &all {
            let d = [q[0] - l.p[0], q[1] - l.p[1]];
            let across = d[0] * l.n[0] + d[1] * l.n[1];
            // Behind, or on the same straight side.
            if across <= 1e-9 {
                continue;
            }
            let far = d[0] * d[0] + d[1] * d[1];
            // The circle through both that touches the outline at the first.
            if far < 2.0 * r * across && across * across > 1e-12 * far {
                r = far / (2.0 * across);
            }
        }
        r
    };
    Ok(looks.iter().map(|ring| ring.iter().map(|l| (l.p, l.n, largest(l))).collect()).collect())
}

/// Places every `spacing` mm or less round an outline, each looking straight in, and at each
/// corner: one where the shape narrows into it, or a fan where it points into the shape.
fn look_in(segs: &[Seg], spacing: f64) -> Vec<Look> {
    let left = |a: f64| [-sin(a), cos(a)];
    // The way each piece runs at its start and end.
    let heading = |s: &Seg, at_end: bool| match s.arc {
        None => atan2(s.to[1] - s.from[1], s.to[0] - s.from[0]),
        Some((c, sweep)) => {
            let p = if at_end { s.to } else { s.from };
            atan2(p[1] - c[1], p[0] - c[0]) + if sweep > 0.0 { PI / 2.0 } else { -PI / 2.0 }
        }
    };
    let mut out = Vec::new();
    for (i, s) in segs.iter().enumerate() {
        let Some(before) = i.checked_sub(1).and_then(|j| segs.get(j)).or(segs.last()) else { continue };
        let (was, now) = (heading(before, true), heading(s, false));
        let turn = (now - was + PI).rem_euclid(2.0 * PI) - PI;
        if turn > CORNER {
            out.push(Look { p: s.from, n: left(now), corner: true });
        } else if turn < -CORNER {
            let n = (-turn / FAN).ceil().max(1.0) as usize;
            out.extend((0..=n).map(|k| Look { p: s.from, n: left(was + turn * k as f64 / n as f64), corner: false }));
        }
        let n = (s.length / spacing).ceil().max(1.0) as usize;
        // Half a step from each end, so none stands on a corner.
        out.extend((0..n).map(|k| {
            let d = s.length * (k as f64 + 0.5) / n as f64;
            let p = s.at(d);
            let way = match s.arc {
                None => now,
                Some((_, sweep)) => now + sweep * d / s.length,
            };
            Look { p, n: left(way), corner: false }
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::FaceRef;
    use crate::profile::Vertex;
    use crate::setup::Bounds;
    use crate::sim::Simulation;
    use crate::tools::{Library, Shape as End};

    fn v_bit(angle: f64) -> Tool {
        Tool { shape: End::VBit { tip_angle: angle, tip_diameter: 0.0 }, ..Library::starter().tool(5).cloned().expect("the V-bit") }
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Profile {
        let v = |x, y| Vertex { x, y, bulge: 0.0 };
        Profile { z: 5.0, vertices: vec![v(x, y), v(x + w, y), v(x + w, y + h), v(x, y + h)] }
    }

    fn settings() -> Engrave {
        Engrave { faces: vec![FaceRef { body: "B".into(), ..FaceRef::default() }], ..Engrave::default() }
    }

    fn cut(shape: Carving, e: &Engrave, t: &Tool) -> Simulation {
        let path = engrave(&[shape], e, t, 10.0).expect("engraves");
        let stock = Bounds { min: [0.0, 0.0, 0.0], max: [40.0, 30.0, 10.0] };
        let moves: Vec<_> = path.moves.iter().map(|m| (0, *m)).collect();
        let mut sim = Simulation::new(&stock, &[t], &moves, 1_200_000).expect("simulates");
        sim.run_to(f64::INFINITY);
        assert!(!sim.warnings().0.iter().any(|w| w.kind == crate::sim::WarningKind::RapidIntoStock), "{:?}", sim.warnings().0);
        sim
    }

    /// How far the cut may be off: the height map's columns and the outline's places.
    const NEAR: f64 = 0.08;

    #[test]
    fn a_bar_is_a_v_groove_with_sharp_corners() {
        let t = v_bit(90.0);
        let bar = Carving { outer: rect(5.0, 10.0, 30.0, 4.0), islands: vec![], top: 10.0, floor: None };
        let sim = cut(bar, &settings(), &t);
        let at = |x: f64, y: f64| sim.height_at(x, y).expect("there");
        // 45 degrees down from each side, 2 mm deep in the middle.
        for (y, depth) in [(10.5, 0.5), (11.0, 1.0), (12.0, 2.0), (13.5, 0.5)] {
            assert!((at(20.0, y) - (10.0 - depth)).abs() < NEAR, "{} at y {y}", at(20.0, y));
        }
        // Into the corner: as deep as the nearer side is far.
        assert!((at(5.3, 10.3) - 9.7).abs() < NEAR, "{}", at(5.3, 10.3));
        assert!((at(5.6, 13.6) - 9.6).abs() < NEAR, "{}", at(5.6, 13.6));
        assert_eq!((at(4.9, 9.9), at(20.0, 9.9), at(35.1, 12.0)), (10.0, 10.0, 10.0), "nothing outside it");
    }

    #[test]
    fn a_wide_shape_has_sloping_sides_and_a_flat_floor() {
        let t = v_bit(60.0);
        // A square frame: 8 mm wide round a 6 mm island, 2 mm deep.
        let frame = Carving { outer: rect(5.0, 4.0, 22.0, 22.0), islands: vec![rect(13.0, 12.0, 6.0, 6.0)], top: 10.0, floor: Some(8.0) };
        let sim = cut(frame, &settings(), &t);
        let at = |x: f64, y: f64| sim.height_at(x, y).expect("there");
        assert_eq!(at(16.0, 15.0), 10.0, "the island stands");
        assert_eq!((at(12.95, 11.5) < 10.0, at(13.1, 12.1)), (true, 10.0));
        // 60 degrees: 1 mm in from the edge is 1.73 mm deep.
        assert!((at(5.5, 15.0) - (10.0 - 0.866)).abs() < 0.15, "{}", at(5.5, 15.0));
        for (x, y) in [(9.0, 15.0), (16.0, 8.0), (23.0, 20.0)] {
            // A pointed bit leaves ridges, half its step wide each side.
            assert!(at(x, y) < 9.0 && at(x, y) > 7.99, "{} at {x}, {y}", at(x, y));
        }
    }

    #[test]
    fn depth_passes_and_the_limit_are_kept() {
        let t = v_bit(90.0);
        let bar = Carving { outer: rect(5.0, 10.0, 30.0, 4.0), islands: vec![], top: 10.0, floor: Some(1.0) };
        let path = engrave(std::slice::from_ref(&bar), &settings(), &t, 10.0).expect("engraves");
        let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        assert!((low - 8.0).abs() < 0.02, "no deeper than the bar is wide: {low}");
        assert_eq!(path.passes, 4, "2 mm at half a millimetre a pass");
        let shallow = engrave(&[bar], &Engrave { max_depth: 0.4, ..settings() }, &t, 10.0).expect("engraves");
        let low = shallow.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
        assert!((low - 9.6).abs() < 1e-6, "{low}");
    }

    #[test]
    fn what_can_not_be_engraved_is_refused() {
        let bar = || Carving { outer: rect(5.0, 10.0, 30.0, 0.1), islands: vec![], top: 10.0, floor: None };
        assert!(engrave(&[bar()], &settings(), &Library::starter().tool(1).cloned().expect("a mill"), 10.0).is_err());
        let blunt = Tool { shape: End::VBit { tip_angle: 90.0, tip_diameter: 0.5 }, ..v_bit(90.0) };
        assert!(engrave(&[bar()], &settings(), &blunt, 10.0).is_err(), "the tip is wider than the shape");
        assert!(engrave(&[Carving { top: f64::NAN, ..bar() }], &settings(), &v_bit(90.0), 10.0).is_err());
        assert!(engrave(&[bar()], &settings(), &v_bit(90.0), 100.0).is_err(), "out of reach");
    }
}
