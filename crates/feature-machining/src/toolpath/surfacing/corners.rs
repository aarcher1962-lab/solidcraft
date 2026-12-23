//! Corner and pencil: passes in the inside corners alone.

use super::*;

/// Rings over only what a larger tool left: where this one, resting on the body, is below the
/// lowest surface that one could make.
pub(super) fn corner(plan: &Plan<'_>) -> Result<Vec<Pass>> {
    let d = plan.op.previous_diameter;
    let d = if d > 0.0 { d } else { 2.0 * plan.tool.diameter };
    if d <= plan.tool.diameter + 1e-6 {
        return refuse(format!("the previous tool must be larger than this one ({:.3} mm)", plan.tool.diameter));
    }
    let before = Tool { diameter: d, ..plan.tool.clone() };
    let (small, large) = (Cutter::new(plan.tool, plan.op.stock_to_leave)?, Cutter::new(&before, plan.op.stock_to_leave)?);
    let on_body = Surface::new(plan.body, false, large, plan.op.floor_to_leave)?;
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], 2.0 * large.radius())?;
    let kernel = |c: &Cutter| -> Vec<(isize, isize, f64)> {
        let n = (c.radius() / g.h).floor() as isize;
        let all = (-n..=n).flat_map(|j| (-n..=n).map(move |i| (i, j)));
        all.map(|(i, j)| (i, j, hypot(i as f64 * g.h, j as f64 * g.h)))
            .filter(|(_, _, r)| *r <= c.radius())
            .map(|(i, j, r)| (i, j, c.height(r)))
            .collect()
    };
    let (ks, kl) = (kernel(&small), kernel(&large));
    let tips = g.map(|p| on_body.at(p).max(plan.floor))?;
    let at = |v: &[f64], k: usize, i: isize, j: isize| {
        let (x, y) = ((k % g.nx).checked_add_signed(i)?, (k / g.nx).checked_add_signed(j)?);
        if x < g.nx && y < g.ny { v.get(y * g.nx + x).copied() } else { None }
    };
    // The lowest the larger cutter's surface comes over each point.
    let rows = |f: &(dyn Fn(usize) -> f64 + Sync)| -> Result<Vec<f64>> {
        Ok(each(g.ny, |j| (0..g.nx).map(|i| f(j * g.nx + i)).collect::<Vec<_>>())?.into_iter().flatten().collect())
    };
    let left = rows(&|k| kl.iter().filter_map(|(i, j, up)| Some(at(&tips, k, *i, *j)? + up)).fold(f64::INFINITY, f64::min))?;
    // Steps of the grid blur how far each reached by about this much on a slope.
    let least = 0.05_f64.max(g.h * 0.25);
    // On a slope that goes on to both sides, by its rise over a square: at the foot of a wall one
    // side is level, and what is left there counts.
    let blur = |p: P2, z: f64| {
        let off = |d: P2| (plan.height([p[0] + d[0], p[1] + d[1]]) - z).abs();
        let both = |d: P2| off(d).min(off([-d[0], -d[1]]));
        both([g.h, 0.0]).max(both([0.0, g.h]))
    };
    let bites = |p: P2, z: f64| {
        plan.runs(p, z)
            && g.nearest(p).is_some_and(|k| {
                let deep = ks.iter().filter_map(|(i, j, up)| Some(at(&left, k, *i, *j)? - z - up)).filter(|v| v.is_finite());
                let deep = deep.fold(0.0, f64::max);
                deep > least && deep > 2.0 * blur(p, z)
            })
    };
    rings_along(plan, &bites, true)
}

