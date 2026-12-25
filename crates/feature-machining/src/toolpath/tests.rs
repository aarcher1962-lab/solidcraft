use super::*;
use crate::operation::Contour;
use crate::profile::Vertex;
use crate::tools::Library;

fn tool() -> Tool {
    // The starter kit's 3.175 mm flat end mill: 12 mm flutes, 1 mm stepdown, 800/300 mm/min.
    Library::starter().tools.first().cloned().expect("starter tool")
}

fn rect(w: f64, h: f64) -> Profile {
    let v = |x, y| Vertex { x, y, bulge: 0.0 };
    Profile { z: 0.0, vertices: vec![v(0.0, 0.0), v(w, 0.0), v(w, h), v(0.0, h)] }
}

/// The XY box of the cutting moves at their deepest pass.
fn cut_box(path: &Toolpath) -> [f64; 4] {
    let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for m in &path.moves {
        if !matches!(m, Move::Rapid { .. }) && (m.to()[2] - low).abs() < 1e-9 {
            let [x, y, _] = m.to();
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    b
}

/// The signed area of the deepest pass's corner points: negative when it runs clockwise.
fn deepest_area(path: &Toolpath) -> f64 {
    let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    let pts: Vec<[f64; 3]> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. }) && (m.to()[2] - low).abs() < 1e-9).map(Move::to).collect();
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// Cutting moves' ends at the deepest Z, and at the tab top.
fn heights(path: &Toolpath) -> Vec<f64> {
    path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(|m| m.to()[2]).collect()
}

#[test]
fn shapes_are_cut_highest_first_then_nearest_at_the_clearance_height() {
    let at = |x: f64, z: f64| {
        let mut p = rect(20.0, 20.0);
        p.vertices.iter_mut().for_each(|v| v.x += x);
        Profile { z, ..p }
    };
    let shapes = [at(0.0, 1.0), at(200.0, 4.0), at(40.0, 4.0), at(100.0, 4.0)];
    let c = Contour::default();
    let one = |p: &Profile| contour(p, &c, &tool(), 8.0);
    let path = in_turn(&shapes, |p| p, one).expect("toolpath");
    // Where each begins, from its first move: each starts and ends at the clearance height.
    let mut starts = Vec::new();
    for w in path.moves.windows(2) {
        if let [Move::Rapid { to: a }, Move::Rapid { to: b }] = w
            && a[2] == 13.0
            && b[2] == 13.0
        {
            starts.push(b[0]);
        }
    }
    assert_eq!(starts.len(), 3, "{starts:?}");
    assert!(starts[0] > 90.0 && starts[1] > 190.0 && starts[2] < 25.0, "40, then 100, 200, and the low one last: {starts:?}");
    let alone: Vec<Toolpath> = shapes.iter().map(|p| one(p).expect("one")).collect();
    assert!((path.cut_length - alone.iter().map(|p| p.cut_length).sum::<f64>()).abs() < 1e-6);
    assert!(path.rapid_length > alone.iter().map(|p| p.rapid_length).sum::<f64>() + 200.0);
    assert_eq!(path.passes, alone.iter().map(|p| p.passes).max().unwrap());
    // One that can't be cut is named by where it is.
    let e = in_turn(&[at(0.0, 1.0), at(50.0, 9.0)], |p| p, one).expect_err("above the stock").to_string();
    assert!(e.contains("height 9.00"), "{e}");
}

#[test]
fn tabs_lift_the_deepest_passes_over_even_bridges() {
    use crate::operation::Tabs;
    let t = tool();
    // 80 x 50 plate, 8 mm deep in 1 mm passes from a stock top at 8 to a bottom at -0.3.
    let c = Contour { bottom_offset: -0.3, tabs: Tabs { count: 4, width: 6.0, height: 1.5, ..Tabs::default() }, ..Contour::default() };
    let path = contour(&rect(80.0, 50.0), &c, &t, 8.0).expect("toolpath");
    let plain = contour(&rect(80.0, 50.0), &Contour { tabs: Tabs::default(), ..c.clone() }, &t, 8.0).expect("plain");
    let tab_top = -0.3 + 1.5;
    // Only the passes below the tab top change; each goes over every tab once.
    let deep = path.moves.iter().filter(|m| matches!(m, Move::Line { to, .. } if (to[2] - tab_top).abs() < 1e-9)).count();
    assert!(deep > 0);
    let passes_below = pass_depths(8.0, -0.3, t.cutting.stepdown).expect("depths").into_iter().filter(|z| *z < tab_top - 1e-9).count();
    assert_eq!(passes_below, 2, "passes at 0.71 and -0.3 go under the tab top 1.2");
    // Each tab adds a step up and a step down per deep pass.
    let steps = |p: &Toolpath| {
        p.moves
            .windows(2)
            .filter(|w| matches!(w[1], Move::Line { to, .. } if to[0] == w[0].to()[0] && to[1] == w[0].to()[1] && to[2] != w[0].to()[2]))
            .count()
    };
    assert_eq!(steps(&path) - steps(&plain), 4 * 2 * passes_below);
    // The cut never goes below the bottom, and the same XY ground is covered.
    assert!(heights(&path).iter().all(|z| *z >= -0.3 - 1e-9));
    assert_eq!(cut_box(&path), cut_box(&plain));
    // The length cut over the tabs at the tab top: tab width plus the cutter's diameter each.
    let over: f64 = path
        .moves
        .windows(2)
        .filter_map(|w| match w[1] {
            Move::Line { to, .. } if (to[2] - tab_top).abs() < 1e-9 && (w[0].to()[2] - tab_top).abs() < 1e-9 => {
                Some(hypot(to[0] - w[0].to()[0], to[1] - w[0].to()[1]))
            }
            _ => None,
        })
        .sum();
    assert!((over - 4.0 * (6.0 + t.diameter) * passes_below as f64).abs() < 1e-6, "over tabs {over}");
}

