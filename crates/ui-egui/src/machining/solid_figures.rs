//! The pictures of the 3D operations: a block with a rounded hill, or with a step, and the passes
//! each makes over it.

use egui::Stroke;
use solidcraft_feature_machining::Strategy;

use super::figures::{BLOCK, P3, Scene, Tip, blend, turn};

/// The hill's middle, radius and height.
const HILL: ([f32; 2], f32, f32) = ([62.0, 46.0], 42.0, 17.0);
/// How far below the block's top the ground round the hill is.
const GROUND: f32 = -14.0;

/// The ground's height: gentle enough that every part of it is seen.
fn hill(x: f32, y: f32) -> f32 {
    let ([cx, cy], r, tall) = HILL;
    let d = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
    if d >= r { GROUND } else { GROUND + tall * (1.0 + turn(0.5 * d / r).0) / 2.0 }
}

/// A sheet that rolls over, for passes along its own lines.
fn roll(x: f32, y: f32) -> f32 {
    GROUND + 8.0 + 7.0 * turn(x / BLOCK[0] * 0.9 + y / BLOCK[1] * 0.12).1
}

type Ground = fn(f32, f32) -> f32;

/// The block with `ground` for its top.
fn land(s: &Scene<'_>, ground: Ground) {
    const N: usize = 26;
    let [w, d, tall] = BLOCK;
    let at = |i: usize, j: usize| {
        let (x, y) = (w * i as f32 / N as f32, d * j as f32 / N as f32);
        [x, y, ground(x, y)]
    };
    for i in 0..N {
        let (a, b) = (at(i, N), at(i + 1, N));
        s.plain(&[a, b, [b[0], b[1], -tall], [a[0], a[1], -tall]], s.t.figure_face_left);
        let (a, b) = (at(N, i), at(N, i + 1));
        s.plain(&[a, b, [b[0], b[1], -tall], [a[0], a[1], -tall]], s.t.figure_face_right);
    }
    for i in 0..N {
        for j in 0..N {
            let q = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            // Lit from the left: darker the more it falls to the right.
            let fall = ((q[0][2] - q[1][2]) * 0.16 - (q[0][2] - q[3][2]) * 0.10).clamp(-0.45, 0.55);
            let (to, k) = if fall > 0.0 { (s.t.figure_face_right, fall) } else { (s.t.figure_highlight, -fall) };
            s.plain(&q, blend(s.t.figure_face_top, to, (k * 1.6).min(0.9)));
        }
    }
    let edge = Stroke::new(1.0, s.t.figure_line);
    let side = |along: fn(f32) -> [f32; 2]| (0..=N).map(|i| along(i as f32 / N as f32)).map(|[x, y]| [x, y, ground(x, y)]).collect::<Vec<P3>>();
    for line in [side(|f| [BLOCK[0] * f, 0.0]), side(|f| [BLOCK[0] * f, BLOCK[1]]), side(|f| [0.0, BLOCK[1] * f]), side(|f| [BLOCK[0], BLOCK[1] * f])]
    {
        s.line(&line, edge);
    }
    for [x, y] in [[0.0, d], [w, d], [w, 0.0]] {
        s.line(&[[x, y, ground(x, y)], [x, y, -tall]], edge);
    }
    s.line(&[[0.0, d, -tall], [w, d, -tall], [w, 0.0, -tall]], edge);
}

/// Draws `plan` laid over `ground`.
fn over(s: &Scene<'_>, ground: Ground, plan: &[[f32; 2]]) {
    s.line(&laid(ground, plan), Stroke::new(1.5, s.t.figure_accent));
}

fn laid(ground: Ground, plan: &[[f32; 2]]) -> Vec<P3> {
    let mut out: Vec<P3> = plan.first().map(|[x, y]| [*x, *y, ground(*x, *y)]).into_iter().collect();
    for (a, b) in plan.iter().zip(plan.iter().skip(1)) {
        let n = (((b[0] - a[0]).abs() + (b[1] - a[1]).abs()) / 3.0).ceil().clamp(1.0, 60.0) as usize;
        out.extend(
            (1..=n).map(|i| i as f32 / n as f32).map(|t| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]).map(|[x, y]| [x, y, ground(x, y)]),
        );
    }
    out
}

