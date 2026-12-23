use super::*;
use crate::tools::Library;

fn tool(shape: Shape, diameter: f64, flutes: f64) -> Tool {
    let mut t = Library::starter().tools.first().cloned().expect("starter tool");
    t.shape = shape;
    t.diameter = diameter;
    t.flute_length = flutes;
    t
}

fn stock() -> Bounds {
    Bounds { min: [0.0, 0.0, 0.0], max: [40.0, 20.0, 10.0] }
}

fn feed(to: [f64; 3]) -> (usize, Move) {
    (0, Move::Line { to, feed: 600.0 })
}

fn rapid(to: [f64; 3]) -> (usize, Move) {
    (0, Move::Rapid { to })
}

fn run(t: &Tool, moves: &[(usize, Move)]) -> Simulation {
    let mut sim = Simulation::new(&stock(), &[t], moves, 200_000).expect("simulates");
    sim.run_to(f64::INFINITY);
    sim
}

fn height(sim: &Simulation, x: f64, y: f64) -> f64 {
    sim.height_at(x, y).expect("over the stock")
}

/// A groove along X at y = 10, its floor at z.
fn groove(z: f64) -> Vec<(usize, Move)> {
    vec![rapid([5.0, 10.0, 15.0]), feed([5.0, 10.0, z]), feed([35.0, 10.0, z]), feed([35.0, 10.0, 15.0])]
}

#[test]
fn a_flat_end_mill_cuts_a_square_groove_and_counts_its_volume() {
    let t = tool(Shape::FlatEndMill, 6.0, 20.0);
    let sim = run(&t, &groove(7.0));
    let h = sim.cell();
    assert!((height(&sim, 20.0, 10.0) - 7.0).abs() < 1e-4);
    assert!((height(&sim, 20.0, 12.9 - h) - 7.0).abs() < 1e-4, "the full width is cut");
    assert!((height(&sim, 20.0, 13.0 + h) - 10.0).abs() < 1e-4, "nothing beyond it");
    assert!((height(&sim, 2.0 - h, 10.0) - 10.0).abs() < 1e-4);
    // 30 mm long, 6 wide, 3 deep, plus two half discs.
    let expect = 3.0 * (30.0 * 6.0 + std::f64::consts::PI * 9.0);
    assert!((sim.removed() - expect).abs() < expect * 0.03, "{} vs {expect}", sim.removed());
    assert_eq!(sim.warnings().1, 0);
}

#[test]
fn a_ball_end_mill_leaves_a_round_groove() {
    let t = tool(Shape::BallEndMill, 6.0, 20.0);
    let sim = run(&t, &groove(7.0));
    for d in [0.0, 1.0, 2.0, 2.5] {
        let expect = 7.0 + 3.0 - sqrt(9.0 - d * d);
        let got = height(&sim, 20.0, 10.0 + d);
        // A column's centre is up to half a cell from where it is asked about.
        assert!((got - expect).abs() < 0.05 + sim.cell(), "at {d}: {got} vs {expect}");
    }
}

#[test]
fn a_v_bit_plunge_leaves_a_cone() {
    let t = tool(Shape::VBit { tip_angle: 90.0, tip_diameter: 0.0 }, 10.0, 20.0);
    let sim = run(&t, &[rapid([20.0, 10.0, 15.0]), feed([20.0, 10.0, 7.0]), feed([20.0, 10.0, 15.0])]);
    // 90°: the cone rises one mm per mm out.
    for d in [0.0, 1.0, 2.0] {
        let got = height(&sim, 20.0 + d, 10.0);
        assert!((got - (7.0 + d)).abs() < 2.0 * sim.cell(), "at {d}: {got}");
    }
    assert!((height(&sim, 24.0, 10.0) - 10.0).abs() < 1e-4, "the cone meets the top 3 mm out");
}

