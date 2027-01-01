use super::*;
use crate::operation::{STRATEGIES, StepMode, Stepdown};
use crate::profile::RunPoint;
use crate::toolpath::Move;

type Quad = [P3; 4];

fn body(quads: Vec<Quad>, picked: impl Fn(&Quad) -> bool) -> Body {
    let mut b = Body::default();
    for q in quads {
        let [p, r, s, t] = q;
        for tri in [[p, r, s], [p, s, t]] {
            b.triangles.push(tri);
            b.picked.push(picked(&q));
        }
    }
    b
}

/// The upper side of a shape `f` over 40 × 30 mm, in squares, with sides down to 0.
fn land(f: impl Fn(f64, f64) -> f64) -> Vec<Quad> {
    let (nx, ny) = (80, 60);
    let at = |i: usize, j: usize| {
        let (x, y) = (i as f64 * 0.5, j as f64 * 0.5);
        [x, y, f(x, y)]
    };
    let mut q = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            q.push([at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
        }
    }
    let foot = |p: P3| [p[0], p[1], 0.0];
    for i in 0..nx {
        q.push([foot(at(i, 0)), foot(at(i + 1, 0)), at(i + 1, 0), at(i, 0)]);
        q.push([foot(at(i + 1, ny)), foot(at(i, ny)), at(i, ny), at(i + 1, ny)]);
    }
    for j in 0..ny {
        q.push([foot(at(0, j + 1)), foot(at(0, j)), at(0, j), at(0, j + 1)]);
        q.push([foot(at(nx, j)), foot(at(nx, j + 1)), at(nx, j + 1), at(nx, j)]);
    }
    q
}

/// A dome of radius 12 standing 8 mm out of a floor at 4 mm.
fn dome(x: f64, y: f64) -> f64 {
    let r = hypot(x - 20.0, y - 15.0);
    4.0 + ((169.0 - r * r).max(0.0).sqrt() - 5.0).max(0.0)
}

/// A step: 10 mm high left of x = 20, 4 mm right of it, with an upright wall between.
fn step() -> Vec<Quad> {
    let wall = |x: f64, lo: f64, hi: f64| [[x, 0.0, lo], [x, 30.0, lo], [x, 30.0, hi], [x, 0.0, hi]];
    let top = |a: f64, b: f64, z: f64| [[a, 0.0, z], [b, 0.0, z], [b, 30.0, z], [a, 30.0, z]];
    let side = |y: f64, a: f64, b: f64, z: f64| [[a, y, 0.0], [b, y, 0.0], [b, y, z], [a, y, z]];
    vec![
        top(0.0, 20.0, 10.0),
        top(20.0, 40.0, 4.0),
        wall(20.0, 4.0, 10.0),
        wall(0.0, 0.0, 10.0),
        wall(40.0, 0.0, 4.0),
        side(0.0, 0.0, 20.0, 10.0),
        side(0.0, 20.0, 40.0, 4.0),
        side(30.0, 0.0, 20.0, 10.0),
        side(30.0, 20.0, 40.0, 4.0),
    ]
}

fn stock() -> Bounds {
    Bounds { min: [-4.0, -4.0, 0.0], max: [44.0, 34.0, 13.0] }
}

fn tool(shape: ToolShape) -> Tool {
    let mut t = Tool { diameter: 4.0, flute_length: 20.0, ..Tool::template(shape) };
    t.stickout = t.stickout.max(30.0);
    t
}

fn ball() -> Tool {
    tool(ToolShape::BallEndMill)
}

fn mill() -> Tool {
    tool(ToolShape::FlatEndMill)
}

fn curve(points: &[P2]) -> Run {
    let points = points.iter().map(|p| RunPoint { at: [p[0], p[1], 0.0], bulge: 0.0 }).collect();
    Run { points, closed: false, chamfer: 0.0, chamfer_slope: 0.0, sided: false }
}

fn two_curves() -> Vec<Run> {
    vec![curve(&[[2.0, 3.0], [20.0, 1.0], [38.0, 3.0]]), curve(&[[38.0, 27.0], [2.0, 27.0]])]
}

fn flow(f: impl Fn(f64, f64) -> f64) -> Vec<Flow> {
    let row = |i: usize| (0..=60).map(|j| [i as f64 * 0.5, j as f64 * 0.5, f(i as f64 * 0.5, j as f64 * 0.5)]).collect();
    vec![Flow { rows: (0..=80).map(row).collect() }]
}

