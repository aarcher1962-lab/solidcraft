//! The walks along the edge of the material, and the search for where the next one starts.

use super::*;

/// The planner's state: what is still uncut, and where the cutter's centre may go.
pub(super) struct Planner {
    pub(super) g: Grid,
    /// The cutter's radius.
    pub(super) r: f64,
    /// Walk step (mm).
    pub(super) step: f64,
    /// The load width (mm).
    pub(super) load: f64,
    /// How far inside the exact reach outline a step's ends must stay, so the straight step
    /// between them does too (mm).
    pub(super) margin: f64,
    /// 1 where material is still uncut.
    pub(super) material: Vec<u8>,
    /// Whether each cell's centre is inside the reach outline.
    pub(super) in_reach: Vec<bool>,
    /// Squared distance (cells) to the nearest cell outside the reach outline.
    pub(super) clear_sq: Vec<f64>,
    /// Squared distance (cells) to the nearest cell inside it.
    pub(super) out_sq: Vec<f64>,
    /// The exact reach outline: anticlockwise round the outside, clockwise round islands.
    pub(super) outline: Vec<Polyline<f64>>,
    /// Material the walks go after: all but a load-wide strip along the walls, which the wall
    /// passes take.
    pub(super) target: Vec<bool>,
    /// The coarse grid's cell size in fine cells (0 until it is set up) and its row length.
    pub(super) cc: usize,
    pub(super) cnx: usize,
    /// Per coarse cell, how many fine cells hold material, and material still wanted.
    pub(super) any: Vec<u32>,
    pub(super) want: Vec<u32>,
    /// Material keeps to the cutter's right (climb) or left.
    pub(super) side: f64,
    pub(super) steps: usize,
}

impl Planner {
    /// Whether the cutter's centre may stand at `p`.
    fn may_stand(&self, p: [f64; 2]) -> bool {
        let Some(k) = self.g.cell(p) else { return false };
        let h = self.g.h;
        let (Some(&inside), Some(&clear), Some(&out)) = (self.in_reach.get(k), self.clear_sq.get(k), self.out_sq.get(k)) else { return false };
        if inside && clear.sqrt() * h > self.margin + 2.3 * h {
            return true;
        }
        if !inside && out.sqrt() * h > 2.3 * h {
            return false;
        }
        let v = Vector2::new(p[0], p[1]);
        let winding: i32 = self.outline.iter().map(|pl| pl.winding_number(v)).sum();
        winding != 0 && self.outline.iter().all(|pl| pl.closest_point(v, 1e-9).is_none_or(|c| c.distance >= self.margin))
    }

    /// Whether the grid alone shows the cutter's centre may stand at cell `k`.
    fn surely_stands(&self, k: usize) -> bool {
        let h = self.g.h;
        self.in_reach.get(k).copied().unwrap_or(false) && self.clear_sq.get(k).is_some_and(|c| c.sqrt() * h > self.margin + 2.3 * h)
    }

    /// The uncut cells the cutter passes over moving from `a` to `b`, cleared when `cut`.
    pub(super) fn sweep(&mut self, a: [f64; 2], b: [f64; 2], cut: bool) -> usize {
        let g = self.g;
        let Some((j0, j1)) = g.rows(a[1].min(b[1]) - self.r, a[1].max(b[1]) + self.r) else { return 0 };
        let mut count = 0;
        for j in j0..=j1 {
            let Some((lo, hi)) = capsule_span(a, b, self.r, g.row_y(j)) else { continue };
            let Some((i0, i1)) = g.columns(lo, hi) else { continue };
            let base = j * g.nx;
            if let Some(cells) = self.material.get_mut(base + i0..=base + i1) {
                if !cut {
                    count += cells.iter().map(|&c| usize::from(c)).sum::<usize>();
                    continue;
                }
                for (i, c) in cells.iter_mut().enumerate() {
                    if *c == 1 {
                        *c = 0;
                        count += 1;
                        if let (Some(cj), Some(ci)) = (j.checked_div(self.cc), (i0 + i).checked_div(self.cc)) {
                            let kc = cj * self.cnx + ci;
                            if let Some(n) = self.any.get_mut(kc) {
                                *n = n.saturating_sub(1);
                            }
                            if self.target.get(base + i0 + i).copied().unwrap_or(false)
                                && let Some(n) = self.want.get_mut(kc)
                            {
                                *n = n.saturating_sub(1);
                            }
                        }
                    }
                }
            }
        }
        count
    }

    /// The width of the bite moving from `a` to `b`: area newly cut per millimetre moved.
    fn bite(&mut self, a: [f64; 2], b: [f64; 2]) -> f64 {
        let len = hypot(b[0] - a[0], b[1] - a[1]).max(1e-9);
        self.sweep(a, b, false) as f64 * self.g.h * self.g.h / len
    }

