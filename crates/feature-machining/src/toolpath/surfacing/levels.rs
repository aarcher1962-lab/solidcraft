//! Adaptive, pocket, flat, contour, ramp, and steep and shallow: cuts in level layers.

use super::*;

/// Clears the stock over and round the body in level layers, each everywhere the tip can be at that
/// height without cutting the body. Where it can be at one height it can be at every one above, so
/// each layer lies under what the one before cleared.
pub(super) fn clear(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let (lo, hi) = (plan.stock.min, plan.stock.max);
    let (min, max) = ([lo[0], lo[1]], [hi[0], hi[1]]);
    let g = plan.grid(min, max, 0.0)?;
    let top = hi[2];
    let layers = plan.layers(top)?;
    if layers.is_empty() {
        return refuse("there is nothing to clear: the stock is no higher than the lowest cut");
    }
    let within =
        |p: P2| (min[0]..=max[0]).contains(&p[0]) && (min[1]..=max[1]).contains(&p[1]) && plan.picked.as_ref().is_none_or(|s| s.at(p).is_finite());
    let nodes = g.map(|p| if within(p) { plan.all.at(p) } else { f64::INFINITY })?;
    let regions = each(layers.len(), |i| {
        let z = layers.get(i).copied().unwrap_or(top) + 1e-4;
        let free = |p: P2| within(p) && plan.all.at(p) <= z;
        let on: Vec<bool> = nodes.iter().map(|h| *h <= z).collect();
        let loops = outlines(&g, &on, |a, b| edge_between(g.point(a), g.point(b), free), free);
        (on, worth(&g, loops.iter().map(|l| settle(l, g.h, &free))))
    })?;
    // Layers of one shape are planned once.
    let like = |(_, a): &(Vec<bool>, Vec<Vec<P2>>), (_, b): &(Vec<bool>, Vec<Vec<P2>>)| {
        a.len() == b.len() && a.iter().zip(b).all(|(p, q)| p.len() == q.len() && p.iter().zip(q).all(|(u, v)| hypot(u[0] - v[0], u[1] - v[1]) < 2e-3))
    };
    let mut kinds: Vec<usize> = Vec::new();
    let mut which: Vec<usize> = Vec::with_capacity(regions.len());
    for (i, r) in regions.iter().enumerate() {
        let same = kinds.last().and_then(|k| regions.get(*k)).is_some_and(|k| like(k, r));
        if !same {
            kinds.push(i);
        }
        which.push(kinds.len().saturating_sub(1));
    }
    let region = |k: usize| {
        let (on, loops) = kinds.get(k).and_then(|i| regions.get(*i))?;
        (!loops.is_empty()).then(|| Inset::new(&g, on, loops.clone()))
    };
    let mut b = Builder::new();
    let mut above = top;
    let mut cut = 0;
    if plan.op.strategy == Strategy::Adaptive3d {
        let d = plan.tool.diameter;
        let load = if plan.op.load == 0.0 { DEFAULT_LOAD * d } else { plan.op.load };
        if load < MIN_LOAD * d - 1e-9 || load > MAX_LOAD * d + 1e-9 {
            return refuse(format!("the load width must be between {:.3} and {:.3} mm for a {d:.3} mm tool", MIN_LOAD * d, MAX_LOAD * d));
        }
        let plans: Vec<Vec<Step>> = each(kinds.len(), |k| {
            let Some(area) = region(k) else { return Ok(Vec::new()) };
            let inside = |by: f64| worth(&g, area.at(by).into_iter()).iter().map(|l| pline(l)).collect::<Vec<_>>();
            crate::toolpath::adaptive::plan(&Area::Centres(&inside), d / 2.0, 0.0, load, plan.op.direction)
        })?
        .into_iter()
        .collect::<Result<_>>()?;
        for (z, k) in layers.iter().zip(&which) {
            if let Some(steps) = plans.get(*k).filter(|s| !s.is_empty()) {
                cut_level(&mut b, steps, above, *z, plan.op.direction, heights, plan.tool)?;
                cut += 1;
            }
            above = *z;
        }
    } else {
        let radius = plan.tool.diameter / 2.0;
        let sets: Vec<_> = each(kinds.len(), |k| region(k).map_or(Ok(Vec::new()), |a| rings_in(&g, &a, plan.step, 0.9 * radius)))?
            .into_iter()
            .collect::<Result<_>>()?;
        for (z, k) in layers.iter().zip(&which) {
            if let Some(set) = sets.get(*k).filter(|s| !s.is_empty()) {
                clear_rings(&mut b, set.clone(), plan.op.direction, &[*z], above, plan.step, heights, plan.tool, |a, b| plan.open(a, b))?;
                cut += 1;
            }
            above = *z;
        }
    }
    b.finish(heights, cut)
}

