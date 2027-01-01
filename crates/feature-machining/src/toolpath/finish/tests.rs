use super::*;
use crate::operation::{Adaptive, Bore, Circular, Entry, FaceRef, Facing, Finishing, Leads, LiftTo, Linking, Slot, StepMode};
use crate::profile::Vertex;
use crate::setup::Bounds;
use crate::sim::Simulation;
use crate::toolpath::{adaptive, bore, circular, contour, drill, facing, linked, pocket, slot};
use crate::tools::Library;

const TOP: f64 = 10.0;
const FLOOR: f64 = 2.0;
const AMOUNT: f64 = 0.2;

fn tool() -> Tool {
    Library::starter().tool(2).cloned().expect("the 6 mm end mill")
}

fn v(x: f64, y: f64, bulge: f64) -> Vertex {
    Vertex { x, y, bulge }
}

fn rect(a: [f64; 2], b: [f64; 2]) -> Profile {
    Profile { z: FLOOR, vertices: vec![v(a[0], a[1], 0.0), v(b[0], a[1], 0.0), v(b[0], b[1], 0.0), v(a[0], b[1], 0.0)] }
}

fn outer() -> Profile {
    rect([20.0, 20.0], [60.0, 50.0])
}

fn on() -> Finishing {
    Finishing { on: true, amount: AMOUNT }
}

fn leads() -> Leads {
    Leads { on: true, radius: 2.0 }
}

fn picked() -> Vec<FaceRef> {
    vec![FaceRef { body: "B".into(), ..FaceRef::default() }]
}

fn simulate(path: &Toolpath, t: &Tool) -> Simulation {
    let stock = Bounds { min: [0.0, 0.0, 0.0], max: [80.0, 70.0, TOP] };
    let moves: Vec<_> = path.moves.iter().map(|m| (0, *m)).collect();
    let mut sim = Simulation::new(&stock, &[t], &moves, 1_000_000).expect("simulates");
    sim.run_to(f64::INFINITY);
    assert_eq!(sim.warnings().1, 0, "{:?}", sim.warnings().0);
    sim
}

/// Heights all over the stock, 0.7 mm apart.
fn tops(path: &Toolpath, t: &Tool) -> Vec<([f64; 2], f64)> {
    let sim = simulate(path, t);
    (1..113)
        .flat_map(|i| (1..99).map(move |j| [f64::from(i) * 0.7, f64::from(j) * 0.7]))
        .filter_map(|p| sim.height_at(p[0], p[1]).map(|z| (p, z)))
        .collect()
}

/// How far from the walls of `outlines` the middle of a move's end is.
fn away(outlines: &[Vec<Seg>], m: &Move) -> f64 {
    let [x, y, _] = m.to();
    outlines.iter().filter_map(|o| nearest(o, [x, y])).map(|(_, d)| d).fold(f64::INFINITY, f64::min)
}

/// Checks that everything up to the last pass keeps `AMOUNT` off the walls (and off the floor when
/// `floor`), and that the last pass is all at the bottom and does reach the finished size.
fn roughs_then_finishes(name: &str, path: &Toolpath, outlines: &[Vec<Seg>], r: f64, floor: bool) {
    let cuts: Vec<&Move> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).collect();
    let past = |m: &Move| away(outlines, m) < r + AMOUNT - 1e-6 || (floor && m.to()[2] < FLOOR + AMOUNT - 1e-6);
    let first = cuts.iter().position(|m| past(m)).unwrap_or_else(|| panic!("{name}: never finished"));
    assert!(first > 4, "{name}: nothing roughed");
    for m in &cuts[first..] {
        assert!((m.to()[2] - FLOOR).abs() < 1e-6, "{name}: the last pass is cut at {}", m.to()[2]);
    }
    let least = cuts.iter().map(|m| away(outlines, m)).fold(f64::INFINITY, f64::min);
    assert!((least - r).abs() < 2e-3, "{name}: ends up {least} from the wall");
    let lowest = cuts[..first].iter().map(|m| m.to()[2]).fold(f64::INFINITY, f64::min);
    assert!((lowest - if floor { FLOOR + AMOUNT } else { FLOOR }).abs() < 1e-6, "{name}: roughed down to {lowest}");
}

