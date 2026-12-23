//! Rings of even distance along the surface: scallop, geodesic and blend.

use super::*;

/// The grid over the body with the tip's height at each point and whether passes run there.
pub(super) struct Ground {
    pub(super) g: Grid,
    pub(super) z: Vec<f64>,
    pub(super) on: Vec<bool>,
}

impl Ground {
    pub(super) fn new(plan: &Plan<'_>, runs: &(impl Fn(P2, f64) -> bool + Sync)) -> Result<Self> {
        let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], 0.0)?;
        let all = g.map(|p| {
            let z = plan.height(p);
            (z, runs(p, z))
        })?;
        Ok(Self { z: all.iter().map(|a| a.0).collect(), on: all.iter().map(|a| a.1).collect(), g })
    }

    pub(super) fn is(&self, k: usize) -> bool {
        self.on.get(k).copied().unwrap_or(false)
    }

    /// The points at the edge of where passes run, half a square from it.
    fn rim(&self) -> Vec<(usize, f64)> {
        (0..self.g.count())
            .filter(|k| self.is(*k) && self.g.round(*k).iter().any(|n| n.is_none_or(|n| !self.is(n))))
            .map(|k| (k, self.g.h / 2.0))
            .collect()
    }

    /// The points near `lines`, with how far along the surface they are from them.
    pub(super) fn near(&self, plan: &Plan<'_>, lines: &[Line]) -> Vec<(usize, f64)> {
        let mut best: std::collections::BTreeMap<usize, f64> = std::collections::BTreeMap::new();
        for l in lines {
            let n = (line_length(l) / (self.g.h / 2.0)).ceil().clamp(1.0, 1e6) as usize;
            for p in evenly(l, n) {
                let Some(k) = self.g.nearest(p) else { continue };
                let z = plan.height(p);
                for k in self.g.round(k).into_iter().flatten().chain([k]) {
                    let q = self.g.point(k);
                    let d = apart([p[0], p[1], z], [q[0], q[1], self.z.get(k).copied().unwrap_or(z)]);
                    let had = best.entry(k).or_insert(f64::INFINITY);
                    *had = had.min(d);
                }
            }
        }
        best.into_iter().collect()
    }

    /// The outlines round where `far` is more than `d`, each point with whether it lies between two
    /// places passes run rather than at their edge.
    pub(super) fn further(&self, far: &[f64], d: f64) -> Vec<Vec<(P2, bool)>> {
        let at = |k: usize| far.get(k).copied().filter(|f| f.is_finite());
        let inside: Vec<bool> = (0..self.g.count()).map(|k| at(k).is_some_and(|f| f > d)).collect();
        let cross = |a: usize, b: usize| {
            let (p, q) = (self.g.point(a), self.g.point(b));
            let (fa, fb) = (at(a).unwrap_or(d), at(b).unwrap_or(-self.g.h / 2.0));
            let t = if fa - fb > 1e-12 { ((fa - d) / (fa - fb)).clamp(0.0, 1.0) } else { 0.0 };
            ([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t], at(b).is_some())
        };
        outlines(&self.g, &inside, cross, |p| self.g.nearest(p).is_some_and(|k| inside.get(k).copied().unwrap_or(false)))
    }

    /// Which separate area of the points `inside` each belongs to, from 1, and how far the furthest
    /// point of each is.
    fn areas(&self, far: &[f64], d: f64) -> (Vec<u32>, Vec<f64>) {
        let more = |k: usize| far.get(k).is_some_and(|f| f.is_finite() && *f > d);
        let mut label = vec![0_u32; self.g.count()];
        let mut most = vec![0.0];
        for k in 0..self.g.count() {
            if !more(k) || label.get(k).is_none_or(|l| *l != 0) {
                continue;
            }
            let id = u32::try_from(most.len()).unwrap_or(u32::MAX);
            let mut furthest = 0.0_f64;
            let mut stack = vec![k];
            while let Some(k) = stack.pop() {
                let Some(l) = label.get_mut(k).filter(|l| **l == 0) else { continue };
                *l = id;
                furthest = furthest.max(far.get(k).copied().unwrap_or(0.0));
                stack.extend(self.g.round(k).into_iter().flatten().filter(|n| more(*n) && label.get(*n) == Some(&0)));
            }
            most.push(furthest);
        }
        (label, most)
    }
}