/// Rings without needless points, and without specks no bigger than a grid square, which clear
/// nothing worth a plunge.
fn worth(g: &Grid, loops: impl Iterator<Item = Vec<P2>>) -> Vec<Vec<P2>> {
    loops.map(|l| thin_ring(&l, 0.002)).filter(|l| l.len() > 2 && ring_area(l).abs() > g.h * g.h).collect()
}

/// The rings that clear an area: its outlines, then each `step` further in while any fit; the last
/// no more than `last` from the middle.
fn rings_in(g: &Grid, area: &Inset<'_>, step: f64, last: f64) -> Result<Vec<Vec<Polyline<f64>>>> {
    let at = |by: f64| worth(g, area.at(by).into_iter()).iter().map(|l| pline(l)).collect::<Vec<_>>();
    let mut levels = Vec::new();
    let mut by = 0.0;
    loop {
        let mut rings = at(by);
        if rings.is_empty() && step > last && by > 0.0 {
            by += last - step;
            rings = at(by);
        }
        if rings.is_empty() {
            return Ok(levels);
        }
        if levels.len() >= MAX_PASSES {
            return refuse("the area needs too many rings: use a larger stepover");
        }
        levels.push(rings);
        by += step;
    }
}

pub(super) fn ring_area(l: &[P2]) -> f64 {
    l.iter().zip(l.iter().cycle().skip(1)).map(|(a, b)| (a[0] * b[1] - b[0] * a[1]) / 2.0).sum()
}

/// Cuts each level area at its own height, in rings: everywhere the flat of the cutter rests on it.
pub(super) fn flat(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], plan.reach)?;
    let nodes = g.map(|p| plan.all.at(p))?;
    let levels: Vec<f64> = plan.body.levels().into_iter().map(|z| z + plan.op.floor_to_leave).filter(|z| *z >= plan.floor - 1e-6).collect();
    let sets: Vec<_> = each(levels.len(), |i| {
        let z = levels.get(i).copied().unwrap_or_default();
        let rests = |h: f64| (h - z).abs() < 1e-3;
        let on = |p: P2| rests(plan.all.at(p)) && plan.on_picked(p, z);
        let inside: Vec<bool> = nodes.iter().enumerate().map(|(k, h)| rests(*h) && plan.on_picked(g.point(k), z)).collect();
        let loops = outlines(&g, &inside, |a, b| edge_between(g.point(a), g.point(b), on), on);
        let area = Inset::new(&g, &inside, worth(&g, loops.iter().map(|l| settle(l, g.h, &on))));
        rings_in(&g, &area, plan.step, 0.45 * plan.tool.diameter)
    })?
    .into_iter()
    .collect::<Result<_>>()?;
    let mut b = Builder::new();
    let mut cut = 0;
    for (z, set) in levels.iter().zip(sets).filter(|(_, s)| !s.is_empty()) {
        clear_rings(&mut b, set, plan.op.direction, &[*z], heights.lift, plan.step, heights, plan.tool, |a, b| plan.open(a, b))?;
        cut += 1;
    }
    b.finish(heights, cut)
}

/// The walls as level passes, layer by layer from the top.
pub(super) fn contours(plan: &Plan<'_>) -> Result<Vec<Vec<Pass>>> {
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], plan.reach)?;
    let nodes = g.map(|p| plan.all.at(p))?;
    let layers = plan.layers(plan.max[2] + plan.op.floor_to_leave)?;
    each(layers.len(), |i| {
        let z = layers.get(i).copied().unwrap_or(plan.floor);
        plan.walls(&g, &nodes, z).iter().flat_map(|l| broken(l, |p| [p[0], p[1], z], plan.op.direction)).collect()
    })
}