#[test]
fn a_rapid_through_the_stock_is_reported() {
    let t = tool(Shape::FlatEndMill, 6.0, 20.0);
    let mut moves = groove(7.0);
    moves.push(rapid([20.0, 3.0, 8.0]));
    let sim = run(&t, &moves);
    let (warnings, count) = sim.warnings();
    assert_eq!(count, 1, "{warnings:?}");
    assert_eq!(warnings.first().map(|w| w.kind), Some(WarningKind::RapidIntoStock));
    assert!(warnings.first().is_some_and(|w| (w.depth - 2.0).abs() < 1e-3));
    // Rapids over the stock, or down into the cut groove, are fine.
    let sim = run(
        &t,
        &[
            rapid([5.0, 10.0, 15.0]),
            feed([5.0, 10.0, 7.0]),
            feed([35.0, 10.0, 7.0]),
            rapid([35.0, 10.0, 15.0]),
            rapid([20.0, 10.0, 15.0]),
            rapid([20.0, 10.0, 7.5]),
        ],
    );
    assert_eq!(sim.warnings().1, 0, "{:?}", sim.warnings().0);
}

#[test]
fn material_above_the_flutes_is_reported() {
    let t = tool(Shape::FlatEndMill, 6.0, 2.0);
    let sim = run(&t, &groove(5.0));
    let (warnings, count) = sim.warnings();
    assert!(count >= 1);
    assert!(warnings.iter().all(|w| w.kind == WarningKind::AboveFlutes));
    assert!(warnings.first().is_some_and(|w| (w.depth - 3.0).abs() < 1e-3), "{warnings:?}");
    // In steps no deeper than the flutes, it's fine.
    let mut steps = vec![rapid([5.0, 10.0, 15.0])];
    for z in [8.5, 7.0, 5.5, 5.0] {
        steps.extend([feed([5.0, 10.0, z]), feed([35.0, 10.0, z]), feed([35.0, 10.0, 15.0]), rapid([5.0, 10.0, 15.0])]);
    }
    assert_eq!(run(&t, &steps).warnings().1, 0);
}

#[test]
fn a_ramp_cuts_down_to_its_line() {
    let t = tool(Shape::FlatEndMill, 4.0, 20.0);
    let sim = run(&t, &[rapid([5.0, 10.0, 10.0]), feed([35.0, 10.0, 7.0])]);
    // Halfway along, the tip was 1.5 mm down.
    let got = height(&sim, 20.0, 10.0);
    assert!((got - 8.5).abs() < 0.1 + 2.0 * sim.cell(), "{got}");
}

#[test]
fn a_helix_cuts_a_round_hole() {
    let t = tool(Shape::FlatEndMill, 4.0, 20.0);
    let mut moves = vec![rapid([24.0, 10.0, 11.0])];
    // Down a mm a turn to z 7, then a level turn there.
    for (half, end) in [(9.5, 9.0), (8.5, 8.0), (7.5, 7.0), (7.0, 7.0)] {
        moves.push((0, Move::Arc { to: [16.0, 10.0, half], centre: [20.0, 10.0], anticlockwise: true, feed: 400.0 }));
        moves.push((0, Move::Arc { to: [24.0, 10.0, end], centre: [20.0, 10.0], anticlockwise: true, feed: 400.0 }));
    }
    let sim = run(&t, &moves);
    // Radius 4 path, 2 mm cutter: a ring from 2 to 6 mm out is cut to z 7; the core stays.
    assert!((height(&sim, 20.0, 10.0 + 4.0) - 7.0).abs() < 1e-3);
    assert!((height(&sim, 20.0, 10.0) - 10.0).abs() < 1e-3);
    assert!((height(&sim, 20.0 + 6.5, 10.0) - 10.0).abs() < 1e-3);
}

#[test]
fn replaying_in_steps_matches_replaying_at_once() {
    let t = tool(Shape::BallEndMill, 6.0, 20.0);
    let moves = [rapid([5.0, 5.0, 12.0]), feed([5.0, 5.0, 8.0]), feed([35.0, 15.0, 6.0]), feed([10.0, 15.0, 7.0]), feed([10.0, 15.0, 12.0])];
    let whole = run(&t, &moves);
    let mut stepped = Simulation::new(&stock(), &[&t], &moves, 200_000).expect("simulates");
    let total = stepped.total_minutes();
    assert!(total > 0.0);
    for k in 1..=37 {
        stepped.run_to(total * k as f64 / 37.0);
    }
    let (a, b) = (stepped.heights(1000), whole.heights(1000));
    assert_eq!((a.nx, a.ny), (b.nx, b.ny));
    assert!(a.z.iter().zip(&b.z).all(|(x, y)| (x - y).abs() < 1e-5));
    assert!((stepped.removed() - whole.removed()).abs() < 1e-6 * whole.removed());
    // Part way, the tip is part way.
    let mut half = Simulation::new(&stock(), &[&t], &moves, 200_000).expect("simulates");
    half.run_to(total / 2.0);
    assert!((half.minutes() - total / 2.0).abs() < 1e-12);
    assert!(half.removed() > 0.0 && half.removed() < whole.removed());
}

