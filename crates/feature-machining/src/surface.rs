//! A body's surface as 3D operations see it: how low a cutter's tip can go at any place before
//! some part of the cutter touches the body. Worked out from fine triangles, exactly for each one
//! (corners, edges and flats), so a tip kept at or above it never cuts into them.
//!
//! Also what the patterns are made from: outlines of areas on a grid, and distance along the
//! surface.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use cad_geom::det::{hypot, sqrt, tan};

use crate::tools::{Shape, Tool};
use crate::{MachiningError, Result};

/// Most triangles a body is read as.
pub const MAX_TRIANGLES: usize = 3_000_000;

/// Most entries of the index of triangles by place.
const MAX_ENTRIES: usize = 30_000_000;

/// Most points of the grid patterns are worked out on.
pub const MAX_NODES: usize = 400_000;

pub type P2 = [f64; 2];
pub type P3 = [f64; 3];
type Triangle = [P3; 3];

/// A body as triangles, each with whether it is of a picked face.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Body {
    pub triangles: Vec<Triangle>,
    pub picked: Vec<bool>,
}

impl Body {
    /// Refuses no triangles, too many, or ones that aren't usable numbers.
    pub fn validate(&self) -> Result<()> {
        if self.triangles.is_empty() || self.triangles.len() > MAX_TRIANGLES || self.picked.len() != self.triangles.len() {
            return Err(MachiningError::Invalid("the body's surface could not be read".into()));
        }
        if self.triangles.iter().flatten().flatten().any(|v| !v.is_finite() || v.abs() > 1e6) {
            return Err(MachiningError::Invalid("the body's surface has a point out of range".into()));
        }
        Ok(())
    }

    /// The lowest and highest corners.
    pub fn bounds(&self) -> (P3, P3) {
        let mut b = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in self.triangles.iter().flatten() {
            for ((lo, hi), v) in b.0.iter_mut().zip(b.1.iter_mut()).zip(p) {
                *lo = lo.min(*v);
                *hi = hi.max(*v);
            }
        }
        b
    }

    /// The heights of the level areas that face up, highest first; only picked ones when any are.
    pub fn levels(&self) -> Vec<f64> {
        let any = self.picked.iter().any(|p| *p);
        let mut areas: Vec<(f64, f64)> = Vec::new();
        for (t, _) in self.triangles.iter().zip(&self.picked).filter(|(_, p)| **p || !any) {
            let [a, b, c] = t;
            let up = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0;
            let level = (a[2] - b[2]).abs() < 1e-5 && (a[2] - c[2]).abs() < 1e-5;
            if level && up > 0.0 {
                areas.push((a[2], up));
            }
        }
        areas.sort_by(|p, q| q.0.total_cmp(&p.0));
        let mut out: Vec<(f64, f64)> = Vec::new();
        for (z, area) in areas {
            match out.last_mut() {
                Some((at, sum)) if (*at - z).abs() < 1e-3 => *sum += area,
                _ => out.push((z, area)),
            }
        }
        out.into_iter().filter(|(_, area)| *area > 0.05).map(|(z, _)| z).collect()
    }
}

/// The end of a cutter.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    Flat,
    Ball,
    /// Level out to `flat` mm from the axis, then rising `rise` mm for each mm out.
    Cone {
        flat: f64,
        rise: f64,
    },
}

/// A cutter as it meets the surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cutter {
    radius: f64,
    end: End,
}

impl Cutter {
    /// `tool`, grown by `leave` mm to its sides so that much is left on the surface.
    pub fn new(tool: &Tool, leave: f64) -> Result<Self> {
        let r = tool.diameter / 2.0;
        if !(r.is_finite() && r > 0.0 && r <= 500.0 && leave.is_finite() && (0.0..=100.0).contains(&leave)) {
            return Err(MachiningError::Invalid(format!("{} has no usable diameter", tool.name)));
        }
        let end = match tool.shape {
            Shape::BallEndMill => End::Ball,
            Shape::VBit { tip_angle, tip_diameter } => {
                let rise = 1.0 / tan((tip_angle.clamp(1.0, 179.0) / 2.0).to_radians());
                End::Cone { flat: tip_diameter.clamp(0.0, tool.diameter) / 2.0 + leave, rise }
            }
            Shape::FlatEndMill | Shape::Drill { .. } | Shape::ThreadMill { .. } => End::Flat,
        };
        Ok(Self { radius: r + leave, end })
    }

    /// Straight down along a line: the surface itself.
    pub fn line() -> Self {
        Self { radius: 0.0, end: End::Flat }
    }

