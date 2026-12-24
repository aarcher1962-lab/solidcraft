//! The cutter in a simulation, drawn as a shaded solid from the tool's own sizes: its end, its
//! flutes up to the flute length, then the plain shank up to the stickout. Two arrows round it
//! show which way it spins: clockwise seen from above, the way `M3` turns it.

use egui::Color32;
use solidcraft_feature_machining::Tool;
use solidcraft_feature_machining::tools::Shape as End;

use super::sim::{View, mix};

/// Points round the cutter, shared among its flutes.
const ROUND: usize = 64;
/// The most rings up the flutes, and how far they wind from one to the next (radians).
const RINGS: usize = 60;
const TURN: f64 = 0.24;
/// The slope of the flutes' winding: 30°.
const HELIX: f64 = 0.577;
/// The share of each flute that is land, at the full diameter.
const LAND: f64 = 0.3;
/// How far an arrow goes round, and how much of that is its head (radians).
const ARROW: f64 = 2.0;
const HEAD: f64 = 0.65;

/// A ring of the cutter's outline: height above the tip, radius, and how deep the flutes cut into
/// it (a share of the radius).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ring {
    z: f64,
    r: f64,
    groove: f64,
}

fn ring(z: f64, r: f64, groove: f64) -> Ring {
    Ring { z, r, groove }
}

/// The outline from the middle of the tip up to the top of the flutes, and from there the shank.
fn outline(tool: &Tool) -> (Vec<Ring>, Vec<Ring>) {
    let r = (tool.diameter / 2.0).max(0.05);
    let flutes = tool.flute_length.max(0.1);
    let groove = 0.45 / (1.0 + 0.08 * f64::from(tool.flutes.clamp(1, 12)));
    let half_tan = |angle: f64| cad_geom::det::tan((angle.clamp(1.0, 179.0) / 2.0).to_radians());
    let mut cutting = vec![ring(0.0, 0.0, groove)];
    match tool.shape {
        End::FlatEndMill => cutting.push(ring(0.0, r, groove)),
        End::BallEndMill => {
            let high = r.min(flutes);
            cutting.extend((1..=10).map(|i| {
                let (s, c) = cad_geom::det::sin_cos(std::f64::consts::FRAC_PI_2 * f64::from(i) / 10.0);
                ring(high * (1.0 - c), r * s, groove)
            }));
        }
        End::VBit { tip_angle, tip_diameter } => {
            let flat = (tip_diameter / 2.0).clamp(0.0, r);
            cutting.push(ring(0.0, flat, groove));
            cutting.push(ring(((r - flat) / half_tan(tip_angle)).min(flutes), r, groove));
        }
        End::Drill { point_angle } => cutting.push(ring((r / half_tan(point_angle)).min(flutes), r, groove)),
        End::ThreadMill { neck_diameter, .. } => {
            // Three rows of teeth, cut through to the neck by the flutes.
            let neck = (neck_diameter / 2.0).clamp(0.02, r);
            let tall = ((r - neck) * 1.15).clamp(0.01, flutes / 3.0);
            cutting.push(ring(0.0, neck, 0.0));
            for i in 0..3 {
                let low = tall * f64::from(i);
                cutting.push(ring(low + tall / 2.0, r, 1.0 - neck / r));
                cutting.push(ring(low + tall, neck, 0.0));
            }
            cutting.push(ring(flutes, neck, 0.0));
        }
    }
    let shank = (tool.shank() / 2.0).max(0.05);
    let top = tool.stickout.max(flutes);
    let mut held = vec![ring(flutes, cutting.last().map_or(r, |l| l.r), 0.0), ring(flutes, shank, 0.0)];
    held.extend([ring(top, shank, 0.0), ring(top, 0.0, 0.0)]);
    if let Some(from) = cutting.last().copied().filter(|l| l.z < flutes && l.groove > 0.0) {
        // The straight part, in steps short enough for the flutes to wind; they run out at its top.
        let steps = ((flutes - from.z) * HELIX / (r * TURN)).ceil().clamp(4.0, RINGS as f64) as usize;
        cutting.extend((1..=steps).map(|i| {
            let up = i as f64 / steps as f64;
            ring(from.z + (flutes - from.z) * up, r, groove * ((1.0 - up) / 0.12).min(1.0))
        }));
    }
    (cutting, held)
}