fn run(b: &Body, op: &Surfacing, t: &Tool) -> Result<Toolpath> {
    let all = two_curves();
    let runs: &[Run] = if op.strategy.needs_picks() && op.strategy != Strategy::Flow { &all } else { &[] };
    surfacing(b, runs, &flow(dome), op, t, &stock())
}

/// Every place along the cuts, no more than 0.1 mm apart, each with whether it is a rapid.
fn along(path: &Toolpath) -> Vec<(P3, bool)> {
    let mut out = Vec::new();
    let mut at: Option<P3> = None;
    for m in &path.moves {
        let to = m.to();
        let from = at.unwrap_or(to);
        let rapid = matches!(m, Move::Rapid { .. });
        // Arcs lie in the level clearing, where their ends and chords are looked at.
        let n = (apart(from, to) / 0.1).ceil().max(1.0) as usize;
        if matches!(m, Move::Arc { .. }) {
            out.push((to, false));
        } else {
            out.extend((1..=n).map(|k| {
                let t = k as f64 / n as f64;
                ([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, from[2] + (to[2] - from[2]) * t], rapid)
            }));
        }
        at = Some(to);
    }
    out
}

/// The deepest any part of the path cuts into the body (mm).
fn gouge(b: &Body, op: &Surfacing, t: &Tool, path: &Toolpath) -> f64 {
    let s = Surface::new(b, false, Cutter::new(t, op.stock_to_leave).unwrap(), op.floor_to_leave).unwrap();
    let places = along(path);
    let worst = each(places.len(), |i| {
        let p = places[i].0;
        // Beside an upright wall a hair sideways counts for a hair, not for the wall's height.
        [[0.0, 0.0], [0.015, 0.0], [-0.015, 0.0], [0.0, 0.015], [0.0, -0.015]]
            .iter()
            .map(|d| s.at([p[0] + d[0], p[1] + d[1]]) - p[2])
            .fold(f64::INFINITY, f64::min)
    });
    worst.unwrap().into_iter().fold(0.0, f64::max)
}

/// The most left standing over the surface at places where `f` says to look, sampled 1 mm apart.
fn left(b: &Body, t: &Tool, path: &Toolpath, look: impl Fn(P2) -> bool) -> f64 {
    let c = Cutter::new(t, 0.0).unwrap();
    let line = Surface::new(b, false, Cutter::line(), 0.0).unwrap();
    let places: Vec<P3> = along(path).into_iter().filter(|(_, rapid)| !rapid).map(|(p, _)| p).collect();
    let spots: Vec<P2> = (1..40).flat_map(|i| (1..30).map(move |j| [f64::from(i) + 0.03, f64::from(j) + 0.04])).filter(|p| look(*p)).collect();
    assert!(!spots.is_empty());
    let over = each(spots.len(), |i| {
        let p = spots[i];
        let near = places.iter().map(|q| (hypot(q[0] - p[0], q[1] - p[1]), q[2])).filter(|(d, _)| *d <= c.radius());
        near.map(|(d, z)| z + c.height(d)).fold(f64::INFINITY, f64::min) - line.at(p)
    });
    over.unwrap().into_iter().fold(0.0, f64::max)
}

fn setting(strategy: Strategy) -> Surfacing {
    Surfacing { stepover: 0.8, stock_to_leave: 0.0, floor_to_leave: 0.0, ..Surfacing::new(strategy) }
}

/// The tool each strategy is tried with.
fn suited(s: Strategy) -> Tool {
    if s.clears() || s == Strategy::Flat { mill() } else { ball() }
}

#[test]
fn no_strategy_cuts_into_the_body() {
    let shapes = [("dome", body(land(dome), |_| false)), ("step", body(step(), |_| false))];
    for (name, b) in &shapes {
        for s in STRATEGIES.iter().copied() {
            let (op, t) = (setting(s), suited(s));
            match run(b, &op, &t) {
                Ok(path) => {
                    let g = gouge(b, &op, &t, &path);
                    assert!(g < 0.03, "{} cuts {g} mm into the {name}", s.id());
                    assert!(path.cut_length > 10.0, "{} on the {name}", s.id());
                }
                Err(e) => panic!("{} on the {name}: {e}", s.id()),
            }
        }
    }
}

#[test]
fn stock_left_is_left() {
    let b = body(land(dome), |_| false);
    for s in STRATEGIES.iter().copied() {
        let op = Surfacing { stock_to_leave: 0.4, floor_to_leave: 0.2, ..setting(s) };
        let t = suited(s);
        let path = run(&b, &op, &t).unwrap_or_else(|e| panic!("{}: {e}", s.id()));
        assert!(gouge(&b, &op, &t, &path) < 0.03, "{}", s.id());
    }
}

