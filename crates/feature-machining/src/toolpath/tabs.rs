//! Holding tabs placed by hand: where each lies on the cutter's path, and whether there is room
//! for another.

use super::contour::cutter_paths;
use super::*;
use crate::operation::MAX_TABS;

/// How much of a path tabs may take up; the rest is for the cutter to come down in.
const MOST: f64 = 0.8;

/// The nearest point of a closed path to `p`: how far along it is, and how far away.
pub(super) fn nearest(segs: &[Seg], p: [f64; 2]) -> Option<(f64, f64)> {
    let mut start = 0.0;
    let mut best: Option<(f64, f64)> = None;
    for seg in segs {
        let along = match seg.arc {
            None => {
                let (dx, dy) = (seg.to[0] - seg.from[0], seg.to[1] - seg.from[1]);
                ((p[0] - seg.from[0]) * dx + (p[1] - seg.from[1]) * dy) / seg.length
            }
            Some((c, sweep)) => {
                let angle = |q: [f64; 2]| atan2(q[1] - c[1], q[0] - c[0]);
                // How far round from the start, the way the arc turns.
                let turned = ((angle(p) - angle(seg.from)) * sweep.signum()).rem_euclid(std::f64::consts::TAU);
                // Past its end: back to whichever end is nearer.
                let past = turned - sweep.abs();
                if past <= 0.0 {
                    seg.length * turned / sweep.abs().max(1e-12)
                } else if past < std::f64::consts::TAU - turned {
                    seg.length
                } else {
                    0.0
                }
            }
        }
        .clamp(0.0, seg.length);
        let q = seg.at(along);
        let away = hypot(q[0] - p[0], q[1] - p[1]);
        if best.is_none_or(|(_, least)| away < least) {
            best = Some((start + along, away));
        }
        start += seg.length;
    }
    best
}

/// The nearest of several paths to `p`: which, how far along it, and how far away.
fn nearest_path(paths: &[Vec<Seg>], p: [f64; 2]) -> Option<(usize, f64, f64)> {
    let all = paths.iter().enumerate().filter_map(|(i, segs)| nearest(segs, p).map(|(along, away)| (i, along, away)));
    all.min_by(|a, b| a.2.total_cmp(&b.2))
}

/// How long a path is.
fn total(segs: &[Seg]) -> f64 {
    segs.iter().map(|s| s.length).sum()
}

/// Whether tabs centred at `centres` round a path `total` long are each `span` clear of the next.
fn clear(centres: &[f64], total: f64, span: f64) -> bool {
    let mut sorted = centres.to_vec();
    sorted.sort_by(f64::total_cmp);
    let next = sorted.iter().skip(1).copied().chain(sorted.first().map(|c| c + total));
    let apart = sorted.iter().zip(next).all(|(a, b)| b - a >= span - 1e-6);
    apart && span * centres.len() as f64 <= total * MOST
}

/// The middle of each hand-placed tab along each of `paths`; refused when two are too close together.
pub(super) fn placed(paths: &[Vec<Seg>], spots: &[[f64; 3]], span: f64) -> Result<Vec<Vec<f64>>> {
    let mut centres = vec![Vec::new(); paths.len()];
    for s in spots {
        if let Some((i, along, _)) = nearest_path(paths, [s[0], s[1]])
            && let Some(list) = centres.get_mut(i)
        {
            list.push(along);
        }
    }
    if !centres.iter().zip(paths).all(|(c, segs)| clear(c, total(segs), span)) {
        return Err(MachiningError::Invalid(
            "the tabs placed by hand are too close together for their width and this tool: take one out, or make them narrower".into(),
        ));
    }
    Ok(centres)
}

/// The piece of `seg` between two distances along it.
fn part(seg: &Seg, a: f64, b: f64) -> Seg {
    let share = if seg.length > 0.0 { (b - a) / seg.length } else { 0.0 };
    Seg { from: seg.at(a), to: seg.at(b), arc: seg.arc.map(|(c, sweep)| (c, sweep * share)), length: b - a }
}

/// A closed path started `start` mm further round.
pub(super) fn turned_to(segs: &[Seg], start: f64) -> Vec<Seg> {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    let mut at = 0.0;
    for &seg in segs {
        let cut = start - at;
        at += seg.length;
        if cut <= 1e-6 {
            after.push(seg);
        } else if cut >= seg.length - 1e-6 {
            before.push(seg);
        } else {
            before.push(part(&seg, 0.0, cut));
            after.push(part(&seg, cut, seg.length));
        }
    }
    after.extend(before);
    after
}

/// The path started where no tab is, as the cutter comes down there: where it starts now if that is
/// clear, else midway between the two tabs furthest apart.
pub(super) fn started_clear(segs: Vec<Seg>, mut centres: Vec<f64>, span: f64) -> (Vec<Seg>, Vec<f64>) {
    let total = total(&segs);
    centres.sort_by(f64::total_cmp);
    let (Some(first), Some(last)) = (centres.first().copied(), centres.last().copied()) else { return (segs, centres) };
    if first >= span / 2.0 && total - last >= span / 2.0 {
        return (segs, centres);
    }
    let next = centres.iter().skip(1).copied().chain([first + total]);
    let gaps = centres.iter().zip(next).map(|(a, b)| (b - a, (a + b) / 2.0));
    let start = gaps.max_by(|a, b| a.0.total_cmp(&b.0)).map_or(0.0, |(_, mid)| mid.rem_euclid(total));
    let after = turned_to(&segs, start);
    let mut centres: Vec<f64> = centres.into_iter().map(|c| (c - start).rem_euclid(total)).collect();
    centres.sort_by(f64::total_cmp);
    (after, centres)
}

