//! Following edges: traces, and chamfers cut with the side of a V-bit.

use cad_geom::det::{atan2, hypot, tan};
use cavalier_contours::polyline::{PlineSource, PlineVertex};

use super::{Builder, Heights, Seg, Toolpath, pass_depths};
use crate::operation::{Chamfer, Direction, Side, Trace};
use crate::profile::{Run, RunPoint};
use crate::tools::{Shape, Tool};
use crate::{MachiningError, Result};

/// Runs whose ends are this close (mm) are followed without lifting.
const JOINS: f64 = 1e-2;

/// How far below the surface a V-bit is per mm of radius: its cone's tangent, and its tip's radius.
pub(super) fn cone(tool: &Tool, what: &str) -> Result<(f64, f64)> {
    match tool.shape {
        Shape::VBit { tip_angle, tip_diameter } => Ok((tan((tip_angle / 2.0).to_radians()), tip_diameter / 2.0)),
        _ => Err(MachiningError::Invalid(format!("{what} needs a V-bit: {} isn't one", tool.name))),
    }
}

/// Refuses a cut from `top` down to `z` that is deeper than the flutes, or one so far below the
/// stock's top that the collet would meet the stock. What stands above `top` is for earlier
/// operations to clear; the simulation says when they haven't.
pub(super) fn reaches(tool: &Tool, stock_top: f64, top: f64, z: f64) -> Result<()> {
    if top - z > tool.flute_length + 1e-9 {
        return Err(MachiningError::Invalid(format!(
            "the cut is {:.2} mm deep but the tool's flutes are only {:.2} mm long: choose a longer tool, or cut less deep",
            top - z,
            tool.flute_length
        )));
    }
    if stock_top - z > tool.stickout + 1e-9 {
        return Err(MachiningError::Invalid(format!(
            "the cut is {:.2} mm below the stock's top but the tool sticks out only {:.2} mm: choose a longer tool, or cut less deep",
            stock_top - z,
            tool.stickout
        )));
    }
    Ok(())
}

/// `run` moved `by` mm to its right, away from the material.
fn beside(run: &Run, by: f64) -> Result<Vec<Run>> {
    if by == 0.0 {
        return Ok(vec![run.clone()]);
    }
    let Some(z) = run.level().filter(|_| run.sided) else {
        return Err(MachiningError::Invalid("an edge followed to one side must be the edge of a flat face square to Z".into()));
    };
    let moved: Vec<Run> = run
        .pline()
        .parallel_offset(-by)
        .into_iter()
        .filter(|pl| pl.is_closed() == run.closed && pl.vertex_count() >= 2)
        .map(|pl| Run { points: pl.iter_vertexes().map(|v| RunPoint { at: [v.x, v.y, z], bulge: v.bulge }).collect(), ..*run })
        .collect();
    if moved.is_empty() {
        return Err(MachiningError::Invalid("the tool doesn't fit beside one of these edges: choose a smaller one".into()));
    }
    Ok(moved)
}

/// Follows a run `down` mm below it.
fn follow(b: &mut Builder, run: &Run, down: f64, feed: f64) -> Result<()> {
    let last = if run.closed { run.points.first() } else { None };
    for (i, p) in run.points.iter().enumerate() {
        let Some(q) = run.points.get(i + 1).or(last) else { break };
        let seg = Seg::new(PlineVertex::new(p.at[0], p.at[1], p.bulge), PlineVertex::new(q.at[0], q.at[1], 0.0));
        let to = [q.at[0], q.at[1], q.at[2] - down];
        match seg.arc {
            Some((centre, sweep)) => b.arc(to, centre, sweep, feed)?,
            None => b.line(to, feed)?,
        }
    }
    Ok(())
}

/// The runs in the order they are cut, the nearest next; an open one that may be followed either way
/// starts from its nearer end.
fn ordered(runs: Vec<Run>, either_way: bool) -> Vec<Run> {
    let mut left = runs;
    let mut out: Vec<Run> = Vec::with_capacity(left.len());
    let ends = |r: &Run| Some((r.points.first()?.at, if r.closed { r.points.first()?.at } else { r.points.last()?.at }));
    let mut here = left.first().and_then(ends).map(|(a, _)| a);
    while !left.is_empty() {
        let away = |p: [f64; 3]| here.map_or(0.0, |h| hypot(hypot(p[0] - h[0], p[1] - h[1]), p[2] - h[2]));
        let (k, _, flip) = left.iter().enumerate().fold((0, f64::INFINITY, false), |best, (k, r)| {
            let Some((a, z)) = ends(r) else { return best };
            let (from, back) = (away(a), if either_way && !r.closed { away(z) } else { f64::INFINITY });
            let near = from.min(back);
            if near < best.1 { (k, near, back < from) } else { best }
        });
        let run = left.swap_remove(k);
        let run = if flip { run.reversed() } else { run };
        here = ends(&run).map(|(_, z)| z);
        out.push(run);
    }
    out
}