fn same_result(name: &str, with: &Toolpath, without: &Toolpath, t: &Tool, beside: impl Fn([f64; 2]) -> bool) {
    let off: Vec<_> = tops(with, t).into_iter().zip(tops(without, t)).filter(|((p, a), (_, b))| !beside(*p) && (a - b).abs() > 1e-3).collect();
    assert!(off.is_empty(), "{name}: {} places differ, such as {:?}", off.len(), off.first());
}

fn outlines(all: &[&Profile]) -> Vec<Vec<Seg>> {
    all.iter().map(|p| segs_of(&p.anticlockwise_pline())).collect()
}

#[test]
fn a_contour_leaves_the_finish_amount_then_goes_round_once_at_full_depth() {
    let t = tool();
    let p = outer();
    for side in [Side::Outside, Side::Inside] {
        for direction in [Direction::Climb, Direction::Conventional] {
            for lead in [Leads::default(), leads()] {
                let name = format!("{side:?} {direction:?} {}", lead.on);
                let plain = Contour { side, direction, ..Contour::default() };
                let c = Contour { finishing: on(), leads: lead, ..plain.clone() };
                let path = contour(&p, &c, &t, TOP).expect("cuts");
                let before = contour(&p, &plain, &t, TOP).expect("cuts");
                assert_eq!(path.passes, before.passes + 1);
                roughs_then_finishes(&name, &path, &outlines(&[&p]), 3.0, false);
                // The slot round it is wider by what the roughing kept off and the leads; the part isn't.
                let inside = |q: [f64; 2]| q[0] > 20.0 && q[0] < 60.0 && q[1] > 20.0 && q[1] < 50.0;
                same_result(&name, &path, &before, &t, |q| inside(q) == (side == Side::Inside));
                // Once at depth it goes straight on to the finishing pass.
                let rapids = |p: &Toolpath| p.moves.iter().filter(|m| matches!(m, Move::Rapid { .. })).count();
                assert_eq!(rapids(&path), rapids(&before), "{name}");
            }
        }
    }
}

#[test]
fn leads_meet_the_wall_smoothly_and_only_where_there_is_room() {
    let t = tool();
    let p = outer();
    for side in [Side::Outside, Side::Inside] {
        for direction in [Direction::Climb, Direction::Conventional] {
            let path = contour(&p, &Contour { side, direction, leads: leads(), ..Contour::default() }, &t, TOP).expect("cuts");
            // Every plunge is a lead's radius off the path the cutter runs on.
            let mut at = [0.0_f64; 3];
            let mut plunges = 0;
            for m in &path.moves {
                let to = m.to();
                if matches!(m, Move::Line { .. }) && hypot(to[0] - at[0], to[1] - at[1]) < 1e-9 && to[2] < at[2] - 1e-9 {
                    // Off a corner it is a little further from the part.
                    assert!((5.0 - 1e-3..5.4).contains(&away(&outlines(&[&p]), m)), "{side:?} {direction:?}: {to:?}");
                    plunges += 1;
                }
                at = to;
            }
            assert_eq!(plunges, path.passes);
        }
    }
    // A hole with 0.4 mm to spare has room for a small one only, and one with none still cuts.
    for (gap, size) in [(0.4, true), (0.05, false)] {
        let hole = rect([20.0, 20.0], [26.0 + 2.0 * gap, 26.0 + 2.0 * gap]);
        let path = contour(&hole, &Contour { side: Side::Inside, leads: leads(), ..Contour::default() }, &t, TOP).expect("cuts");
        assert_eq!(path.moves.iter().any(|m| matches!(m, Move::Arc { .. })), size);
        for (q, z) in tops(&path, &t) {
            let outside = q[0] < 20.0 || q[1] < 20.0 || q[0] > hole.vertices[2].x || q[1] > hole.vertices[2].y;
            assert!(!outside || z == TOP, "cut into the wall at {q:?}");
        }
    }
}