#[test]
fn going_back_shows_what_replaying_to_there_shows() {
    let t = tool(Shape::BallEndMill, 6.0, 20.0);
    let mut moves = vec![rapid([5.0, 5.0, 12.0])];
    for k in 0..40 {
        let y = 3.0 + 0.35 * f64::from(k);
        moves.push(feed([5.0, y, 7.0]));
        moves.push(feed([35.0, y, 6.0]));
    }
    let mut sim = run(&t, &moves);
    let total = sim.total_minutes();
    assert!(sim.snapshots.len() > 10, "{}", sim.snapshots.len());
    for share in [0.9, 0.31, 0.6, 0.0, 1.0, 0.02] {
        sim.seek(total * share);
        let mut plain = Simulation::new(&stock(), &[&t], &moves, 200_000).expect("simulates");
        plain.run_to(total * share);
        assert!((sim.minutes() - plain.minutes()).abs() < 1e-12);
        assert!(sim.top.iter().zip(&plain.top).all(|(a, b)| (a - b).abs() < 1e-5), "at {share}");
        assert!((sim.removed() - plain.removed()).abs() < 1e-6 * plain.removed().max(1.0));
    }
    sim.seek(f64::NAN);
    assert_eq!(sim.minutes(), total, "not a number means the end");
}

#[test]
fn problems_are_timed_where_they_start() {
    let t = tool(Shape::FlatEndMill, 2.0, 20.0);
    let mut moves = groove(5.0);
    // Back along y = 3 at the rapid rate, 1 mm into the stock.
    moves.extend([rapid([39.0, 3.0, 15.0]), rapid([39.0, 3.0, 9.0]), rapid([1.0, 3.0, 9.0])]);
    let sim = run(&t, &moves);
    // Designed: the groove only 4 deep from x = 25 on.
    let slot = |x: f64, y: f64| Some(if distance_squared([x, y], [5.0, 10.0], [35.0, 10.0]) > 1.0 || x > 25.0 { 6.0 } else { 5.0 });
    let tops = design(&sim, 200, slot);
    let found = sim.problems(200, &tops).expect("finds");
    assert_eq!(found.len(), 2, "{found:?}");
    let (gouge, crash) = (found[0], found[1]);
    assert_eq!((gouge.kind, crash.kind), (WarningKind::Gouge, WarningKind::RapidIntoStock));
    assert!((gouge.at[0] - 25.0).abs() < 0.5 && (gouge.depth - 1.0).abs() < 1e-3, "{gouge:?}");
    assert!((crash.depth - 1.0).abs() < 1e-3, "{crash:?}");
    // Replayed to the mark, the gouge is there; a little before it, it is not.
    for (minutes, there) in [(gouge.minutes, true), (gouge.minutes - 0.002, false)] {
        let mut at = sim.clone();
        at.seek(minutes);
        assert_eq!(at.check(200, &tops).expect("checks").gouge_area > 0.0, there);
    }
    let mut at = sim.clone();
    at.seek(crash.minutes);
    assert_eq!(at.warnings().1, 1, "replayed to the mark, the crash is reported");
    // A clean job has none, and a design of the wrong size is refused.
    let clean = run(&t, &groove(5.0));
    assert!(clean.problems(200, &vec![Some(5.0); tops.len()]).expect("finds").is_empty());
    assert!(clean.problems(200, &[]).is_err());
}

#[test]
fn the_drawing_shows_the_lowest_column_it_covers() {
    let t = tool(Shape::FlatEndMill, 1.0, 20.0);
    let sim = run(&t, &[rapid([20.0, 10.0, 15.0]), feed([20.0, 10.0, 4.0])]);
    let map = sim.heights(20);
    assert!(map.nx <= 20 && map.ny <= 20);
    assert_eq!(map.z.len(), map.nx * map.ny);
    let low = map.z.iter().copied().fold(f32::INFINITY, f32::min);
    assert!((f64::from(low) - 4.0).abs() < 1e-4, "{low}");
}

/// The design's top at each check point, from `top(x, y)`.
fn design(sim: &Simulation, side: usize, top: impl Fn(f64, f64) -> Option<f64>) -> Vec<Option<f64>> {
    sim.check_points(side).into_iter().map(|[x, y]| top(x, y)).collect()
}