#[test]
fn triangular_tabs_never_stop_the_cutter_and_leave_the_size_asked_for() {
    use crate::operation::{TabShape, Tabs};
    let t = tool();
    let tabs = Tabs { count: 4, width: 6.0, height: 1.5, shape: TabShape::Triangular };
    let round = Profile { z: 0.0, vertices: vec![Vertex { x: -20.0, y: 0.0, bulge: 1.0 }, Vertex { x: 20.0, y: 0.0, bulge: 1.0 }] };
    // Straight sides, and arcs, which climb as helices.
    for shape in [rect(80.0, 50.0), round] {
        let c = Contour { bottom_offset: -0.3, tabs, ..Contour::default() };
        let path = contour(&shape, &c, &t, 8.0).expect("toolpath");
        let plain = contour(&shape, &Contour { tabs: Tabs::default(), ..c.clone() }, &t, 8.0).expect("plain");
        // Nothing but the plunges into each pass goes straight up or down.
        let steps = |p: &Toolpath| {
            let still = |w: &&[Move]| hypot(w[1].to()[0] - w[0].to()[0], w[1].to()[1] - w[0].to()[1]) < 1e-9;
            p.moves.windows(2).filter(still).filter(|w| !matches!(w[1], Move::Rapid { .. })).count()
        };
        assert_eq!(steps(&path), steps(&plain));
        // Down a slope it goes into the material no faster than it plunges, and up one at full feed.
        let (mut ups, mut downs) = (0, 0);
        for (k, w) in path.moves.windows(2).enumerate() {
            let (Move::Line { to, feed } | Move::Arc { to, feed, .. }) = w[1] else { continue };
            let from = w[0].to();
            let run = match w[1] {
                Move::Arc { centre, .. } => {
                    let r = hypot(to[0] - centre[0], to[1] - centre[1]);
                    let chord = hypot(to[0] - from[0], to[1] - from[1]);
                    2.0 * r * atan2(chord / 2.0, (r * r - chord * chord / 4.0).max(0.0).sqrt())
                }
                _ => hypot(to[0] - from[0], to[1] - from[1]),
            };
            let rise = to[2] - from[2];
            if run < 1e-9 || rise.abs() < 1e-9 {
                continue;
            }
            // Every pass keeps to the one slope: the tab's height over half its width.
            assert!((rise.abs() / run - 1.5 / 3.0).abs() < 1e-6, "move {k}: {rise} over {run}");
            if rise > 0.0 {
                ups += 1;
                assert!((feed - t.cutting.feed).abs() < 1e-9);
            } else {
                downs += 1;
                assert!(feed * -rise / hypot(run, rise) <= t.cutting.plunge_feed + 1e-6);
            }
        }
        assert!(ups >= 8 && downs >= 8, "four tabs, two passes: {ups} up, {downs} down");
    }

    // What is left under the first of two tabs, on a straight side, simulated: a triangle 6 long and 1.5 high.
    let c = Contour { tabs: Tabs { count: 2, ..tabs }, ..Contour::default() };
    let path = contour(&rect(80.0, 50.0), &c, &t, 5.0).expect("toolpath");
    let top: Vec<[f64; 3]> = path.moves.iter().map(Move::to).filter(|p| (p[2] - 1.5).abs() < 1e-9).collect();
    let [a, b, ..] = top.as_slice() else { panic!("goes over the tab") };
    let (cx, cy) = ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0);
    let along = if (a[0] - b[0]).abs() > (a[1] - b[1]).abs() { [1.0, 0.0] } else { [0.0, 1.0] };
    let stock = crate::Bounds { min: [-10.0, -10.0, 0.0], max: [90.0, 60.0, 5.0] };
    let moves: Vec<(usize, Move)> = path.moves.iter().map(|m| (0, *m)).collect();
    let mut sim = crate::sim::Simulation::new(&stock, &[&t], &moves, 4_000_000).expect("simulated");
    sim.seek(f64::INFINITY);
    for (d, left) in [(0.0, 1.5), (1.0, 1.0), (-1.0, 1.0), (2.0, 0.5), (-2.0, 0.5), (3.2, 0.0), (-3.2, 0.0)] {
        let z = sim.height_at(cx + along[0] * d, cy + along[1] * d).expect("in the stock");
        assert!((z - left).abs() < 0.1, "{d} mm from the middle: {z}, not {left}");
    }
}