    pub fn radius(&self) -> f64 {
        self.radius
    }

    /// The cutter's height above its tip, `d` mm from its axis.
    pub fn height(&self, d: f64) -> f64 {
        match self.end {
            End::Flat => 0.0,
            End::Ball => self.radius - sqrt((self.radius * self.radius - d * d).max(0.0)),
            End::Cone { flat, rise } => (d - flat).max(0.0) * rise,
        }
    }

    /// The lowest the tip can be at `p` without cutting `t`, if they meet.
    fn on(&self, t: &Triangle, p: P2) -> f64 {
        let mut z = f64::NEG_INFINITY;
        let [a, b, c] = *t;
        for v in t {
            let d = hypot(v[0] - p[0], v[1] - p[1]);
            if d <= self.radius {
                z = z.max(v[2] - self.height(d));
            }
        }
        if self.radius > 0.0 {
            for (q, r) in [(a, b), (b, c), (c, a)] {
                z = z.max(self.on_edge(q, r, p));
            }
        }
        // The flat of the triangle, where the cutter touches it inside its edges.
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        let det = u[0] * v[1] - u[1] * v[0];
        if det.abs() > 1e-12 {
            let g = [(u[2] * v[1] - v[2] * u[1]) / det, (v[2] * u[0] - u[2] * v[0]) / det];
            let steep = hypot(g[0], g[1]);
            let out = match self.end {
                _ if steep < 1e-12 => 0.0,
                End::Flat => self.radius,
                End::Ball => self.radius * steep / sqrt(1.0 + steep * steep),
                End::Cone { flat, rise } => {
                    if steep > rise {
                        self.radius
                    } else {
                        flat
                    }
                }
            };
            let k = if steep < 1e-12 { 0.0 } else { out / steep };
            let q = [p[0] + g[0] * k, p[1] + g[1] * k];
            let w = [q[0] - a[0], q[1] - a[1]];
            let (s, r) = ((w[0] * v[1] - w[1] * v[0]) / det, (u[0] * w[1] - u[1] * w[0]) / det);
            if s >= -1e-9 && r >= -1e-9 && s + r <= 1.0 + 1e-9 {
                z = z.max(a[2] + g[0] * w[0] + g[1] * w[1] - self.height(out));
            }
        }
        z
    }

    /// The same for the edge from `a` to `b`: where along it the cutter first meets it.
    fn on_edge(&self, a: P3, b: P3, p: P2) -> f64 {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = hypot(dx, dy);
        if l < 1e-9 {
            return f64::NEG_INFINITY;
        }
        let (ux, uy) = (dx / l, dy / l);
        let from = (a[0] - p[0]) * ux + (a[1] - p[1]) * uy;
        let off = ((a[0] - p[0]) * uy - (a[1] - p[1]) * ux).abs();
        if off >= self.radius {
            return f64::NEG_INFINITY;
        }
        let reach = sqrt(self.radius * self.radius - off * off);
        let (lo, hi) = (from.max(-reach), (from + l).min(reach));
        if lo > hi {
            return f64::NEG_INFINITY;
        }
        let m = (b[2] - a[2]) / l;
        let best = match self.end {
            End::Flat => {
                if m > 0.0 {
                    hi
                } else {
                    lo
                }
            }
            End::Ball => m * reach / sqrt(1.0 + m * m),
            End::Cone { flat, rise } => {
                let on_flat = sqrt((flat * flat - off * off).max(0.0));
                let far = if m.abs() >= rise { reach } else { (m.abs() * off / sqrt(rise * rise - m * m)).max(on_flat) };
                if m >= 0.0 { far } else { -far }
            }
        };
        let s = best.clamp(lo, hi);
        a[2] + m * (s - from) - self.height(hypot(off, s).min(self.radius))
    }
}

/// How low a cutter's tip can go, anywhere over a body.
pub struct Surface<'a> {
    triangles: &'a [Triangle],
    cutter: Cutter,
    /// Added to every height: what is left on level areas.
    lift: f64,
    min: P2,
    cell: f64,
    nx: usize,
    ny: usize,
    /// Where each cell's triangles start in `list`.
    starts: Vec<usize>,
    /// The highest each triangle could hold the tip anywhere in the cell, and its number; the
    /// highest first in each cell.
    list: Vec<(f64, u32)>,
}

