//! Round walls: boring holes in a helix, circular milling of round pockets and bosses, and
//! threads.

use super::finish::rough_depths;
use super::{Builder, Heights, MAX_PASSES, MAX_RINGS, PLUNGE_FIT, Toolpath, cut_depths, helix_down, nearest_order};
use crate::operation::{Bore, Circular, Direction, Stepdown, Thread};
use crate::profile::Hole;
use crate::tools::{Shape, Tool};
use crate::{MachiningError, Result};

const PI: f64 = std::f64::consts::PI;

/// How far outside a boss the cutter goes down (mm).
const STAND_OFF: f64 = 1.0;

/// How far a bored wall is left before lifting (mm).
const CLEAR_OFF: f64 = 0.25;

fn end_mill(tool: &Tool, what: &str) -> Result<()> {
    match tool.shape {
        Shape::FlatEndMill | Shape::BallEndMill => Ok(()),
        _ => Err(MachiningError::Invalid(format!("{what} needs an end mill: {} isn't one", tool.name))),
    }
}

/// The bore toolpath: each hole cut to size in a helix down from the stock top at `stock_top` to its
/// bottom plus the bottom offset, a hole wider than about twice the cutter from the middle out.
pub fn bore(holes: &[Hole], o: &Bore, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    o.validate()?;
    tool.validate()?;
    end_mill(tool, "boring")?;
    let tr = tool.diameter / 2.0;
    let left = o.finishing.left();
    for h in holes {
        h.validate()?;
        if h.radius - o.stock_to_leave - left - tr <= PLUNGE_FIT {
            return Err(MachiningError::Invalid(format!(
                "a {:.3} mm tool can't bore a {:.3} mm hole: it needs room to go round. Choose a smaller tool, or use Drill",
                tool.diameter,
                h.radius * 2.0
            )));
        }
        cut_depths(h.bottom + o.bottom_offset, tool, stock_top, &Stepdown::default())?;
    }
    let heights = Heights::new(stock_top, o.clearance);
    let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
    let step = tool.stepover_mm().max(0.01);
    let mut b = Builder::new();
    let mut turns = 0;
    for h in &nearest_order(holes) {
        let bottom = h.bottom + o.bottom_offset;
        let wall = h.radius - o.stock_to_leave - tr;
        // From the wall in, until what is left in the middle is within the cutter's reach.
        let mut radii = vec![wall - left];
        while let Some(&last) = radii.last()
            && o.clear_middle
            && last > 0.9 * tr
        {
            if radii.len() >= MAX_RINGS {
                return Err(MachiningError::Invalid(format!("the hole needs more than {MAX_RINGS} rings: use a larger tool or stepover")));
            }
            radii.push((last - step).max(0.5 * tr));
        }
        // Down the wall once more at the finished size.
        if left > 0.0 {
            radii.insert(0, wall);
        }
        if o.repeat {
            radii.insert(0, wall);
        }
        for &r in radii.iter().rev() {
            b.enter([h.x + r, h.y, stock_top], heights, plunge)?;
            let pitch = o.stepdown.step(stock_top - bottom, tool.cutting.stepdown);
            turns = turns.max(helix_down(&mut b, [h.x, h.y], r, bottom, pitch, o.direction == Direction::Climb, feed)?);
            // Just off the wall before lifting: the middle may still be solid.
            // The helix ends on this side or the far one.
            let side = if b.at.is_some_and(|a| a[0] < h.x) { -1.0 } else { 1.0 };
            b.line([h.x + side * (r - CLEAR_OFF.min(r)), h.y, bottom], feed)?;
        }
    }
    b.finish(heights, turns)
}

