//! The grid of cells that records what is still uncut, and the distances on it.

use super::*;

/// A grid of square cells over the floor, row by row from the bottom left.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grid {
    pub(super) x0: f64,
    pub(super) y0: f64,
    pub(super) h: f64,
    pub(super) nx: usize,
    pub(super) ny: usize,
}

impl Grid {
    pub(super) fn len(&self) -> usize {
        self.nx * self.ny
    }

    pub(super) fn centre(&self, k: usize) -> [f64; 2] {
        let (i, j) = (k % self.nx, k / self.nx);
        [self.x0 + (i as f64 + 0.5) * self.h, self.y0 + (j as f64 + 0.5) * self.h]
    }

    /// The cell holding `p`, if it is on the grid.
    pub(super) fn cell(&self, p: [f64; 2]) -> Option<usize> {
        let fi = ((p[0] - self.x0) / self.h).floor();
        let fj = ((p[1] - self.y0) / self.h).floor();
        if !(fi >= 0.0 && fj >= 0.0 && fi < self.nx as f64 && fj < self.ny as f64) {
            return None;
        }
        Some(fj as usize * self.nx + fi as usize)
    }

    /// The columns whose centres lie in `[a, b]`, clipped to the grid.
    pub(super) fn columns(&self, a: f64, b: f64) -> Option<(usize, usize)> {
        let lo = ((a - self.x0) / self.h - 0.5).ceil().max(0.0);
        let hi = ((b - self.x0) / self.h - 0.5).floor().min(self.nx as f64 - 1.0);
        (lo <= hi && lo.is_finite() && hi.is_finite()).then_some((lo as usize, hi as usize))
    }

    /// The rows whose centres lie in `[a, b]`, clipped to the grid.
    pub(super) fn rows(&self, a: f64, b: f64) -> Option<(usize, usize)> {
        let lo = ((a - self.y0) / self.h - 0.5).ceil().max(0.0);
        let hi = ((b - self.y0) / self.h - 0.5).floor().min(self.ny as f64 - 1.0);
        (lo <= hi && lo.is_finite() && hi.is_finite()).then_some((lo as usize, hi as usize))
    }

    pub(super) fn row_y(&self, j: usize) -> f64 {
        self.y0 + (j as f64 + 0.5) * self.h
    }
}

/// A closed polyline as points, arcs split into chords no more than `sag` off.
pub(super) fn flatten(pl: &Polyline<f64>, sag: f64) -> Vec<[f64; 2]> {
    let v: Vec<_> = pl.iter_vertexes().collect();
    let mut out = Vec::with_capacity(v.len());
    for (i, v1) in v.iter().enumerate() {
        let Some(v2) = v.get(i + 1).or(v.first()) else { continue };
        let seg = Seg::new(*v1, *v2);
        out.push(seg.from);
        if let Some((c, sweep)) = seg.arc {
            let r = hypot(seg.from[0] - c[0], seg.from[1] - c[1]);
            let step = if r > sag { 2.0 * acos(1.0 - sag / r) } else { std::f64::consts::FRAC_PI_2 };
            let n = (sweep.abs() / step.max(1e-4)).ceil().clamp(1.0, 4096.0) as usize;
            for k in 1..n {
                out.push(seg.at(seg.length * k as f64 / n as f64));
            }
        }
    }
    out
}

