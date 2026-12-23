//! Lines drawn in plan and laid over the surface: parallel, spirals, radial, morph, project and flow.

use super::*;

pub(super) fn count_of(n: f64, what: &str) -> Result<usize> {
    if n.is_finite() && n <= 200_000.0 { Ok(n.max(1.0) as usize) } else { refuse(format!("that needs too many {what}: use a larger stepover")) }
}

pub(super) fn parallel(plan: &Plan<'_>) -> Result<Vec<Pass>> {
    let mut passes = Vec::new();
    let c = [(plan.min[0] + plan.max[0]) / 2.0, (plan.min[1] + plan.max[1]) / 2.0];
    let half = hypot(plan.max[0] - plan.min[0], plan.max[1] - plan.min[1]) / 2.0;
    for turn in [Some(0.0), plan.op.cross.then_some(90.0)].into_iter().flatten() {
        let a = (plan.op.angle + turn).to_radians();
        let (u, v) = ([cos(a), sin(a)], [-sin(a), cos(a)]);
        // As far across as the body's corners go.
        let across = (0..4).map(|k| {
            let x = if k % 2 == 0 { plan.min[0] } else { plan.max[0] };
            let y = if k < 2 { plan.min[1] } else { plan.max[1] };
            (x - c[0]) * v[0] + (y - c[1]) * v[1]
        });
        let (lo, hi) = across.fold((f64::INFINITY, f64::NEG_INFINITY), |b, w| (b.0.min(w), b.1.max(w)));
        // Just inside the first and last edges, evenly between.
        let (lo, hi) = (lo + 1e-3, hi - 1e-3);
        let n = count_of(((hi - lo) / plan.step).ceil(), "passes")?;
        let flip = plan.op.direction == Direction::Conventional;
        let line = |i: usize| {
            let w = lo + (hi - lo) * i as f64 / n as f64;
            let at = |s: f64| [c[0] + v[0] * w + u[0] * s, c[1] + v[1] * w + u[1] * s];
            let points = if flip { vec![at(half), at(-half)] } else { vec![at(-half), at(half)] };
            Line { points, closed: false }
        };
        passes.extend(plan.drape_all(&(0..=n).map(line).collect::<Vec<_>>(), |p, z| plan.runs(p, z))?);
    }
    Ok(passes)
}

fn turning(plan: &Plan<'_>, turns: f64, radius: impl Fn(f64) -> f64) -> Result<Vec<Line>> {
    let c = plan.centre();
    let way = if plan.op.direction == Direction::Climb { 1.0 } else { -1.0 };
    let mut points = Vec::new();
    let mut a = 0.0;
    while a <= turns * TAU {
        let r = radius(a);
        points.push([c[0] + r * cos(a), c[1] + r * sin(a) * way]);
        // Short enough that the straight way between is as close as the pass is asked to be.
        a += (0.5 / r.max(0.5)).min(0.2);
        if points.len() > MAX_PATTERN {
            return refuse("that needs too many turns: use a larger stepover");
        }
    }
    Ok(vec![Line { points, closed: false }])
}

pub(super) fn spiral(plan: &Plan<'_>) -> Result<Vec<Line>> {
    let far = plan.furthest(plan.centre());
    let from = plan.op.inner_radius;
    if from >= far {
        return refuse("the inner radius is past the edge of the body");
    }
    let turns = (far - from) / plan.step + 1.0;
    turning(plan, turns, |a| from + plan.step * a / TAU)
}