#[test]
fn tabs_on_arcs_keep_the_arc_and_bad_tabs_are_refused() {
    use crate::operation::Tabs;
    let t = tool();
    let circle = Profile { z: 0.0, vertices: vec![Vertex { x: -20.0, y: 0.0, bulge: 1.0 }, Vertex { x: 20.0, y: 0.0, bulge: 1.0 }] };
    let c = Contour { tabs: Tabs { count: 3, ..Tabs::default() }, ..Contour::default() };
    let path = contour(&circle, &c, &t, 5.0).expect("toolpath");
    let r = 20.0 + t.diameter / 2.0;
    for m in &path.moves {
        if let Move::Arc { to, centre, .. } = m {
            assert!((hypot(to[0] - centre[0], to[1] - centre[1]) - r).abs() < 1e-6, "split arcs stay on the circle");
        }
    }
    let too_many = Contour { tabs: Tabs { count: 40, width: 6.0, height: 1.5, ..Tabs::default() }, ..Contour::default() };
    assert!(contour(&circle, &too_many, &t, 5.0).is_err(), "40 tabs don't fit round a 136 mm path");
    let too_tall = Contour { tabs: Tabs { count: 2, width: 6.0, height: 6.0, ..Tabs::default() }, ..Contour::default() };
    assert!(contour(&circle, &too_tall, &t, 5.0).is_err());
    for bad in [Tabs { count: 65, ..Tabs::default() }, Tabs { width: f64::NAN, ..Tabs::default() }, Tabs { height: 0.0, ..Tabs::default() }] {
        assert!(Contour { tabs: bad, ..Contour::default() }.validate().is_err(), "{bad:?}");
    }
}

/// The grid points inside `outer` and away from `holes` (rectangles [x0, y0, x1, y1]) that the
/// deepest pass never brings within the cutter's radius, leaving out the square inside corners
/// a round cutter can't reach; and the closest a cut comes to a hole.
fn coverage(path: &Toolpath, r: f64, outer: [f64; 4], holes: &[[f64; 4]]) -> (Vec<[f64; 2]>, f64) {
    let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    let mut pts: Vec<[f64; 2]> = Vec::new();
    for (rapid, run) in preview(path, 0.01) {
        if rapid {
            continue;
        }
        for w in run.windows(2) {
            if (w[0][2] - low).abs() > 1e-9 || (w[1][2] - low).abs() > 1e-9 {
                continue;
            }
            let n = (hypot(w[1][0] - w[0][0], w[1][1] - w[0][1]) / 0.1).ceil().max(1.0) as usize;
            for i in 0..=n {
                let t = i as f64 / n as f64;
                pts.push([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t]);
            }
        }
    }
    let inside = |p: [f64; 2], b: [f64; 4]| p[0] > b[0] && p[0] < b[2] && p[1] > b[1] && p[1] < b[3];
    let mut missed = Vec::new();
    let mut x = outer[0] + 0.25;
    while x < outer[2] {
        let mut y = outer[1] + 0.25;
        while y < outer[3] {
            let q = [x, y];
            let near_hole = holes.iter().any(|h| inside(q, [h[0] - 0.3, h[1] - 0.3, h[2] + 0.3, h[3] + 0.3]));
            let corner = (x - outer[0]).min(outer[2] - x) < r && (y - outer[1]).min(outer[3] - y) < r;
            if !near_hole && !corner && !pts.iter().any(|p| hypot(p[0] - x, p[1] - y) <= r + 1e-6) {
                missed.push(q);
            }
            y += 0.5;
        }
        x += 0.5;
    }
    let closest = pts
        .iter()
        .flat_map(|p| holes.iter().map(move |h| hypot((h[0] - p[0]).max(p[0] - h[2]).max(0.0), (h[1] - p[1]).max(p[1] - h[3]).max(0.0))))
        .fold(f64::INFINITY, f64::min);
    (missed, closest)
}

#[test]
fn a_pocket_clears_everything_inside_its_walls() {
    let t = tool();
    let r = t.diameter / 2.0;
    let p = Pocket { bottom_offset: 0.0, ..Pocket::default() };
    let path = pocket(&rect(40.0, 25.0), &[], &p, &t, 3.0).expect("pocket");
    assert_eq!(path.passes, 3);
    let (missed, _) = coverage(&path, r, [0.0, 0.0, 40.0, 25.0], &[]);
    assert!(missed.is_empty(), "floor points never under the cutter: {missed:?}");
    // Never outside the wall: cuts stay a radius inside.
    let [x0, y0, x1, y1] = cut_box(&path);
    assert!(x0 >= r - 1e-6 && y0 >= r - 1e-6 && x1 <= 40.0 - r + 1e-6 && y1 <= 25.0 - r + 1e-6, "{x0} {y0} {x1} {y1}");
    // The floor is the deepest cut; rapids inside the pocket never go below the last pass.
    let lowest = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    assert!(lowest.abs() < 1e-9);
    assert_eq!(path.moves.last().map(|m| m.to()[2]), Some(8.0), "ends clear");
}