#[test]
fn passes_over_a_surface_leave_only_low_ridges() {
    let b = body(land(dome), |_| false);
    // Not in the corner round the dome, which a ball can't reach into.
    let reached = |p: P2| {
        let r = hypot(p[0] - 20.0, p[1] - 15.0);
        !(9.0..16.0).contains(&r)
    };
    for s in [
        Strategy::Parallel,
        Strategy::Scallop,
        Strategy::Spiral,
        Strategy::Radial,
        Strategy::MorphedSpiral,
        Strategy::Flow,
        Strategy::Geodesic,
        Strategy::SteepShallow,
    ] {
        let path = run(&b, &setting(s), &ball()).unwrap();
        let most = left(&b, &ball(), &path, reached);
        assert!(most < 0.12, "{} leaves {most}", s.id());
    }
    // The ones between two curves reach as far as the curves.
    let within = |p: P2| reached(p) && (4.0..36.0).contains(&p[0]) && (4.0..26.0).contains(&p[1]);
    for s in [Strategy::Blend, Strategy::Morph] {
        for across in [false, true] {
            let path = run(&b, &Surfacing { across, ..setting(s) }, &ball()).unwrap();
            let most = left(&b, &ball(), &path, within);
            assert!(most < 0.12, "{} across {across} leaves {most}", s.id());
        }
    }
}

#[test]
fn clearing_takes_every_layer_down_to_the_level_areas() {
    let b = body(step(), |_| false);
    for s in [Strategy::Adaptive3d, Strategy::Pocket3d] {
        let path = run(&b, &setting(s), &mill()).unwrap();
        let most = left(&b, &mill(), &path, |p| (p[0] - 20.0).abs() > 1.5);
        assert!(most < 0.01, "{} leaves {most}", s.id());
    }
    let path = run(&b, &setting(Strategy::Flat), &mill()).unwrap();
    assert!(left(&b, &mill(), &path, |p| (p[0] - 20.0).abs() > 1.5) < 0.01);
    assert_eq!(path.passes, 2, "one go at each of the two level areas");
}

#[test]
fn no_rapid_goes_below_the_stock_top() {
    let b = body(land(dome), |_| false);
    for s in STRATEGIES.iter().copied() {
        let path = run(&b, &setting(s), &suited(s)).unwrap();
        let mut at = f64::INFINITY;
        for m in &path.moves {
            let z = m.to()[2];
            if matches!(m, Move::Rapid { .. }) && !s.clears() {
                // Straight up is always free.
                assert!(z >= stock().max[2] - 1e-9 || z >= at, "{}", s.id());
            }
            at = z;
        }
    }
}

#[test]
fn walls_are_cut_layer_by_layer_and_a_ramp_never_rises() {
    let b = body(land(dome), |_| false);
    let stepdown = Stepdown { mode: StepMode::Depth, depth: 1.0, ..Stepdown::default() };
    let contour = run(&b, &Surfacing { stepdown, ..setting(Strategy::Contour3d) }, &ball()).unwrap();
    let mut last = f64::INFINITY;
    let mut heights = 0;
    for m in &contour.moves {
        if let Move::Line { to, .. } = m
            && (to[2] - last).abs() > 1e-6
            && to[2] < last
        {
            assert!(last - to[2] <= 1.0 + 1e-6 || last > 12.0, "from {last} to {}", to[2]);
            last = to[2];
            heights += 1;
        }
    }
    assert!(heights >= 12, "{heights}");
    let ramp = run(&b, &Surfacing { stepdown, ..setting(Strategy::Ramp) }, &ball()).unwrap();
    let cuts: Vec<f64> = ramp.moves.iter().filter(|m| matches!(m, Move::Line { .. })).map(|m| m.to()[2]).collect();
    assert!(cuts.windows(2).all(|w| w[1] <= w[0] + 1e-3), "it only ever sinks");
    assert!((cuts.last().unwrap()).abs() < 1e-6, "to the bottom");
}

#[test]
fn steep_and_shallow_slopes_are_kept_apart() {
    let b = body(land(dome), |_| false);
    let op = Surfacing { slope_from: 0.0, slope_to: 20.0, ..setting(Strategy::Parallel) };
    let path = run(&b, &op, &ball()).unwrap();
    let whole = run(&b, &setting(Strategy::Parallel), &ball()).unwrap();
    assert!(path.cut_length < 0.95 * whole.cut_length);
    // On the ball's way over the dome, 20° is this far from the middle.
    let edge = 15.0 * sin(20f64.to_radians());
    let cuts = along(&path).into_iter().filter(|(p, r)| !r && p[2] < 12.5 && p[2] > 4.5);
    let stray = cuts.filter(|(p, _)| hypot(p[0] - 20.0, p[1] - 15.0) > edge + 0.3).count();
    assert!(stray < along(&path).len() / 10, "{stray} places on the steep part");
}