/// A spiral whose turns go from a point to the shape of the boundary.
pub(super) fn morphed_spiral(plan: &Plan<'_>) -> Result<Vec<Line>> {
    const WAYS: usize = 1440;
    let c = plan.centre();
    let far = plan.furthest(c);
    let way = if plan.op.direction == Direction::Climb { 1.0 } else { -1.0 };
    // The furthest there is anything to cut, each way from the centre.
    let edge = each(WAYS, |k| {
        let a = TAU * k as f64 / WAYS as f64;
        let mut r = far;
        while r > 0.0 {
            let p = [c[0] + r * cos(a), c[1] + r * sin(a) * way];
            if plan.runs(p, plan.height(p)) {
                return r;
            }
            r -= plan.pace();
        }
        0.0
    })?;
    let widest = edge.iter().copied().fold(0.0, f64::max);
    if widest <= 0.0 {
        return Ok(Vec::new());
    }
    let turns = (widest / plan.step).ceil();
    let boundary = |a: f64| {
        let x = a / TAU * WAYS as f64;
        let at = |i: usize| edge.get(i % WAYS).copied().unwrap_or(0.0);
        at(x as usize) + (at(x as usize + 1) - at(x as usize)) * x.fract()
    };
    // A last turn right along the boundary.
    turning(plan, turns + 1.0, |a| boundary(a) * (a / (turns * TAU)).min(1.0))
}

/// Lines out from the centre. Every other one starts further out, as they would crowd together near
/// the middle.
pub(super) fn spokes(plan: &Plan<'_>) -> Result<Vec<Line>> {
    let c = plan.centre();
    let far = plan.furthest(c);
    let n = count_of((TAU * far / plan.step / 16.0).ceil() * 16.0, "lines")?;
    let line = |i: usize| {
        let halved = if i == 0 { 30 } else { i.trailing_zeros().min(30) };
        // With only the lines that start nearer, they are a stepover apart here.
        let from = (plan.step * n as f64 / (2.0 * TAU) / cad_geom::det::powi(2.0, i32::try_from(halved).unwrap_or(30))).max(plan.op.inner_radius);
        let a = TAU * i as f64 / n as f64;
        let at = |r: f64| [c[0] + r * cos(a), c[1] + r * sin(a)];
        let ends = if plan.op.direction == Direction::Climb { [at(from), at(far)] } else { [at(far), at(from)] };
        (from < far).then(|| Line { points: ends.to_vec(), closed: false })
    };
    Ok((0..n).filter_map(line).collect())
}

// ----- Picked curves -----

/// A run as points in plan, arcs in short pieces.
fn flattened(run: &Run) -> Line {
    let last = if run.closed { run.points.first() } else { None };
    let mut points: Vec<P2> = run.points.first().map(|p| [p.at[0], p.at[1]]).into_iter().collect();
    for (i, p) in run.points.iter().enumerate() {
        let Some(q) = run.points.get(i + 1).or(last) else { break };
        let seg = Seg::new(PlineVertex::new(p.at[0], p.at[1], p.bulge), PlineVertex::new(q.at[0], q.at[1], 0.0));
        let n = if seg.arc.is_some() { (seg.length / 0.1).ceil().clamp(1.0, 1e5) as usize } else { 1 };
        points.extend((1..=n).map(|k| seg.at(seg.length * k as f64 / n as f64)));
    }
    if run.closed {
        points.pop();
    }
    Line { points, closed: run.closed }
}

/// The curves `runs` make: those that meet end to end become one.
pub(super) fn curves(runs: &[Run]) -> Vec<Line> {
    let meet = |a: Option<&P2>, b: Option<&P2>| a.zip(b).is_some_and(|(a, b)| hypot(a[0] - b[0], a[1] - b[1]) < 0.005);
    let mut left: Vec<Line> = runs.iter().map(flattened).filter(|l| !l.points.is_empty()).collect();
    let mut out = Vec::new();
    while !left.is_empty() {
        let mut now = left.remove(0);
        while !now.closed {
            let (first, last) = (now.points.first(), now.points.last());
            if now.points.len() > 2 && meet(first, last) {
                now.points.pop();
                now.closed = true;
                break;
            }
            let next = left.iter().position(|l| !l.closed && [l.points.first(), l.points.last()].iter().any(|p| meet(*p, first) || meet(*p, last)));
            let Some(mut next) = next.map(|i| left.remove(i)) else { break };
            if !(meet(next.points.first(), last) || meet(next.points.last(), last)) {
                now.points.reverse();
            }
            if !meet(next.points.first(), now.points.last()) {
                next.points.reverse();
            }
            now.points.extend(next.points.into_iter().skip(1));
        }
        out.push(now);
    }
    out
}