#[test]
fn a_pocket_leaves_its_islands_and_turns_climb() {
    let t = tool();
    let r = t.diameter / 2.0;
    let v = |x: f64, y: f64| Vertex { x, y, bulge: 0.0 };
    let island = Profile { z: 0.0, vertices: vec![v(15.0, 10.0), v(25.0, 10.0), v(25.0, 15.0), v(15.0, 15.0)] };
    let path = pocket(&rect(40.0, 25.0), &[island], &Pocket::default(), &t, 2.0).expect("pocket");
    let (missed, closest) = coverage(&path, r, [0.0, 0.0, 40.0, 25.0], &[[15.0, 10.0, 25.0, 15.0]]);
    assert!(missed.is_empty(), "missed round the island: {missed:?}");
    assert!(closest >= r - 0.011, "the cutter's centre stays a radius off the island (chords sag 0.01 mm): {closest}");
    // Climb: the last (wall) ring of the deepest pass runs anticlockwise.
    let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    let wall: Vec<[f64; 3]> =
        path.moves.iter().rev().skip(1).take_while(|m| !matches!(m, Move::Rapid { .. }) && (m.to()[2] - low).abs() < 1e-9).map(Move::to).collect();
    let n = wall.len();
    let area: f64 = (0..n).map(|i| wall[i][0] * wall[(i + 1) % n][1] - wall[(i + 1) % n][0] * wall[i][1]).sum::<f64>() / 2.0;
    assert!(area < 0.0, "reversed list: the wall ring runs anticlockwise");
}

#[test]
fn pockets_too_small_or_too_deep_are_refused() {
    let t = tool();
    assert!(pocket(&rect(2.0, 2.0), &[], &Pocket::default(), &t, 2.0).is_err(), "a 3.175 mm cutter doesn't fit a 2 mm pocket");
    assert!(pocket(&rect(40.0, 25.0), &[], &Pocket::default(), &t, 20.0).is_err(), "deeper than the flutes");
    assert!(pocket(&rect(40.0, 25.0), &[], &Pocket { stock_to_leave: -1.0, ..Pocket::default() }, &t, 2.0).is_err());
    let bad = Profile { z: f64::NAN, vertices: rect(4.0, 4.0).vertices };
    assert!(pocket(&rect(40.0, 25.0), &[bad], &Pocket::default(), &t, 2.0).is_err());
}

fn drill_bit(diameter: f64) -> Tool {
    let mut t = Library::starter().tools.into_iter().find(|t| matches!(t.shape, crate::tools::Shape::Drill { .. })).expect("starter drill");
    t.diameter = diameter;
    t
}

#[test]
fn a_drill_plunges_each_hole_pecking_nearest_next() {
    let t = drill_bit(3.0);
    let holes = [
        Hole { x: 50.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 },
        Hole { x: 0.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 },
        Hole { x: 10.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 },
    ];
    let d = Drill { peck: 4.0, bottom_offset: -0.5, ..Drill::default() };
    let path = drill(&holes, &d, &t, 10.0).expect("drills");
    // Cuts only straight down, at the plunge feed, at the holes' centres.
    let cuts: Vec<[f64; 3]> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(Move::to).collect();
    assert!(path.moves.iter().all(|m| match m {
        Move::Line { feed, .. } => *feed == t.cutting.plunge_feed,
        Move::Arc { .. } => false,
        Move::Rapid { .. } => true,
    }));
    // 10.5 mm in 4 mm pecks: 3 pecks a hole, to 6, 2 and -0.5.
    assert_eq!(cuts.len(), 9);
    assert_eq!(cuts.iter().filter(|p| (p[2] + 0.5).abs() < 1e-9).count(), 3);
    let xs: Vec<f64> = cuts.iter().map(|p| p[0]).collect();
    assert_eq!(xs, vec![50.0, 50.0, 50.0, 10.0, 10.0, 10.0, 0.0, 0.0, 0.0], "nearest next");
    // Each peck lifts clear of the stock before the next one.
    let lifts = path.moves.iter().filter(|m| matches!(m, Move::Rapid { to } if (to[2] - 11.0).abs() < 1e-9)).count();
    assert!(lifts >= 3 * 3);
    // A drill can't bore, and no tool cuts a hole narrower than itself.
    assert!(drill(&[Hole { radius: 3.0, ..holes[0] }], &d, &t, 10.0).is_err());
    assert!(drill(&[Hole { radius: 1.0, ..holes[0] }], &d, &t, 10.0).is_err());
}