#[test]
fn holding_tabs_stand_through_the_finishing_pass() {
    let t = tool();
    let p = outer();
    for shape in [TabShape::Rectangular, TabShape::Triangular] {
        for spots in [None, Some(vec![[30.0, 20.0, FLOOR], [60.0, 41.0, FLOOR], [33.0, 50.0, FLOOR]])] {
            for lead in [Leads::default(), leads()] {
                let tabs = Tabs { count: 3, width: 6.0, height: 2.0, shape };
                let c = Contour { tabs, tab_spots: spots.clone(), leads: lead, ..Contour::default() };
                let standing = |c: &Contour| {
                    let sim = simulate(&contour(&p, c, &t, TOP).expect("cuts"), &t);
                    // Just outside the finished wall, all the way round.
                    let round = (0..400).map(f64::from).map(|k| k * 0.35);
                    let at = |d: f64| match d {
                        d if d < 40.0 => [20.0 + d, 19.5],
                        d if d < 70.0 => [60.5, 20.0 + d - 40.0],
                        d if d < 110.0 => [60.0 - (d - 70.0), 50.5],
                        d => [19.5, 50.0 - (d - 110.0)],
                    };
                    round.map(at).filter_map(|q| sim.height_at(q[0], q[1])).collect::<Vec<_>>()
                };
                let with = standing(&Contour { finishing: on(), ..c.clone() });
                let without = standing(&Contour { leads: Leads::default(), ..c.clone() });
                let high = |all: &[f64]| all.iter().filter(|z| **z > FLOOR + 0.5).count() as f64 * 0.35;
                assert!(high(&without) > 5.0, "there are tabs to start with");
                assert!((high(&with) - high(&without)).abs() < 3.0, "{shape:?} {}: {} and {}", spots.is_some(), high(&with), high(&without));
                assert!(with.iter().all(|z| *z <= FLOOR + 2.0 + 1e-6), "nothing but tabs");
            }
        }
    }
}

#[test]
fn clearing_leaves_the_amount_on_floor_and_walls_then_takes_both() {
    let t = tool();
    let (p, boss) = (outer(), rect([34.0, 31.0], [42.0, 37.0]));
    let all = outlines(&[&p, &boss]);
    for direction in [Direction::Climb, Direction::Conventional] {
        for lead in [Leads::default(), leads()] {
            let o = Pocket { direction, finishing: on(), leads: lead, ..Pocket::default() };
            let path = pocket(&p, std::slice::from_ref(&boss), &o, &t, TOP).expect("cuts");
            let plain = pocket(&p, std::slice::from_ref(&boss), &Pocket { direction, ..Pocket::default() }, &t, TOP).expect("cuts");
            roughs_then_finishes("pocket", &path, &all, 3.0, true);
            same_result("pocket", &path, &plain, &t, |_| false);

            let o = Adaptive { direction, finishing: on(), leads: lead, ..Adaptive::default() };
            let path = adaptive(&p, std::slice::from_ref(&boss), &o, &t, TOP).expect("cuts");
            roughs_then_finishes("adaptive", &path, &all, 3.0, true);
            same_result("adaptive", &path, &plain, &t, |_| false);
        }
    }
}

#[test]
fn a_neck_the_roughing_cannot_enter_is_not_cut_in_one_full_depth_slot() {
    let t = tool();
    // Two rooms joined by a neck with 0.3 mm to spare: less than the roughing keeps off both walls.
    let (a, b) = (35.0 - 3.15, 35.0 + 3.15);
    let p = Profile {
        z: FLOOR,
        vertices: [
            [10.0, 20.0],
            [30.0, 20.0],
            [30.0, a],
            [45.0, a],
            [45.0, 20.0],
            [65.0, 20.0],
            [65.0, 50.0],
            [45.0, 50.0],
            [45.0, b],
            [30.0, b],
            [30.0, 50.0],
            [10.0, 50.0],
        ]
        .map(|q| v(q[0], q[1], 0.0))
        .to_vec(),
    };
    let o = Pocket { finishing: on(), ..Pocket::default() };
    let path = pocket(&p, &[], &o, &t, TOP).expect("cuts");
    let depths = |path: &Toolpath| {
        let mut at = [0.0_f64; 3];
        let mut z: Vec<f64> = Vec::new();
        for m in &path.moves {
            let to = m.to();
            if at[0].min(to[0]) < 33.0 && at[0].max(to[0]) > 42.0 && to[2] < TOP {
                z.push(to[2]);
            }
            at = to;
        }
        z.dedup();
        z
    };
    let steps = depths(&path);
    assert!(steps.len() >= 5 && steps.windows(2).all(|w| w[0] - w[1] <= t.cutting.stepdown + 1e-9), "{steps:?}");
    same_result("neck", &path, &pocket(&p, &[], &Pocket::default(), &t, TOP).expect("cuts"), &t, |_| false);
}

