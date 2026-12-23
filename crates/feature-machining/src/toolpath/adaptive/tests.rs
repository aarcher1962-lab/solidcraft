use super::*;
use crate::profile::Vertex;
use crate::toolpath::preview;
use crate::tools::Library;

fn tool() -> Tool {
    // The starter kit's 3.175 mm flat end mill: 12 mm flutes, 1 mm stepdown.
    Library::starter().tools.first().cloned().expect("starter tool")
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Profile {
    let v = |x, y| Vertex { x, y, bulge: 0.0 };
    Profile { z: 0.0, vertices: vec![v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1)] }
}

/// Distance from `p` to the box [x0, y0, x1, y1] (0 inside).
fn to_box(p: [f64; 2], b: [f64; 4]) -> f64 {
    hypot((b[0] - p[0]).max(p[0] - b[2]).max(0.0), (b[1] - p[1]).max(p[1] - b[3]).max(0.0))
}

/// What cutting `path` does to a fine height map of the floor `outer` less the `islands`
/// (boxes), starting at `top`.
struct Sim {
    /// The widest bite (area cut per mm, over pieces of at most 0.5 mm) of a straight cut
    /// taking more than `shallow` mm of depth.
    widest: f64,
    /// The widest bite of a cut no deeper than `shallow`.
    widest_shallow: f64,
    /// Floor points the cutter could reach but left material on.
    missed: Vec<[f64; 2]>,
    /// The closest the cutter's centre came to a wall or island.
    closest_wall: f64,
    /// Rapid moves that ran the cutter into material.
    crashes: usize,
}