    /// Clears every cell within `radius` of `c`.
    pub(super) fn clear_disc(&mut self, c: [f64; 2], radius: f64) {
        let saved = self.r;
        self.r = radius;
        self.sweep(c, c, true);
        self.r = saved;
    }

    /// The direction `turn` radians from `heading` towards the material.
    pub(super) fn turned(&self, heading: [f64; 2], turn: f64) -> [f64; 2] {
        let a = -self.side * turn;
        let (s, c) = (sin(a), cos(a));
        [heading[0] * c - heading[1] * s, heading[0] * s + heading[1] * c]
    }

    /// Walks along the material's edge from `start`, heading `heading`, until it runs out of
    /// material or can't go on without biting too much. Returns the points cut through and the
    /// area cut (mm²).
    pub(super) fn walk(&mut self, start: [f64; 2], heading: [f64; 2], first_turn: f64) -> Result<(Vec<[f64; 2]>, f64)> {
        let mut at = start;
        let mut heading = heading;
        let mut points = Vec::new();
        let mut kept = 0;
        let mut area = 0.0;
        let mut air = 0.0;
        let mut widest = first_turn;
        let air_limit = 2.0 * self.r;
        let quiet = 0.1 * self.load;
        let coarse = std::f64::consts::PI / 12.0;
        loop {
            self.steps += 1;
            if self.steps > MAX_MOVES {
                return Err(MachiningError::Invalid(format!("adaptive clearing needs more than {MAX_MOVES} steps: use a larger load width or tool")));
            }
            // From the most into the material to the least: the first turn that bites no wider
            // than the load, refined between it and the turn before.
            let ok = |pl: &mut Self, turn: f64| -> Option<([f64; 2], f64)> {
                let d = pl.turned(heading, turn);
                let to = [at[0] + d[0] * pl.step, at[1] + d[1] * pl.step];
                if !pl.may_stand(to) {
                    return None;
                }
                let w = pl.bite(at, to);
                (w <= 0.9 * pl.load).then_some((to, w))
            };
            let mut found: Option<(f64, [f64; 2], f64)> = None;
            let mut turn = widest;
            let mut before: Option<f64> = None;
            while turn >= -widest - 1e-9 {
                if let Some((to, w)) = ok(self, turn) {
                    found = Some((turn, to, w));
                    break;
                }
                before = Some(turn);
                turn -= coarse;
            }
            if found.is_none() {
                // Hemmed in: try turning further, back the way it came.
                let mut t = turn;
                while t >= -std::f64::consts::PI - 1e-9 {
                    if let Some((to, w)) = ok(self, t) {
                        found = Some((t, to, w));
                        break;
                    }
                    before = Some(t);
                    t -= coarse;
                }
            }
            let Some((mut good, mut to, mut w)) = found else {
                break;
            };
            if let Some(mut bad) = before {
                for _ in 0..6 {
                    let mid = (good + bad) / 2.0;
                    match ok(self, mid) {
                        Some((t, wm)) => {
                            good = mid;
                            to = t;
                            w = wm;
                        }
                        None => bad = mid,
                    }
                }
            } else {
                // Even the turn furthest into the material bites less than the load: the edge has
                // fallen away. Take the turn that bites most.
                let mut t = turn - coarse;
                while t >= -widest - 1e-9 {
                    if let Some((tt, wt)) = ok(self, t)
                        && wt > w + 1e-12
                    {
                        to = tt;
                        w = wt;
                    }
                    t -= coarse;
                }
            }
            let cut = self.sweep(at, to, true) as f64 * self.g.h * self.g.h;
            area += cut;
            heading = [(to[0] - at[0]) / self.step, (to[1] - at[1]) / self.step];
            at = to;
            points.push(to);
            if w < quiet {
                air += self.step;
                if air > air_limit {
                    break;
                }
            } else {
                air = 0.0;
                kept = points.len();
            }
            widest = std::f64::consts::FRAC_PI_2;
        }
        points.truncate(kept);
        Ok((points, area))
    }

    /// The nearest uncut cell to `p` within `reach` mm.
    pub(super) fn nearest_material(&self, p: [f64; 2], reach: f64) -> Option<[f64; 2]> {
        let g = self.g;
        let (j0, j1) = g.rows(p[1] - reach, p[1] + reach)?;
        let (i0, i1) = g.columns(p[0] - reach, p[0] + reach)?;
        let mut best: Option<([f64; 2], f64)> = None;
        for j in j0..=j1 {
            for i in i0..=i1 {
                let k = j * g.nx + i;
                if self.material.get(k).copied() == Some(1) && self.target.get(k).copied().unwrap_or(false) {
                    let c = g.centre(k);
                    let d = hypot(c[0] - p[0], c[1] - p[1]);
                    if best.is_none_or(|b| d < b.1) {
                        best = Some((c, d));
                    }
                }
            }
        }
        best.map(|b| b.0)
    }