#[test]
fn a_groove_cut_just_as_designed_checks_clean() {
    let t = tool(Shape::FlatEndMill, 2.0, 20.0);
    let sim = run(&t, &groove(5.0));
    // The design is the groove itself: its walls fall between columns, which must not count.
    let slot = |x: f64, y: f64| Some(if distance_squared([x, y], [5.0, 10.0], [35.0, 10.0]) <= 1.0 { 5.0 } else { 10.0 });
    let check = sim.check(200, &design(&sim, 200, slot)).expect("checks");
    assert_eq!((check.nx, check.ny), (sim.heights(200).nx, sim.heights(200).ny));
    assert_eq!(check.gouge_area, 0.0);
    assert_eq!(check.left_area, 0.0);
    assert!((check.part_area - 800.0).abs() < 4.0, "{}", check.part_area);
    assert!(check.class.iter().all(|c| *c == Check::Ok));
}

#[test]
fn the_check_finds_gouges_and_stock_left_above_the_design() {
    let t = tool(Shape::FlatEndMill, 2.0, 20.0);
    let sim = run(&t, &groove(5.0));
    // Designed: a slot 6 deep and 3 wide along the groove, and no part past x = 38.
    let top = |x: f64, y: f64| (x < 38.0).then(|| if (8.5..=11.5).contains(&y) && (5.0..=35.0).contains(&x) { 4.0 } else { 10.0 });
    let check = sim.check(200, &design(&sim, 200, top)).expect("checks");
    // The groove floor is 1 mm above the slot's: stock left all along it, nowhere gouged
    // except the cutter's round ends, which run past the slot's square ones.
    assert!((check.left_depth - 6.0).abs() < 1e-3, "{}", check.left_depth);
    assert!(check.left_area > 30.0 * 3.0 * 0.9, "{}", check.left_area);
    assert!((check.gouge_depth - 5.0).abs() < 1e-3, "{}", check.gouge_depth);
    assert!(check.gouge_area > 1.0 && check.gouge_area < 4.0, "{}", check.gouge_area);
    assert!((check.part_area - 38.0 * 20.0).abs() < 4.0, "{}", check.part_area);
    assert!(check.class.contains(&Check::Outside));
    // Every column coloured as stock left is drawn above the design (none at a wall's foot).
    let (shown, tops) = (sim.heights(200), design(&sim, 200, top));
    for ((class, z), want) in check.class.iter().zip(&shown.z).zip(&tops) {
        if *class == Check::Left {
            assert!(f64::from(*z) > want.unwrap_or(f64::INFINITY) + CHECK_TOLERANCE);
        }
    }
    // At the start, before any cut, all the slot is stock left.
    let fresh = Simulation::new(&stock(), &[&t], &groove(5.0), 200_000).expect("simulates");
    let check = fresh.check(200, &design(&fresh, 200, top)).expect("checks");
    assert_eq!(check.gouge_area, 0.0);
    assert!((check.left_depth - 6.0).abs() < 1e-3);
    // The wrong number of heights is refused.
    assert!(fresh.check(200, &[Some(1.0)]).is_err());
}