/// Which cells' centres lie inside `loops` (closed point lists; even-odd, so holes are holes).
pub(super) fn fill(g: &Grid, loops: &[Vec<[f64; 2]>]) -> Vec<bool> {
    let mut crossings: Vec<Vec<f64>> = vec![Vec::new(); g.ny];
    for pts in loops {
        for (i, a) in pts.iter().enumerate() {
            let Some(b) = pts.get(i + 1).or(pts.first()) else { continue };
            if a[1] == b[1] {
                continue;
            }
            let (lo, hi) = if a[1] < b[1] { (a[1], b[1]) } else { (b[1], a[1]) };
            // Half open, [lo, hi): a vertex on a row counts once.
            let j0 = ((lo - g.y0) / g.h - 0.5).ceil().max(0.0);
            let j1 = ((hi - g.y0) / g.h - 0.5).ceil().min(g.ny as f64);
            if !(j0 < j1) {
                continue;
            }
            for j in j0 as usize..j1 as usize {
                let y = g.row_y(j);
                if let Some(row) = crossings.get_mut(j) {
                    row.push(a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
                }
            }
        }
    }
    let mut inside = vec![false; g.len()];
    for (j, row) in crossings.iter_mut().enumerate() {
        row.sort_by(f64::total_cmp);
        for pair in row.as_chunks::<2>().0 {
            let lo = ((pair[0] - g.x0) / g.h - 0.5).ceil().max(0.0);
            let hi = ((pair[1] - g.x0) / g.h - 0.5).ceil().min(g.nx as f64);
            if lo < hi {
                let base = j * g.nx;
                for cell in inside.iter_mut().take(base + hi as usize).skip(base + lo as usize) {
                    *cell = true;
                }
            }
        }
    }
    inside
}

/// Squared distance (in cells) from each cell to the nearest cell where `feature` is true;
/// a large number where there is none. Exact Euclidean (Felzenszwalb and Huttenlocher's method).
pub(super) fn distance_sq(g: &Grid, feature: &[bool]) -> Vec<f64> {
    const FAR: f64 = 1e20;
    let n = g.nx.max(g.ny);
    let mut f = vec![0.0; n];
    let mut d = vec![0.0; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0; n + 1];
    let mut out: Vec<f64> = feature.iter().map(|&on| if on { 0.0 } else { FAR }).collect();
    let mut pass = |len: usize, get: &dyn Fn(usize) -> usize, out: &mut Vec<f64>| {
        for (q, fq) in f.iter_mut().enumerate().take(len) {
            *fq = out.get(get(q)).copied().unwrap_or(FAR);
        }
        // The lower envelope of the parabolas rooted at feature cells only.
        let mut top: Option<usize> = None;
        for (q, &fq) in f.iter().enumerate().take(len) {
            if fq >= FAR {
                continue;
            }
            let qf = q as f64;
            let mut s = f64::NEG_INFINITY;
            while let Some(k) = top {
                let vk = v[k] as f64;
                s = ((fq + qf * qf) - (f[v[k]] + vk * vk)) / (2.0 * qf - 2.0 * vk);
                if s <= z[k] {
                    top = k.checked_sub(1);
                    s = f64::NEG_INFINITY;
                } else {
                    break;
                }
            }
            let k = top.map_or(0, |k| k + 1);
            v[k] = q;
            z[k] = s;
            z[k + 1] = f64::INFINITY;
            top = Some(k);
        }
        if top.is_none() {
            d[..len].fill(FAR);
        } else {
            let mut k = 0;
            for (q, dq_out) in d.iter_mut().enumerate().take(len) {
                while z[k + 1] < q as f64 {
                    k += 1;
                }
                let dq = q as f64 - v[k] as f64;
                *dq_out = (dq * dq + f[v[k]]).min(FAR);
            }
        }
        for (q, &dq) in d.iter().enumerate().take(len) {
            if let Some(cell) = out.get_mut(get(q)) {
                *cell = dq;
            }
        }
    };
    let nx = g.nx;
    for j in 0..g.ny {
        pass(g.nx, &|i| j * nx + i, &mut out);
    }
    for i in 0..g.nx {
        pass(g.ny, &|j| j * nx + i, &mut out);
    }
    out
}

/// The span of x a capsule (every point within `r` of the segment `a`–`b`) covers at height `y`.
pub(super) fn capsule_span(a: [f64; 2], b: [f64; 2], r: f64, y: f64) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for c in [a, b] {
        let dy = y - c[1];
        if dy.abs() <= r {
            let w = (r * r - dy * dy).max(0.0).sqrt();
            lo = lo.min(c[0] - w);
            hi = hi.max(c[0] + w);
        }
    }
    let len = hypot(b[0] - a[0], b[1] - a[1]);
    if len > 1e-12 {
        let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
        let dy = y - a[1];
        // Points a + (dx, dy) with 0 <= along <= len and |across| <= r; both linear in dx.
        let band = |coef: f64, rest: f64, min: f64, max: f64| -> Option<(f64, f64)> {
            if coef.abs() < 1e-12 {
                return (rest >= min && rest <= max).then_some((f64::NEG_INFINITY, f64::INFINITY));
            }
            let (p, q) = ((min - rest) / coef, (max - rest) / coef);
            Some((p.min(q), p.max(q)))
        };
        if let (Some(s), Some(t)) = (band(ux, uy * dy, 0.0, len), band(-uy, ux * dy, -r, r)) {
            let (l, h) = (s.0.max(t.0), s.1.min(t.1));
            if l <= h {
                lo = lo.min(a[0] + l);
                hi = hi.max(a[0] + h);
            }
        }
    }
    (lo <= hi).then_some((lo, hi))
}
