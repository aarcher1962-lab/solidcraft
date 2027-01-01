//! How a toolpath moves between its cuts: how high it lifts, where its plunges start, and ramps in
//! place of them. Worked out on the finished moves, so it is the same for every kind of operation.
//!
//! A ramp goes back and forth over the start of the very cut it leads to, never lower than that, so
//! it takes off nothing the cut itself would not.

use cad_geom::det::tan;

use super::*;
use crate::operation::{Entry, LiftTo, Linking};

/// A cut shorter than this has no room for a ramp: the cutter plunges (mm).
const SHORTEST: f64 = 1.0;

/// Most times a ramp goes back and forth; a shorter way down is plunged.
const MOST_TURNS: f64 = 2000.0;

const NEAR: f64 = 1e-6;

/// A move from `from` as a piece of a path, when it cuts level.
fn level(from: [f64; 3], m: &Move) -> Option<(Seg, f64)> {
    let to = m.to();
    if (from[2] - to[2]).abs() > NEAR {
        return None;
    }
    let (a, b) = ([from[0], from[1]], [to[0], to[1]]);
    Some(match *m {
        Move::Rapid { .. } => return None,
        Move::Line { feed, .. } => (Seg { from: a, to: b, arc: None, length: hypot(b[0] - a[0], b[1] - a[1]) }, feed),
        Move::Arc { centre, anticlockwise, feed, .. } => {
            let sweep = turn(a, b, centre, anticlockwise);
            (Seg { from: a, to: b, arc: Some((centre, sweep)), length: hypot(a[0] - centre[0], a[1] - centre[1]) * sweep.abs() }, feed)
        }
    })
}

/// How far an arc turns (radians, anticlockwise positive); one that ends where it starts is a whole turn.
fn turn(from: [f64; 2], to: [f64; 2], centre: [f64; 2], anticlockwise: bool) -> f64 {
    let angle = |p: [f64; 2]| atan2(p[1] - centre[1], p[0] - centre[0]);
    let s = if anticlockwise { 1.0 } else { -1.0 };
    let round = ((angle(to) - angle(from)) * s).rem_euclid(std::f64::consts::TAU);
    s * if round < 1e-9 { std::f64::consts::TAU } else { round }
}

/// Adds a move, its length worked out.
fn add(b: &mut Builder, m: Move) -> Result<()> {
    match m {
        Move::Rapid { to } => b.rapid(to),
        Move::Line { to, feed } => b.line(to, feed),
        Move::Arc { to, centre, anticlockwise, feed } => {
            let from = b.at.unwrap_or(to);
            b.arc(to, centre, turn([from[0], from[1]], [to[0], to[1]], centre, anticlockwise), feed)
        }
    }
}

/// Along `segs`, from `out` mm along them to `to` mm, either way, sinking evenly from `high` to `low`.
fn slope(b: &mut Builder, segs: &[Seg], out: f64, to: f64, high: f64, low: f64, feed: f64) -> Result<()> {
    let forward = to > out;
    let run = (to - out).abs().max(1e-9);
    let mut pieces: Vec<(f64, &Seg)> = Vec::with_capacity(segs.len());
    let mut start = 0.0;
    for s in segs {
        pieces.push((start, s));
        start += s.length;
    }
    if !forward {
        pieces.reverse();
    }
    for (start, s) in pieces {
        let (lo, hi) = (out.min(to).max(start), out.max(to).min(start + s.length));
        if hi - lo < 1e-9 {
            continue;
        }
        let end = if forward { hi } else { lo };
        let [x, y] = s.at(end - start);
        let z = high + (low - high) * ((end - out).abs() / run).min(1.0);
        match s.arc {
            None => b.line([x, y, z], feed)?,
            Some((centre, sweep)) => b.arc([x, y, z], centre, sweep * (hi - lo) / s.length * if forward { 1.0 } else { -1.0 }, feed)?,
        }
    }
    Ok(())
}

/// `path` with its moves between cuts as `l` says. Its rapids run `clearance` above the stock;
/// `ramps` when its plunges may be ramps.
pub fn linked(path: Toolpath, l: &Linking, clearance: f64, ramps: bool) -> Result<Toolpath> {
    l.validate()?;
    let ramp = ramps && l.entry == Entry::Ramp;
    if (Linking { entry: Entry::Plunge, ramp_angle: Linking::default().ramp_angle, ..*l }).is_default() && !ramp {
        return Ok(path);
    }
    let Some(clear) = path.moves.first().map(|m| m.to()[2]) else { return Ok(path) };
    let top = clear - clearance;
    let (old, new) = (top + FEED_HEIGHT.min(clearance), top + l.plunge_from.min(clearance));
    // Heights rapids stop at on the way down: where plunges start, and nothing above that.
    let height = |z: f64| if (z - old).abs() < NEAR || (z > new && z < old) { new } else { z };
    let mut b = Builder::new();
    for (i, m) in path.moves.iter().enumerate() {
        let [x, y, z] = m.to();
        match *m {
            Move::Rapid { .. } => {
                let to = [x, y, height(z)];
                let Some(at) = b.at else {
                    b.rapid(to)?;
                    continue;
                };
                let across = hypot(x - at[0], y - at[1]) > NEAR;
                // Moves low down inside what is already cleared stay there.
                if across && l.lift == LiftTo::Clearance && to[2] >= new - NEAR && to[2] < clear - NEAR {
                    b.rapid([at[0], at[1], clear])?;
                    b.rapid([x, y, clear])?;
                }
                if b.at.is_none_or(|a| a != to) {
                    b.rapid(to)?;
                }
            }
            Move::Line { feed, .. } if ramp && b.at.is_some_and(|a| hypot(x - a[0], y - a[1]) < NEAR && a[2] - z > NEAR) => {
                let high = b.at.map_or(z, |a| a[2]).min(top.max(z));
                // The level cut that follows, as far as the ramp needs it.
                let need = (high - z) / tan(l.ramp_angle.to_radians());
                let mut segs: Vec<Seg> = Vec::new();
                let (mut from, mut length, mut cut) = ([x, y, z], 0.0, feed);
                for next in path.moves.iter().skip(i + 1) {
                    let Some((s, f)) = level(from, next).filter(|_| length < need / 2.0) else { break };
                    from = next.to();
                    cut = f;
                    length += s.length;
                    if s.length > 1e-9 {
                        segs.push(s);
                    }
                }
                let out = length.min(need / 2.0);
                let turns = (need / (2.0 * out.max(1e-9)) - 1e-9).ceil().max(1.0);
                if high - z <= NEAR || length < SHORTEST || turns > MOST_TURNS {
                    b.line([x, y, z], feed)?;
                    continue;
                }
                if b.at.is_some_and(|a| a[2] - high > NEAR) {
                    b.line([x, y, high], feed)?;
                }
                // No faster down than a plunge.
                let fall = (high - z) / (2.0 * turns * out);
                let along = cut.min(feed * hypot(1.0, fall) / fall.max(1e-9));
                let legs = 2 * turns as usize;
                let at = |k: usize| high + (z - high) * k as f64 / legs as f64;
                for k in 0..legs {
                    let (a, c) = if k % 2 == 0 { (0.0, out) } else { (out, 0.0) };
                    slope(&mut b, &segs, a, c, at(k), at(k + 1), along)?;
                }
            }
            // A cut that starts on the way down starts where the rapid now stops.
            _ => add(&mut b, *m)?,
        }
    }
    Ok(Toolpath { moves: b.moves, passes: path.passes, cut_length: b.cut, rapid_length: b.rapid, minutes: b.minutes })
}