impl<'a> Surface<'a> {
    /// `cutter` over the body's triangles, or only its picked ones.
    pub fn new(body: &'a Body, picked_only: bool, cutter: Cutter, lift: f64) -> Result<Self> {
        let r = cutter.radius + 1e-6;
        let used = || body.triangles.iter().zip(&body.picked).enumerate().filter(move |(_, (_, p))| **p || !picked_only);
        let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in used().flat_map(|(_, (t, _))| t) {
            min = [min[0].min(p[0] - r), min[1].min(p[1] - r)];
            max = [max[0].max(p[0] + r), max[1].max(p[1] + r)];
        }
        if !(max[0] >= min[0] && max[1] >= min[1]) {
            return Err(MachiningError::Invalid("there is no surface to cut".into()));
        }
        let (w, h) = (max[0] - min[0], max[1] - min[1]);
        let cell = (w.max(h) / 400.0).max(cutter.radius / 6.0).max(0.05);
        let (nx, ny) = ((w / cell) as usize + 1, (h / cell) as usize + 1);
        let span = |t: &Triangle| {
            let axis = |k: usize, n: usize| {
                let v = [t[0][k], t[1][k], t[2][k]];
                let (lo, hi) = (v[0].min(v[1]).min(v[2]) - r, v[0].max(v[1]).max(v[2]) + r);
                let at = |x: f64| (((x - min[k]) / cell).max(0.0) as usize).min(n - 1);
                (at(lo), at(hi))
            };
            (axis(0, nx), axis(1, ny))
        };
        let mut starts = vec![0_usize; nx * ny + 1];
        let mut total = 0_usize;
        for (_, (t, _)) in used() {
            let ((i0, i1), (j0, j1)) = span(t);
            total = total.saturating_add((i1 - i0 + 1) * (j1 - j0 + 1));
            if total > MAX_ENTRIES {
                return Err(MachiningError::Invalid("the body's surface is too detailed to plan over with this tool".into()));
            }
            for j in j0..=j1 {
                starts.iter_mut().skip(j * nx + i0 + 1).take(i1 - i0 + 1).for_each(|n| *n += 1);
            }
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut next = starts.clone();
        let mut list = vec![(0.0, 0_u32); total];
        for (n, (t, _)) in used() {
            let top = t[0][2].max(t[1][2]).max(t[2][2]);
            let ((i0, i1), (j0, j1)) = span(t);
            // How far a cell is from the triangle's box along one axis.
            let gap = |axis: usize, n: usize| {
                let v = [t[0][axis], t[1][axis], t[2][axis]];
                let from = min[axis] + n as f64 * cell;
                (v[0].min(v[1]).min(v[2]) - from - cell).max(from - v[0].max(v[1]).max(v[2])).max(0.0)
            };
            for (i, j) in (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i, j))) {
                let k = j * nx + i;
                let top = top - cutter.height(hypot(gap(0, i), gap(1, j)).min(cutter.radius));
                if let Some(slot) = next.get_mut(k) {
                    if let Some(e) = list.get_mut(*slot) {
                        *e = (top, u32::try_from(n).unwrap_or(u32::MAX));
                    }
                    *slot += 1;
                }
            }
        }
        for w in starts.windows(2) {
            if let Some(cell) = list.get_mut(w[0]..w[1]) {
                cell.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
            }
        }
        Ok(Self { triangles: &body.triangles, cutter, lift, min, cell, nx, ny, starts, list })
    }

    /// The lowest the tip can be at `p`; minus infinity where the cutter clears the body altogether.
    pub fn at(&self, p: P2) -> f64 {
        let (x, y) = ((p[0] - self.min[0]) / self.cell, (p[1] - self.min[1]) / self.cell);
        if !(x >= 0.0 && y >= 0.0) || x as usize >= self.nx || y as usize >= self.ny {
            return f64::NEG_INFINITY;
        }
        let k = y as usize * self.nx + x as usize;
        let (Some(from), Some(to)) = (self.starts.get(k), self.starts.get(k + 1)) else { return f64::NEG_INFINITY };
        let mut z = f64::NEG_INFINITY;
        for (top, n) in self.list.get(*from..*to).unwrap_or_default() {
            if *top <= z {
                break;
            }
            if let Some(t) = self.triangles.get(*n as usize) {
                // Most only hold the tip up near them: the box round one says whether it could here.
                let gap = |k: usize| {
                    let (a, b, c) = (t[0][k], t[1][k], t[2][k]);
                    (a.min(b).min(c) - p[k]).max(p[k] - a.max(b).max(c)).max(0.0)
                };
                let (dx, dy) = (gap(0), gap(1));
                let d2 = dx * dx + dy * dy;
                let r = self.cutter.radius;
                if d2 > r * r + 1e-9 {
                    continue;
                }
                let top = t[0][2].max(t[1][2]).max(t[2][2]);
                if self.cutter.end != End::Flat && top - self.cutter.height(sqrt(d2).min(r)) <= z {
                    continue;
                }
                z = z.max(self.cutter.on(t, p));
            }
        }
        z + self.lift
    }
}