/// The stretches of a ring that are asked for, `at` giving each point's place.
pub(super) fn broken(ring: &[(P2, bool)], at: impl Fn(P2) -> P3, direction: Direction) -> Vec<Pass> {
    let mut out: Vec<Pass> = if ring.iter().all(|(_, ok)| *ok) {
        vec![Pass { points: ring.iter().map(|(p, _)| at(*p)).collect(), closed: true }]
    } else {
        // Start just after a gap, so no stretch is cut in two.
        let gap = ring.iter().position(|(_, ok)| !ok).unwrap_or(0);
        let turned: Vec<_> = ring.iter().cycle().skip(gap).take(ring.len()).collect();
        turned.split(|(_, ok)| !ok).filter(|s| s.len() > 1).map(|s| Pass { points: s.iter().map(|(p, _)| at(*p)).collect(), closed: false }).collect()
    };
    // What blocks is on the right, which is climb milling.
    if direction == Direction::Conventional {
        out.iter_mut().for_each(|p| p.points.reverse());
    }
    out
}

/// Cuts layers one after another, each from the pass nearest to where the last ended.
pub(super) fn layered(plan: &Plan<'_>, layers: Vec<Vec<Pass>>, heights: Heights, count: usize) -> Result<Toolpath> {
    let mut b = Builder::new();
    for passes in layers {
        level_passes(plan, &mut b, passes, heights)?;
    }
    b.finish(heights, count)
}

/// Cuts passes at one height, keeping the way each runs.
fn level_passes(plan: &Plan<'_>, b: &mut Builder, mut left: Vec<Pass>, heights: Heights) -> Result<()> {
    while !left.is_empty() {
        let here = b.at.unwrap_or([plan.min[0], plan.min[1], 0.0]);
        let (k, i, _) = (left.iter().enumerate())
            .flat_map(|(k, p)| {
                let starts = if p.closed { p.points.len() } else { 1 };
                p.points.iter().take(starts).enumerate().map(move |(i, q)| (k, i, hypot(q[0] - here[0], q[1] - here[1])))
            })
            .fold((0, 0, f64::INFINITY), |best, c| if c.2 < best.2 { c } else { best });
        let mut p = left.swap_remove(k);
        if p.closed {
            p.points.rotate_left(i);
        }
        follow(plan, b, &p, heights, 0.0)?;
    }
    Ok(())
}

/// The walls in one winding cut: once round for each layer, sinking all the way, against the wall
/// at every height on the way down. A level turn ends each one at a level area or the bottom.
pub(super) fn ramp(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let g = plan.grid([plan.min[0], plan.min[1]], [plan.max[0], plan.max[1]], plan.reach)?;
    let nodes = g.map(|p| plan.all.at(p))?;
    let top = plan.max[2] + plan.op.floor_to_leave;
    let layers = plan.layers(top)?;
    let rings = each(layers.len(), |i| plan.walls(&g, &nodes, layers.get(i).copied().unwrap_or(plan.floor)))?;
    let level: Vec<f64> = plan.body.levels().into_iter().map(|z| z + plan.op.floor_to_leave).chain([plan.floor]).collect();
    let mut b = Builder::new();
    let mut above = top;
    for (z, rings) in layers.iter().copied().zip(&rings) {
        let mut left: Vec<&Vec<(P2, bool)>> = rings.iter().filter(|r| r.len() > 2).collect();
        while !left.is_empty() {
            let here = b.at.unwrap_or([plan.min[0], plan.min[1], 0.0]);
            let (k, i, _) = (left.iter().enumerate())
                .flat_map(|(k, r)| r.iter().enumerate().map(move |(i, (q, _))| (k, i, hypot(q[0] - here[0], q[1] - here[1]))))
                .fold((0, 0, f64::INFINITY), |best, c| if c.2 < best.2 { c } else { best });
            let ring = left.swap_remove(k);
            if ring.iter().any(|(_, ok)| !ok) {
                // Only part of the way round is asked for: that is cut level.
                level_passes(plan, &mut b, broken(ring, |p| [p[0], p[1], z], plan.op.direction), heights)?;
                continue;
            }
            let mut points: Vec<P2> = ring.iter().map(|(p, _)| *p).collect();
            points.rotate_left(i);
            let conventional = plan.op.direction == Direction::Conventional;
            if conventional {
                points.reverse();
                points.rotate_right(1);
            }
            sink(plan, &mut b, &points, above, z, !conventional, heights)?;
            if level.iter().any(|l| (l - z).abs() < 1e-3) {
                follow(plan, &mut b, &Pass { points: points.iter().map(|p| [p[0], p[1], z]).collect(), closed: true }, heights, 0.0)?;
            }
        }
        above = z;
    }
    b.finish(heights, layers.len())
}