#[test]
fn picked_faces_bound_the_passes() {
    let low = body(step(), |q| q.iter().all(|p| p[2] == 4.0));
    for s in [Strategy::Parallel, Strategy::Scallop, Strategy::Flat, Strategy::Geodesic, Strategy::Spiral] {
        let path = run(&low, &setting(s), &suited(s)).unwrap();
        let cuts: Vec<P3> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(|m| m.to()).filter(|p| p[2] < 12.0).collect();
        assert!(!cuts.is_empty());
        // Past the ends of the wall the cutter goes round its corners.
        let clear = |p: &P3| p[0] > 21.9 || !(0.0..=30.0).contains(&p[1]);
        assert!(cuts.iter().all(|p| clear(p) && p[2] > 4.0 - 1e-6 && (p[2] < 4.0 + 1e-6 || s == Strategy::Flat)), "{}", s.id());
    }
}

#[test]
fn a_pencil_cut_runs_along_the_inside_corner() {
    let b = body(step(), |_| false);
    let path = run(&b, &setting(Strategy::Pencil), &ball()).unwrap();
    let cuts: Vec<P3> = along(&path).into_iter().filter(|(p, r)| !r && (p[2] - 4.0).abs() < 1e-3).map(|(p, _)| p).collect();
    assert!(cuts.iter().all(|p| (p[0] - 22.0).abs() < 0.05), "a radius from the wall");
    let (lo, hi) = cuts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |b, p| (b.0.min(p[1]), b.1.max(p[1])));
    assert!(lo < 0.6 && hi > 29.4, "{lo} to {hi}");
    let wide = run(&b, &Surfacing { side_passes: 3, ..setting(Strategy::Pencil) }, &ball()).unwrap();
    assert!(wide.cut_length > 2.0 * path.cut_length);
}

#[test]
fn corners_are_cut_only_where_the_larger_tool_left_some() {
    let b = body(step(), |_| false);
    let op = Surfacing { previous_diameter: 12.0, stepover: 0.4, ..setting(Strategy::Corner) };
    let path = run(&b, &op, &ball()).unwrap();
    for (p, _) in along(&path).into_iter().filter(|(p, r)| !r && (p[2] - 4.0).abs() < 1e-3) {
        assert!((21.9..27.0).contains(&p[0]), "{p:?}");
    }
    assert!(run(&b, &Surfacing { previous_diameter: 3.0, ..op }, &ball()).is_err());
}

#[test]
fn corner_passes_stay_at_the_foot_of_a_round_wall() {
    let rim = |i: i32, z: f64| {
        let turn = f64::from(i) / 48.0 * TAU;
        [20.0 + 8.0 * cos(turn), 15.0 + 8.0 * sin(turn), z]
    };
    let mut quads = land(|_, _| 4.0);
    for i in 0..48 {
        quads.push([rim(i, 4.0), rim(i + 1, 4.0), rim(i + 1, 12.0), rim(i, 12.0)]);
        quads.push([rim(i, 12.0), rim(i + 1, 12.0), [20.0, 15.0, 12.0], [20.0, 15.0, 12.0]]);
    }
    let b = body(quads, |_| false);
    let op = Surfacing { previous_diameter: 12.0, ..setting(Strategy::Corner) };
    let path = run(&b, &op, &ball()).unwrap();
    let places = along(&path);
    let sideways = places.windows(2).filter(|w| !w[1].1 && hypot(w[1].0[0] - w[0].0[0], w[1].0[1] - w[0].0[1]) > 1e-6);
    let highest = sideways.map(|w| w[1].0[2]).fold(0.0, f64::max);
    assert!((4.0..6.5).contains(&highest), "{highest}");
}

#[test]
fn rings_are_not_joined_across_a_corner() {
    // A block with a strip round it no wider than the cutter's radius: at its corners the strip
    // leaves four specks, each with an arc the straight way back would cross.
    let b = body(step(), |_| false);
    let t = mill();
    let (min, max) = b.bounds();
    let r = t.diameter / 2.0;
    let round = Bounds { min: [min[0] - r, min[1] - r, min[2]], max: [max[0] + r, max[1] + r, max[2] + 1.0] };
    let op = Surfacing { stepover: 1.6, ..setting(Strategy::Pocket3d) };
    let path = surfacing(&b, &[], &[], &op, &t, &round).unwrap();
    assert!(gouge(&b, &op, &t, &path) < 0.02);
}

