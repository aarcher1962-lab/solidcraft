//! A closed outline in a horizontal plane: lines and circular arcs, as the model's exact edges
//! give them. Toolpaths are offsets of it.

use cavalier_contours::polyline::{PlineCreation, PlineSource, PlineSourceMut, Polyline};
use serde::{Deserialize, Serialize};

use crate::{MachiningError, Result};

/// Most vertices an outline may have. Model faces have far fewer; this bounds hostile input.
pub const MAX_VERTICES: usize = 100_000;

/// Largest coordinate accepted (mm): a 6040 is 600 mm long; this leaves room for any router.
pub const MAX_COORD: f64 = 100_000.0;

/// A vertex of an outline: where a segment starts, and its bulge (`tan(sweep / 4)`: 0 for a
/// line, positive for an anticlockwise arc, negative for a clockwise one).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Vertex {
    pub x: f64,
    pub y: f64,
    pub bulge: f64,
}

/// A closed outline at height `z`: each vertex's segment runs to the next, the last back to
/// the first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub z: f64,
    pub vertices: Vec<Vertex>,
}

impl Profile {
    /// The rectangle round it: its lowest X and Y, and its highest.
    pub fn bounds(&self) -> Option<([f64; 2], [f64; 2])> {
        let b = self.pline().extents()?;
        Some(([b.min_x, b.min_y], [b.max_x, b.max_y]))
    }

    /// Refuses an outline that is too small, too big, not finite, or encloses no area.
    pub fn validate(&self) -> Result<()> {
        if !self.z.is_finite() || self.z.abs() > MAX_COORD {
            return Err(MachiningError::Invalid(format!("the outline's height {} is out of range", self.z)));
        }
        if self.vertices.len() < 2 {
            return Err(MachiningError::Invalid("the outline needs at least two points".into()));
        }
        if self.vertices.len() > MAX_VERTICES {
            return Err(MachiningError::Invalid(format!("the outline has {} points, over the limit of {MAX_VERTICES}", self.vertices.len())));
        }
        for v in &self.vertices {
            let finite = v.x.is_finite() && v.y.is_finite() && v.bulge.is_finite();
            // A bulge of 1 is a half circle; past ~1e6 the arc is a whole circle on a vanishing chord.
            if !finite || v.x.abs() > MAX_COORD || v.y.abs() > MAX_COORD || v.bulge.abs() > 1e6 {
                return Err(MachiningError::Invalid("the outline has a point out of range".into()));
            }
        }
        if !(self.area().abs() > 1e-6) {
            return Err(MachiningError::Invalid("the outline encloses no area".into()));
        }
        Ok(())
    }

    /// The signed area: positive when the outline runs anticlockwise (seen from +Z).
    pub fn area(&self) -> f64 {
        self.pline().area()
    }

    /// The outline as the offset library's closed polyline.
    pub(crate) fn pline(&self) -> Polyline<f64> {
        let mut p = Polyline::with_capacity(self.vertices.len(), true);
        for v in &self.vertices {
            p.add(v.x, v.y, v.bulge);
        }
        p
    }

    /// The same outline running anticlockwise.
    pub(crate) fn anticlockwise_pline(&self) -> Polyline<f64> {
        let mut p = self.pline();
        if p.area() < 0.0 {
            p.invert_direction_mut();
        }
        p
    }
}

/// A point of a [`Run`], and the bulge of the piece that starts there (0 for a straight one).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RunPoint {
    pub at: [f64; 3],
    pub bulge: f64,
}

/// Edges followed one after the other, with the material on the left (seen from above) where they
/// bound a flat face.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub points: Vec<RunPoint>,
    /// The last point joins the first.
    pub closed: bool,
    /// How far down the design's own chamfer goes from here (mm); 0 for a sharp edge.
    #[serde(default)]
    pub chamfer: f64,
    /// How far out that chamfer goes for each mm down (1 at 45°).
    #[serde(default)]
    pub chamfer_slope: f64,
    /// Which side the material is on is known, so it can be followed to one side.
    #[serde(default)]
    pub sided: bool,
}