/// Rings in from the edge of where `runs` lets passes go, a stepover apart along the surface, and
/// one more in any middle the last ring leaves too wide. With `snug` the first runs right along the edge itself, a hair inside.
pub(super) fn rings_along(plan: &Plan<'_>, runs: &(impl Fn(P2, f64) -> bool + Sync), snug: bool) -> Result<Vec<Pass>> {
    let ground = Ground::new(plan, runs)?;
    let far = distances(&ground.g, &ground.z, &ground.on, &ground.rim());
    let deepest = far.iter().copied().filter(|f| f.is_finite()).fold(0.0, f64::max);
    let n = count_of((deepest / plan.step).floor() + 1.0, "passes")?;
    let rings = each(2 * n, |i| {
        let whole = i % 2 == 0;
        let d = (i / 2) as f64 * plan.step
            + if whole && i == 0 && snug {
                ground.g.h * 0.55
            } else if whole {
                1e-3
            } else {
                plan.step / 2.0
            };
        let next = ((i / 2) + 1) as f64 * plan.step + 1e-3;
        let loops = ground.further(&far, d);
        if whole {
            return loops;
        }
        // Between two rings only where the next one never comes.
        let (label, most) = ground.areas(&far, d);
        let ends = |l: &Vec<(P2, bool)>| {
            let near = l.first().and_then(|(p, _)| ground.g.nearest(*p));
            let all = near.into_iter().flat_map(|k| ground.g.round(k).into_iter().flatten().chain([k]));
            let id = all.filter_map(|k| label.get(k)).copied().find(|id| *id != 0);
            id.and_then(|id| most.get(id as usize)).is_some_and(|m| *m <= next)
        };
        loops.into_iter().filter(ends).collect()
    })?;
    let turn = plan.op.direction == Direction::Conventional;
    // A hair clear of the edge all round, so rounding and thinning never put a point over it.
    let free = |p: P2| {
        [[0.0, 0.0], [PENCIL_GAP, 0.0], [-PENCIL_GAP, 0.0], [0.0, PENCIL_GAP], [0.0, -PENCIL_GAP]].iter().all(|d| {
            let q = [p[0] + d[0], p[1] + d[1]];
            runs(q, plan.height(q))
        })
    };
    let lines: Vec<Line> = rings
        .into_iter()
        .enumerate()
        .flat_map(|(i, all)| all.into_iter().map(move |l| (i, l)))
        .map(|(i, l)| {
            let ring: Vec<P2> = l.iter().map(|(p, _)| *p).collect();
            let ring = if i == 0 && snug { settle(&to_edge(&ring, ground.g.h, &free), ground.g.h, &free) } else { ring };
            let mut points = thin_ring(&ring, 0.002);
            if turn {
                points.reverse();
            }
            Line { points, closed: true }
        })
        .filter(|l| l.points.len() > 2 && line_length(l) > 2.0 * ground.g.h)
        .collect();
    plan.drape_all(&lines, |p, _| plan.line.at(p).is_finite())
}

/// The stretches of outlines that don't run along the edge of where passes go.
pub(super) fn inner_lines(loops: Vec<Vec<(P2, bool)>>, h: f64) -> Vec<Line> {
    (loops.iter())
        .flat_map(|l| broken(l, |p| [p[0], p[1], 0.0], Direction::Climb))
        .map(|p| Line { closed: p.closed, points: thin(&p.points, 0.005).iter().map(|q| [q[0], q[1]]).collect() })
        .filter(|l| l.points.len() > 1 && line_length(l) > h)
        .collect()
}

/// Passes at even distances along the surface from the curves picked, or from the boundary.
pub(super) fn geodesic(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Pass>> {
    if runs.is_empty() {
        return rings_along(plan, &|p, z| plan.runs(p, z), false);
    }
    let from = curves(runs);
    let ground = Ground::new(plan, &|p, z| plan.runs(p, z))?;
    let far = distances(&ground.g, &ground.z, &ground.on, &ground.near(plan, &from));
    let deepest = far.iter().copied().filter(|f| f.is_finite()).fold(0.0, f64::max);
    let n = count_of((deepest / plan.step).floor(), "passes")?;
    let mut lines = from;
    lines.extend(each(n, |i| inner_lines(ground.further(&far, (i + 1) as f64 * plan.step), ground.g.h))?.into_iter().flatten());
    plan.drape_all(&lines, |p, z| plan.runs(p, z))
}

/// Passes from the first curve to the second, evenly spaced along the surface between them.
pub(super) fn blend(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Pass>> {
    let (a, b, closed) = pair(plan, runs)?;
    // Between them: inside one but not the other when closed, else inside the shape the two make.
    let odd = |ring: &[P2], p: P2| {
        let crossings = ring
            .iter()
            .zip(ring.iter().cycle().skip(1))
            .filter(|(u, v)| (u[1] > p[1]) != (v[1] > p[1]) && p[0] < u[0] + (p[1] - u[1]) / (v[1] - u[1]) * (v[0] - u[0]));
        crossings.count() % 2 == 1
    };
    let coarse = |l: &[P2]| thin(&l.iter().map(|p| [p[0], p[1], 0.0]).collect::<Vec<_>>(), 0.01).iter().map(|p| [p[0], p[1]]).collect::<Vec<P2>>();
    let (ca, cb) = (coarse(&a), coarse(&b));
    let whole: Vec<P2> = ca.iter().chain(cb.iter().rev()).copied().collect();
    let inside = |p: P2| if closed { odd(&ca, p) != odd(&cb, p) } else { odd(&whole, p) };
    let ground = Ground::new(plan, &|p, z| inside(p) && plan.runs(p, z))?;
    let line = |l: &[P2]| Line { points: l.to_vec(), closed: false };
    let (la, lb) = (line(&a), line(&b));
    let from = |l: &Line| distances(&ground.g, &ground.z, &ground.on, &ground.near(plan, std::slice::from_ref(l)));
    let (da, db) = (from(&la), from(&lb));
    let widest = da.iter().zip(&db).filter(|(p, q)| p.is_finite() && q.is_finite()).map(|(p, q)| p + q).fold(0.0, f64::max);
    let n = count_of((widest / plan.step).ceil(), "passes")?;
    let share: Vec<f64> =
        da.iter().zip(&db).map(|(p, q)| if p.is_finite() && q.is_finite() { p / (p + q).max(1e-9) } else { f64::INFINITY }).collect();
    let mut lines = vec![la];
    lines.extend(each(n.saturating_sub(1), |i| inner_lines(ground.further(&share, (i + 1) as f64 / n as f64), ground.g.h))?.into_iter().flatten());
    lines.push(lb);
    plan.drape_all(&lines, |p, z| plan.runs(p, z))
}

// ----- Corners -----