#[test]
fn an_end_mill_bores_a_hole_in_a_helix_and_rings() {
    let t = tool();
    let tr = t.diameter / 2.0;
    // A 6 mm hole: one helix of radius 3 - 1.5875.
    let small = Hole { x: 20.0, y: 10.0, radius: 3.0, top: 5.0, bottom: 0.0 };
    let path = drill(&[small], &Drill::default(), &t, 5.0).expect("bores");
    let arcs: Vec<&Move> = path.moves.iter().filter(|m| matches!(m, Move::Arc { .. })).collect();
    // 5 mm at 1 mm a turn: 10 half turns down, then a flat turn.
    assert_eq!(arcs.len(), 12);
    for m in &arcs {
        if let Move::Arc { to, centre, anticlockwise, .. } = m {
            assert!((hypot(to[0] - centre[0], to[1] - centre[1]) - (3.0 - tr)).abs() < 1e-9);
            assert!(*anticlockwise, "climb inside a hole turns anticlockwise");
        }
    }
    let zs: Vec<f64> = arcs.iter().map(|m| m.to()[2]).collect();
    assert!(zs.windows(2).all(|w| w[1] <= w[0] + 1e-12), "always descending: {zs:?}");
    assert!(zs.iter().all(|z| *z >= -1e-9) && (zs[11]).abs() < 1e-9);
    // Each half turn drops no more than half a stepdown.
    assert!(zs.windows(2).all(|w| w[0] - w[1] <= t.cutting.stepdown / 2.0 + 1e-9));
    // The preview's helix descends along the way.
    let strokes = preview(&path, 0.05);
    assert!(
        strokes.iter().any(|(rapid, pts)| !rapid && pts.windows(2).any(|w| w[1][2] < w[0][2] && w[1][2] > 0.0 && (w[0][0] - w[1][0]).abs() > 1e-6))
    );

    // A 20 mm hole: rings from the middle out, the outermost at 10 - r, the middle reached.
    let wide = Hole { radius: 10.0, ..small };
    let path = drill(&[wide], &Drill::default(), &t, 5.0).expect("bores");
    let radii: Vec<f64> = path
        .moves
        .iter()
        .filter_map(|m| match m {
            Move::Arc { to, centre, .. } => Some((hypot(to[0] - centre[0], to[1] - centre[1]) * 1e6).round() / 1e6),
            _ => None,
        })
        .collect();
    let mut distinct = radii.clone();
    distinct.dedup();
    assert!(distinct.windows(2).all(|w| w[1] > w[0]), "middle out: {distinct:?}");
    assert!((distinct.last().copied().unwrap_or(0.0) - (10.0 - tr)).abs() < 1e-6);
    let inner = distinct.first().copied().unwrap_or(f64::INFINITY);
    let plunged = path.moves.iter().any(|m| matches!(m, Move::Line { to, .. } if to[0] == 20.0 && to[1] == 10.0 && to[2] < 5.0));
    assert!(inner <= tr || plunged, "the middle is cut: innermost ring {inner}");
    assert!(distinct.windows(2).all(|w| w[1] - w[0] <= t.diameter * t.cutting.stepover + 1e-6), "rings a stepover apart");
}

#[test]
fn bad_holes_are_refused() {
    let t = tool();
    let ok = Hole { x: 0.0, y: 0.0, radius: 3.0, top: 5.0, bottom: 0.0 };
    assert!(drill(&[], &Drill::default(), &t, 5.0).is_err());
    assert!(drill(&[Hole { x: f64::NAN, ..ok }], &Drill::default(), &t, 5.0).is_err());
    assert!(drill(&[Hole { top: -1.0, ..ok }], &Drill::default(), &t, 5.0).is_err());
    assert!(drill(&[ok], &Drill { peck: -1.0, ..Drill::default() }, &t, 5.0).is_err());
    assert!(drill(&[Hole { bottom: -50.0, ..ok }], &Drill::default(), &t, 5.0).is_err(), "deeper than the flutes");
}

#[test]
fn passes_are_equal_and_end_on_the_bottom() {
    let d = pass_depths(10.0, -0.3, 1.0).expect("depths");
    assert_eq!(d.len(), 11);
    assert_eq!(d.last().copied(), Some(-0.3));
    let step = 10.3 / 11.0;
    assert!((d[0] - (10.0 - step)).abs() < 1e-9);
    assert!(d.windows(2).all(|w| ((w[0] - w[1]) - step).abs() < 1e-9));
    assert_eq!(pass_depths(10.0, 7.0, 1.0).expect("depths"), vec![9.0, 8.0, 7.0], "a whole number of steps");
    assert!(pass_depths(5.0, 5.0, 1.0).is_err(), "nothing to cut");
    assert!(pass_depths(5.0, 0.0, 0.0).is_err());
    assert!(pass_depths(1e9, -1e9, 1e-3).is_err(), "too many passes");
}

#[test]
fn an_outside_contour_runs_a_tool_radius_outside_the_part() {
    let c = Contour { bottom_offset: -0.3, ..Contour::default() };
    let path = contour(&rect(80.0, 50.0), &c, &tool(), 10.0).expect("toolpath");
    let r = 3.175 / 2.0;
    let [x0, y0, x1, y1] = cut_box(&path);
    assert!((x0 + r).abs() < 1e-6 && (y0 + r).abs() < 1e-6, "{x0} {y0}");
    assert!((x1 - 80.0 - r).abs() < 1e-6 && (y1 - 50.0 - r).abs() < 1e-6, "{x1} {y1}");
    assert_eq!(path.passes, 11);
    let lowest = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    assert!((lowest + 0.3).abs() < 1e-9, "cuts through to -0.3: {lowest}");
    // Outside corners are rounded by the tool: arcs of the tool's radius about the part's corners.
    assert!(path.moves.iter().any(|m| matches!(m, Move::Arc { centre, .. } if centre[0].abs() < 1e-6 && centre[1].abs() < 1e-6)));
    // Starts and ends clear of the stock.
    assert_eq!(path.moves.first().map(|m| m.to()[2]), Some(15.0));
    assert_eq!(path.moves.last().map(|m| m.to()[2]), Some(15.0));
}