impl Run {
    /// Refuses a run that is too short, too long or not usable numbers.
    pub fn validate(&self) -> Result<()> {
        let bad = |p: &RunPoint| !(p.at.iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD) && p.bulge.is_finite() && p.bulge.abs() <= 1e6);
        if self.points.len() < 2 || self.points.len() > MAX_VERTICES || self.points.iter().any(bad) || !self.chamfer.is_finite() {
            return Err(MachiningError::Invalid("an edge to follow can't be used: it has no length, or a point out of range".into()));
        }
        Ok(())
    }

    /// The same places followed the other way.
    #[must_use]
    pub fn reversed(&self) -> Run {
        // Each piece's bulge belongs to the point it starts from, which is its other end now.
        let mut points: Vec<RunPoint> = Vec::with_capacity(self.points.len());
        let before = |i: usize| match i.checked_sub(1) {
            Some(j) => self.points.get(j),
            None if self.closed => self.points.last(),
            None => None,
        };
        for (i, p) in self.points.iter().enumerate().rev() {
            points.push(RunPoint { at: p.at, bulge: before(i).map_or(0.0, |b| -b.bulge) });
        }
        Run { points, ..*self }
    }

    /// Its height, when it is all at one.
    pub fn level(&self) -> Option<f64> {
        let z = self.points.first()?.at[2];
        self.points.iter().all(|p| (p.at[2] - z).abs() < 1e-4).then_some(z)
    }

    pub(crate) fn pline(&self) -> Polyline<f64> {
        let mut out = Polyline::with_capacity(self.points.len(), self.closed);
        for p in &self.points {
            out.add(p.at[0], p.at[1], p.bulge);
        }
        out
    }
}

/// A round hole square to Z: its centre, radius, and the heights of its top and bottom (mm).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hole {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub top: f64,
    pub bottom: f64,
}

impl Hole {
    /// Refuses a hole that isn't usable numbers, has no size, or is upside down.
    pub fn validate(&self) -> Result<()> {
        let all = [self.x, self.y, self.radius, self.top, self.bottom];
        if !all.iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD) {
            return Err(MachiningError::Invalid("a hole's position or size is not a usable number".into()));
        }
        if !(self.radius > 1e-3) || !(self.top >= self.bottom) {
            return Err(MachiningError::Invalid("a hole needs a size and a top above its bottom".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn rect(w: f64, h: f64) -> Profile {
        let v = |x, y| Vertex { x, y, bulge: 0.0 };
        Profile { z: 0.0, vertices: vec![v(0.0, 0.0), v(w, 0.0), v(w, h), v(0.0, h)] }
    }

    #[test]
    fn a_rectangle_has_its_area_and_direction() {
        let r = rect(80.0, 50.0);
        assert!((r.area() - 4000.0).abs() < 1e-9);
        let mut back = r.clone();
        back.vertices.reverse();
        assert!((back.area() + 4000.0).abs() < 1e-9);
        assert!((back.anticlockwise_pline().area() - 4000.0).abs() < 1e-9);
    }

    #[test]
    fn a_circle_from_two_half_arcs() {
        let c = Profile { z: 5.0, vertices: vec![Vertex { x: 10.0, y: 0.0, bulge: 1.0 }, Vertex { x: -10.0, y: 0.0, bulge: 1.0 }] };
        assert!((c.area() - std::f64::consts::PI * 100.0).abs() < 1e-9);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn hostile_outlines_are_refused() {
        let v = |x, y, bulge| Vertex { x, y, bulge };
        for bad in [
            Profile { z: 0.0, vertices: vec![] },
            Profile { z: 0.0, vertices: vec![v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0)] },
            Profile { z: f64::NAN, vertices: rect(1.0, 1.0).vertices },
            Profile { z: 0.0, vertices: vec![v(f64::INFINITY, 0.0, 0.0), v(1.0, 0.0, 0.0), v(1.0, 1.0, 0.0)] },
            Profile { z: 0.0, vertices: vec![v(0.0, 0.0, 1e9), v(1.0, 0.0, 0.0), v(1.0, 1.0, 0.0)] },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }
}