#[test]
fn round_walls_slots_and_faces_are_finished_too() {
    let t = tool();
    let hole = Hole { x: 40.0, y: 35.0, radius: 10.0, top: TOP, bottom: FLOOR };
    let q = [Profile { z: FLOOR, vertices: vec![v(50.0, 35.0, 1.0), v(30.0, 35.0, 1.0)] }];
    let wall = outlines(&[&q[0]]);

    for direction in [Direction::Climb, Direction::Conventional] {
        let plain = Bore { faces: picked(), direction, ..Bore::default() };
        let path = bore(&[hole], &Bore { finishing: on(), ..plain.clone() }, &t, TOP).expect("bores");
        same_result("bore", &path, &bore(&[hole], &plain, &t, TOP).expect("bores"), &t, |_| false);
        let at: Vec<f64> = path.moves.iter().map(|m| hypot(m.to()[0] - 40.0, m.to()[1] - 35.0)).collect();
        let reached = |r: f64| at.iter().position(|d| (d - r).abs() < 1e-9);
        assert!(reached(7.0 - AMOUNT).expect("roughed") < reached(7.0).expect("finished"));

        for inside in [true, false] {
            let plain = Circular { faces: picked(), direction, ..Circular::default() };
            let path = circular(&[(hole, inside)], &Circular { finishing: on(), ..plain.clone() }, &t, TOP).expect("mills");
            roughs_then_finishes("circular", &path, &wall, 3.0, true);
            same_result("circular", &path, &circular(&[(hole, inside)], &plain, &t, TOP).expect("mills"), &t, |q| {
                hypot(q[0] - 40.0, q[1] - 35.0) > 15.9
            });
        }
    }

    for (width, ramp) in [(9.0, true), (9.0, false), (6.2, true), (6.0, false)] {
        let r = width / 2.0;
        let p = Profile { z: FLOOR, vertices: vec![v(20.0, 35.0 - r, 0.0), v(60.0, 35.0 - r, 1.0), v(60.0, 35.0 + r, 0.0), v(20.0, 35.0 + r, 1.0)] };
        let plain = Slot { ramp, ..Slot::default() };
        let path = slot(&p, &Slot { finishing: on(), ..plain.clone() }, &t, TOP).expect("cuts");
        if width > 8.0 {
            roughs_then_finishes("slot", &path, &outlines(&[&p]), 3.0, true);
        }
        same_result("slot", &path, &slot(&p, &plain, &t, TOP).expect("cuts"), &t, |_| false);
    }

    let f = Facing { finishing: on(), ..Facing::default() };
    let path = facing([0.0, 0.0], [80.0, 70.0], 8.0, &f, &t, TOP).expect("faces");
    let mut z: Vec<f64> = path.moves.iter().filter(|m| !matches!(m, Move::Rapid { .. })).map(|m| m.to()[2]).collect();
    z.dedup();
    assert!((z[z.len() - 2] - 8.0 - AMOUNT).abs() < 1e-9 && z[z.len() - 1] == 8.0, "{z:?}");
}