/// A level circle round the hill.
fn circle(r: f32) -> Vec<[f32; 2]> {
    let [x, y] = HILL.0;
    (0..=48).map(|i| turn(i as f32 / 48.0)).map(|(c, s)| [x + r * c, y + r * s]).collect()
}

fn ring(x0: f32, y0: f32, x1: f32, y1: f32) -> [[f32; 2]; 5] {
    [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]
}

/// The cutter, resting on `ground`.
fn ball(s: &Scene<'_>, ground: Ground, [x, y]: [f32; 2]) {
    s.cutter([x, y, ground(x, y)], 7.0, Tip::Ball);
}

/// A curve across the block, `y` from the far side.
fn curve(y: f32, bend: f32) -> Vec<[f32; 2]> {
    (0..=24).map(|i| i as f32 / 24.0).map(|f| [6.0 + 106.0 * f, y + bend * turn(f * 0.5).1]).collect()
}

/// The picture of a 3D operation.
pub(super) fn draw(s: &Scene<'_>, strategy: Strategy) {
    let [w, d, _] = BLOCK;
    let [cx, cy] = HILL.0;
    match strategy {
        Strategy::Adaptive3d | Strategy::Pocket3d => clearing(s, strategy == Strategy::Adaptive3d),
        Strategy::Flat => flat(s),
        Strategy::Pencil | Strategy::Corner => corner(s, strategy == Strategy::Pencil),
        Strategy::Parallel => {
            land(s, hill);
            for i in 0..12 {
                let y = 4.0 + 7.3 * i as f32;
                over(s, hill, &[[2.0, y], [w - 2.0, y]]);
            }
            ball(s, hill, [84.0, 4.0 + 7.3 * 7.0]);
        }
        Strategy::Scallop => {
            land(s, hill);
            for i in 0..6 {
                let e = 3.0 + 7.2 * i as f32;
                over(s, hill, &ring(e, e, w - e, d - e));
            }
            ball(s, hill, [w - 17.4, d - 17.4]);
        }
        Strategy::Contour3d => {
            land(s, hill);
            for r in [11.0, 17.0, 22.0, 27.0, 33.0] {
                over(s, hill, &circle(r));
            }
            ball(s, hill, [cx + 23.3, cy + 23.3]);
        }
        Strategy::Ramp => {
            land(s, hill);
            let way = |f: f32| {
                let (c, si) = turn(f * 4.25);
                let r = 9.0 + 26.0 * f;
                [cx + r * c, cy + r * si]
            };
            let path: Vec<[f32; 2]> = (0..=200).map(|i| way(i as f32 / 200.0)).collect();
            over(s, hill, &path);
            ball(s, hill, [cx + 1.0, cy + 34.0]);
        }
        Strategy::SteepShallow => {
            land(s, hill);
            for r in [13.0, 19.0, 25.0, 31.0] {
                over(s, hill, &circle(r));
            }
            // The level ground, in lines that stop at the hill.
            for i in 0..12 {
                let y = 4.0 + 7.3 * i as f32;
                let half = (39.0 * 39.0 - (y - cy) * (y - cy)).max(0.0).sqrt();
                if half > 0.0 {
                    over(s, hill, &[[2.0, y], [cx - half, y]]);
                    over(s, hill, &[[cx + half, y], [w - 2.0, y]]);
                } else {
                    over(s, hill, &[[2.0, y], [w - 2.0, y]]);
                }
            }
            ball(s, hill, [cx + 22.0, cy + 22.0]);
        }
        Strategy::Spiral => {
            land(s, hill);
            let way = |f: f32| {
                let (c, si) = turn(f * 6.1);
                [cx + 40.0 * f * c, cy + 40.0 * f * si]
            };
            let path: Vec<[f32; 2]> = (0..=280).map(|i| way(i as f32 / 280.0)).collect();
            over(s, hill, &path);
            ball(s, hill, way(0.853));
        }
        Strategy::Radial => {
            land(s, hill);
            for i in 0..28 {
                let (c, si) = turn(i as f32 / 28.0);
                over(s, hill, &[[cx + 8.0 * c, cy + 8.0 * si], [cx + 40.0 * c, cy + 40.0 * si]]);
            }
            let (c, si) = turn(4.0 / 28.0);
            ball(s, hill, [cx + 28.0 * c, cy + 28.0 * si]);
        }
        Strategy::MorphedSpiral => {
            land(s, hill);
            let way = |f: f32| {
                let (c, si) = turn(f * 6.0);
                // From round in the middle to the block's own shape at the edge.
                let square = 1.0 / c.abs().max(si.abs()).max(0.01);
                let k = f * (1.0 + (square - 1.0) * f);
                [w / 2.0 + (w / 2.0 - 3.0) * k * c, d / 2.0 + (d / 2.0 - 3.0) * k * si]
            };
            let path: Vec<[f32; 2]> = (0..=300).map(|i| way(i as f32 / 300.0)).collect();
            over(s, hill, &path);
            ball(s, hill, way(0.69));
        }
        Strategy::Project => {
            land(s, hill);
            let wave: Vec<[f32; 2]> = (0..=60).map(|i| i as f32 / 60.0).map(|f| [10.0 + 98.0 * f, 50.0 + 20.0 * turn(f).1]).collect();
            // The curve as picked, above, and where it lands.
            let above: Vec<P3> = wave.iter().map(|[x, y]| [*x, *y, 26.0]).collect();
            s.line(&above, Stroke::new(1.5, s.t.figure_line));
            for i in [0, 15, 30, 45, 60] {
                if let Some([x, y]) = wave.get(i) {
                    s.line(&[[*x, *y, 26.0], [*x, *y, hill(*x, *y)]], Stroke::new(0.75, s.t.figure_line));
                }
            }
            s.line(&laid(hill, &wave), Stroke::new(5.0, blend(s.t.figure_face_right, s.t.figure_shadow, 0.25)));
            over(s, hill, &wave);
            if let Some(end) = wave.last() {
                ball(s, hill, *end);
            }
        }
        Strategy::Blend | Strategy::Morph => {
            land(s, hill);
            let blending = strategy == Strategy::Blend;
            let (from, to) = if blending { (curve(8.0, 0.0), curve(80.0, 0.0)) } else { (curve(5.0, 16.0), curve(82.0, -16.0)) };
            let n = 9;
            for i in 0..=n {
                let k = i as f32 / n as f32;
                let mix: Vec<[f32; 2]> = from
                    .iter()
                    .zip(&to)
                    .map(|(a, b)| {
                        // Closer together where the hill makes the way longer.
                        let side = (a[0] - cx) / 60.0;
                        let lean = if blending { 5.0 * turn(k).1 * (1.0 - side * side).max(0.0) } else { 0.0 };
                        [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k + lean]
                    })
                    .collect();
                over(s, hill, &mix);
            }
            for picked in [&from, &to] {
                s.line(&laid(hill, picked), Stroke::new(3.0, s.t.figure_warn));
            }
            if let Some([x, y]) = to.get(15) {
                ball(s, hill, [*x, *y]);
            }
        }
        Strategy::Flow => {
            land(s, roll);
            for i in 0..12 {
                let y = 4.0 + 7.3 * i as f32;
                let lean = |x: f32| y - 5.0 * turn(x / w * 0.5).1;
                let path: Vec<[f32; 2]> = (0..=24).map(|i| 2.0 + (w - 4.0) * i as f32 / 24.0).map(|x| [x, lean(x).max(1.0)]).collect();
                over(s, roll, &path);
            }
            ball(s, roll, [46.0, 60.0]);
        }
        Strategy::Geodesic => {
            land(s, hill);
            // Spreading out from a picked corner of the block.
            for i in 1..15 {
                let r = 9.0 * i as f32;
                let path: Vec<[f32; 2]> = (0..=40)
                    .map(|k| turn(0.25 * k as f32 / 40.0))
                    // The hill holds the front back, as the way over it is longer.
                    .map(|(c, si)| [r * c, r * si])
                    .map(|[x, y]| {
                        let hold = 0.35 * (hill(x, y) - GROUND);
                        [x - hold * x / r, y - hold * y / r]
                    })
                    .filter(|[x, y]| *x <= w && *y <= d)
                    .collect();
                over(s, hill, &path);
            }
            s.line(&[[0.0, 14.0, GROUND], [0.0, 0.0, GROUND], [14.0, 0.0, GROUND]], Stroke::new(3.0, s.t.figure_warn));
            ball(s, hill, [66.0, 60.0]);
        }
    }
}