/// The circular toolpath: full circles at each depth, a stepover apart. Inside a hole they grow
/// from the middle to the wall, entered in a helix; round a boss (`walls` with `false`) they close
/// in on it from outside the material round it.
pub fn circular(walls: &[(Hole, bool)], o: &Circular, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    o.validate()?;
    tool.validate()?;
    end_mill(tool, "circular milling")?;
    let tr = tool.diameter / 2.0;
    let step = if o.stepover > 0.0 { o.stepover } else { tool.stepover_mm() }.clamp(0.01, tool.diameter);
    let heights = Heights::new(stock_top, o.clearance);
    let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
    let left = o.finishing.left();
    let mut b = Builder::new();
    let mut most = 0;
    for (h, hole) in walls {
        h.validate()?;
        let (bottom, mut depths) = rough_depths(h.bottom + o.bottom_offset, left, tool, stock_top, &o.stepdown)?;
        let roughed = depths.len();
        if left > 0.0 {
            depths.push(bottom);
        }
        most = most.max(depths.len());
        let centre = [h.x, h.y];
        // Climb milling keeps the wall on the right: anticlockwise in a hole, clockwise round a boss.
        let anticlockwise = *hole == (o.direction == Direction::Climb);
        let sweep = if anticlockwise { PI } else { -PI };
        // The circles' radii, the wall's last.
        let mut radii: Vec<f64> = Vec::new();
        let finished = if *hole { h.radius - o.stock_to_leave - tr } else { h.radius + o.stock_to_leave + tr };
        let wall = if *hole { finished - left } else { finished + left };
        if *hole && wall <= PLUNGE_FIT {
            return Err(MachiningError::Invalid(format!(
                "a {:.3} mm tool can't go round inside a {:.3} mm hole: choose a smaller tool",
                tool.diameter,
                h.radius * 2.0
            )));
        }
        radii.push(wall);
        let edge = h.radius + o.around;
        while let Some(&last) = radii.last() {
            let more = if *hole { last > 0.9 * tr } else { last + tr < edge - 1e-9 };
            if !more {
                break;
            }
            if radii.len() >= MAX_RINGS {
                return Err(MachiningError::Invalid(format!("this needs more than {MAX_RINGS} circles: use a larger tool or stepover")));
            }
            radii.push(if *hole { (last - step).max(0.5 * tr) } else { (last + step).min(edge - tr).max(last + 0.01) });
        }
        radii.reverse();
        let first = radii.first().copied().unwrap_or(wall);
        let mut above = stock_top;
        for (level, &z) in depths.iter().enumerate() {
            if *hole {
                if level == 0 {
                    b.enter([h.x + first, h.y, stock_top], heights, plunge)?;
                } else {
                    b.line([h.x + first, h.y, above], feed)?;
                }
                helix_down(&mut b, centre, first, z, (above - z) * 2.0, anticlockwise, feed)?;
                // A helix can end on the far side; the next circle starts on this one.
                if let Some(a) = b.at
                    && a[0] < h.x
                {
                    b.arc([h.x + first, h.y, z], centre, sweep, feed)?;
                }
            } else {
                // Down in the open, then in to the first circle.
                b.enter([h.x + edge.max(first) + tr + STAND_OFF, h.y, z], heights, plunge)?;
            }
            // The last pass goes over the floor, then round the wall at the finished size.
            let end = (level >= roughed).then_some(&finished);
            for &r in radii.iter().skip(usize::from(*hole)).chain(end) {
                b.line([h.x + r, h.y, z], feed)?;
                b.arc([h.x - r, h.y, z], centre, sweep, feed)?;
                b.arc([h.x + r, h.y, z], centre, sweep, feed)?;
            }
            above = z;
        }
        let out = if *hole { h.x } else { h.x + finished + STAND_OFF };
        b.line([out, h.y, above], feed)?;
        if let Some(a) = b.at {
            b.rapid([a[0], a[1], heights.lift])?;
        }
    }
    b.finish(heights, most)
}