fn simulate(path: &Toolpath, r: f64, leave: f64, outer: [f64; 4], islands: &[[f64; 4]], top: f64, shallow: f64) -> Sim {
    let h = 0.05;
    let nx = ((outer[2] - outer[0]) / h).ceil() as usize;
    let ny = ((outer[3] - outer[1]) / h).ceil() as usize;
    let centre = |i: usize, j: usize| [outer[0] + (i as f64 + 0.5) * h, outer[1] + (j as f64 + 0.5) * h];
    let mut height = vec![top; nx * ny];
    let floor = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    // The cutter at height `z` moving from `a` to `b`: the area cut and its deepest bite.
    let cut = |height: &mut [f64], a: [f64; 2], b: [f64; 2], z: f64| -> (f64, f64) {
        let (lx, ly) = ((a[0].min(b[0]) - r - outer[0]) / h, (a[1].min(b[1]) - r - outer[1]) / h);
        let (hx, hy) = ((a[0].max(b[0]) + r - outer[0]) / h, (a[1].max(b[1]) + r - outer[1]) / h);
        let len2 = (b[0] - a[0]) * (b[0] - a[0]) + (b[1] - a[1]) * (b[1] - a[1]);
        let (mut area, mut deepest) = (0.0, 0.0f64);
        for j in (ly.floor().max(0.0) as usize)..(hy.ceil().max(0.0) as usize).min(ny) {
            for i in (lx.floor().max(0.0) as usize)..(hx.ceil().max(0.0) as usize).min(nx) {
                let q = centre(i, j);
                let t = if len2 > 0.0 { (((q[0] - a[0]) * (b[0] - a[0]) + (q[1] - a[1]) * (b[1] - a[1])) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let cell = &mut height[j * nx + i];
                if hypot(q[0] - p[0], q[1] - p[1]) <= r && *cell > z + 1e-9 {
                    deepest = deepest.max(*cell - z);
                    area += h * h;
                    *cell = z;
                }
            }
        }
        (area, deepest)
    };
    let (mut widest, mut widest_shallow) = (0.0f64, 0.0f64);
    let mut closest_wall = f64::INFINITY;
    let mut at: Option<[f64; 3]> = None;
    let mut crashes = 0;
    for m in &path.moves {
        let to = m.to();
        if let (Some(from), Move::Rapid { .. }) = (at, m) {
            let n = (hypot(to[0] - from[0], to[1] - from[1]) / 0.2).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let p = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
                let z = from[2] + (to[2] - from[2]) * t;
                if z >= top - 1e-9 {
                    continue;
                }
                let walls = to_box(p, [outer[0] + r, outer[1] + r, outer[2] - r, outer[3] - r]) > 1e-6;
                let island = islands.iter().any(|b| to_box(p, *b) < r - 1e-6);
                let (i0, j0) = (((p[0] - r - outer[0]) / h).floor().max(0.0) as usize, ((p[1] - r - outer[1]) / h).floor().max(0.0) as usize);
                let (i1, j1) = ((((p[0] + r - outer[0]) / h).ceil().max(0.0)) as usize, (((p[1] + r - outer[1]) / h).ceil().max(0.0)) as usize);
                let mut hit = walls || island;
                for j in j0..j1.min(ny) {
                    for i in i0..i1.min(nx) {
                        let q = centre(i, j);
                        if hypot(q[0] - p[0], q[1] - p[1]) <= r - 0.06 && height[j * nx + i] > z + 1e-6 {
                            hit = true;
                        }
                    }
                }
                if hit {
                    crashes += 1;
                    break;
                }
            }
        }
        if let (Some(from), false) = (at, matches!(m, Move::Rapid { .. })) {
            // The way it goes, arcs as fine chords; descending moves cut at their lower end.
            let mut pts = vec![[from[0], from[1]]];
            if let Move::Arc { .. } = m {
                let one = Toolpath { moves: vec![Move::Rapid { to: from }, *m], ..Toolpath::default() };
                pts.extend(preview(&one, 0.002).into_iter().filter(|(rapid, _)| !rapid).flat_map(|(_, run)| run.into_iter().map(|p| [p[0], p[1]])));
            } else {
                pts.push([to[0], to[1]]);
            }
            let flat = (from[2] - to[2]).abs() < 1e-9;
            for w in pts.windows(2) {
                let len = hypot(w[1][0] - w[0][0], w[1][1] - w[0][1]);
                let n = (len / 0.5).ceil().max(1.0) as usize;
                for k in 0..n {
                    let a = [w[0][0] + (w[1][0] - w[0][0]) * k as f64 / n as f64, w[0][1] + (w[1][1] - w[0][1]) * k as f64 / n as f64];
                    let b = [w[0][0] + (w[1][0] - w[0][0]) * (k + 1) as f64 / n as f64, w[0][1] + (w[1][1] - w[0][1]) * (k + 1) as f64 / n as f64];
                    let (area, deepest) = cut(&mut height, a, b, to[2].max(floor));
                    let piece = len / n as f64;
                    if flat && matches!(m, Move::Line { .. }) && piece > 0.05 {
                        if deepest > shallow + 1e-6 {
                            widest = widest.max(area / piece);
                        } else {
                            widest_shallow = widest_shallow.max(area / piece);
                        }
                    }
                    let wall = (b[0] - outer[0]).min(outer[2] - b[0]).min(b[1] - outer[1]).min(outer[3] - b[1]);
                    let island = islands.iter().map(|i| to_box(b, *i)).fold(f64::INFINITY, f64::min);
                    closest_wall = closest_wall.min(wall.min(island));
                }
            }
        }
        at = Some(to);
    }
    // Reachable: within r of where the centre may go (r + leave in from the walls and off the
    // islands).
    let d = r + leave;
    let reach = [outer[0] + d, outer[1] + d, outer[2] - d, outer[3] - d];
    let mut missed = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let q = centre(i, j);
            let in_island = islands.iter().any(|b| to_box(q, *b) < leave + 0.06);
            if height[j * nx + i] > floor + 1e-6 && !in_island && to_box(q, reach) < r - 0.06 {
                missed.push(q);
            }
        }
    }
    Sim { widest, widest_shallow, missed, closest_wall, crashes }
}

#[test]
fn adaptive_clears_a_box_without_wide_bites() {
    let t = tool();
    let r = t.diameter / 2.0;
    let path = adaptive(&rect(0.0, 0.0, 30.0, 20.0), &[], &Adaptive::default(), &t, 3.0).expect("adaptive");
    assert_eq!(path.passes, 1, "3 mm deep in one level of up to 6.35 mm");
    let load = DEFAULT_LOAD * t.diameter;
    let sim = simulate(&path, r, 0.0, [0.0, 0.0, 30.0, 20.0], &[], 3.0, t.cutting.stepdown);
    assert_eq!(sim.crashes, 0, "rapids into material");
    assert!(sim.missed.len() < 5, "{} floor points never cut: {:?}", sim.missed.len(), &sim.missed[..sim.missed.len().min(10)]);
    assert!(sim.widest <= 1.25 * load, "widest full-depth bite {:.3} mm for a {load:.3} mm load", sim.widest);
    assert!(sim.widest_shallow <= t.stepover_mm(), "stepdown passes bite {:.3} mm, over the tool's stepover", sim.widest_shallow);
    assert!(sim.closest_wall >= r - 1e-6, "the cutter's centre came within {} of a wall", sim.closest_wall);
    let lowest = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    assert!(lowest.abs() < 1e-9);
    assert_eq!(path.moves.last().map(|m| m.to()[2]), Some(8.0), "ends clear");
}