/// Along inside corners: where the way of the tip bends sharply up, which is where the cutter
/// touches the body in two places.
pub(super) fn pencil(plan: &Plan<'_>) -> Result<Vec<Pass>> {
    let ground = Ground::new(plan, &|p, z| plan.line.at(p).is_finite() && plan.all.at(p) >= plan.floor - 1e-9 && plan.on_picked(p, z))?;
    let g = &ground.g;
    let z = |k: Option<usize>| k.and_then(|k| ground.z.get(k)).copied();
    // How sharply the way bends up at a point, along each of four lines through it.
    let bends: Vec<Option<(f64, usize)>> = (0..g.count())
        .map(|k| {
            if !ground.is(k) {
                return None;
            }
            let ring = g.round(k);
            let here = z(Some(k))?;
            (0..4)
                .filter_map(|d| {
                    let l = if d % 2 == 0 { g.h } else { g.h * std::f64::consts::SQRT_2 };
                    let (p, q) = (z(*ring.get(d)?)?, z(*ring.get(d + 4)?)?);
                    Some(((p + q - 2.0 * here) / l, d))
                })
                .fold(None, |best: Option<(f64, usize)>, b| if best.is_none_or(|a| b.0 > a.0) { Some(b) } else { best })
                .filter(|(b, _)| *b > PENCIL_BEND)
        })
        .collect();
    let bend = |k: usize| bends.get(k).copied().flatten();
    // Only the sharpest of neighbours across the corner.
    let mut on: Vec<bool> = (0..g.count())
        .map(|k| {
            bend(k).is_some_and(|(b, d)| {
                let ring = g.round(k);
                let beside = |s: usize| ring.get(s).copied().flatten().and_then(bend).map_or(0.0, |(b, _)| b);
                b >= beside(d) && b > beside(d + 4)
            })
        })
        .collect();
    let mut lines = Vec::new();
    // From the ends of each chain first, then what is left goes round.
    for ends in [true, false] {
        for k in 0..g.count() {
            let is = |on: &[bool], k: usize| on.get(k).copied().unwrap_or(false);
            let count = g.round(k).into_iter().flatten().filter(|n| is(&on, *n)).count();
            if !is(&on, k) || (ends && count > 1) {
                continue;
            }
            let mut chain = Vec::new();
            let mut now = Some(k);
            while let Some(k) = now {
                chain.push(k);
                if let Some(o) = on.get_mut(k) {
                    *o = false;
                }
                let ring = g.round(k);
                // Straight neighbours before corner ones, then across a gap of one.
                let near = [0, 2, 4, 6, 1, 3, 5, 7].into_iter().filter_map(|s| ring.get(s).copied().flatten()).find(|n| is(&on, *n));
                now = near.or_else(|| {
                    let back = chain.len().checked_sub(4).and_then(|i| chain.get(i))?;
                    let (a, b) = (g.point(*back), g.point(k));
                    let ahead = |n: usize| (g.point(n)[0] - b[0]) * (b[0] - a[0]) + (g.point(n)[1] - b[1]) * (b[1] - a[1]) > 0.0;
                    ring.into_iter().flatten().flat_map(|n| g.round(n).into_iter().flatten()).find(|n| is(&on, *n) && ahead(*n))
                });
            }
            if chain.len() < 4 {
                continue;
            }
            let closed = chain.len() > 8
                && chain.first().zip(chain.last()).is_some_and(|(a, b)| {
                    let (a, b) = (g.point(*a), g.point(*b));
                    hypot(a[0] - b[0], a[1] - b[1]) < 2.5 * g.h
                });
            lines.push(Line { points: chain.into_iter().map(|k| g.point(k)).collect(), closed });
        }
    }
    let placed: Vec<Line> = each(lines.len(), |i| lines.get(i).map(|l| in_corner(plan, l, g.h)).unwrap_or_default())?;
    let slope_ok = |p: P2, side: P2| {
        // The corner's own slope: along it.
        let d = 0.1;
        let rise = plan.height([p[0] - side[1] * d, p[1] + side[0] * d]) - plan.height([p[0] + side[1] * d, p[1] - side[0] * d]);
        plan.slope_fits(atan((rise / (2.0 * d)).abs()))
    };
    let mut passes: Vec<Pass> = Vec::new();
    for l in &placed {
        let n = l.points.len();
        let ring: Vec<(P2, bool)> = (0..n)
            .filter_map(|i| {
                let before = if l.closed { (i + n - 1) % n } else { i.saturating_sub(1) };
                let after = if l.closed { (i + 1) % n } else { (i + 1).min(n - 1) };
                Some((*l.points.get(i)?, right_of(*l.points.get(before)?, *l.points.get(after)?)))
            })
            .map(|(p, side)| (p, slope_ok(p, side)))
            .collect();
        let place = |p: P2| [p[0], p[1], plan.height(p)];
        let mut made = if l.closed {
            broken(&ring, place, Direction::Climb)
        } else {
            ring.split(|(_, ok)| !ok)
                .filter(|s| s.len() > 1)
                .map(|s| Pass { points: s.iter().map(|(p, _)| place(*p)).collect(), closed: false })
                .collect()
        };
        made.iter_mut().for_each(|p| p.points = rested(plan, &p.points, p.closed));
        passes.extend(made);
    }
    if plan.op.side_passes > 0 && !placed.is_empty() {
        let far = distances(&ground.g, &ground.z, &ground.on, &ground.near(plan, &placed));
        let beside = each(plan.op.side_passes as usize, |i| inner_lines(ground.further(&far, (i + 1) as f64 * plan.step), g.h))?;
        // The corner itself last, when what is beside it is gone.
        let lines: Vec<Line> = beside.into_iter().rev().flatten().collect();
        let mut all = plan.drape_all(&lines, |p, z| plan.runs(p, z))?;
        all.extend(passes);
        passes = all;
    }
    Ok(passes)
}