#[test]
fn each_operation_takes_a_number_of_passes_or_a_pass_depth() {
    use crate::operation::{StepMode, Stepdown};
    let t = tool();
    let passes = |n| Stepdown { mode: StepMode::Passes, passes: n, depth: 0.0 };
    let depth = |d| Stepdown { mode: StepMode::Depth, passes: 0, depth: d };
    let levels = |path: &Toolpath| {
        let mut z: Vec<f64> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(|m| m.to()[2]).collect();
        z.sort_by(|a, b| b.total_cmp(a));
        z.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        z
    };
    // A contour 10.3 deep (10 of stock, 0.3 through): 4 equal passes, or passes of at most 2.5.
    let c = Contour { bottom_offset: -0.3, stepdown: passes(4), ..Contour::default() };
    let path = contour(&rect(80.0, 50.0), &c, &t, 10.0).expect("four passes");
    assert_eq!(path.passes, 4);
    let z = levels(&path);
    assert!(z.windows(2).all(|w| ((w[0] - w[1]) - 10.3 / 4.0).abs() < 1e-9), "{z:?}");
    assert_eq!(z.last().copied(), Some(-0.3));
    let c = Contour { bottom_offset: -0.3, stepdown: depth(2.5), ..Contour::default() };
    assert_eq!(contour(&rect(80.0, 50.0), &c, &t, 10.0).expect("2.5 mm").passes, 5);
    // Switching back to automatic forgets nothing typed, and cuts at the tool's stepdown.
    let c = Contour { bottom_offset: -0.3, stepdown: Stepdown { mode: StepMode::Auto, passes: 4, depth: 2.5 }, ..Contour::default() };
    assert_eq!(contour(&rect(80.0, 50.0), &c, &t, 10.0).expect("auto").passes, 11);
    // A pocket 3 deep in one pass.
    let p = Pocket { stepdown: passes(1), ..Pocket::default() };
    assert_eq!(pocket(&rect(40.0, 25.0), &[], &p, &t, 3.0).expect("one pass").passes, 1);
    // Drilling: the passes are pecks; boring: they are helix turns.
    let bit = drill_bit(3.0);
    let hole = Hole { x: 0.0, y: 0.0, radius: 1.5, top: 10.0, bottom: 0.0 };
    let d = Drill { peck: 4.0, stepdown: passes(2), ..Drill::default() };
    let plunges = drill(&[hole], &d, &bit, 10.0).expect("two pecks");
    assert_eq!(plunges.passes, 2);
    let d = Drill { peck: 4.0, stepdown: depth(6.0), ..Drill::default() };
    assert_eq!(drill(&[hole], &d, &bit, 10.0).expect("6 mm pecks").passes, 2);
    let wide = Hole { radius: 4.0, ..hole };
    let d = Drill { stepdown: passes(3), ..Drill::default() };
    assert_eq!(drill(&[wide], &d, &t, 10.0).expect("three turns").passes, 3);
    // A count or depth that can't be cut is refused.
    for bad in [passes(0), passes(20_000), depth(0.0), depth(-1.0), depth(f64::NAN), depth(1e9)] {
        assert!(Contour { stepdown: bad, ..Contour::default() }.validate().is_err(), "{bad:?}");
        assert!(contour(&rect(80.0, 50.0), &Contour { stepdown: bad, ..Contour::default() }, &t, 10.0).is_err(), "{bad:?}");
        assert!(drill(&[hole], &Drill { stepdown: bad, ..Drill::default() }, &bit, 10.0).is_err(), "{bad:?}");
    }
}

#[test]
fn climb_runs_clockwise_outside_and_anticlockwise_inside() {
    let t = tool();
    let outside = contour(&rect(80.0, 50.0), &Contour::default(), &t, 5.0).expect("outside");
    assert!(deepest_area(&outside) < 0.0, "climb outside is clockwise");
    let conv = contour(&rect(80.0, 50.0), &Contour { direction: Direction::Conventional, ..Contour::default() }, &t, 5.0).expect("conventional");
    assert!(deepest_area(&conv) > 0.0);
    let inside = contour(&rect(80.0, 50.0), &Contour { side: Side::Inside, ..Contour::default() }, &t, 5.0).expect("inside");
    assert!(deepest_area(&inside) > 0.0, "climb inside is anticlockwise");
}