/// How deep the flutes are (0 to 1) `u` of the way from one cutting edge round to the next: the
/// land, then a hollow that ends steeply at the next edge.
fn hollow(u: f64) -> f64 {
    if u < LAND {
        return 0.0;
    }
    let w = (u - LAND) / (1.0 - LAND);
    cad_geom::det::sin(std::f64::consts::PI * w * w).max(0.0)
}

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `a` at length 1; one with no length stays as it is.
fn unit(a: P) -> P {
    let long = cad_geom::det::sqrt(dot(a, a));
    if long > 1e-12 { a.map(|v| v / long) } else { a }
}

/// A face waiting to be drawn: how near the eye it is, its corners and their colours.
struct Face {
    near: f64,
    corners: [P; 4],
    colours: [Color32; 4],
}

/// The light on the cutter: from over the viewer's left shoulder.
struct Light {
    from: P,
    /// Half way between the light and the eye, where metal shines.
    shine: P,
}

impl Light {
    fn new(view: View<'_>) -> Self {
        let (right, up, back) = view.axes();
        let from = unit([0, 1, 2].map(|i| 0.9 * back[i] + 0.45 * up[i] - 0.45 * right[i]));
        Self { from, shine: unit([0, 1, 2].map(|i| from[i] + back[i])) }
    }

    fn on(&self, colour: Color32, normal: P) -> Color32 {
        let lit = dot(normal, self.from).max(0.0);
        let shine = dot(normal, self.shine).max(0.0);
        let shine = shine * shine * shine * shine;
        let shine = shine * shine * shine * shine;
        let base = mix(Color32::BLACK, colour, (0.35 + 0.65 * lit) as f32);
        mix(base, Color32::WHITE, (0.55 * shine) as f32)
    }
}

/// The surface through `rings`, the parts of it that face the eye.
fn surface(rings: &[Ring], tool: &Tool, at: P, spin: f64, colour: Color32, view: View<'_>, light: &Light, faces: &mut Vec<Face>) {
    let flutes = tool.flutes.clamp(1, 12) as usize;
    let around = flutes * (ROUND / flutes).max(5);
    let length = tool.flute_length.max(0.1);
    // Radians a mm, wound no more than the rings can follow.
    let wind = (HELIX / (tool.diameter / 2.0).max(0.05)).min(TURN * RINGS as f64 / length);
    // A right-hand cutter: its flutes wind anticlockwise going up. It turns clockwise.
    let point = |k: &Ring, i: usize| -> P {
        let share = (i % around) as f64 / around as f64;
        let (s, c) = cad_geom::det::sin_cos(std::f64::consts::TAU * share + wind * k.z.min(length) - spin);
        let u = share * flutes as f64;
        let r = k.r * (1.0 - k.groove * hollow(u - u.floor()));
        [at[0] + r * c, at[1] + r * s, at[2] + k.z]
    };
    // Whether the outline runs on past `b` without a corner.
    let runs_on = |a: &Ring, b: &Ring, c: &Ring| {
        let ((r0, z0), (r1, z1)) = ((b.r - a.r, b.z - a.z), (c.r - b.r, c.z - b.z));
        r0 * r1 + z0 * z1 > 0.9 * cad_geom::det::hypot(r0, z0) * cad_geom::det::hypot(r1, z1)
    };
    for (k, (low, high)) in rings.iter().zip(rings.iter().skip(1)).enumerate() {
        let wide = if low.r >= high.r { low } else { high };
        // Smooth round the cutter, and up it but for its corners, so its end and steps keep their edges.
        let before = k.checked_sub(1).and_then(|k| rings.get(k)).filter(|b| runs_on(b, low, high)).unwrap_or(low);
        let after = rings.get(k + 2).filter(|a| runs_on(low, high, a)).unwrap_or(high);
        let normal = |i: usize, from: &Ring, to: &Ring| {
            let along = sub(point(wide, i + 1), point(wide, i + around - 1));
            unit(cross(along, sub(point(to, i), point(from, i))))
        };
        for i in 0..around {
            let corners = [point(low, i), point(low, i + 1), point(high, i + 1), point(high, i)];
            let middle = [0, 1, 2].map(|a| corners.iter().map(|c| c[a]).sum::<f64>() / 4.0);
            let out = cross(sub(point(wide, i + 1), point(wide, i)), sub(middle_of(corners[2], corners[3]), middle_of(corners[0], corners[1])));
            if dot(out, view.to_eye(middle)) <= 0.0 {
                continue;
            }
            let lit = |i: usize, from: &Ring, to: &Ring| light.on(colour, normal(i, from, to));
            let colours = [lit(i, before, high), lit(i + 1, before, high), lit(i + 1, low, after), lit(i, low, after)];
            faces.push(Face { near: view.nearness(middle), corners, colours });
        }
    }
}