/// Moves each point of a chain of grid points across it into the corner itself.
fn in_corner(plan: &Plan<'_>, l: &Line, h: f64) -> Line {
    let n = l.points.len();
    let at = |i: isize| {
        let i = if l.closed { i.rem_euclid(n as isize) } else { i.clamp(0, n as isize - 1) };
        l.points.get(i as usize).copied().unwrap_or_default()
    };
    let points: Vec<P2> = (0..n as isize)
        .map(|i| {
            let side = right_of(at(i - 3), at(i + 3));
            let p = at(i);
            let to = |s: f64| [p[0] + side[0] * s, p[1] + side[1] * s];
            let height = |s: f64| plan.height(to(s));
            let bend = |s: f64, d: f64| (height(s + d) + height(s - d) - 2.0 * height(s)) / d;
            let (mut s, mut d) = (0.0, h);
            for _ in 0..8 {
                d /= 2.0;
                let best =
                    [s, s - d, s + d].into_iter().map(|c| (c, bend(c, d))).fold((s, f64::NEG_INFINITY), |b, c| if c.1 > b.1 + 1e-9 { c } else { b });
                s = best.0;
            }
            // Beside a wall, a hair off it, so going straight between points doesn't climb it.
            let up = |way: f64| height(s + way * 2.0 * d) - height(s);
            let off = if up(1.0) > 20.0 * d {
                -PENCIL_GAP
            } else if up(-1.0) > 20.0 * d {
                PENCIL_GAP
            } else {
                0.0
            };
            to(s + off)
        })
        .collect();
    // Out of line by a square or more: the corner turned away there.
    let smooth: Vec<P2> = (0..points.len())
        .filter(|i| {
            let (a, b) = (at(*i as isize), points.get(*i).copied().unwrap_or_default());
            hypot(a[0] - b[0], a[1] - b[1]) < 0.98 * h
        })
        .filter_map(|i| points.get(i).copied())
        .collect();
    Line { points: smooth, closed: l.closed }
}

/// `points` with more between where the straight way would go into the body: beside it if there is
/// room within a hair, else over.
fn rested(plan: &Plan<'_>, points: &[P3], closed: bool) -> Vec<P3> {
    let mut out: Vec<P3> = Vec::with_capacity(points.len());
    let close = if closed { points.first() } else { None };
    for (i, a) in points.iter().enumerate() {
        out.push(*a);
        let Some(b) = points.get(i + 1).or(close) else { continue };
        let side = right_of([a[0], a[1]], [b[0], b[1]]);
        for t in [0.25, 0.5, 0.75] {
            let m = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let line = a[2] + (b[2] - a[2]) * t;
            let z = plan.height(m);
            if z <= line + plan.op.tolerance {
                continue;
            }
            let near = [0.01, -0.01, 0.02, -0.02, 0.04, -0.04, 0.08, -0.08].into_iter().map(|d| [m[0] + side[0] * d, m[1] + side[1] * d]);
            let found = near.map(|q| [q[0], q[1], plan.height(q)]).find(|q| q[2] <= line + plan.op.tolerance);
            out.push(found.unwrap_or([m[0], m[1], z]));
        }
    }
    out
}