#[test]
fn a_finishing_pass_that_cannot_be_cut_says_why() {
    let t = tool();
    let much = Finishing { on: true, amount: 5.0 };
    let shallow = Profile { z: 6.0, ..outer() };
    let e = pocket(&shallow, &[], &Pocket { finishing: much, ..Pocket::default() }, &t, TOP).expect_err("too much").to_string();
    assert!(e.contains("finish amount"), "{e}");
    assert!(adaptive(&shallow, &[], &Adaptive { finishing: much, ..Adaptive::default() }, &t, TOP).is_err());
    let tight = rect([20.0, 20.0], [26.2, 40.0]);
    for e in [
        contour(&tight, &Contour { side: Side::Inside, finishing: on(), ..Contour::default() }, &t, TOP),
        pocket(&tight, &[], &Pocket { finishing: on(), ..Pocket::default() }, &t, TOP),
        adaptive(&tight, &[], &Adaptive { finishing: on(), ..Adaptive::default() }, &t, TOP),
    ] {
        let e = e.expect_err("no room").to_string();
        assert!(e.contains("finishing pass"), "{e}");
    }
    assert!(Contour { side: Side::On, finishing: on(), ..Contour::default() }.validate().is_err());
    for bad in [0.0, -1.0, 6.0, f64::NAN, f64::INFINITY] {
        assert!(Contour { finishing: Finishing { on: false, amount: bad }, ..Contour::default() }.validate().is_err());
        assert!(Pocket { leads: Leads { on: true, radius: bad * 10.0 }, ..Pocket::default() }.validate().is_err(), "{bad}");
        assert!(Linking { ramp_angle: bad * 10.0 - 1.0, ..Linking::default() }.validate().is_err(), "{bad}");
        assert!(linked(Toolpath::default(), &Linking { plunge_from: bad * 100.0, ..Linking::default() }, 5.0, true).is_err());
    }
}

#[test]
fn linking_changes_only_how_the_cutter_gets_about() {
    let t = tool();
    let (p, boss) = (outer(), rect([34.0, 31.0], [42.0, 37.0]));
    let step = Stepdown { mode: StepMode::Depth, passes: 0, depth: 2.0 };
    let c = Contour { leads: leads(), finishing: on(), stepdown: step, tabs: Tabs { count: 3, width: 4.0, ..Tabs::default() }, ..Contour::default() };
    let d = crate::operation::Drill { faces: picked(), peck: 2.0, ..Default::default() };
    let holes = [[10.0, 10.0], [70.0, 10.0]].map(|q| Hole { x: q[0], y: q[1], radius: 3.0, top: TOP, bottom: FLOOR });
    let paths = [
        ("contour", contour(&p, &c, &t, TOP).expect("cuts"), true),
        ("pocket", pocket(&p, &[boss], &Pocket { finishing: on(), ..Pocket::default() }, &t, TOP).expect("cuts"), true),
        ("drill", drill(&holes, &d, &t, TOP).expect("drills"), false),
    ];
    for (name, path, ramps) in paths {
        assert_eq!(linked(path.clone(), &Linking::default(), 5.0, ramps).expect("links"), path, "nothing asked for");
        for lift in [LiftTo::Stock, LiftTo::Clearance] {
            for entry in [Entry::Plunge, Entry::Ramp] {
                for plunge_from in [0.3, 1.0, 3.0, 50.0] {
                    let l = Linking { lift, entry, plunge_from, ramp_angle: 5.0 };
                    let new = linked(path.clone(), &l, 5.0, ramps).expect("links");
                    same_result(name, &new, &path, &t, |_| false);
                    let mut at: Option<[f64; 3]> = None;
                    for m in &new.moves {
                        let to = m.to();
                        if let Some(a) = at {
                            let across = hypot(to[0] - a[0], to[1] - a[1]);
                            if matches!(m, Move::Rapid { .. }) {
                                assert!(across < 1e-9 || (a[2] - to[2]).abs() < 1e-9, "{name}: a rapid sideways and down at once");
                                let low = if lift == LiftTo::Clearance { 15.0 } else { TOP + plunge_from.min(5.0) };
                                assert!(across < 1e-9 || to[2] >= low - 1e-9 || name == "pocket", "{name}: across at {}", to[2]);
                            } else if a[2] - to[2] > 1e-9 {
                                // Straight down only through air, or where ramps aren't for it.
                                // A lead's quarter circle is that much longer than straight across.
                                let run = if matches!(m, Move::Arc { .. }) { across * 1.1108 } else { across };
                                let steep = (a[2] - to[2]) / run.max(1e-9);
                                let ramped = entry == Entry::Ramp && ramps && a[2] <= TOP + 1e-9;
                                assert!(!ramped || steep < 0.0875 + 1e-3, "{name}: {a:?} to {to:?}");
                            }
                        }
                        at = Some(to);
                    }
                    assert!(new.moves.iter().map(|m| m.to()[2]).fold(f64::NEG_INFINITY, f64::max) <= 15.0 + 1e-9);
                }
            }
        }
    }
}