fn middle_of(a: P, b: P) -> P {
    [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0)
}

/// An arrow bent round the cutter at `radius` and height `z`, its point leading at the angle `tip`.
/// It is `half` high either side of its middle, its head twice that.
#[allow(clippy::too_many_arguments)]
fn arrow(at: P, radius: f64, z: f64, half: f64, tip: f64, colour: Color32, view: View<'_>, faces: &mut Vec<Face>) {
    // Clockwise is towards smaller angles: the point is at the least, the tail at the most.
    let high = |back: f64| if back < HEAD { 2.2 * half * back / HEAD } else { half };
    let point = |back: f64, up: f64| {
        let (s, c) = cad_geom::det::sin_cos(tip + back);
        [at[0] + radius * c, at[1] + radius * s, z + up]
    };
    let steps = 26;
    for i in 0..steps {
        let (a, b) = (ARROW * f64::from(i) / f64::from(steps), ARROW * f64::from(i + 1) / f64::from(steps));
        // The step from head to shaft falls between two pieces.
        let (ha, hb) = if a < HEAD && b > HEAD { (high(a), 2.2 * half) } else { (high(a), high(b)) };
        let corners = [point(a, -ha), point(b, -hb), point(b, hb), point(a, ha)];
        let middle = point((a + b) / 2.0, 0.0);
        // Its far side, seen from within, is in shade.
        let outside = dot(sub(middle, [at[0], at[1], z]), view.to_eye(middle)) > 0.0;
        let c = if outside { colour } else { mix(colour, Color32::BLACK, 0.45) };
        faces.push(Face { near: view.nearness(middle), corners, colours: [c; 4] });
    }
}

/// The cutter with its tip at `at`, turned by `spin` radians, and its arrows. The arrows are
/// drawn clear of the stock, whose top is at `stock_top`, while the cutter is long enough.
pub(super) fn mesh(tool: &Tool, at: P, spin: f64, stock_top: f64, view: View<'_>) -> egui::Mesh {
    let t = solidcraft_theme::Tokens::get();
    let light = Light::new(view);
    let steel = mix(Color32::WHITE, Color32::BLACK, 0.14);
    let mut faces = Vec::new();
    let (cutting, held) = outline(tool);
    surface(&cutting, tool, at, spin, mix(steel, t.accent, 0.18), view, &light, &mut faces);
    surface(&held, tool, at, spin, mix(steel, Color32::BLACK, 0.12), view, &light, &mut faces);

    let long = tool.stickout.max(tool.flute_length).max(0.1);
    let widest = tool.diameter.max(tool.shank()) / 2.0;
    // Never too small to read on screen, however small the tool.
    let point = 1.0 / view.scale([at[0], at[1], at[2] + long / 2.0]).max(1e-6);
    let half = (0.3 * widest).max(4.0 * point);
    let clear = 2.2 * half;
    let z = (at[2] + 0.6 * long).max(stock_top + 1.5 * clear).min(at[2] + long - clear).max(at[2]);
    let radius = widest * 1.6 + 4.0 * point;
    for turned in [0.0, std::f64::consts::PI] {
        arrow(at, radius, z, half, turned - spin, t.accent, view, &mut faces);
    }

    faces.sort_by(|a, b| a.near.total_cmp(&b.near));
    let mut mesh = egui::Mesh::default();
    for f in &faces {
        super::sim::add_shaded(&mut mesh, view, f.corners, f.colours);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_feature_machining::tools::Units;

    #[test]
    fn the_outline_has_the_tools_own_lengths() {
        let shapes = [
            End::FlatEndMill,
            End::BallEndMill,
            End::VBit { tip_angle: 90.0, tip_diameter: 0.2 },
            End::Drill { point_angle: 118.0 },
            End::ThreadMill { tooth_angle: 60.0, neck_diameter: 4.2 },
        ];
        for shape in shapes {
            let tool = Tool::new(shape, Units::Metric);
            let (cutting, held) = outline(&tool);
            assert!(cutting.last().is_some_and(|l| (l.z - tool.flute_length).abs() < 1e-9), "{shape:?}: flutes end at the flute length");
            assert!(held.last().is_some_and(|l| (l.z - tool.stickout).abs() < 1e-9), "{shape:?}: the shank ends at the stickout");
            let widest = cutting.iter().map(|k| k.r).fold(0.0, f64::max);
            assert!((widest - tool.diameter / 2.0).abs() < 1e-9, "{shape:?}: as wide as its diameter");
            assert!(cutting.windows(2).all(|w| w[0].z <= w[1].z), "{shape:?}: goes up");
        }
    }
}