/// Once round `ring` sinking evenly from `above` to `z`, moved up against the wall at each height.
/// The wall is on the right when `wall_right`.
fn sink(plan: &Plan<'_>, b: &mut Builder, ring: &[P2], above: f64, z: f64, wall_right: bool, heights: Heights) -> Result<()> {
    let n = ring.len();
    let at = |i: usize| ring.get(i % n).copied().unwrap_or_default();
    // Fine enough along the ring for the height to change smoothly.
    let mut dense: Vec<(P2, P2)> = Vec::new();
    for i in 0..n {
        let (a, c) = (at(i), at(i + 1));
        let steps = (hypot(c[0] - a[0], c[1] - a[1]) / 0.5).ceil().clamp(1.0, 1e5) as usize;
        let side = right_of(at(i + n - 1), c);
        for k in 0..steps {
            let t = k as f64 / steps as f64;
            let side = if k == 0 { side } else { right_of(a, c) };
            dense.push(([a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t], side));
        }
    }
    if let Some(first) = dense.first().copied() {
        dense.push(first);
    }
    let total: f64 = dense.windows(2).map(|w| hypot(w[1].0[0] - w[0].0[0], w[1].0[1] - w[0].0[1])).sum();
    let mut gone = 0.0;
    let mut before: Option<P2> = None;
    let mut points: Vec<P3> = Vec::with_capacity(dense.len());
    for (p, side) in dense {
        gone += before.map_or(0.0, |q| hypot(p[0] - q[0], p[1] - q[1]));
        before = Some(p);
        let height = above + (z - above) * (gone / total.max(1e-9)).min(1.0);
        let s = if wall_right { 1.0 } else { -1.0 };
        let moved = |d: f64| [p[0] + side[0] * d * s, p[1] + side[1] * d * s];
        let free = |q: P2| plan.all.at(q) <= height + 1e-4;
        // How far the wall leans back between this height and the layer's bottom, up to 45°.
        let most = 1.5 * (above - z) + 0.02;
        let mut d = 0.0;
        while d < most && free(moved((d + 0.05).min(most))) {
            d = (d + 0.05).min(most);
        }
        // Gone all the way: there is no wall within reach, so stay by the one below.
        let q = if d >= most { p } else { edge_between(moved(d), moved(d + 0.05), free) };
        points.push([q[0], q[1], height]);
    }
    // Straight between them must not cut in where the wall bulges.
    let raised: Vec<P3> = points
        .windows(2)
        .flat_map(|w| {
            let m = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
            let line = (w[0][2] + w[1][2]) / 2.0;
            let stuck = plan.all.at(m) > line + 0.01;
            let below = right_of([w[0][0], w[0][1]], [w[1][0], w[1][1]]);
            let s = if wall_right { -1.0 } else { 1.0 };
            let off = (1..=20).map(|k| 0.01 * f64::from(k)).map(|d| [m[0] + below[0] * d * s, m[1] + below[1] * d * s]);
            let found = if stuck { off.into_iter().find(|q| plan.all.at(*q) <= line + 0.01) } else { None };
            [Some(w[0]), found.map(|q| [q[0], q[1], line])]
        })
        .flatten()
        .chain(points.last().copied())
        .collect();
    follow(plan, b, &Pass { points: thin(&raised, 0.002), closed: false }, heights, 0.0)
}

pub(super) fn steep_shallow(plan: &Plan<'_>, heights: Heights) -> Result<Toolpath> {
    let op = plan.op;
    let part = |strategy: Strategy, from: f64, to: f64| Surfacing { strategy, slope_from: from, slope_to: to, ..op.clone() };
    let steep = part(Strategy::Contour3d, op.threshold, 90.0);
    let shallow = part(if op.shallow_lines { Strategy::Parallel } else { Strategy::Scallop }, 0.0, (op.threshold + op.overlap).min(90.0));
    let (walls, floors) = (Plan::new(&steep, plan.tool, plan.body, plan.stock)?, Plan::new(&shallow, plan.tool, plan.body, plan.stock)?);
    let mut b = Builder::new();
    let layers = contours(&walls)?;
    let count = layers.iter().filter(|l| !l.is_empty()).count();
    for passes in layers {
        level_passes(&walls, &mut b, passes, heights)?;
    }
    let passes = if op.shallow_lines { parallel(&floors)? } else { rings_along(&floors, &|p, z| floors.runs(p, z), false)? };
    cut(&floors, &mut b, passes, heights, 0.0)?;
    b.finish(heights, count + 1)
}

// ----- Lines in plan -----
