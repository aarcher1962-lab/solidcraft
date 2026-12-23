//! The cutter's end, and what a straight move of it covers.

use super::*;

/// The cutter's end, as the height above its tip at a distance from its axis.
#[derive(Debug, Clone, Copy)]
pub(super) enum End {
    Flat,
    Ball,
    /// A cone rising `rise` mm per mm of radius beyond a flat of radius `flat`.
    Cone {
        flat: f64,
        rise: f64,
    },
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Cutter {
    pub(super) radius: f64,
    pub(super) flutes: f64,
    pub(super) end: End,
}

impl Cutter {
    pub(super) fn new(tool: &Tool) -> Result<Self> {
        // A thread mill's teeth cut under the surface, which a height map can't show: only its neck
        // is followed, so a hole it threads keeps its size.
        let radius = match tool.shape {
            Shape::ThreadMill { neck_diameter, .. } => neck_diameter / 2.0,
            _ => tool.diameter / 2.0,
        };
        if !(radius.is_finite() && radius > 0.0 && radius <= 500.0) {
            return Err(MachiningError::Invalid(format!("{} has no usable diameter", tool.name)));
        }
        let flutes = if tool.flute_length.is_finite() && tool.flute_length > 0.0 { tool.flute_length } else { f64::INFINITY };
        // A cone's rise per mm of radius: 1 / tan(half the included angle).
        let cone = |angle: f64, flat: f64| {
            let half = (angle.clamp(1.0, 179.0) / 2.0).to_radians();
            let rise = 1.0 / tan(half);
            End::Cone { flat: if flat.is_finite() { flat.clamp(0.0, radius) } else { 0.0 }, rise: if rise.is_finite() { rise.max(0.0) } else { 0.0 } }
        };
        let end = match tool.shape {
            Shape::FlatEndMill | Shape::ThreadMill { .. } => End::Flat,
            Shape::BallEndMill => End::Ball,
            Shape::VBit { tip_angle, tip_diameter } => cone(tip_angle, tip_diameter / 2.0),
            Shape::Drill { point_angle } => cone(point_angle, 0.0),
        };
        Ok(Self { radius, flutes, end })
    }

    /// Height of the cutter's surface above its tip at a distance from the axis, given squared
    /// (at most the radius squared).
    pub(super) fn height(&self, d2: f64) -> f64 {
        match self.end {
            End::Flat => 0.0,
            End::Ball => self.radius - sqrt((self.radius * self.radius - d2).max(0.0)),
            End::Cone { flat, rise } => (sqrt(d2) - flat).max(0.0) * rise,
        }
    }
}

impl Piece {
    /// The moment the sweep reaches `t` of the way along; its end, unless it is level.
    pub(super) fn moment(&self, t: f64) -> f64 {
        if self.level { self.from + (self.to - self.from) * t } else { self.to }
    }

    /// The tip at that moment, at the height the sweep cuts.
    pub(super) fn tip(&self, t: f64) -> [f64; 3] {
        let at = lerp(self.a, self.b, if self.level { t } else { 1.0 });
        [at[0], at[1], self.a[2].min(self.b[2])]
    }
}

/// `a` + (`b` − `a`)·`t`.
pub(super) fn lerp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// How far along the segment `p`→`q` (0 to 1) its nearest point to `x` is.
pub(super) fn along(x: [f64; 2], p: [f64; 2], q: [f64; 2]) -> f64 {
    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
    let len_sq = dx * dx + dy * dy;
    if len_sq > 0.0 { (((x[0] - p[0]) * dx + (x[1] - p[1]) * dy) / len_sq).clamp(0.0, 1.0) } else { 0.0 }
}

/// The square of the distance from `x` to the segment `p`→`q`.
pub(super) fn distance_squared(x: [f64; 2], p: [f64; 2], q: [f64; 2]) -> f64 {
    let t = along(x, p, q);
    let (dx, dy) = (x[0] - (p[0] + (q[0] - p[0]) * t), x[1] - (p[1] + (q[1] - p[1]) * t));
    dx * dx + dy * dy
}

/// The X range of the row at `y` within `r` of the segment `p`→`q` (a capsule, so one range).
pub(super) fn capsule_span(p: [f64; 2], q: [f64; 2], r: f64, y: f64) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut add = |range: Option<(f64, f64)>| {
        if let Some((a, b)) = range
            && a <= b
        {
            lo = lo.min(a);
            hi = hi.max(b);
        }
    };
    // The two end discs.
    for c in [p, q] {
        let dy = y - c[1];
        if dy.abs() <= r {
            let half = sqrt(r * r - dy * dy);
            add(Some((c[0] - half, c[0] + half)));
        }
    }
    // The band between them: along the segment within [0, len], across it within ±r.
    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
    let len = hypot(dx, dy);
    if len > 1e-12 {
        let (ux, uy) = (dx / len, dy / len);
        // Along: (x − px)·ux + (y − py)·uy; across: −(x − px)·uy + (y − py)·ux.
        let along = slab(ux, -p[0] * ux + (y - p[1]) * uy, 0.0, len);
        let across = slab(-uy, p[0] * uy + (y - p[1]) * ux, -r, r);
        add(match (along, across) {
            (Some((a0, a1)), Some((b0, b1))) => Some((a0.max(b0), a1.min(b1))),
            _ => None,
        });
    }
    (lo <= hi).then_some((lo, hi))
}

/// The X values where `k·x + c` lies in `[lo, hi]`: a range, everything, or nothing.
fn slab(k: f64, c: f64, lo: f64, hi: f64) -> Option<(f64, f64)> {
    if k.abs() < 1e-12 {
        return (lo..=hi).contains(&c).then_some((f64::NEG_INFINITY, f64::INFINITY));
    }
    let (a, b) = ((lo - c) / k, (hi - c) / k);
    Some((a.min(b), a.max(b)))
}

/// Points along an arc from `from` to `to` about `centre`, no more than `sag` mm off it, ending
/// at `to`; Z changes evenly with the angle (a helix).
pub fn arc_points(from: [f64; 3], to: [f64; 3], centre: [f64; 2], anticlockwise: bool, sag: f64) -> Vec<[f64; 3]> {
    let r = hypot(from[0] - centre[0], from[1] - centre[1]);
    let a0 = atan2(from[1] - centre[1], from[0] - centre[0]);
    let a1 = atan2(to[1] - centre[1], to[0] - centre[0]);
    let mut sweep = a1 - a0;
    if anticlockwise && sweep <= 0.0 {
        sweep += std::f64::consts::TAU;
    } else if !anticlockwise && sweep >= 0.0 {
        sweep -= std::f64::consts::TAU;
    }
    let step = if r > sag && sag > 0.0 { 2.0 * acos(1.0 - sag / r) } else { std::f64::consts::FRAC_PI_2 };
    let n = (sweep.abs() / step.max(1e-3)).ceil().clamp(1.0, 720.0) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 1..n {
        let t = i as f64 / n as f64;
        let a = a0 + sweep * t;
        out.push([centre[0] + r * cos(a), centre[1] + r * sin(a), from[2] + (to[2] - from[2]) * t]);
    }
    out.push(to);
    out
}