/// `f` of each of `0..n`, shared out over the processor's cores (one after another on the web).
pub fn each<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Result<Vec<T>> {
    let cores = if cfg!(target_arch = "wasm32") { 1 } else { std::thread::available_parallelism().map_or(1, |c| c.get().min(16)) };
    if cores < 2 || n < 2 {
        return Ok((0..n).map(f).collect());
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut mine = Vec::new();
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if i >= n {
                return mine;
            }
            mine.push((i, f(i)));
        }
    };
    let mut all: Vec<(usize, T)> = std::thread::scope(|scope| {
        let others: Vec<_> = (1..cores.min(n)).filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, work).ok()).collect();
        let mut all = work();
        for o in others {
            all.extend(o.join().unwrap_or_default());
        }
        all
    });
    if all.len() != n {
        return Err(MachiningError::Invalid("the toolpath could not be worked out".into()));
    }
    all.sort_unstable_by_key(|(i, _)| *i);
    Ok(all.into_iter().map(|(_, v)| v).collect())
}

/// Points in rows, `h` apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub x0: f64,
    pub y0: f64,
    pub h: f64,
    pub nx: usize,
    pub ny: usize,
}

impl Grid {
    /// A grid from `min` to `max` and two points beyond, `h` apart, or further when that would be
    /// more than [`MAX_NODES`].
    pub fn over(min: P2, max: P2, h: f64) -> Result<Self> {
        let (w, d) = (max[0] - min[0], max[1] - min[1]);
        if !(w >= 0.0 && d >= 0.0 && w < 1e5 && d < 1e5 && h > 0.0) {
            return Err(MachiningError::Invalid("the area to cut has no usable size".into()));
        }
        let h = h.max(sqrt((w + 5.0 * h) * (d + 5.0 * h) / MAX_NODES as f64)).max(0.02);
        Ok(Self { x0: min[0] - 2.0 * h, y0: min[1] - 2.0 * h, h, nx: (w / h).ceil() as usize + 5, ny: (d / h).ceil() as usize + 5 })
    }

    pub fn count(&self) -> usize {
        self.nx * self.ny
    }

    pub fn point(&self, k: usize) -> P2 {
        [self.x0 + (k % self.nx) as f64 * self.h, self.y0 + (k / self.nx) as f64 * self.h]
    }

    /// `f` at every point.
    pub fn map<T: Send>(&self, f: impl Fn(P2) -> T + Sync) -> Result<Vec<T>> {
        let rows = each(self.ny, |j| (0..self.nx).map(|i| f(self.point(j * self.nx + i))).collect::<Vec<T>>())?;
        Ok(rows.into_iter().flatten().collect())
    }

    /// The point nearest `p`, if the grid reaches there.
    pub fn nearest(&self, p: P2) -> Option<usize> {
        let (x, y) = (((p[0] - self.x0) / self.h).round(), ((p[1] - self.y0) / self.h).round());
        (x >= 0.0 && y >= 0.0 && (x as usize) < self.nx && (y as usize) < self.ny).then(|| y as usize * self.nx + x as usize)
    }

    /// The points round `k`, in order from +X anticlockwise; `None` past the rim.
    pub fn round(&self, k: usize) -> [Option<usize>; 8] {
        let (i, j) = (k % self.nx, k / self.nx);
        [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)].map(|(di, dj)| {
            let (x, y) = (i.checked_add_signed(di)?, j.checked_add_signed(dj)?);
            (x < self.nx && y < self.ny).then_some(y * self.nx + x)
        })
    }
}