/// Stock taken down in layers round what is left of it.
fn clearing(s: &Scene<'_>, adaptive: bool) {
    let [w, d, tall] = BLOCK;
    s.block([0.0, 0.0, -tall], [w, d, -14.0]);
    s.fill(&[[0.0, 0.0, -14.0], [w, 0.0, -14.0], [w, d, -14.0], [0.0, d, -14.0]], s.floor());
    let path = Stroke::new(1.5, s.t.figure_accent);
    if adaptive {
        let loops: Vec<P3> = (0..=300)
            .map(|i| i as f32 / 300.0)
            .map(|f| {
                let (c, si) = turn(f * 12.0);
                [16.0 + 84.0 * f + 9.0 * si, 74.0 + 8.0 * c, -14.0]
            })
            .collect();
        s.line(&loops, path);
    } else {
        for e in [4.0, 10.0, 16.0] {
            s.line(&[[e, 4.0, -14.0], [e, d - e, -14.0], [w - e, d - e, -14.0], [w - e, 4.0, -14.0]], path);
        }
    }
    // The hill in steps, as layers leave it.
    for (e, low, high) in [(22.0, -14.0, -7.0), (32.0, -7.0, 0.0), (42.0, 0.0, 7.0)] {
        s.block([e, e - 18.0, low], [w - e, d - e, high]);
    }
    s.cutter(if adaptive { [100.0, 74.0, -14.0] } else { [w - 10.0, d - 10.0, -14.0] }, 8.0, Tip::Flat);
}