/// `n + 1` points evenly along a line.
pub(super) fn evenly(l: &Line, n: usize) -> Vec<P2> {
    let mut points = l.points.clone();
    if l.closed {
        points.extend(l.points.first().copied());
    }
    let total: f64 = points.windows(2).map(|w| hypot(w[1][0] - w[0][0], w[1][1] - w[0][1])).sum();
    let mut out = Vec::with_capacity(n + 1);
    let (mut i, mut gone) = (0, 0.0);
    for k in 0..=n {
        let want = total * k as f64 / n.max(1) as f64;
        while let (Some(a), Some(b)) = (points.get(i), points.get(i + 1)) {
            let l = hypot(b[0] - a[0], b[1] - a[1]);
            if gone + l >= want || i + 2 >= points.len() {
                let t = if l > 0.0 { ((want - gone) / l).clamp(0.0, 1.0) } else { 0.0 };
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                break;
            }
            gone += l;
            i += 1;
        }
    }
    out
}

/// The two curves picked, running the same way, as as many points each.
pub(super) fn pair(plan: &Plan<'_>, runs: &[Run]) -> Result<(Vec<P2>, Vec<P2>, bool)> {
    let made = curves(runs);
    let [a, b] = made.as_slice() else {
        return refuse(format!("pick two separate curves to go between: these edges make {}", made.len()));
    };
    let (a, mut b) = (a.clone(), b.clone());
    if a.closed != b.closed {
        return refuse("one of the curves is closed and the other isn't: pick two alike");
    }
    let long = line_length(&a).max(line_length(&b));
    let n = count_of((long / plan.pace()).ceil(), "points")?;
    let d = |p: &P2, q: &P2| hypot(p[0] - q[0], p[1] - q[1]);
    if a.closed {
        if (ring_area(&a.points) > 0.0) != (ring_area(&b.points) > 0.0) {
            b.points.reverse();
        }
        if let Some(from) = a.points.first() {
            let near = b.points.iter().enumerate().fold((0, f64::INFINITY), |best, (i, q)| if d(from, q) < best.1 { (i, d(from, q)) } else { best });
            b.points.rotate_left(near.0);
        }
    } else if let (Some(a0), Some(a1), Some(b0), Some(b1)) = (a.points.first(), a.points.last(), b.points.first(), b.points.last())
        && d(a0, b1) + d(a1, b0) < d(a0, b0) + d(a1, b1)
    {
        b.points.reverse();
    }
    Ok((evenly(&a, n), evenly(&b, n), a.closed))
}

/// Lines between the two curves picked: along them, each a little more like the second, or straight
/// across from one to the other.
pub(super) fn between(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Line>> {
    let (a, b, closed) = pair(plan, runs)?;
    let d = |p: &P2, q: &P2| hypot(p[0] - q[0], p[1] - q[1]);
    if plan.op.strategy == Strategy::Blend {
        let long = |l: &[P2]| l.windows(2).map(|w| d(&w[0], &w[1])).sum::<f64>();
        let n = count_of((long(&a).max(long(&b)) / plan.step).ceil(), "passes")?;
        let ends = if closed { n } else { n + 1 };
        let at = |l: &[P2], i: usize| l.get(((l.len() - 1) as f64 * i as f64 / n as f64).round() as usize).copied();
        return Ok((0..ends).filter_map(|i| Some(Line { points: vec![at(&a, i)?, at(&b, i)?], closed: false })).collect());
    }
    let widest = a.iter().zip(&b).map(|(p, q)| d(p, q)).fold(0.0, f64::max);
    let n = count_of((widest / plan.step).ceil(), "passes")?;
    if n.saturating_mul(a.len()) > MAX_PATTERN {
        return refuse("the passes are too close together for an area this big: use a larger stepover");
    }
    let mix = |t: f64| a.iter().zip(&b).map(|(p, q)| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]).collect::<Vec<P2>>();
    Ok((0..=n)
        .map(|i| {
            let mut points = mix(i as f64 / n as f64);
            if closed {
                points.pop();
            }
            Line { points, closed }
        })
        .collect())
}