#[test]
fn posted_contour_pocket_adaptive_and_drilling_cut_cleanly() {
    use crate::operation::{Adaptive, Contour, Drill, Pocket};
    use crate::post::{PostInput, PostOperation, grbl};
    use crate::profile::{Hole, Profile, Vertex};
    use crate::toolpath::{adaptive, contour, drill, pocket};
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64, z: f64| {
        let v = |x, y| Vertex { x, y, bulge: 0.0 };
        Profile { z, vertices: vec![v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1)] }
    };
    let kit = Library::starter().tools;
    let small = kit.first().cloned().expect("3.175 mm end mill");
    let six = kit.iter().find(|t| t.diameter == 6.0).cloned().expect("6 mm end mill");
    let twist = kit.iter().find(|t| matches!(t.shape, Shape::Drill { .. })).cloned().expect("drill");
    // Stock 70 × 50 × 10, top at z 10.
    let stock = Bounds { min: [0.0, 0.0, 0.0], max: [70.0, 50.0, 10.0] };
    let top = 10.0;
    let paths = [
        pocket(&rect(8.0, 8.0, 28.0, 28.0, 6.0), &[], &Pocket::default(), &small, top).expect("pocket"),
        adaptive(&rect(34.0, 6.0, 62.0, 30.0, 4.0), &[], &Adaptive::default(), &six, top).expect("adaptive"),
        drill(&[Hole { x: 18.0, y: 40.0, radius: 2.5, top, bottom: 3.0 }], &Drill::default(), &small, top).expect("bore"),
        drill(&[Hole { x: 45.0, y: 41.0, radius: twist.diameter / 2.0, top, bottom: 5.0 }], &Drill::default(), &twist, top).expect("drill"),
        contour(&rect(4.0, 4.0, 66.0, 46.0, 2.0), &Contour::default(), &six, top).expect("contour"),
    ];
    let tools = [&small, &six, &small, &twist, &six];
    let ops: Vec<PostOperation> =
        paths.iter().zip(tools).enumerate().map(|(i, (path, tool))| PostOperation { name: ["a", "b", "c", "d", "e"][i], tool, path }).collect();
    let program = grbl(&PostInput {
        title: "test",
        zero_notes: &[],
        origin: [0.0, 0.0, top],
        turn: crate::Turn::XPlus,
        work_offset: 54,
        safe_z: top + 5.0,
        operations: &ops,
    })
    .expect("posts");
    assert!(program.moves.iter().any(|(op, _)| *op == 4), "every operation's motions are recorded");
    let mut sim = Simulation::new(&stock, &tools, &program.moves, 0).expect("simulates");
    sim.run_to(f64::INFINITY);
    let (warnings, count) = sim.warnings();
    assert_eq!(count, 0, "{warnings:?}");
    let at = |x, y| height(&sim, x, y);
    assert!((at(18.0, 18.0) - 6.0).abs() < 1e-3, "pocket floor {}", at(18.0, 18.0));
    assert!((at(48.0, 18.0) - 4.0).abs() < 1e-3, "adaptive floor {}", at(48.0, 18.0));
    assert!((at(18.0 + 1.8, 40.0) - 3.0).abs() < 1e-3, "bored hole floor {}", at(19.8, 40.0));
    // The drill point is a cone: the nearest column centre is up to half a cell off its tip.
    assert!(at(45.0, 41.0) < 5.0 + sim.cell(), "drilled hole {}", at(45.0, 41.0));
    assert!((at(2.0, 25.0) - 2.0).abs() < 1e-3, "outside the contour {}", at(2.0, 25.0));
    assert!((at(31.0, 40.0) - top).abs() < 1e-3, "between the cuts, untouched");
    // The posted time and the simulated time agree with the toolpaths' own estimates,
    // give or take the moves the post adds between operations.
    let estimate: f64 = paths.iter().map(|p| p.minutes).sum();
    assert!((sim.total_minutes() - estimate).abs() < 0.1 * estimate, "{} vs {estimate}", sim.total_minutes());
}

#[test]
fn hostile_input_is_refused_not_panicked_on() {
    let t = tool(Shape::FlatEndMill, 6.0, 20.0);
    let good = groove(7.0);
    assert!(Simulation::new(&Bounds { min: [0.0; 3], max: [0.0, 10.0, 5.0] }, &[&t], &good, 0).is_err());
    assert!(Simulation::new(&stock(), &[&t], &[], 0).is_err());
    assert!(Simulation::new(&stock(), &[], &good, 0).is_err(), "a move with no tool");
    assert!(Simulation::new(&stock(), &[&t], &[rapid([0.0; 3]), feed([f64::NAN, 0.0, 0.0])], 0).is_err());
    assert!(Simulation::new(&stock(), &[&t], &[rapid([0.0; 3]), (0, Move::Line { to: [1.0, 1.0, 1.0], feed: 0.0 })], 0).is_err());
    let mut bad = t.clone();
    bad.diameter = f64::NAN;
    assert!(Simulation::new(&stock(), &[&bad], &good, 0).is_err());
    // Far outside the stock, and silly times, are harmless.
    let mut sim = Simulation::new(&stock(), &[&t], &[rapid([-500.0, -500.0, 5.0]), feed([900.0, 900.0, -50.0])], usize::MAX).expect("simulates");
    for m in [f64::NAN, -1.0, f64::INFINITY, 1e300] {
        sim.run_to(m);
    }
    assert!(sim.heights(0).z.iter().all(|z| z.is_finite()));
}