/// The closed outlines round the points `inside`, with the inside on the left. `cross` places the
/// outline between a point inside and one outside; `middle` says whether a place is inside, for
/// where two corners of the area meet. Points on the grid's rim count as outside.
pub fn outlines<T: Copy>(g: &Grid, inside: &[bool], mut cross: impl FnMut(usize, usize) -> T, middle: impl Fn(P2) -> bool) -> Vec<Vec<T>> {
    let (nx, ny) = (g.nx, g.ny);
    let is = |k: usize| {
        let (i, j) = (k % nx, k / nx);
        i > 0 && j > 0 && i + 1 < nx && j + 1 < ny && inside.get(k).copied().unwrap_or(false)
    };
    // Each grid line crossed, by its first point and direction, to the next one along the outline.
    let mut next: HashMap<usize, (usize, usize, usize)> = HashMap::new();
    let mut order: Vec<usize> = Vec::new();
    for j in 0..ny.saturating_sub(1) {
        for i in 0..nx.saturating_sub(1) {
            let k = j * nx + i;
            // Corners anticlockwise, and the side after each.
            let corner = [k, k + 1, k + nx + 1, k + nx];
            let side = [2 * k, 2 * (k + 1) + 1, 2 * (k + nx), 2 * k + 1];
            let on = corner.map(is);
            let count = on.iter().filter(|b| **b).count();
            if count == 0 || count == 4 {
                continue;
            }
            // The outline enters the square where, going round, it changes from inside to outside,
            // and leaves at the change back; which one, when there are two, is for the middle.
            let entering = |n: usize| on[n] && !on[(n + 1) % 4];
            let joined = count == 2
                && on[0] == on[2]
                && middle({
                    let p = g.point(k);
                    [p[0] + g.h / 2.0, p[1] + g.h / 2.0]
                });
            for n in (0..4).filter(|n| entering(*n)) {
                let mut m = (n + 1) % 4;
                while !(!on[m] && on[(m + 1) % 4]) {
                    m = (m + 1) % 4;
                }
                if !joined && count == 2 && on[0] == on[2] {
                    m = (m + 2) % 4;
                }
                // The inside is on the left going from the way out to the way in.
                let (from, to) = (side[n], side[m]);
                next.insert(from, (to, corner[n], corner[(n + 1) % 4]));
                order.push(from);
            }
        }
    }
    let mut out = Vec::new();
    for start in order {
        let mut points = Vec::new();
        let mut at = start;
        while let Some((to, a, b)) = next.remove(&at) {
            points.push(cross(a, b));
            at = to;
        }
        if points.len() >= 3 {
            out.push(points);
        }
    }
    out
}

/// How far inside its outlines each point of an area is: exact at every point, so outlines further
/// in come out smooth however ragged the ones given are.
pub struct Inset<'a> {
    g: &'a Grid,
    loops: Vec<Vec<P2>>,
    far: Vec<f64>,
}

impl<'a> Inset<'a> {
    /// `inside` says which of the grid's points `loops` go round.
    pub fn new(g: &'a Grid, inside: &[bool], loops: Vec<Vec<P2>>) -> Self {
        let sides: Vec<(P2, P2)> = loops.iter().flat_map(|l| l.iter().copied().zip(l.iter().copied().cycle().skip(1))).collect();
        let to = |k: usize, side: usize| {
            let Some((a, b)) = sides.get(side) else { return f64::INFINITY };
            let p = g.point(k);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = d[0] * d[0] + d[1] * d[1];
            let t = if l2 > 0.0 { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0) } else { 0.0 };
            hypot(p[0] - a[0] - d[0] * t, p[1] - a[1] - d[1] * t)
        };
        let mut far = vec![f64::INFINITY; g.count()];
        let mut nearest = vec![0_usize; g.count()];
        let mut queue = BinaryHeap::new();
        let offer = |k: usize, side: usize, queue: &mut BinaryHeap<Due>, nearest: &mut Vec<usize>, far: &mut Vec<f64>| {
            if !inside.get(k).copied().unwrap_or(false) {
                return;
            }
            let d = to(k, side);
            if let (Some(f), Some(n)) = (far.get_mut(k), nearest.get_mut(k))
                && d < *f - 1e-12
            {
                (*f, *n) = (d, side);
                queue.push(Due(d, k));
            }
        };
        // From the points round each side outwards, each trying the sides nearest its neighbours.
        for (side, (a, b)) in sides.iter().enumerate() {
            let steps = (hypot(b[0] - a[0], b[1] - a[1]) / g.h).ceil().clamp(1.0, 1e5) as usize;
            for i in 0..=steps {
                let t = i as f64 / steps as f64;
                let Some(k) = g.nearest([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]) else { continue };
                for k in g.round(k).into_iter().flatten().chain([k]) {
                    offer(k, side, &mut queue, &mut nearest, &mut far);
                }
            }
        }
        while let Some(Due(d, k)) = queue.pop() {
            if far.get(k).is_none_or(|f| d > *f) {
                continue;
            }
            let Some(side) = nearest.get(k).copied() else { continue };
            for n in g.round(k).into_iter().flatten() {
                offer(n, side, &mut queue, &mut nearest, &mut far);
            }
        }
        Self { g, loops, far }
    }

    /// The outlines `by` further in.
    pub fn at(&self, by: f64) -> Vec<Vec<P2>> {
        if by <= 0.0 {
            return self.loops.clone();
        }
        let far = |k: usize| self.far.get(k).copied().filter(|f| f.is_finite());
        let inside: Vec<bool> = (0..self.g.count()).map(|k| far(k).is_some_and(|f| f > by)).collect();
        let cross = |a: usize, b: usize| {
            let (p, q, fa, fb) = (self.g.point(a), self.g.point(b), far(a).unwrap_or(by), far(b).unwrap_or(0.0));
            let t = if fa - fb > 1e-12 { ((fa - by) / (fa - fb)).clamp(0.0, 1.0) } else { 0.0 };
            [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
        };
        outlines(self.g, &inside, cross, |_| false)
    }
}