#[test]
fn inside_and_on_contours() {
    let t = tool();
    let r = 3.175 / 2.0;
    let inside = contour(&rect(80.0, 50.0), &Contour { side: Side::Inside, stock_to_leave: 0.5, ..Contour::default() }, &t, 5.0).expect("inside");
    let [x0, y0, x1, y1] = cut_box(&inside);
    assert!((x0 - r - 0.5).abs() < 1e-6 && (y1 - 50.0 + r + 0.5).abs() < 1e-6, "{x0} {y0} {x1} {y1}");
    let on = contour(&rect(80.0, 50.0), &Contour { side: Side::On, ..Contour::default() }, &t, 5.0).expect("on");
    let [x0, y0, x1, y1] = cut_box(&on);
    assert!(x0.abs() < 1e-9 && y0.abs() < 1e-9 && (x1 - 80.0).abs() < 1e-9 && (y1 - 50.0).abs() < 1e-9);
    let small = contour(&rect(2.0, 2.0), &Contour { side: Side::Inside, ..Contour::default() }, &t, 5.0);
    assert!(small.is_err(), "the tool can't fit in a 2 mm square");
}

#[test]
fn a_round_outline_is_cut_with_arcs_one_radius_out() {
    let circle = Profile { z: 0.0, vertices: vec![Vertex { x: 10.0, y: 0.0, bulge: 1.0 }, Vertex { x: -10.0, y: 0.0, bulge: 1.0 }] };
    let path = contour(&circle, &Contour::default(), &tool(), 3.0).expect("toolpath");
    let r = 10.0 + 3.175 / 2.0;
    let arcs: Vec<_> = path.moves.iter().filter_map(|m| if let Move::Arc { to, centre, .. } = m { Some((*to, *centre)) } else { None }).collect();
    assert!(!arcs.is_empty());
    for (to, centre) in arcs {
        assert!((hypot(to[0] - centre[0], to[1] - centre[1]) - r).abs() < 1e-6);
    }
    // Three passes round, plus the plunges from 1 mm above the stock down to the bottom (4 mm).
    assert!((path.cut_length - (3.0 * std::f64::consts::TAU * r + 4.0)).abs() < 1e-6, "{}", path.cut_length);
}

#[test]
fn a_cut_deeper_than_the_flutes_is_refused() {
    let e = contour(&rect(80.0, 50.0), &Contour::default(), &tool(), 23.0).expect_err("23 mm with 12 mm flutes");
    assert!(e.to_string().contains("flutes"), "{e}");
}

#[test]
fn hostile_outlines_never_panic() {
    let t = tool();
    let v = |x, y, bulge| Vertex { x, y, bulge };
    let shapes = [
        vec![v(0.0, 0.0, 0.0), v(10.0, 10.0, 0.0), v(10.0, 0.0, 0.0), v(0.0, 10.0, 0.0)],
        vec![v(0.0, 0.0, 0.0), v(0.0, 0.0, 0.0), v(0.0, 0.0, 0.0)],
        vec![v(0.0, 0.0, 5.0), v(1e-9, 0.0, -5.0), v(0.0, 1e-9, 0.0)],
        vec![v(0.0, 0.0, 0.999), v(1.0, 0.0, 0.999), v(0.5, 1.0, 0.999)],
    ];
    for vertices in shapes {
        for side in [Side::Outside, Side::Inside, Side::On] {
            let _ = contour(&Profile { z: 0.0, vertices: vertices.clone() }, &Contour { side, ..Contour::default() }, &t, 2.0);
        }
    }
}