/// The thread toolpath: a helix of one pitch a turn round each wall, going round `passes` times,
/// each deeper, the last at full depth. Inside a hole (`walls` with `true`) it runs a thread mill
/// round the wall from the middle; round a boss, from outside.
pub fn thread(walls: &[(Hole, bool)], o: &Thread, tool: &Tool, stock_top: f64) -> Result<Toolpath> {
    o.validate()?;
    tool.validate()?;
    let Shape::ThreadMill { neck_diameter, .. } = tool.shape else {
        return Err(MachiningError::Invalid(format!("a thread needs a thread mill: {} isn't one. Add one in the Tool Library", tool.name)));
    };
    let (tr, neck) = (tool.diameter / 2.0, neck_diameter / 2.0);
    let heights = Heights::new(stock_top, o.clearance);
    let (feed, plunge) = (tool.cutting.feed, tool.cutting.plunge_feed);
    let mut b = Builder::new();
    for (h, hole) in walls {
        h.validate()?;
        let deep = o.cut_depth(*hole);
        if tr - neck < deep - 1e-6 {
            return Err(MachiningError::Invalid(format!(
                "the thread is {deep:.3} mm deep but this thread mill's teeth stand out only {:.3} mm: its neck would rub",
                tr - neck
            )));
        }
        if *hole && tr > h.radius - PLUNGE_FIT {
            return Err(MachiningError::Invalid(format!(
                "the {:.3} mm thread mill doesn't go into a {:.3} mm hole: choose a smaller one",
                tool.diameter,
                h.radius * 2.0
            )));
        }
        if !*hole && deep >= h.radius {
            return Err(MachiningError::Invalid("the thread is deeper than the boss is thick".into()));
        }
        let bottom = h.bottom + o.bottom_offset;
        if h.top - bottom < 1e-3 {
            return Err(MachiningError::Invalid("there is no length to thread: check the bottom offset".into()));
        }
        cut_depths(bottom, tool, stock_top.max(h.top), &Stepdown::default())?;
        let half_pitch = o.pitch / 2.0;
        let halves = ((h.top - bottom) / half_pitch - 1e-9).ceil().max(1.0);
        if !(halves <= (2 * MAX_PASSES) as f64) {
            return Err(MachiningError::Invalid(format!("the thread needs more than {MAX_PASSES} turns")));
        }
        // Whole turns, so it ends where it began.
        let n = (halves as usize).next_multiple_of(2);
        let high = bottom + half_pitch * n as f64;
        // Climb milling keeps the wall on the right. A right-hand thread rises turning
        // anticlockwise and falls turning clockwise.
        let anticlockwise = *hole == (o.direction == Direction::Climb);
        let up = anticlockwise != o.left_hand;
        let (start, end) = if up { (bottom, high) } else { (high, bottom) };
        let rise = if up { half_pitch } else { -half_pitch };
        let sweep = if anticlockwise { PI } else { -PI };
        let centre = [h.x, h.y];
        // Where the cutter waits, clear of the wall.
        let away = if *hole { h.x } else { h.x + h.radius + tr + STAND_OFF };
        b.enter([away, h.y, start], heights, plunge)?;
        for pass in 1..=o.passes {
            // Each pass takes about the same area: the thread widens as it deepens.
            let into = deep * cad_geom::det::sqrt(f64::from(pass) / f64::from(o.passes));
            let r = if *hole { h.radius + into - tr } else { h.radius - into + tr };
            b.rapid([away, h.y, start])?;
            if *hole {
                // Onto the wall round a half circle, so no mark is left where the thread starts.
                b.arc([h.x + r, h.y, start], [h.x + r / 2.0, h.y], sweep, feed)?;
            } else {
                b.line([h.x + r, h.y, start], feed)?;
            }
            for i in 1..=n {
                let side = if i % 2 == 1 { -1.0 } else { 1.0 };
                b.arc([h.x + side * r, h.y, start + rise * i as f64], centre, sweep, feed)?;
            }
            b.line([away, h.y, end], feed)?;
        }
        b.rapid([away, h.y, heights.lift.max(end)])?;
    }
    b.finish(heights, usize::try_from(o.passes).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::FaceRef;
    use crate::setup::Bounds;
    use crate::sim::Simulation;
    use crate::toolpath::Move;
    use crate::tools::Library;

    fn tool(id: u32) -> Tool {
        Library::starter().tool(id).cloned().expect("starter tool")
    }

    fn hole(radius: f64) -> Hole {
        Hole { x: 30.0, y: 30.0, radius, top: 10.0, bottom: 2.0 }
    }

    fn cut(path: &Toolpath, t: &Tool) -> Simulation {
        let stock = Bounds { min: [0.0, 0.0, 0.0], max: [60.0, 60.0, 10.0] };
        let moves: Vec<_> = path.moves.iter().map(|m| (0, *m)).collect();
        let mut sim = Simulation::new(&stock, &[t], &moves, 400_000).expect("simulates");
        sim.run_to(f64::INFINITY);
        assert_eq!(sim.warnings().1, 0, "{:?}", sim.warnings().0);
        sim
    }

    /// The heights at distance `d` from the middle.
    fn ring(sim: &Simulation, d: f64) -> Vec<f64> {
        (0..24)
            .filter_map(|k| {
                let a = PI * f64::from(k) / 12.0;
                sim.height_at(30.0 + d * cad_geom::det::cos(a), 30.0 + d * cad_geom::det::sin(a))
            })
            .collect()
    }

    fn all(heights: &[f64], z: f64) -> bool {
        heights.iter().all(|h| (h - z).abs() < 1e-3)
    }

    fn picked() -> Vec<FaceRef> {
        vec![FaceRef { body: "B".into(), ..FaceRef::default() }]
    }

    #[test]
    fn bores_and_circles_clear_the_whole_hole_to_size() {
        let t = tool(2);
        for radius in [4.0, 6.5, 14.0] {
            for direction in [Direction::Climb, Direction::Conventional] {
                let b = Bore { faces: picked(), direction, repeat: true, ..Bore::default() };
                let c = Circular { faces: picked(), direction, ..Circular::default() };
                for path in [bore(&[hole(radius)], &b, &t, 10.0).expect("bores"), circular(&[(hole(radius), true)], &c, &t, 10.0).expect("mills")] {
                    let sim = cut(&path, &t);
                    for i in 0..=10 {
                        let d = (radius - 0.3) * f64::from(i) / 10.0;
                        assert!(all(&ring(&sim, d), 2.0), "radius {radius}, at {d}: {:?}", ring(&sim, d));
                    }
                    assert!(all(&ring(&sim, radius + 0.3), 10.0), "radius {radius}: wider than the hole");
                }
            }
        }
        // Only the wall, in a hole already drilled.
        let wall = Bore { faces: picked(), clear_middle: false, ..Bore::default() };
        let sim = cut(&bore(&[hole(14.0)], &wall, &t, 10.0).expect("bores"), &t);
        assert!(all(&ring(&sim, 13.0), 2.0), "{:?}", ring(&sim, 13.0));
        assert!(all(&ring(&sim, 7.0), 10.0), "{:?}", ring(&sim, 7.0));
        assert!(bore(&[hole(3.0)], &wall, &t, 10.0).is_err(), "a hole the tool's size has no room");
        assert!(bore(&[hole(6.0)], &wall, &tool(6), 10.0).is_err(), "a drill can't go round");
    }

    #[test]
    fn a_boss_is_left_standing_with_the_material_round_it_gone() {
        let t = tool(2);
        for stepover in [0.0, 1.0, 6.0] {
            let c = Circular { faces: picked(), around: 9.0, stepover, ..Circular::default() };
            let sim = cut(&circular(&[(hole(8.0), false)], &c, &t, 10.0).expect("mills"), &t);
            assert!(all(&ring(&sim, 7.7), 10.0), "the boss");
            for d in [8.3, 10.0, 13.0, 16.7] {
                assert!(all(&ring(&sim, d), 2.0), "stepover {stepover}, at {d}");
            }
            assert!(ring(&sim, 17.3).contains(&10.0), "no more than asked");
        }
    }

    /// The thread's turns: how far it turns (radians, anticlockwise positive) and rises on the wall.
    fn helix(path: &Toolpath, r: f64) -> (f64, f64) {
        let mut at = [0.0; 3];
        let (mut turned, mut rose) = (0.0, 0.0);
        for m in &path.moves {
            if let Move::Arc { to, centre, anticlockwise, .. } = *m
                && centre == [30.0, 30.0]
                && ((to[0] - 30.0).abs() - r).abs() < 1e-9
            {
                turned += if anticlockwise { PI } else { -PI };
                rose += to[2] - at[2];
            }
            at = m.to();
        }
        (turned, rose)
    }

    #[test]
    fn threads_turn_the_right_way_at_their_pitch() {
        let t = tool(7);
        for inside in [true, false] {
            for left_hand in [true, false] {
                for direction in [Direction::Climb, Direction::Conventional] {
                    let o = Thread { faces: picked(), pitch: 1.25, left_hand, direction, passes: 3, ..Thread::default() };
                    let path = thread(&[(hole(5.0), inside)], &o, &t, 10.0).expect("threads");
                    let deep = o.cut_depth(inside);
                    let r = if inside { 5.0 + deep - 3.0 } else { 5.0 - deep + 3.0 };
                    let (turned, rose) = helix(&path, r);
                    // A right-hand thread goes up turning anticlockwise.
                    let per_turn = rose / (turned / (2.0 * PI));
                    assert!((per_turn - if left_hand { -1.25 } else { 1.25 }).abs() < 1e-9, "{per_turn}");
                    assert!(rose.abs() >= 8.0 - 1e-9, "the whole length");
                    assert_eq!(turned > 0.0, inside == (direction == Direction::Climb));
                }
            }
        }
    }

    #[test]
    fn threads_that_could_not_be_cut_are_refused() {
        let o = Thread { faces: picked(), ..Thread::default() };
        let t = tool(7);
        assert!(thread(&[(hole(5.0), true)], &o, &tool(2), 10.0).is_err(), "an end mill");
        assert!(thread(&[(hole(2.9), true)], &o, &t, 10.0).is_err(), "a hole too small");
        assert!(thread(&[(hole(5.0), true)], &Thread { depth: 1.0, ..o.clone() }, &t, 10.0).is_err(), "the neck rubs");
        for bad in [Thread { pitch: 0.0, ..o.clone() }, Thread { pitch: f64::NAN, ..o.clone() }, Thread { passes: 0, ..o.clone() }] {
            assert!(bad.validate().is_err());
        }
    }
}