#[test]
fn adaptive_leaves_islands_and_stock_and_cuts_in_levels() {
    let t = tool();
    let r = t.diameter / 2.0;
    let island = rect(12.0, 8.0, 20.0, 13.0);
    let a = Adaptive { stock_to_leave: 0.3, level_depth: 4.0, direction: Direction::Conventional, ..Adaptive::default() };
    let path = adaptive(&rect(0.0, 0.0, 32.0, 21.0), std::slice::from_ref(&island), &a, &t, 7.0).expect("adaptive");
    assert_eq!(path.passes, 2, "7 mm in levels of at most 4");
    // The same as a chosen pass depth, and three levels when asked for three.
    let chosen = Adaptive { level_depth: 0.0, stepdown: Stepdown { mode: crate::StepMode::Depth, passes: 0, depth: 4.0 }, ..a.clone() };
    assert_eq!(adaptive(&rect(0.0, 0.0, 32.0, 21.0), std::slice::from_ref(&island), &chosen, &t, 7.0).expect("4 mm").passes, 2);
    let three = Adaptive { level_depth: 0.0, stepdown: Stepdown { mode: crate::StepMode::Passes, passes: 3, depth: 0.0 }, ..a.clone() };
    assert_eq!(adaptive(&rect(0.0, 0.0, 32.0, 21.0), std::slice::from_ref(&island), &three, &t, 7.0).expect("3 levels").passes, 3);
    let sim = simulate(&path, r, 0.3, [0.0, 0.0, 32.0, 21.0], &[[12.0, 8.0, 20.0, 13.0]], 7.0, t.cutting.stepdown);
    assert_eq!(sim.crashes, 0, "rapids into material");
    let load = DEFAULT_LOAD * t.diameter;
    assert!(sim.widest <= 1.25 * load, "widest full-depth bite {:.3} mm for a {load:.3} mm load", sim.widest);
    assert!(sim.widest_shallow <= t.stepover_mm(), "{}", sim.widest_shallow);
    assert!(sim.closest_wall >= r + 0.3 - 1e-6, "{}", sim.closest_wall);
    assert!(sim.missed.len() < 5, "{} missed: {:?}", sim.missed.len(), &sim.missed[..sim.missed.len().min(10)]);
    // Every level is reached by a helix: arcs that descend.
    assert!(path.moves.iter().any(|m| matches!(m, Move::Arc { to, .. } if to[2] < 3.0 && to[2] > 0.0)));
}

#[test]
fn adaptive_refuses_what_it_cannot_cut() {
    let t = tool();
    let lib = Library::starter();
    let drill = lib.tools.iter().find(|t| matches!(t.shape, ToolShape::Drill { .. })).cloned().expect("drill");
    let area = rect(0.0, 0.0, 30.0, 20.0);
    assert!(adaptive(&area, &[], &Adaptive::default(), &drill, 3.0).is_err(), "a drill can't clear sideways");
    assert!(adaptive(&area, &[], &Adaptive { load: 2.0, ..Adaptive::default() }, &t, 3.0).is_err(), "over half the tool");
    assert!(adaptive(&area, &[], &Adaptive { level_depth: 20.0, ..Adaptive::default() }, &t, 3.0).is_err(), "deeper than the flutes");
    assert!(adaptive(&rect(0.0, 0.0, 3.0, 3.0), &[], &Adaptive::default(), &t, 3.0).is_err(), "the tool doesn't fit");
    assert!(adaptive(&area, &[], &Adaptive::default(), &t, 30.0).is_err(), "30 mm deep, 12 mm flutes");
    for bad in [Adaptive { load: -1.0, ..Adaptive::default() }, Adaptive { level_depth: f64::NAN, ..Adaptive::default() }] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
}

#[test]
fn the_distance_transform_is_exact() {
    let g = Grid { x0: 0.0, y0: 0.0, h: 1.0, nx: 9, ny: 7 };
    let mut on = vec![false; g.len()];
    on[3 * 9 + 4] = true;
    on[0] = true;
    let d = distance_sq(&g, &on);
    for (k, got) in d.iter().enumerate() {
        let (i, j) = ((k % 9) as f64, (k / 9) as f64);
        let want = ((i - 4.0) * (i - 4.0) + (j - 3.0) * (j - 3.0)).min(i * i + j * j);
        assert!((got - want).abs() < 1e-9, "cell {k}: {got} vs {want}");
    }
    assert!(distance_sq(&g, &vec![false; g.len()]).iter().all(|v| *v >= 1e19));
}