/// A block with level areas at three heights.
fn flat(s: &Scene<'_>) {
    let [w, d, tall] = BLOCK;
    let level = |x0: f32, x1: f32, z: f32| {
        s.block([x0, 0.0, -tall], [x1, d, z]);
        s.fill(&[[x0, 0.0, z], [x1, 0.0, z], [x1, d, z], [x0, d, z]], s.floor());
        for i in 0..3 {
            let e = 4.0 + 5.5 * i as f32;
            s.line(&ring(x0 + e, e, x1 - e, d - e).map(|[x, y]| [x, y, z]), Stroke::new(1.5, s.t.figure_accent));
        }
    };
    level(0.0, 38.0, 0.0);
    level(38.0, 78.0, -9.0);
    level(78.0, w, -18.0);
    s.cutter([74.0, d - 9.5, -9.0], 7.5, Tip::Flat);
}

/// A step, with the inside corner at its foot: one pass along it, or a strip of them.
fn corner(s: &Scene<'_>, pencil: bool) {
    let [w, d, tall] = BLOCK;
    let low = -16.0;
    s.block([0.0, 0.0, -tall], [w, d, low]);
    if !pencil {
        s.fill(&[[50.0, 0.0, low], [72.0, 0.0, low], [72.0, d, low], [50.0, d, low]], s.floor());
    }
    s.block([0.0, 0.0, low], [50.0, d, 4.0]);
    let lines: &[f32] = if pencil { &[54.0] } else { &[54.0, 59.0, 64.0, 69.0] };
    for x in lines {
        s.path(&[[*x, 2.0, low], [*x, d - 2.0, low]]);
    }
    s.cutter([if pencil { 55.0 } else { 59.0 }, d - 18.0, low], 5.5, Tip::Ball);
}