/// The nearest place to `outside` on the way from `inside` that is still inside.
pub fn edge_between(inside: P2, outside: P2, is: impl Fn(P2) -> bool) -> P2 {
    let at = |t: f64| [inside[0] + (outside[0] - inside[0]) * t, inside[1] + (outside[1] - inside[1]) * t];
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..11 {
        let mid = (lo + hi) / 2.0;
        if is(at(mid)) { lo = mid } else { hi = mid }
    }
    at(lo)
}

/// A place in the queue: the nearest first.
struct Due(f64, usize);

impl PartialEq for Due {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Due {}
impl PartialOrd for Due {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Due {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}

/// The distance along the surface of heights `z` from the `seeds` (points and what they start at)
/// to every point of `mask`, never leaving it; infinite where it can't be reached.
pub fn distances(g: &Grid, z: &[f64], mask: &[bool], seeds: &[(usize, f64)]) -> Vec<f64> {
    let mut far = vec![f64::INFINITY; g.count()];
    let mut done = vec![false; g.count()];
    let mut queue = BinaryHeap::new();
    let on = |k: usize| mask.get(k).copied().unwrap_or(false);
    for &(k, d) in seeds.iter().filter(|(k, _)| on(*k)) {
        if let Some(f) = far.get_mut(k)
            && d < *f
        {
            *f = d;
            queue.push(Due(d, k));
        }
    }
    let height = |k: usize| z.get(k).copied().unwrap_or(0.0);
    while let Some(Due(_, k)) = queue.pop() {
        if done.get(k).copied().unwrap_or(true) {
            continue;
        }
        if let Some(d) = done.get_mut(k) {
            *d = true;
        }
        for n in g.round(k).into_iter().flatten() {
            if !on(n) || done.get(n).copied().unwrap_or(true) {
                continue;
            }
            // From the point just settled and each of its two neighbours round `n`.
            let ring = g.round(n);
            let Some(at) = ring.iter().position(|r| *r == Some(k)) else { continue };
            let reach = |r: usize| {
                let (dx, dy) = if r.is_multiple_of(2) { (g.h, 0.0) } else { (g.h, g.h) };
                (dx * dx + dy * dy, r)
            };
            let known = |r: usize| ring.get(r).copied().flatten().filter(|m| done.get(*m).copied().unwrap_or(false));
            let mut best = {
                let dz = height(k) - height(n);
                far.get(k).copied().unwrap_or(f64::INFINITY) + sqrt(reach(at).0 + dz * dz)
            };
            for side in [(at + 1) % 8, (at + 7) % 8] {
                let Some(m) = known(side) else { continue };
                let (ta, tb) = (far.get(k).copied().unwrap_or(f64::INFINITY), far.get(m).copied().unwrap_or(f64::INFINITY));
                let (za, zb) = (height(k) - height(n), height(m) - height(n));
                // In plan the two are at 45°, one straight and one across the corner: their product is h².
                let (aa, bb, ab) = (reach(at).0 + za * za, reach(side).0 + zb * zb, g.h * g.h + za * zb);
                if let Some(t) = plane_wave(aa, bb, ab, ta, tb) {
                    best = best.min(t);
                }
            }
            if let Some(f) = far.get_mut(n)
                && best < *f
            {
                *f = best;
                queue.push(Due(best, n));
            }
        }
    }
    far
}

/// When a straight wave that passes two points at `ta` and `tb` reaches the corner they are at
/// (`aa`, `bb`, `ab`: the products of the two ways there), if it comes from between them.
fn plane_wave(aa: f64, bb: f64, ab: f64, ta: f64, tb: f64) -> Option<f64> {
    let det = aa * bb - ab * ab;
    if !(det > 1e-12 * aa * bb && ta.is_finite() && tb.is_finite()) {
        return None;
    }
    let (qa, qb, qc) = (bb / det, aa / det, -ab / det);
    let (s1, s2) = (qa + qb + 2.0 * qc, (qa + qc) * ta + (qb + qc) * tb);
    let s3 = qa * ta * ta + 2.0 * qc * ta * tb + qb * tb * tb - 1.0;
    let disc = s2 * s2 - s1 * s3;
    if disc < 0.0 || s1 <= 0.0 {
        return None;
    }
    let t = (s2 + sqrt(disc)) / s1;
    let (da, db) = (t - ta, t - tb);
    (da >= 0.0 && db >= 0.0 && qa * da + qc * db >= 0.0 && qc * da + qb * db >= 0.0).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(shape: Shape, diameter: f64) -> Tool {
        Tool { diameter, ..Tool::template(shape) }
    }

    /// Two triangles.
    fn quad(a: P3, b: P3, c: P3, d: P3) -> Vec<Triangle> {
        vec![[a, b, c], [a, c, d]]
    }

    fn body(triangles: Vec<Triangle>) -> Body {
        Body { picked: vec![false; triangles.len()], triangles }
    }

    /// The lowest tip height by brute force: every place of the cutter against the triangle's points.
    fn slowly(c: &Cutter, t: &Triangle, p: P2) -> f64 {
        let n = 400;
        let mut z = f64::NEG_INFINITY;
        for i in 0..=n {
            for j in 0..=(n - i) {
                let (u, v) = (i as f64 / n as f64, j as f64 / n as f64);
                let q: Vec<f64> = (0..3).map(|k| t[0][k] + (t[1][k] - t[0][k]) * u + (t[2][k] - t[0][k]) * v).collect();
                let d = hypot(q[0] - p[0], q[1] - p[1]);
                if d <= c.radius {
                    z = z.max(q[2] - c.height(d));
                }
            }
        }
        z
    }

    #[test]
    fn every_cutter_rests_on_a_triangle_where_trying_every_point_says() {
        let triangles: [Triangle; 5] = [
            [[0.0, 0.0, 0.0], [10.0, 0.0, 3.0], [2.0, 9.0, 6.0]],
            [[0.0, 0.0, 5.0], [8.0, 1.0, 5.0], [3.0, 7.0, 5.0]],
            [[0.0, 0.0, 0.0], [4.0, 0.0, 12.0], [0.0, 5.0, 1.0]],
            [[0.0, 0.0, 9.0], [6.0, 6.0, 0.0], [0.0, 6.0, 2.0]],
            [[1.0, 1.0, 0.0], [1.5, 1.0, 4.0], [1.0, 1.6, 2.0]],
        ];
        let v = |tip_angle, tip_diameter| Shape::VBit { tip_angle, tip_diameter };
        for shape in [Shape::FlatEndMill, Shape::BallEndMill, v(60.0, 0.0), v(90.0, 1.0)] {
            for leave in [0.0, 0.4] {
                let c = Cutter::new(&tool(shape, 4.0), leave).unwrap();
                for t in &triangles {
                    for k in 0..49 {
                        let p = [-2.0 + 2.0 * (k % 7) as f64 + 0.03, -2.0 + 2.0 * (k / 7) as f64 + 0.07];
                        let (fast, slow) = (c.on(t, p), slowly(&c, t, p));
                        // The points tried are close together, so they can only fall a little short.
                        assert!(fast >= slow - 1e-9, "{shape:?} {t:?} {p:?}: {fast} is below {slow}");
                        assert!(slow.is_infinite() || fast <= slow + 0.2, "{shape:?} {t:?} {p:?}: {fast} is far above {slow}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_tip_rests_on_level_ground_and_climbs_a_wall_a_radius_early() {
        let mut t = quad([0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0]);
        t.extend(quad([20.0, 0.0, 0.0], [20.0, 0.0, 8.0], [20.0, 20.0, 8.0], [20.0, 20.0, 0.0]));
        t.extend(quad([20.0, 0.0, 8.0], [30.0, 0.0, 8.0], [30.0, 20.0, 8.0], [20.0, 20.0, 8.0]));
        let b = body(t);
        assert_eq!(b.levels(), vec![8.0, 0.0]);
        for shape in [Shape::FlatEndMill, Shape::BallEndMill] {
            let s = Surface::new(&b, false, Cutter::new(&tool(shape, 4.0), 0.0).unwrap(), 0.0).unwrap();
            assert!(s.at([10.0, 10.0]).abs() < 1e-9);
            assert!(s.at([17.99, 10.0]).abs() < 1e-9);
            assert!(s.at([18.01, 10.0]) > 5.0, "{shape:?} {}", s.at([18.01, 10.0]));
            assert!((s.at([25.0, 10.0]) - 8.0).abs() < 1e-9);
            assert!(s.at([50.0, 10.0]).is_infinite());
        }
        let left = Surface::new(&b, false, Cutter::new(&tool(Shape::FlatEndMill, 4.0), 0.5).unwrap(), 0.3).unwrap();
        assert!((left.at([10.0, 10.0]) - 0.3).abs() < 1e-9);
        assert!((left.at([17.45, 10.0]) - 0.3).abs() < 1e-9 && left.at([17.55, 10.0]) > 8.0);
    }

    #[test]
    fn outlines_go_round_areas_and_the_holes_in_them() {
        let g = Grid::over([-10.0, -10.0], [10.0, 10.0], 0.5).unwrap();
        let ring = |p: P2| (3.0..8.0).contains(&hypot(p[0], p[1]));
        let inside = g.map(ring).unwrap();
        let all = outlines(&g, &inside, |a, b| edge_between(g.point(a), g.point(b), ring), ring);
        assert_eq!(all.len(), 2);
        let area = |l: &[P2]| (0..l.len()).map(|i| (l[i], l[(i + 1) % l.len()])).map(|(a, b)| (a[0] * b[1] - b[0] * a[1]) / 2.0).sum::<f64>();
        let mut areas: Vec<f64> = all.iter().map(|l| area(l)).collect();
        areas.sort_by(f64::total_cmp);
        // The inside is on the left: anticlockwise outside, clockwise round the hole.
        assert!((areas[0] + 28.27).abs() < 0.3 && (areas[1] - 201.06).abs() < 0.8, "{areas:?}");
        for p in all.iter().flatten() {
            let r = hypot(p[0], p[1]);
            assert!((r - 3.0).abs() < 2e-3 || (r - 8.0).abs() < 2e-3, "{r}");
        }
        // Corners that only touch stay whole, closed outlines.
        let chequer = |p: P2| ((p[0].floor() + p[1].floor()) as i64).rem_euclid(2) == 0;
        let inside = g.map(chequer).unwrap();
        for l in outlines(&g, &inside, |a, b| edge_between(g.point(a), g.point(b), chequer), chequer) {
            assert!(area(&l).abs() > 0.1);
        }
    }

    #[test]
    fn distance_runs_along_the_slope() {
        let g = Grid::over([0.0, 0.0], [20.0, 20.0], 0.25).unwrap();
        // A plane at 45° up X.
        let z = g.map(|p| p[0]).unwrap();
        let mask = vec![true; g.count()];
        let start = g.nearest([10.0, 10.0]).unwrap();
        let d = distances(&g, &z, &mask, &[(start, 0.0)]);
        let c = g.point(start);
        for (k, d) in d.iter().enumerate() {
            let p = g.point(k);
            let (x, y) = (p[0] - c[0], p[1] - c[1]);
            let want = sqrt(2.0 * x * x + y * y);
            assert!((d - want).abs() < 0.25 + 0.03 * want, "at {x} {y}: {d}, not {want}");
        }
    }

    #[test]
    fn hostile_surfaces_are_refused() {
        assert!(Body::default().validate().is_err());
        assert!(body(vec![[[f64::NAN; 3]; 3]]).validate().is_err());
        assert!(body(vec![[[1e300, 0.0, 0.0]; 3]]).validate().is_err());
        let b = body(vec![[[1.0; 3]; 3]]);
        assert!(b.validate().is_ok());
        assert!(Surface::new(&b, true, Cutter::line(), 0.0).is_err(), "nothing is picked");
        assert!(Surface::new(&b, false, Cutter::line(), 0.0).unwrap().at([f64::NAN, 0.0]).is_infinite());
        assert!(Cutter::new(&tool(Shape::BallEndMill, f64::NAN), 0.0).is_err());
        assert!(Grid::over([0.0; 2], [f64::INFINITY, 1.0], 0.1).is_err());
    }
}