/// How far below the surface each go along projected curves is.
pub(super) fn project_layers(plan: &Plan<'_>) -> Result<Vec<f64>> {
    let depth = plan.op.depth;
    if depth <= 0.0 {
        return Ok(vec![0.0]);
    }
    Ok(crate::toolpath::pass_depths(0.0, -depth, plan.layer(depth)?)?.into_iter().map(|z| -z).collect())
}

pub(super) fn project(plan: &Plan<'_>, runs: &[Run]) -> Result<Vec<Pass>> {
    if runs.is_empty() {
        return refuse("pick the edges to project onto the surface");
    }
    plan.drape_all(&curves(runs), |p, _| plan.all.at(p).is_finite())
}

/// Lines along the picked faces, or across them, from the points in rows of each.
pub(super) fn flow_lines(plan: &Plan<'_>, flow: &[Flow]) -> Result<Vec<Line>> {
    if flow.is_empty() {
        return refuse("pick the faces whose shape the passes follow");
    }
    let ball = if plan.tool.shape == ToolShape::BallEndMill { plan.reach } else { 0.0 };
    let mut out = Vec::new();
    for f in flow {
        let (n, m) = (f.rows.len(), f.rows.first().map_or(0, Vec::len));
        if n < 2 || m < 2 || n.saturating_mul(m) > MAX_PATTERN || f.rows.iter().any(|r| r.len() != m || r.iter().flatten().any(|v| !v.is_finite())) {
            return refuse("a picked face's shape could not be read");
        }
        let at = |i: usize, j: usize| f.rows.get(i).and_then(|r| r.get(j)).copied().unwrap_or_default();
        // The tip's place for the cutter to touch the face there: a ball sits off along the face's normal.
        let tip = |i: usize, j: usize| {
            let diff = |a: P3, b: P3| [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let u = diff(at(i.saturating_sub(1), j), at((i + 1).min(n - 1), j));
            let v = diff(at(i, j.saturating_sub(1)), at(i, (j + 1).min(m - 1)));
            let k = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let l = hypot(hypot(k[0], k[1]), k[2]);
            let s = if l > 1e-12 { ball / l * if k[2] < 0.0 { -1.0 } else { 1.0 } } else { 0.0 };
            let p = at(i, j);
            [p[0] + k[0] * s, p[1] + k[1] * s]
        };
        // Passes run along the rows, or across them.
        let (lines, along) = if plan.op.across { (m, n) } else { (n, m) };
        let pick = |line: usize, k: usize| if plan.op.across { (k, line) } else { (line, k) };
        let space = |k: usize| -> f64 {
            (1..lines)
                .map(|l| {
                    let ((a, b), (c, d)) = (pick(l - 1, k), pick(l, k));
                    apart(at(a, b), at(c, d))
                })
                .sum()
        };
        let widest = (0..along).map(space).fold(0.0, f64::max);
        let count = count_of((widest / plan.step).ceil(), "passes")?;
        if count.saturating_mul(along) > MAX_PATTERN {
            return refuse("the passes are too close together for faces this big: use a larger stepover");
        }
        for c in 0..=count {
            let x = (lines - 1) as f64 * c as f64 / count as f64;
            let (l, t) = ((x as usize).min(lines - 2), x - (x as usize).min(lines - 2) as f64);
            let points = (0..along)
                .map(|k| {
                    let ((a, b), (c, d)) = (pick(l, k), pick(l + 1, k));
                    let (p, q) = (tip(a, b), tip(c, d));
                    [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
                })
                .collect();
            out.push(Line { points, closed: false });
        }
    }
    Ok(out)
}

// ----- Even distances along the surface -----