/// Cuts each run at each of `depths` below it, deepening one run before the next unless they join.
fn cut(runs: &[Run], depths: &[f64], tool: &Tool, heights: Heights) -> Result<Toolpath> {
    let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
    let mut b = Builder::new();
    let end = |r: &Run| if r.closed { r.points.first().map(|p| p.at) } else { r.points.last().map(|p| p.at) };
    // Runs that carry on from one another are cut together at each depth.
    let mut from = 0;
    while from < runs.len() {
        let mut to = from + 1;
        while let (Some(a), Some(b)) = (runs.get(to - 1).and_then(end), runs.get(to).and_then(|r| r.points.first()))
            && hypot(hypot(a[0] - b.at[0], a[1] - b.at[1]), a[2] - b.at[2]) <= JOINS
        {
            to += 1;
        }
        for &down in depths {
            for (i, run) in runs.get(from..to).unwrap_or_default().iter().enumerate() {
                let Some(first) = run.points.first().map(|p| [p.at[0], p.at[1], p.at[2] - down]) else { continue };
                let here = b.at.filter(|a| hypot(a[0] - first[0], a[1] - first[1]) <= JOINS);
                match here {
                    // On from the last run, or straight down for the next pass of a closed one.
                    Some(a) if i > 0 || a[2] >= first[2] => b.line(first, if i > 0 { feed } else { plunge })?,
                    _ => b.enter(first, heights, plunge)?,
                }
                follow(&mut b, run, down, feed)?;
            }
        }
        from = to;
    }
    b.finish(heights, depths.len())
}

/// The trace toolpath: the tip follows `runs` the operation's depth below them, on them or a
/// cutter's radius to one side.
pub fn trace(runs: &[Run], t: &Trace, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    t.validate()?;
    tool.validate()?;
    if runs.is_empty() {
        return Err(MachiningError::Invalid("there is no edge to follow".into()));
    }
    let r = tool.diameter / 2.0;
    let by = match t.side {
        Side::On => 0.0,
        Side::Outside => r,
        Side::Inside => -r,
    };
    // With the material on the left the cutter climbs when it goes back along it. Beside the edge
    // but over the material, the piece kept is the other side.
    let turn = (t.direction == Direction::Climb) != (t.side == Side::Inside);
    let mut all = Vec::new();
    for run in runs {
        run.validate()?;
        for p in &run.points {
            reaches(tool, stock_top, p.at[2], p.at[2] - t.depth)?;
        }
        all.extend(beside(run, by)?.iter().map(|m| if turn && run.sided { m.reversed() } else { m.clone() }));
    }
    let depths = if t.depth > 0.0 {
        pass_depths(0.0, -t.depth, t.stepdown.step(t.depth, tool.cutting.stepdown))?.into_iter().map(|z| -z).collect()
    } else {
        vec![0.0]
    };
    cut(&ordered(all, t.side == Side::On), &depths, tool, Heights::new(stock_top, t.clearance))
}