    /// Whether the cutter's centre stays where it may all the way straight from `a` to `b`.
    pub(super) fn inside_way(&self, a: [f64; 2], b: [f64; 2]) -> bool {
        let len = hypot(b[0] - a[0], b[1] - a[1]);
        let n = (len / (self.step / 2.0)).ceil().clamp(1.0, 1e7) as usize;
        (0..=n).all(|k| {
            let t = k as f64 / n as f64;
            self.may_stand([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
        })
    }

    /// Whether the cutter can move straight from `a` to `b` at the cutting depth: its centre stays
    /// where it may, and it cuts no more than scraps on the way.
    pub(super) fn clear_way(&mut self, a: [f64; 2], b: [f64; 2]) -> bool {
        let len = hypot(b[0] - a[0], b[1] - a[1]);
        let n = (len / (self.step / 2.0)).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            if !self.may_stand([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]) {
                return false;
            }
        }
        self.sweep(a, b, false) as f64 * self.g.h * self.g.h <= 0.1 * self.load * len.max(self.step)
    }

    /// A way through cleared space from `from` to the nearest spot next to material, with the spot,
    /// searched on the coarse grid. `None` when no such spot is reachable in cleared space.
    pub(super) fn find_next(
        &self,
        from: [f64; 2],
        c: &Coarse,
        material_sq: &[f64],
        target_sq: &[f64],
        tried: &[bool],
    ) -> Option<(Vec<[f64; 2]>, [f64; 2])> {
        let g = c.g;
        let start = g.cell(from)?;
        let mut parent = vec![u32::MAX; g.len()];
        let mut queue = std::collections::VecDeque::new();
        *parent.get_mut(start)? = start as u32;
        queue.push_back(start);
        let mut goal = None;
        while let Some(k) = queue.pop_front() {
            if k != start && c.near(self, target_sq, k) && !tried.get(k).copied().unwrap_or(true) {
                goal = Some(k);
                break;
            }
            let (i, j) = ((k % g.nx) as isize, (k / g.nx) as isize);
            for (di, dj) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let (ni, nj) = (i + di, j + dj);
                if ni < 0 || nj < 0 || ni >= g.nx as isize || nj >= g.ny as isize {
                    continue;
                }
                let nk = nj as usize * g.nx + ni as usize;
                if parent.get(nk).copied() == Some(u32::MAX) && c.free(self, material_sq, nk) {
                    if let Some(p) = parent.get_mut(nk) {
                        *p = k as u32;
                    }
                    queue.push_back(nk);
                }
            }
        }
        let goal = goal?;
        let mut cells = vec![goal];
        let mut k = goal;
        while k != start {
            k = *parent.get(k)? as usize;
            cells.push(k);
            if cells.len() > g.len() {
                return None;
            }
        }
        cells.reverse();
        let mut path: Vec<[f64; 2]> = vec![from];
        path.extend(cells.iter().skip(1).map(|&k| g.centre(k)));
        Some((path, g.centre(goal)))
    }

    /// Straightens a way found cell by cell into the fewest clear straight moves; `None` when a
    /// piece of it isn't clear at the cutting depth.
    pub(super) fn straighten(&mut self, path: &[[f64; 2]]) -> Option<Vec<[f64; 2]>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 1 < path.len() {
            // Grow the reach while clear, then narrow down to the furthest clear point.
            let mut good = i;
            let mut jump = 1;
            let mut bad = path.len();
            while i + jump < path.len() {
                if self.clear_way(*path.get(i)?, *path.get(i + jump)?) {
                    good = i + jump;
                    jump *= 2;
                } else {
                    bad = i + jump;
                    break;
                }
            }
            while bad > good + 1 {
                let mid = (good + bad) / 2;
                if self.clear_way(*path.get(i)?, *path.get(mid)?) {
                    good = mid;
                } else {
                    bad = mid;
                }
            }
            if good == i {
                return None;
            }
            out.push(*path.get(good)?);
            i = good;
        }
        Some(out)
    }

    /// Where to enter next: the spot with the most room around it whose cutter would sit over
    /// material still wanted, and the helix radius that fits there.
    pub(super) fn entry(&self, c: &Coarse, target_sq: &[f64]) -> Option<([f64; 2], f64)> {
        let reach_sq = sq((self.r + 0.71 * c.g.h) / c.g.h);
        let (k, clear) = (0..c.g.len())
            .filter(|&k| c.stands.get(k).copied().unwrap_or(false) && target_sq.get(k).is_some_and(|d| *d <= reach_sq))
            .filter_map(|k| c.clear.get(k).map(|cl| (k, *cl)))
            .fold(None, |best: Option<(usize, f64)>, x| if best.is_none_or(|b| x.1 > b.1) { Some(x) } else { best })?;
        let room = clear - self.margin - 2.3 * self.g.h;
        let radius = (0.9 * self.r).min(room);
        Some((c.g.centre(k), if radius >= 0.1 * self.r { radius } else { 0.0 }))
    }
}