#[test]
fn the_preview_bends_arcs_and_separates_rapids() {
    let circle = Profile { z: 0.0, vertices: vec![Vertex { x: 10.0, y: 0.0, bulge: 1.0 }, Vertex { x: -10.0, y: 0.0, bulge: 1.0 }] };
    let path = contour(&circle, &Contour::default(), &tool(), 1.0).expect("toolpath");
    let runs = preview(&path, 0.05);
    assert!(runs.first().is_some_and(|(rapid, _)| *rapid));
    let cut: Vec<_> = runs.iter().filter(|(rapid, _)| !rapid).flat_map(|(_, p)| p.iter().copied()).collect();
    let r = 10.0 + 3.175 / 2.0;
    let deep: Vec<_> = cut.iter().filter(|p| p[2] < 0.5).collect();
    assert!(deep.iter().all(|p| (hypot(p[0], p[1]) - r).abs() < 1e-6), "every point is on the arc");
    // No chord strays more than the sag from the arc: its midpoint is within 0.05 mm.
    for w in deep.windows(2) {
        let mid = hypot((w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0);
        assert!(r - mid <= 0.05 + 1e-9, "{}", r - mid);
    }
    assert!(deep.len() > 30, "{}", deep.len());
}

#[test]
fn tabs_placed_by_hand_are_cut_where_they_were_put() {
    use crate::operation::Tabs;
    let t = tool();
    let plate = rect(80.0, 50.0);
    // The start corner is (0, 0): one tab lies right on it, where the cutter would come down.
    let spots = vec![[30.0, 0.0, 0.0], [80.0, 20.0, 0.0], [0.0, 0.5, 0.0]];
    let c = Contour { tabs: Tabs { width: 6.0, height: 1.5, ..Tabs::default() }, tab_spots: Some(spots.clone()), ..Contour::default() };
    let path = contour(&plate, &c, &t, 5.0).expect("toolpath");
    let stock = crate::Bounds { min: [-10.0, -10.0, 0.0], max: [90.0, 60.0, 5.0] };
    let moves: Vec<(usize, Move)> = path.moves.iter().map(|m| (0, *m)).collect();
    let mut sim = crate::sim::Simulation::new(&stock, &[&t], &moves, 1_000_000).expect("simulated");
    sim.seek(f64::INFINITY);
    let off = t.diameter / 2.0;
    let left = |x: f64, y: f64| sim.height_at(x, y).expect("in the stock");
    // Each stands 1.5 high beside its place, and the slot is cut right down a little further on.
    for (x, y) in [(30.0, -off), (28.0, -off), (32.0, -off), (80.0 + off, 20.0), (80.0 + off, 22.0), (-off, 0.5), (-off, 1.5)] {
        assert!((left(x, y) - 1.5).abs() < 0.01, "a tab at {x}, {y}: {}", left(x, y));
    }
    for (x, y) in [(26.0, -off), (34.0, -off), (80.0 + off, 16.0), (80.0 + off, 24.0), (-off, 6.0), (40.0, 50.0 + off)] {
        assert!(left(x, y).abs() < 0.01, "cut through at {x}, {y}: {}", left(x, y));
    }
    // None at all is a plain cut, whatever the count says.
    let none = Contour { tab_spots: Some(Vec::new()), tabs: Tabs { count: 4, ..c.tabs }, ..c.clone() };
    assert_eq!(contour(&plate, &none, &t, 5.0).expect("plain"), contour(&plate, &Contour::default(), &t, 5.0).expect("plain"));

    // Two tabs keep a tab and the cutter's width apart, on their edge and round a corner.
    let plan = TabPlan::new(std::slice::from_ref(&plate), &c, &t);
    let span = 6.0 + t.diameter;
    assert!(plan.fits(&spots));
    assert!(!plan.room(&spots, [30.0 + span - 0.1, 0.0, 0.0]) && !plan.room(&spots, [30.0 - span + 0.1, 0.0, 0.0]));
    assert!(plan.room(&spots, [30.0 + span + 0.1, 0.0, 0.0]) && plan.room(&spots, [40.0, 50.0, 0.0]));
    assert!(!plan.room(&spots, [2.0, 0.0, 0.0]), "round the corner from the one at the start");
    let close = Contour { tab_spots: Some(vec![[30.0, 0.0, 0.0], [35.0, 0.0, 0.0]]), ..c.clone() };
    assert!(contour(&plate, &close, &t, 5.0).expect_err("too close").to_string().contains("too close together"));
    // A click beside an edge lands on it.
    let (at, away) = plan.snap([30.0, 1.0, 0.0]).expect("an edge");
    assert!(hypot(at[0] - 30.0, at[1]) < 1e-9 && (away - 1.0).abs() < 1e-9);
    for bad in [vec![[f64::NAN; 3]], vec![[1e9, 0.0, 0.0]], vec![[0.0; 3]; 65]] {
        assert!(Contour { tab_spots: Some(bad), ..Contour::default() }.validate().is_err());
    }
}

#[test]
fn tabs_placed_by_hand_go_to_their_own_face_and_follow_arcs() {
    use crate::operation::Tabs;
    let t = tool();
    let circle =
        |x: f64, z: f64| Profile { z, vertices: vec![Vertex { x: x - 20.0, y: 0.0, bulge: 1.0 }, Vertex { x: x + 20.0, y: 0.0, bulge: 1.0 }] };
    let outlines = [circle(0.0, 0.0), circle(100.0, -2.0)];
    // Seen from below, Y and Z are the other way up: the design's (100, 20, 2) is at (100, -20, -2).
    let c =
        Contour { tabs: Tabs { count: 2, ..Tabs::default() }, tab_spots: Some(vec![[100.0, 20.0, 2.0], [0.0, -20.0, 0.0]]), ..Contour::default() };
    let shared = shared_out(&c, &outlines, true);
    let own: Vec<_> = shared.iter().map(|c| c.tab_spots.clone().unwrap_or_default()).collect();
    assert_eq!(own.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1]);
    assert!(hypot(own[0][0][0], own[0][0][1] - 20.0) < 1e-9 && hypot(own[1][0][0] - 100.0, own[1][0][1] + 20.0) < 1e-9, "{own:?}");
    for (outline, c) in outlines.iter().zip(&shared) {
        let path = contour(outline, c, &t, 5.0).expect("toolpath");
        let top = outline.z + 1.5;
        let up: Vec<[f64; 3]> = path.moves.iter().map(Move::to).filter(|p| (p[2] - top).abs() < 1e-9).collect();
        let spot = c.tab_spots.as_ref().and_then(|s| s.first()).expect("its tab");
        assert!(!up.is_empty() && up.iter().all(|p| hypot(p[0] - spot[0], p[1] - spot[1]) < 6.0), "{up:?} near {spot:?}");
    }
}