/// The chamfer toolpath along `runs` (top edges, the material on their left) with the side of a
/// V-bit.
///
/// A sharp edge gets a chamfer that starts `width` in from it, as steep as the V-bit. An edge that
/// is the top of a chamfer in the design is cut to that chamfer. The tip runs below the chamfer by
/// the tip offset, outside the wall.
pub fn chamfer(runs: &[Run], c: &Chamfer, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    c.validate()?;
    tool.validate()?;
    let (slope, tip) = cone(tool, "a chamfer")?;
    if runs.is_empty() {
        return Err(MachiningError::Invalid("there is no edge to chamfer".into()));
    }
    let mut passes = 0;
    let mut levels: Vec<Vec<Run>> = Vec::new();
    for run in runs {
        run.validate()?;
        let z = run
            .level()
            .filter(|_| run.sided)
            .ok_or_else(|| MachiningError::Invalid("pick edges round the top of a flat face, square to Z".into()))?;
        let sharp = !(run.chamfer > 0.0);
        let height = if sharp { c.width / slope } else { run.chamfer };
        if !sharp && (run.chamfer_slope - slope).abs() > 0.02 * slope.max(run.chamfer_slope) {
            let angle = 2.0 * atan2(run.chamfer_slope, 1.0).to_degrees();
            return Err(MachiningError::Invalid(format!("the design's chamfer needs a {angle:.0}° V-bit: {} has another angle", tool.name)));
        }
        let wide = tip + (height + c.tip_offset) * slope;
        if wide > tool.diameter / 2.0 + 1e-6 {
            return Err(MachiningError::Invalid(format!(
                "this chamfer needs a V-bit at least {:.2} mm across: use a larger one, a smaller chamfer or less tip offset",
                wide * 2.0
            )));
        }
        let low = z - height - c.tip_offset;
        reaches(tool, stock_top, z, low)?;
        // How far out the tip runs: the cone meets the wall at the chamfer's foot, or the design's
        // chamfer at its top edge.
        let out = if sharp { tip + c.tip_offset * slope } else { wide };
        let depths = pass_depths(0.0, -height, c.stepdown.step(height, height))?;
        passes = passes.max(depths.len());
        for (i, d) in depths.iter().enumerate() {
            // An earlier pass stands further off, so it cuts a smaller chamfer.
            let level = beside(run, out + (height + d) * slope)?;
            let lowered = level.into_iter().map(|mut m| {
                for p in &mut m.points {
                    p.at[2] = low;
                }
                if c.direction == Direction::Climb { m.reversed() } else { m }
            });
            if levels.len() <= i {
                levels.push(Vec::new());
            }
            if let Some(level) = levels.get_mut(i) {
                level.extend(lowered);
            }
        }
    }
    let mut runs = Vec::new();
    for level in levels {
        runs.extend(ordered(level, false));
    }
    let mut path = cut(&runs, &[0.0], tool, Heights::new(stock_top, c.clearance))?;
    path.passes = passes;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::FaceRef;
    use crate::setup::Bounds;
    use crate::sim::Simulation;
    use crate::tools::Library;

    fn tool(id: u32) -> Tool {
        Library::starter().tool(id).cloned().expect("starter tool")
    }

    fn sharp_v() -> Tool {
        Tool { shape: Shape::VBit { tip_angle: 90.0, tip_diameter: 0.0 }, ..tool(5) }
    }

    fn picked() -> Vec<FaceRef> {
        vec![FaceRef { body: "B".into(), ..FaceRef::default() }]
    }

    fn p(x: f64, y: f64) -> RunPoint {
        RunPoint { at: [x, y, 10.0], bulge: 0.0 }
    }

    /// The top of a 40 x 30 block whose corner is at (10, 10), the material on the left.
    fn block() -> Run {
        Run { points: vec![p(10.0, 10.0), p(50.0, 10.0), p(50.0, 40.0), p(10.0, 40.0)], closed: true, chamfer: 0.0, chamfer_slope: 0.0, sided: true }
    }

    fn cut_stock(path: &Toolpath, t: &Tool) -> Simulation {
        let stock = Bounds { min: [0.0, 0.0, 0.0], max: [60.0, 50.0, 10.0] };
        let moves: Vec<_> = path.moves.iter().map(|m| (0, *m)).collect();
        let mut sim = Simulation::new(&stock, &[t], &moves, 1_000_000).expect("simulates");
        sim.run_to(f64::INFINITY);
        assert_eq!(sim.warnings().1, 0, "{:?}", sim.warnings().0);
        sim
    }

    #[test]
    fn a_cut_on_a_cleared_level_is_held_to_its_own_depth_and_the_stickout() {
        let bit = Tool { flute_length: 6.0, stickout: 25.0, ..Tool::template(Shape::VBit { tip_angle: 90.0, tip_diameter: 0.0 }) };
        // 17 mm below the raw stock's top, but only 1.2 mm deep itself.
        assert!(reaches(&bit, 24.0, 8.0, 6.8).is_ok());
        assert!(reaches(&bit, 24.0, 8.0, 1.5).unwrap_err().to_string().contains("flutes"));
        assert!(reaches(&bit, 40.0, 8.0, 6.8).unwrap_err().to_string().contains("sticks out"));
    }

    #[test]
    fn a_sharp_edge_gets_a_chamfer_of_its_width() {
        let t = sharp_v();
        for stepdown in [crate::Stepdown::default(), crate::Stepdown { mode: crate::StepMode::Passes, passes: 3, depth: 0.0 }] {
            for direction in [Direction::Climb, Direction::Conventional] {
                let c = Chamfer { faces: picked(), width: 1.0, direction, stepdown, ..Chamfer::default() };
                let path = chamfer(&[block()], &c, &t, 10.0).expect("cuts");
                let sim = cut_stock(&path, &t);
                let at = |x: f64| sim.height_at(x, 25.0).expect("there");
                // 45 degrees, from 1 mm in to 1 mm down at the wall.
                assert_eq!(at(11.2), 10.0);
                assert!((at(10.5) - 9.5).abs() < 0.06, "{}", at(10.5));
                assert!((at(10.05) - 9.05).abs() < 0.06, "{}", at(10.05));
                assert_eq!(path.passes, if stepdown.passes == 3 { 3 } else { 1 });
            }
        }
    }

    #[test]
    fn a_modelled_chamfer_is_cut_from_its_top_edge() {
        let t = sharp_v();
        let run = Run { chamfer: 1.5, chamfer_slope: 1.0, ..block() };
        let sim = cut_stock(&chamfer(&[run], &Chamfer { faces: picked(), ..Chamfer::default() }, &t, 10.0).expect("cuts"), &t);
        let at = |x: f64| sim.height_at(x, 25.0).expect("there");
        assert_eq!(at(10.1), 10.0, "inside its top edge");
        assert!((at(9.0) - 9.0).abs() < 0.06 && (at(8.6) - 8.6).abs() < 0.06);
    }

    #[test]
    fn chamfers_that_do_not_fit_are_refused() {
        let c = Chamfer { faces: picked(), ..Chamfer::default() };
        assert!(chamfer(&[block()], &c, &tool(1), 10.0).is_err(), "an end mill");
        assert!(chamfer(&[block()], &Chamfer { width: 4.0, ..c.clone() }, &sharp_v(), 10.0).is_err(), "wider than the bit");
        assert!(chamfer(&[Run { sided: false, ..block() }], &c, &sharp_v(), 10.0).is_err());
        let steep = Run { chamfer: 1.0, chamfer_slope: 0.5, ..block() };
        assert!(chamfer(&[steep], &c, &sharp_v(), 10.0).is_err(), "another angle than the bit's");
        assert!(chamfer(&[], &c, &sharp_v(), 10.0).is_err());
    }

    #[test]
    fn a_trace_follows_the_edge_at_its_depth() {
        let t = tool(1);
        let o = Trace { faces: picked(), depth: 2.0, ..Trace::default() };
        let path = trace(&[block()], &o, &t, 10.0).expect("traces");
        assert_eq!(path.passes, 2);
        let sim = cut_stock(&path, &t);
        for (x, y) in [(10.0, 25.0), (30.0, 10.0), (50.0, 40.0)] {
            assert!((sim.height_at(x, y).expect("there") - 8.0).abs() < 1e-3);
        }
        assert_eq!(sim.height_at(30.0, 25.0), Some(10.0));
        // To one side: the edge itself is just reached.
        for (side, cut, kept) in [(Side::Outside, 9.0, 11.0), (Side::Inside, 11.0, 9.0)] {
            let sim = cut_stock(&trace(&[block()], &Trace { side, ..o.clone() }, &t, 10.0).expect("traces"), &t);
            assert!((sim.height_at(cut, 25.0).expect("there") - 8.0).abs() < 1e-3, "{side:?}");
            assert_eq!(sim.height_at(kept, 25.0), Some(10.0), "{side:?}");
        }
    }

    #[test]
    fn separate_edges_that_meet_are_followed_without_lifting() {
        let edge = |a, b| Run { points: vec![a, b], closed: false, chamfer: 0.0, chamfer_slope: 0.0, sided: false };
        let up = RunPoint { at: [50.0, 40.0, 8.0], bulge: 0.0 };
        // Out of order, one the wrong way round, the last sloping down.
        let runs = [edge(p(10.0, 10.0), p(50.0, 10.0)), edge(up, p(50.0, 25.0)), edge(p(50.0, 10.0), p(50.0, 25.0))];
        let path = trace(&runs, &Trace { edges: picked(), depth: 0.0, ..Trace::default() }, &tool(1), 10.0).expect("traces");
        let ends: Vec<_> = path.moves.iter().map(|m| m.to()).collect();
        let cuts: Vec<_> = path.moves.iter().filter(|m| !matches!(m, crate::Move::Rapid { .. })).map(|m| m.to()).collect();
        assert_eq!(ends.len() - cuts.len(), 3, "down at the start and up at the end only: {ends:?}");
        assert_eq!(cuts.last(), Some(&[50.0, 40.0, 8.0]));
    }

    #[test]
    fn reversing_a_run_keeps_its_arcs() {
        let open = Run {
            points: vec![p(0.0, 0.0), RunPoint { bulge: 0.5, ..p(10.0, 0.0) }, p(10.0, 10.0)],
            closed: false,
            chamfer: 0.0,
            chamfer_slope: 0.0,
            sided: true,
        };
        let back = open.reversed();
        assert_eq!(
            back.points.iter().map(|p| (p.at[0], p.at[1], p.bulge)).collect::<Vec<_>>(),
            [(10.0, 10.0, -0.5), (10.0, 0.0, 0.0), (0.0, 0.0, 0.0)]
        );
        assert_eq!(back.reversed().points, open.points);
    }
}