/// The nearest of `outlines` to `spot`: which, and the point on it with how far away that is.
fn nearest_outline(outlines: &[Vec<Seg>], heights: &[f64], spot: [f64; 3]) -> Option<(usize, [f64; 3], f64)> {
    let found = outlines.iter().zip(heights).enumerate().filter_map(|(i, (segs, z))| {
        let (along, away) = nearest(segs, [spot[0], spot[1]])?;
        let [x, y] = point_at(segs, along);
        Some((i, [x, y, *z], hypot(away, spot[2] - z)))
    });
    found.min_by(|a, b| a.2.total_cmp(&b.2))
}

/// The point `along` mm round a path.
pub(super) fn point_at(segs: &[Seg], along: f64) -> [f64; 2] {
    let mut left = along;
    for seg in segs {
        if left <= seg.length {
            return seg.at(left);
        }
        left -= seg.length;
    }
    segs.last().map_or([0.0, 0.0], |s| s.to)
}

/// `c` for each of `outlines` (in the setup's own coordinates; `flip` when it is turned over): each
/// has the hand-placed tabs nearest to it, in the same coordinates.
pub fn shared_out(c: &Contour, outlines: &[Profile], flip: bool) -> Vec<Contour> {
    let Some(spots) = &c.tab_spots else { return vec![c.clone(); outlines.len()] };
    let mut own = vec![Vec::new(); outlines.len()];
    let segs: Vec<Vec<Seg>> = outlines.iter().map(|p| segs_of(&p.pline())).collect();
    let heights: Vec<f64> = outlines.iter().map(|p| p.z).collect();
    for spot in spots.iter().map(|s| crate::turned_over(*s, flip)) {
        if let Some((i, at, _)) = nearest_outline(&segs, &heights, spot)
            && let Some(list) = own.get_mut(i)
        {
            list.push(at);
        }
    }
    own.into_iter().map(|spots| Contour { tab_spots: Some(spots), ..c.clone() }).collect()
}

/// The outlines a contour goes round and the paths the cutter takes, to place tabs on. Everything
/// is in the setup's own coordinates.
#[derive(Debug, Clone)]
pub struct TabPlan {
    outlines: Vec<Vec<Seg>>,
    heights: Vec<f64>,
    /// The cutter's paths round each outline; none where it doesn't fit.
    paths: Vec<Vec<Vec<Seg>>>,
    /// How much of its path each tab takes up, and how far the path is from the outline.
    span: f64,
    reach: f64,
}

impl TabPlan {
    pub fn new(outlines: &[Profile], c: &Contour, tool: &Tool) -> Self {
        let paths = outlines.iter().map(|p| p.validate().and_then(|()| cutter_paths(p, c, tool)).unwrap_or_default());
        TabPlan {
            paths: paths.collect(),
            outlines: outlines.iter().map(|p| segs_of(&p.pline())).collect(),
            heights: outlines.iter().map(|p| p.z).collect(),
            span: c.tabs.width + tool.diameter,
            reach: if c.side == Side::On { 0.0 } else { tool.diameter / 2.0 + c.stock_to_leave },
        }
    }

    /// Points round each outline, close enough together to draw it and to find where it is clicked.
    pub fn points(&self) -> Vec<Vec<[f64; 3]>> {
        let along = |segs: &Vec<Seg>, z: f64| {
            let step = (total(segs) / 400.0).max(0.05);
            let mut points = Vec::new();
            for seg in segs {
                // Checked finite and small: outlines are bounded, and each step is a 400th of one.
                let n = (seg.length / step).ceil().clamp(1.0, 400.0) as usize;
                points.extend((0..n).map(|i| seg.at(seg.length * i as f64 / n as f64)).map(|[x, y]| [x, y, z]));
            }
            points.extend(points.first().copied());
            points
        };
        self.outlines.iter().zip(&self.heights).map(|(segs, z)| along(segs, *z)).collect()
    }

    /// The nearest place to `spot` on the outlines, and how far away it is.
    pub fn snap(&self, spot: [f64; 3]) -> Option<([f64; 3], f64)> {
        nearest_outline(&self.outlines, &self.heights, spot).map(|(_, at, away)| (at, away))
    }

    /// Whether a tab at each of `spots` can be cut, none reaching into the next.
    pub fn fits(&self, spots: &[[f64; 3]]) -> bool {
        let mut own = vec![Vec::new(); self.outlines.len()];
        for s in spots {
            if let Some((i, at, _)) = nearest_outline(&self.outlines, &self.heights, *s)
                && let Some(list) = own.get_mut(i)
            {
                list.push(at);
            }
        }
        own.iter().zip(&self.paths).all(|(own, paths)| own.is_empty() || placed(paths, own, self.span).is_ok_and(|_| !paths.is_empty()))
    }

    /// Whether a tab at `new` can be added to those at `spots`: the cutter gets there, and it stays
    /// clear of them.
    pub fn room(&self, spots: &[[f64; 3]], new: [f64; 3]) -> bool {
        if spots.len() >= MAX_TABS as usize {
            return false;
        }
        let Some((i, at, _)) = nearest_outline(&self.outlines, &self.heights, new) else { return false };
        // In a gap too narrow for the cutter, its path is further off than round a square corner.
        let near = self.paths.get(i).and_then(|p| nearest_path(p, [at[0], at[1]])).is_some_and(|(_, _, away)| away <= self.reach * 1.5 + 0.01);
        near && self.fits(&spots.iter().copied().chain([at]).collect::<Vec<_>>())
    }
}