#[test]
fn picked_edges_that_meet_make_one_curve() {
    let runs =
        [curve(&[[0.0, 0.0], [5.0, 0.0]]), curve(&[[9.0, 9.0], [9.0, 5.0]]), curve(&[[5.0, 5.0], [5.0, 0.0]]), curve(&[[5.0, 5.0], [0.0, 0.0]])];
    let made = curves(&runs);
    assert_eq!(made.iter().map(|l| (l.points.len(), l.closed)).collect::<Vec<_>>(), [(3, true), (2, false)]);
}

#[test]
fn projected_curves_are_cut_to_their_depth() {
    let b = body(land(dome), |_| false);
    let stepdown = Stepdown { mode: StepMode::Passes, passes: 2, ..Stepdown::default() };
    let op = Surfacing { depth: 0.5, stepdown, ..setting(Strategy::Project) };
    let path = run(&b, &op, &ball()).unwrap();
    assert_eq!(path.passes, 2);
    let low = path.moves.iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    assert!((low - 3.5).abs() < 1e-6, "{low}");
    assert!(surfacing(&b, &[], &[], &op, &ball(), &stock()).is_err(), "nothing picked");
}

#[test]
fn unusable_input_is_refused_not_a_crash() {
    let b = body(step(), |_| false);
    for s in STRATEGIES.iter().copied() {
        let t = suited(s);
        for bad in [
            Surfacing { stepover: f64::NAN, ..setting(s) },
            Surfacing { stepover: 1e-9, ..setting(s) },
            Surfacing { stock_to_leave: f64::INFINITY, ..setting(s) },
            Surfacing { slope_from: 50.0, slope_to: 10.0, ..setting(s) },
            Surfacing { tolerance: 0.0, ..setting(s) },
            Surfacing { side_passes: u32::MAX, ..setting(s) },
        ] {
            assert!(run(&b, &bad, &t).is_err(), "{} {bad:?}", s.id());
        }
        // Odd but allowed: an answer or a refusal, never a crash.
        for odd in [
            Surfacing { own_centre: true, centre_x: 9e4, inner_radius: 9e3, ..setting(s) },
            Surfacing { bottom_offset: 50.0, ..setting(s) },
            Surfacing { stock_to_leave: 9.0, stepover: 50.0, ..setting(s) },
        ] {
            let _ = run(&b, &odd, &t);
        }
        assert!(surfacing(&Body::default(), &[], &[], &setting(s), &t, &stock()).is_err());
        let _ = surfacing(
            &b,
            &[curve(&[[5.0, 5.0]]), curve(&[[5.0, 5.0], [5.0, 5.0]])],
            &[Flow { rows: vec![vec![[0.0; 3]; 2]; 2] }],
            &setting(s),
            &t,
            &stock(),
        );
        assert!(
            surfacing(&b, &two_curves(), &flow(dome), &setting(s), &Tool { stickout: 5.0, flute_length: 4.0, ..t }, &stock()).is_err(),
            "{} deeper than the tool",
            s.id()
        );
    }
}

#[test]
fn a_3d_finishing_pass_follows_roughing_that_leaves_the_amount() {
    use crate::operation::Finishing;
    let b = body(land(dome), |_| false);
    for s in STRATEGIES.iter().copied().filter(|s| s.finishes()) {
        let op = Surfacing { finishing: Finishing { on: true, amount: 0.5 }, ..setting(s) };
        let t = suited(s);
        let path = run(&b, &op, &t).unwrap_or_else(|e| panic!("{}: {e}", s.id()));
        assert!(gouge(&b, &op, &t, &path) < 0.03, "{}", s.id());
        // The roughing is what the same operation cuts leaving that much.
        let rough = run(&b, &Surfacing { stock_to_leave: 0.5, floor_to_leave: 0.5, ..setting(s) }, &t).unwrap();
        assert_eq!(path.moves.get(..rough.moves.len()), Some(rough.moves.as_slice()), "{}", s.id());
        assert_eq!(path.passes, rough.passes + 1);
        let last = Toolpath { moves: path.moves[rough.moves.len()..].to_vec(), ..Toolpath::default() };
        let low = |p: &Toolpath| left(&b, &t, p, |q| hypot(q[0] - 20.0, q[1] - 15.0) < 3.0);
        if s != Strategy::Flat && s != Strategy::Contour3d && s != Strategy::Ramp {
            assert!(low(&last) < 0.12 && low(&rough) > 0.3, "{}: {} then {}", s.id(), low(&rough), low(&last));
        }
    }
}