/// A coarser grid over the fine one for finding where to go next: each coarse cell is `c` fine
/// cells square, holds material if any of its fine cells does, and may hold the cutter's centre
/// only if all its fine cells surely may. Distances measured on it are allowed a cell's
/// half-diagonal of slack.
pub(super) struct Coarse {
    pub(super) g: Grid,
    pub(super) c: usize,
    /// Whether the cutter's centre surely may stand anywhere in the cell.
    stands: Vec<bool>,
    /// Room round the cell's centre to the edge of where the centre may go (mm).
    pub(super) clear: Vec<f64>,
}

impl Coarse {
    pub(super) fn new(pl: &Planner, c: usize) -> Self {
        let f = pl.g;
        let g = Grid { x0: f.x0, y0: f.y0, h: f.h * c as f64, nx: f.nx.div_ceil(c), ny: f.ny.div_ceil(c) };
        let mut stands = vec![true; g.len()];
        for k in 0..f.len() {
            let (i, j) = (k % f.nx / c, k / f.nx / c);
            if !pl.surely_stands(k)
                && let Some(s) = stands.get_mut(j * g.nx + i)
            {
                *s = false;
            }
        }
        // Cells that run off the fine grid's edge can't hold the centre.
        for (kc, s) in stands.iter_mut().enumerate() {
            let (i, j) = (kc % g.nx, kc / g.nx);
            if (i + 1) * c > f.nx || (j + 1) * c > f.ny {
                *s = false;
            }
        }
        let clear = (0..g.len()).map(|kc| f.cell(g.centre(kc)).and_then(|k| pl.clear_sq.get(k)).map_or(0.0, |d| d.sqrt() * f.h)).collect();
        Coarse { g, c, stands, clear }
    }

    /// Starts the planner's counts of material per coarse cell.
    pub(super) fn count(&self, pl: &mut Planner) {
        let f = pl.g;
        pl.cc = self.c;
        pl.cnx = self.g.nx;
        pl.any = vec![0; self.g.len()];
        pl.want = vec![0; self.g.len()];
        for (k, m) in pl.material.iter().enumerate() {
            if *m == 1 {
                let kc = (k / f.nx / self.c) * self.g.nx + k % f.nx / self.c;
                if let Some(n) = pl.any.get_mut(kc) {
                    *n += 1;
                }
                if pl.target.get(k).copied().unwrap_or(false)
                    && let Some(n) = pl.want.get_mut(kc)
                {
                    *n += 1;
                }
            }
        }
    }

    /// The coarse cells holding material still uncut, and holding material still wanted.
    pub(super) fn occupancy(&self, pl: &Planner) -> (Vec<bool>, Vec<bool>) {
        (pl.any.iter().map(|n| *n > 0).collect(), pl.want.iter().map(|n| *n > 0).collect())
    }

    /// Whether the cutter at cell `k`'s centre is surely clear of all material.
    pub(super) fn free(&self, pl: &Planner, material_sq: &[f64], k: usize) -> bool {
        self.stands.get(k).copied().unwrap_or(false) && material_sq.get(k).is_some_and(|d| d.sqrt() * self.g.h - 0.71 * self.g.h > pl.r)
    }

    /// Whether wanted material lies close enough to cell `k` for a walk from there to reach it.
    pub(super) fn near(&self, pl: &Planner, target_sq: &[f64], k: usize) -> bool {
        target_sq.get(k).is_some_and(|d| d.sqrt() * self.g.h <= pl.r + 1.5 * pl.step + 0.71 * self.g.h)
    }
}

/// Points dropped from a run of straight moves where the run stays within `tol` of them.
pub(super) fn merge(points: &[[f64; 2]], from: [f64; 2], tol: f64) -> Vec<[f64; 2]> {
    let mut all = Vec::with_capacity(points.len() + 1);
    all.push(from);
    all.extend_from_slice(points);
    let n = all.len();
    if n <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (all[a], all[b]);
        let len = hypot(pb[0] - pa[0], pb[1] - pa[1]);
        let (mut far, mut at) = (0.0, a);
        for (k, p) in all.iter().enumerate().take(b).skip(a + 1) {
            let d = if len < 1e-12 {
                hypot(p[0] - pa[0], p[1] - pa[1])
            } else {
                ((pb[0] - pa[0]) * (pa[1] - p[1]) - (pa[0] - p[0]) * (pb[1] - pa[1])).abs() / len
            };
            if d > far {
                far = d;
                at = k;
            }
        }
        if far > tol {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    all.iter().zip(&keep).skip(1).filter(|(_, k)| **k).map(|(p, _)| *p).collect()
}
