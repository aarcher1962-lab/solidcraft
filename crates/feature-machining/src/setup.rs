//! A setup's stock and work origin, and the maths that places them.
//!
//! Coordinates are the setup's own, in millimetres, with Z up at the machine. They are the design's,
//! unless the setup is flipped to cut the part's underside: then the design is turned half round its
//! X axis first ([`turned_over`]), and the machine's Z is the design's Z-. Stock, copies, toolpaths
//! and the simulation are all worked out in the setup's own coordinates.
//! The work origin moves the zero, and may turn X and Y a quarter turn at a time.

use serde::{Deserialize, Serialize};

use crate::{MachiningError, Result};

/// Largest margin added around the model (mm).
pub const MAX_MARGIN: f64 = 500.0;
/// Smallest stock dimension (mm).
pub const MIN_STOCK: f64 = 0.1;
/// Largest stock dimension (mm): well past any hobby router's travel.
pub const MAX_STOCK: f64 = 5000.0;
/// How far a fixed stock may be smaller than the model before it is refused (mm): rounding.
pub(crate) const FIT_SLACK: f64 = 1e-6;
/// Largest step a stock's size is rounded up to (mm).
pub const MAX_ROUND: f64 = 100.0;
/// Furthest a chosen work zero may be from the design's origin (mm).
pub const MAX_POINT: f64 = 100_000.0;

/// An axis-aligned box (mm).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Bounds {
    /// A box from two corners; `None` unless every value is finite and `min <= max`.
    pub fn new(min: [f64; 3], max: [f64; 3]) -> Option<Self> {
        let ok = (0..3).all(|i| min[i].is_finite() && max[i].is_finite() && min[i] <= max[i]);
        ok.then_some(Self { min, max })
    }

    /// The box holding both.
    pub fn union(self, other: Self) -> Self {
        Self {
            min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1]), self.min[2].min(other.min[2])],
            max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1]), self.max[2].max(other.max[2])],
        }
    }

    /// The box as a setup sees it, or back in the design: the same box when not `flip`ped.
    pub fn turned_over(self, flip: bool) -> Self {
        if !flip {
            return self;
        }
        let [a, b] = [turned_over(self.min, true), turned_over(self.max, true)];
        Self { min: [a[0], b[1], b[2]], max: [b[0], a[1], a[2]] }
    }

    /// Its size along X, Y and Z.
    pub fn size(&self) -> [f64; 3] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1], self.max[2] - self.min[2]]
    }

    /// Its twelve edges, each as two corners.
    pub fn edges(&self) -> [([f64; 3], [f64; 3]); 12] {
        let (a, b) = (self.min, self.max);
        let c = |x: bool, y: bool, z: bool| [if x { b[0] } else { a[0] }, if y { b[1] } else { a[1] }, if z { b[2] } else { a[2] }];
        [
            (c(false, false, false), c(true, false, false)),
            (c(false, true, false), c(true, true, false)),
            (c(false, false, true), c(true, false, true)),
            (c(false, true, true), c(true, true, true)),
            (c(false, false, false), c(false, true, false)),
            (c(true, false, false), c(true, true, false)),
            (c(false, false, true), c(false, true, true)),
            (c(true, false, true), c(true, true, true)),
            (c(false, false, false), c(false, false, true)),
            (c(true, false, false), c(true, false, true)),
            (c(false, true, false), c(false, true, true)),
            (c(true, true, false), c(true, true, true)),
        ]
    }
}

/// The side of the stock a model is placed from, along one axis: low is left, front or bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side3 {
    Low,
    #[default]
    Centre,
    High,
}

/// Where the model sits in a fixed-size stock along one axis: `offset` mm in from a side, or in
/// the middle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AxisPlace {
    pub side: Side3,
    pub offset: f64,
}

/// Where the model sits in a fixed-size stock along X, Y and Z.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Position {
    pub x: AxisPlace,
    pub y: AxisPlace,
    pub z: AxisPlace,
}

/// Where a fixed-size stock sits around the model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockPlace {
    /// The model centred on the stock in X and Y, its bottom on the stock's bottom.
    #[default]
    Centre,
    /// The model's front-left-bottom corner on the stock's front-left-bottom corner.
    LowerLeft,
    /// So far in from the stock's sides.
    At(Position),
}

impl StockPlace {
    /// The place as a position along each axis.
    pub fn position(&self) -> Position {
        let low = AxisPlace { side: Side3::Low, offset: 0.0 };
        match *self {
            StockPlace::Centre => Position { z: low, ..Position::default() },
            StockPlace::LowerLeft => Position { x: low, y: low, z: low },
            StockPlace::At(p) => p,
        }
    }
}

/// How far a stock reaches past the model's box on each of its six sides (mm, all 0 or more).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Offsets {
    pub x_minus: f64,
    pub x_plus: f64,
    pub y_minus: f64,
    pub y_plus: f64,
    pub z_minus: f64,
    pub z_plus: f64,
    /// The stock's sizes are rounded up to a multiple of this (0: not rounded). The extra is
    /// shared by both sides in X and Y, and goes on top in Z.
    pub round: f64,
}

impl Offsets {
    /// The six values with their names, X- first.
    pub fn named(&self) -> [(&'static str, f64); 6] {
        [
            ("X- offset", self.x_minus),
            ("X+ offset", self.x_plus),
            ("Y- offset", self.y_minus),
            ("Y+ offset", self.y_plus),
            ("Z- offset", self.z_minus),
            ("Z+ offset", self.z_plus),
        ]
    }
}

/// The block of material the part is cut from.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Stock {
    /// Exactly the model's box.
    ModelBox,
    /// The model's box grown by its own amount on each of the six sides.
    Offset(Offsets),
    /// The model's box grown by margins: `side` on all four sides, `top` above, `bottom` below.
    /// Older projects keep this form; it is the same as [`Stock::Offset`].
    FromModel {
        side: f64,
        top: f64,
        bottom: f64,
        /// As [`Offsets::round`].
        #[serde(default)]
        round: f64,
    },
    /// A block of a fixed size placed around the model as `place` says. With no model, its
    /// front-left-bottom corner is at the design origin.
    Fixed {
        x: f64,
        y: f64,
        z: f64,
        #[serde(default)]
        place: StockPlace,
    },
}

impl Default for Stock {
    /// The model's box, 2 mm bigger on each side and 1 mm above it, flat on the bottom.
    fn default() -> Self {
        Stock::FromModel { side: 2.0, top: 1.0, bottom: 0.0, round: 0.0 }
    }
}

impl Stock {
    /// The six offsets around the model when the stock grows from the model's box.
    pub fn offsets(&self) -> Option<Offsets> {
        match *self {
            Stock::ModelBox => Some(Offsets::default()),
            Stock::Offset(o) => Some(o),
            Stock::FromModel { side, top, bottom, round } => {
                Some(Offsets { x_minus: side, x_plus: side, y_minus: side, y_plus: side, z_minus: bottom, z_plus: top, round })
            }
            Stock::Fixed { .. } => None,
        }
    }

    /// Refuses margins and sizes that are not finite or out of range.
    pub fn validate(&self) -> Result<()> {
        let check = |name: &str, v: f64, lo: f64, hi: f64| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(MachiningError::Invalid(format!("stock {name} must be between {lo} and {hi} mm (got {v})")))
            }
        };
        match *self {
            Stock::ModelBox => Ok(()),
            Stock::Offset(o) => {
                check("rounding", o.round, 0.0, MAX_ROUND)?;
                o.named().into_iter().try_for_each(|(name, v)| check(name, v, 0.0, MAX_MARGIN))
            }
            Stock::FromModel { side, top, bottom, round } => {
                check("rounding", round, 0.0, MAX_ROUND)?;
                check("side margin", side, 0.0, MAX_MARGIN)?;
                check("top margin", top, 0.0, MAX_MARGIN)?;
                check("bottom margin", bottom, 0.0, MAX_MARGIN)
            }
            Stock::Fixed { x, y, z, place } => {
                let at = place.position();
                for (name, p) in [("X position", at.x), ("Y position", at.y), ("Z position", at.z)] {
                    check(name, p.offset, 0.0, MAX_STOCK)?;
                }
                check("X size", x, MIN_STOCK, MAX_STOCK)?;
                check("Y size", y, MIN_STOCK, MAX_STOCK)?;
                check("Z size", z, MIN_STOCK, MAX_STOCK)
            }
        }
    }

    /// The block `blank` as a stock of a fixed size, with `part` where it is in it. Refused when the
    /// part sticks out of it.
    pub fn around(part: &Bounds, blank: &Bounds) -> Result<Self> {
        if (0..3).any(|i| part.min[i] < blank.min[i] - FIT_SLACK || part.max[i] > blank.max[i] + FIT_SLACK) {
            return Err(MachiningError::Invalid("the part sticks out of the body chosen as its stock".into()));
        }
        let [x, y, z] = blank.size();
        let at = |i: usize| AxisPlace { side: Side3::Low, offset: (part.min[i] - blank.min[i]).max(0.0) };
        Ok(Stock::Fixed { x, y, z, place: StockPlace::At(Position { x: at(0), y: at(1), z: at(2) }) })
    }

    /// The stock's box around `model` (the design's bodies; `None` when there are none).
    pub fn place(&self, model: Option<Bounds>) -> Result<Bounds> {
        self.validate()?;
        if let Some(o) = self.offsets() {
            let Some(m) = model else {
                return Err(MachiningError::Invalid("the design has no bodies to size the stock from".into()));
            };
            let mut b = Bounds {
                min: [m.min[0] - o.x_minus, m.min[1] - o.y_minus, m.min[2] - o.z_minus],
                max: [m.max[0] + o.x_plus, m.max[1] + o.y_plus, m.max[2] + o.z_plus],
            };
            if o.round > 0.0 {
                let [x, y, z] = b.size().map(|v| ((v - FIT_SLACK) / o.round).ceil().max(1.0) * o.round - v);
                b.min = [b.min[0] - x / 2.0, b.min[1] - y / 2.0, b.min[2]];
                b.max = [b.max[0] + x / 2.0, b.max[1] + y / 2.0, b.max[2] + z];
            }
            return too_big(b);
        }
        let Stock::Fixed { x, y, z, place } = *self else {
            return Err(MachiningError::Invalid("unknown stock mode".into()));
        };
        let Some(m) = model else {
            return Ok(Bounds { min: [0.0, 0.0, 0.0], max: [x, y, z] });
        };
        let size = m.size();
        for (axis, (want, have)) in ["X", "Y", "Z"].iter().zip([x, y, z].into_iter().zip(size)) {
            if want + FIT_SLACK < have {
                return Err(MachiningError::Invalid(format!("the stock is {want} mm in {axis} but needs at least {have:.3} mm")));
            }
        }
        let at = place.position();
        let mut b = Bounds { min: [0.0; 3], max: [x, y, z] };
        for (i, (axis, p)) in [("X", at.x), ("Y", at.y), ("Z", at.z)].into_iter().enumerate() {
            let size = b.max[i];
            let low = match p.side {
                Side3::Low => m.min[i] - p.offset,
                Side3::Centre => (m.min[i] + m.max[i]) / 2.0 - size / 2.0,
                Side3::High => m.max[i] + p.offset - size,
            };
            (b.min[i], b.max[i]) = (low, low + size);
            if b.min[i] > m.min[i] + FIT_SLACK || b.max[i] < m.max[i] - FIT_SLACK {
                return Err(MachiningError::Invalid(format!("placed there, the part sticks out of the stock in {axis}")));
            }
        }
        Ok(b)
    }
}

/// Refuses a grown box bigger than any stock.
fn too_big(b: Bounds) -> Result<Bounds> {
    match b.size().into_iter().find(|s| !s.is_finite() || *s > MAX_STOCK) {
        Some(s) => Err(MachiningError::Invalid(format!("the stock would be {s} mm, over the {MAX_STOCK} mm limit"))),
        None => Ok(b),
    }
}

/// Where the work zero sits on the stock, seen from the front of the machine (front is -Y,
/// left is -X).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginCorner {
    #[default]
    FrontLeft,
    FrontRight,
    BackLeft,
    BackRight,
    Centre,
    FrontCentre,
    BackCentre,
    LeftCentre,
    RightCentre,
}

/// The height of the work zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginHeight {
    /// Zero on top of the stock: touch off on the material (the usual router choice).
    #[default]
    StockTop,
    /// Zero on the stock's underside: touch off on the spoilboard.
    StockBottom,
    /// Zero half way up.
    Middle,
}

/// What the work zero is measured from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginFrom {
    /// A point on the stock's box.
    #[default]
    Stock,
    /// A point on the part's box (its heights are then the part's top and bottom).
    Part,
    /// The design's own origin.
    Design,
    /// A chosen point.
    Point,
}

/// The design direction the machine's X axis runs along; Y is a quarter turn anticlockwise of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    #[default]
    XPlus,
    YPlus,
    XMinus,
    YMinus,
}

impl Turn {
    /// The machine's X and Y axes along the X and Y it is measured in.
    pub fn axes(self) -> [[f64; 2]; 2] {
        match self {
            Turn::XPlus => [[1.0, 0.0], [0.0, 1.0]],
            Turn::YPlus => [[0.0, 1.0], [-1.0, 0.0]],
            Turn::XMinus => [[-1.0, 0.0], [0.0, -1.0]],
            Turn::YMinus => [[0.0, -1.0], [1.0, 0.0]],
        }
    }

    /// The same design direction as a setup sees it: turned over, the design's Y runs the other way.
    fn turned_over(self, flip: bool) -> Self {
        match self {
            Turn::YPlus if flip => Turn::YMinus,
            Turn::YMinus if flip => Turn::YPlus,
            other => other,
        }
    }

    /// A design direction along the machine's axes.
    fn to_machine(self, d: [f64; 2]) -> [f64; 2] {
        self.axes().map(|a| a[0] * d[0] + a[1] * d[1])
    }

    /// A direction along the machine's axes in the design.
    fn to_design(self, d: [f64; 2]) -> [f64; 2] {
        let [x, y] = self.axes();
        [x[0] * d[0] + y[0] * d[1], x[1] * d[0] + y[1] * d[1]]
    }
}

/// The work origin of a setup: the machine's zero and the way its X axis runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkOrigin {
    pub from: OriginFrom,
    pub corner: OriginCorner,
    pub height: OriginHeight,
    /// The zero, in design coordinates, when it is a chosen point.
    pub point: [f64; 3],
    /// The design direction the machine's X axis runs along.
    pub turn: Turn,
    /// The machine's Z+ is the design's Z-: the part lies upside down, to cut its underside.
    pub flip: bool,
}

/// A design point as a setup sees it, or back in the design: turned half round the design's X axis
/// when `flip`ped.
pub fn turned_over([x, y, z]: [f64; 3], flip: bool) -> [f64; 3] {
    // From 0 rather than negated, so that 0 stays 0 and never reads -0.
    if flip { [x, 0.0 - y, 0.0 - z] } else { [x, y, z] }
}

impl WorkOrigin {
    /// Refuses a chosen point that is not a usable number.
    pub fn validate(&self) -> Result<()> {
        if self.point.iter().all(|v| v.is_finite() && v.abs() <= MAX_POINT) {
            Ok(())
        } else {
            Err(MachiningError::Invalid(format!("the work zero must be within {MAX_POINT} mm of the design's origin")))
        }
    }

    /// The way the machine's X axis runs in the setup's own coordinates.
    pub fn setup_turn(&self) -> Turn {
        self.turn.turned_over(self.flip)
    }

    /// The machine's X, Y and Z axes in the design.
    pub fn design_axes(&self) -> [[f64; 3]; 3] {
        let [x, y] = self.setup_turn().axes();
        [[x[0], x[1], 0.0], [y[0], y[1], 0.0], [0.0, 0.0, 1.0]].map(|a| turned_over(a, self.flip))
    }

    /// The eight corners of `stock` (in the setup's own coordinates), each in the design with the
    /// work origin that has its zero there.
    pub fn stock_corners(&self, stock: &Bounds) -> [([f64; 3], WorkOrigin); 8] {
        let corners = [OriginCorner::FrontLeft, OriginCorner::FrontRight, OriginCorner::BackLeft, OriginCorner::BackRight];
        let at = |corner, height| {
            let o = WorkOrigin { from: OriginFrom::Stock, corner, height, ..*self };
            (turned_over(o.point(stock, None), self.flip), o)
        };
        let [a, b, c, d] = corners.map(|k| at(k, OriginHeight::StockTop));
        let [e, f, g, h] = corners.map(|k| at(k, OriginHeight::StockBottom));
        [a, b, c, d, e, f, g, h]
    }

    /// The work zero for a part in `stock`, all in the setup's own coordinates. Corners are as seen
    /// standing at the machine's front, so they turn with its axes.
    pub fn point(&self, stock: &Bounds, part: Option<Bounds>) -> [f64; 3] {
        let b = match self.from {
            OriginFrom::Stock => *stock,
            OriginFrom::Part => part.unwrap_or(*stock),
            OriginFrom::Design => return [0.0; 3],
            OriginFrom::Point => return turned_over(self.point, self.flip),
        };
        let (x, y) = match self.corner {
            OriginCorner::FrontLeft => (-0.5, -0.5),
            OriginCorner::FrontRight => (0.5, -0.5),
            OriginCorner::BackLeft => (-0.5, 0.5),
            OriginCorner::BackRight => (0.5, 0.5),
            OriginCorner::Centre => (0.0, 0.0),
            OriginCorner::FrontCentre => (0.0, -0.5),
            OriginCorner::BackCentre => (0.0, 0.5),
            OriginCorner::LeftCentre => (-0.5, 0.0),
            OriginCorner::RightCentre => (0.5, 0.0),
        };
        let [x, y] = self.setup_turn().to_design([x, y]);
        let across = |i: usize, k: f64| match k {
            k if k < -0.25 => b.min[i],
            k if k > 0.25 => b.max[i],
            _ => (b.min[i] + b.max[i]) / 2.0,
        };
        let z = match self.height {
            OriginHeight::StockTop => b.max[2],
            OriginHeight::StockBottom => b.min[2],
            OriginHeight::Middle => (b.min[2] + b.max[2]) / 2.0,
        };
        [across(0, x), across(1, y), z]
    }
}

/// A point of the setup in work coordinates: what the machine reads once zeroed at `origin`, its X axis
/// running along `turn`.
pub fn to_work(p: [f64; 3], origin: [f64; 3], turn: Turn) -> [f64; 3] {
    let [x, y] = turn.to_machine([p[0] - origin[0], p[1] - origin[1]]);
    [x, y, p[2] - origin[2]]
}

/// A point in work coordinates back in the setup's own coordinates.
pub fn to_design(p: [f64; 3], origin: [f64; 3], turn: Turn) -> [f64; 3] {
    let [x, y] = turn.to_design([p[0], p[1]]);
    [x + origin[0], y + origin[1], p[2] + origin[2]]
}

#[cfg(test)]
mod tests {
    fn sq(v: f64) -> f64 {
        v * v
    }

    use super::*;

    fn part() -> Bounds {
        Bounds::new([10.0, 20.0, 0.0], [110.0, 80.0, 18.0]).expect("valid")
    }

    #[test]
    fn stock_from_model_adds_its_margins() {
        let s = Stock::FromModel { side: 2.0, top: 1.0, bottom: 0.5, round: 0.0 }.place(Some(part())).expect("placed");
        assert_eq!(s.min, [8.0, 18.0, -0.5]);
        assert_eq!(s.max, [112.0, 82.0, 19.0]);
        assert_eq!(s.size(), [104.0, 64.0, 19.5]);
    }

    #[test]
    fn fixed_stock_is_centred_and_sits_on_the_model_bottom() {
        let s = Stock::Fixed { x: 120.0, y: 70.0, z: 20.0, place: StockPlace::Centre }.place(Some(part())).expect("placed");
        assert_eq!(s.min, [0.0, 15.0, 0.0]);
        assert_eq!(s.max, [120.0, 85.0, 20.0]);
    }

    #[test]
    fn fixed_stock_smaller_than_the_model_is_refused() {
        let err = Stock::Fixed { x: 120.0, y: 50.0, z: 20.0, place: StockPlace::Centre }.place(Some(part())).expect_err("too small");
        assert!(err.to_string().contains(" Y "), "{err}");
        // Exactly the model's size fits.
        assert!(Stock::Fixed { x: 100.0, y: 60.0, z: 18.0, place: StockPlace::Centre }.place(Some(part())).is_ok());
    }

    #[test]
    fn stock_without_a_model() {
        assert!(Stock::default().place(None).is_err());
        let s = Stock::Fixed { x: 50.0, y: 40.0, z: 12.0, place: StockPlace::Centre }.place(None).expect("placed");
        assert_eq!((s.min, s.max), ([0.0; 3], [50.0, 40.0, 12.0]));
    }

    #[test]
    fn bad_numbers_are_refused() {
        for stock in [
            Stock::FromModel { side: -1.0, top: 0.0, bottom: 0.0, round: 0.0 },
            Stock::FromModel { side: f64::NAN, top: 0.0, bottom: 0.0, round: 0.0 },
            Stock::FromModel { side: 0.0, top: f64::INFINITY, bottom: 0.0, round: 0.0 },
            Stock::FromModel { side: 0.0, top: 0.0, bottom: 501.0, round: 0.0 },
            Stock::Fixed { x: 0.0, y: 1.0, z: 1.0, place: StockPlace::Centre },
            Stock::Fixed { x: 1.0, y: 1e300, z: 1.0, place: StockPlace::LowerLeft },
        ] {
            assert!(stock.place(Some(part())).is_err(), "{stock:?}");
        }
        // A huge model with a margin stays a refusal, not an overflow.
        let huge = Bounds::new([-1e308, 0.0, 0.0], [1e308, 1.0, 1.0]).expect("finite");
        assert!(Stock::default().place(Some(huge)).is_err());
    }

    #[test]
    fn origin_corners_and_heights() {
        let s = Bounds::new([0.0, 0.0, -5.0], [100.0, 60.0, 20.0]).expect("valid");
        let at = |corner, height| WorkOrigin { corner, height, ..WorkOrigin::default() }.point(&s, None);
        assert_eq!(at(OriginCorner::FrontLeft, OriginHeight::StockTop), [0.0, 0.0, 20.0]);
        assert_eq!(at(OriginCorner::FrontRight, OriginHeight::StockTop), [100.0, 0.0, 20.0]);
        assert_eq!(at(OriginCorner::BackLeft, OriginHeight::StockBottom), [0.0, 60.0, -5.0]);
        assert_eq!(at(OriginCorner::BackRight, OriginHeight::StockBottom), [100.0, 60.0, -5.0]);
        assert_eq!(at(OriginCorner::Centre, OriginHeight::StockTop), [50.0, 30.0, 20.0]);
    }

    #[test]
    fn work_coordinates_put_the_stock_top_at_zero() {
        let s = Stock::default().place(Some(part())).expect("placed");
        let o = WorkOrigin::default().point(&s, None);
        // The part's top is 1 mm below the stock top; its front-left corner 2 mm in from the stock's.
        assert_eq!(to_work([10.0, 20.0, 18.0], o, Turn::XPlus), [2.0, 2.0, -1.0]);
    }

    #[test]
    fn bounds_reject_bad_corners_and_list_twelve_edges() {
        assert!(Bounds::new([1.0, 0.0, 0.0], [0.0, 1.0, 1.0]).is_none());
        assert!(Bounds::new([f64::NAN, 0.0, 0.0], [1.0, 1.0, 1.0]).is_none());
        let b = part();
        let total: f64 = b.edges().iter().map(|(p, q)| (sq(q[0] - p[0]) + sq(q[1] - p[1]) + sq(q[2] - p[2])).sqrt()).sum();
        assert!((total - 4.0 * (100.0 + 60.0 + 18.0)).abs() < 1e-9);
    }

    #[test]
    fn stock_and_origin_read_from_json() {
        let s: Stock = serde_json::from_str(r#"{"mode": "fixed", "x": 1, "y": 2, "z": 3}"#).expect("reads");
        assert_eq!(s, Stock::Fixed { x: 1.0, y: 2.0, z: 3.0, place: StockPlace::Centre });
        let o: WorkOrigin = serde_json::from_str(r#"{"corner": "centre"}"#).expect("reads");
        assert_eq!(o, WorkOrigin { corner: OriginCorner::Centre, ..WorkOrigin::default() });
        assert!(serde_json::from_str::<Stock>(r#"{"mode": "sphere"}"#).is_err());
        assert!(serde_json::from_str::<WorkOrigin>(r#"{"corner": "middle"}"#).is_err());
    }

    #[test]
    fn the_model_box_and_six_offsets_grow_the_stock_side_by_side() {
        assert_eq!(Stock::ModelBox.place(Some(part())).expect("placed"), part());
        let o = Offsets { x_minus: 1.0, x_plus: 2.0, y_minus: 3.0, y_plus: 4.0, z_minus: 5.0, z_plus: 6.0, round: 0.0 };
        let s = Stock::Offset(o).place(Some(part())).expect("placed");
        assert_eq!(s.min, [9.0, 17.0, -5.0]);
        assert_eq!(s.max, [112.0, 84.0, 24.0]);
        assert!(Stock::Offset(Offsets { z_plus: -1.0, ..o }).validate().is_err());
        assert!(Stock::Offset(Offsets { x_minus: f64::NAN, ..o }).validate().is_err());
        assert!(Stock::ModelBox.place(None).is_err());
        // The older side/top/bottom form is the same as six offsets.
        let legacy = Stock::FromModel { side: 2.0, top: 1.0, bottom: 0.5, round: 0.0 };
        let same = Offsets { x_minus: 2.0, x_plus: 2.0, y_minus: 2.0, y_plus: 2.0, z_minus: 0.5, z_plus: 1.0, round: 0.0 };
        assert_eq!(legacy.place(Some(part())).ok(), Stock::Offset(same).place(Some(part())).ok());
    }

    #[test]
    fn a_fixed_stock_can_sit_at_the_models_lower_left_corner() {
        let s = Stock::Fixed { x: 120.0, y: 70.0, z: 20.0, place: StockPlace::LowerLeft }.place(Some(part())).expect("placed");
        assert_eq!(s.min, [10.0, 20.0, 0.0]);
        assert_eq!(s.max, [130.0, 90.0, 20.0]);
    }

    #[test]
    fn new_stock_modes_read_from_json() {
        let s: Stock = serde_json::from_str(r#"{"mode": "model_box"}"#).expect("reads");
        assert_eq!(s, Stock::ModelBox);
        let s: Stock = serde_json::from_str(r#"{"mode": "offset", "x_plus": 3}"#).expect("reads");
        assert_eq!(s, Stock::Offset(Offsets { x_plus: 3.0, ..Offsets::default() }));
        let s: Stock = serde_json::from_str(r#"{"mode": "fixed", "x": 1, "y": 2, "z": 3, "place": "lower_left"}"#).expect("reads");
        assert_eq!(s, Stock::Fixed { x: 1.0, y: 2.0, z: 3.0, place: StockPlace::LowerLeft });
        assert!(serde_json::from_str::<Stock>(r#"{"mode": "offset", "w": 3}"#).is_err());
        let back: Stock = serde_json::from_str(&serde_json::to_string(&s).expect("writes")).expect("reads");
        assert_eq!(back, s);
    }

    #[test]
    fn a_fixed_stock_is_placed_from_its_sides() {
        let stock = |x, y, z| Stock::Fixed { x: 120.0, y: 80.0, z: 25.0, place: StockPlace::At(Position { x, y, z }) };
        let at = |side, offset| AxisPlace { side, offset };
        let s = stock(at(Side3::Low, 3.0), at(Side3::High, 4.0), at(Side3::High, 2.0)).place(Some(part())).expect("placed");
        assert_eq!((s.min, s.max), ([7.0, 4.0, -5.0], [127.0, 84.0, 20.0]));
        let s = stock(at(Side3::Centre, 9.0), at(Side3::Centre, 0.0), at(Side3::Centre, 0.0)).place(Some(part())).expect("placed");
        assert_eq!((s.min, s.max), ([0.0, 10.0, -3.5], [120.0, 90.0, 21.5]), "an offset means nothing in the middle");
        let err = stock(at(Side3::Low, 21.0), at(Side3::Centre, 0.0), at(Side3::Low, 0.0)).place(Some(part())).expect_err("out");
        assert!(err.to_string().ends_with("in X"), "{err}");
        assert!(stock(at(Side3::Low, f64::NAN), at(Side3::Low, 0.0), at(Side3::Low, 0.0)).place(Some(part())).is_err());
        let back: Stock = serde_json::from_str(r#"{"mode": "fixed", "x": 9, "y": 9, "z": 9, "place": {"at": {"z": {"side": "high", "offset": 1}}}}"#)
            .expect("reads");
        assert_eq!(back, Stock::Fixed { x: 9.0, y: 9.0, z: 9.0, place: StockPlace::At(Position { z: at(Side3::High, 1.0), ..Position::default() }) });
    }

    #[test]
    fn a_grown_stock_rounds_its_sizes_up() {
        let s = Stock::FromModel { side: 2.0, top: 1.0, bottom: 0.0, round: 10.0 }.place(Some(part())).expect("placed");
        assert_eq!(s.size(), [110.0, 70.0, 20.0]);
        assert_eq!((s.min, s.max), ([5.0, 15.0, 0.0], [115.0, 85.0, 20.0]));
        // Already a multiple: left alone.
        let s = Stock::Offset(Offsets { round: 2.0, ..Offsets::default() }).place(Some(part())).expect("placed");
        assert_eq!(s, part());
        for round in [-1.0, f64::NAN, 1e9] {
            assert!(Stock::Offset(Offsets { round, ..Offsets::default() }).validate().is_err());
        }
    }

    #[test]
    fn the_work_zero_and_axes_can_be_chosen() {
        let stock = Bounds::new([0.0, 0.0, 0.0], [100.0, 60.0, 20.0]).expect("valid");
        let part = Bounds::new([10.0, 5.0, 2.0], [90.0, 55.0, 18.0]);
        let o = WorkOrigin { from: OriginFrom::Part, corner: OriginCorner::BackCentre, height: OriginHeight::Middle, ..WorkOrigin::default() };
        assert_eq!(o.point(&stock, part), [50.0, 55.0, 10.0]);
        assert_eq!(WorkOrigin { from: OriginFrom::Design, ..o }.point(&stock, part), [0.0; 3]);
        assert_eq!(WorkOrigin { from: OriginFrom::Point, point: [1.0, 2.0, 3.0], ..o }.point(&stock, part), [1.0, 2.0, 3.0]);
        assert!(WorkOrigin { point: [f64::NAN, 0.0, 0.0], ..o }.validate().is_err());
        // From the front left corner the whole stock reads positive, whichever way X runs.
        for turn in [Turn::XPlus, Turn::YPlus, Turn::XMinus, Turn::YMinus] {
            let zero = WorkOrigin { turn, ..WorkOrigin::default() }.point(&stock, None);
            for p in [[0.0, 0.0, 20.0], [100.0, 0.0, 20.0], [0.0, 60.0, 20.0], [100.0, 60.0, 0.0]] {
                let w = to_work(p, zero, turn);
                assert!(w[0] >= 0.0 && w[1] >= 0.0 && w[2] <= 0.0, "{turn:?} {w:?}");
                assert_eq!(to_design(w, zero, turn), p);
            }
        }
        assert_eq!(to_work([100.0, 60.0, 0.0], [100.0, 0.0, 0.0], Turn::YPlus), [60.0, 0.0, 0.0]);
    }

    #[test]
    fn a_flipped_setup_reads_the_design_from_below() {
        let design = Bounds::new([0.0, 10.0, -5.0], [100.0, 70.0, 20.0]).expect("valid");
        let stock = design.turned_over(true);
        assert_eq!((stock.min, stock.max), ([0.0, -70.0, -20.0], [100.0, -10.0, 5.0]));
        assert_eq!(stock.turned_over(true), design);
        assert_eq!(design.turned_over(false), design);
        for turn in [Turn::XPlus, Turn::YPlus, Turn::XMinus, Turn::YMinus] {
            let o = WorkOrigin { turn, flip: true, ..WorkOrigin::default() };
            // X runs where it says in the design, Z is down there, and the axes are right-handed.
            let [x, y, z] = o.design_axes();
            let [dx, dy] = turn.axes()[0];
            assert_eq!((x, z), ([dx, dy, 0.0], [0.0, 0.0, -1.0]), "{turn:?}");
            let cross = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
            assert_eq!(cross.map(|v| v + 0.0), z, "{turn:?}");
            // Zeroed at the front left of the top, the whole stock is at X+, Y+ and Z-.
            let zero = o.point(&stock, None);
            for (_, corner) in o.stock_corners(&stock) {
                let w = to_work(corner.point(&stock, None), zero, o.setup_turn());
                assert!(w[0] >= 0.0 && w[1] >= 0.0 && w[2] <= 0.0, "{turn:?} {w:?}");
            }
            assert_eq!(turned_over(zero, true)[2], -5.0, "the top is the design's underside");
        }
        // A chosen point is kept in the design.
        let o = WorkOrigin { from: OriginFrom::Point, point: [1.0, 2.0, 3.0], flip: true, ..WorkOrigin::default() };
        assert_eq!(turned_over(o.point(&stock, None), true), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn every_stock_corner_can_be_the_work_zero() {
        let design = Bounds::new([0.0, 10.0, -5.0], [100.0, 70.0, 20.0]).expect("valid");
        for flip in [false, true] {
            for turn in [Turn::XPlus, Turn::YPlus, Turn::XMinus, Turn::YMinus] {
                let o = WorkOrigin { from: OriginFrom::Design, turn, flip, ..WorkOrigin::default() };
                let stock = design.turned_over(flip);
                let mut found = o.stock_corners(&stock).map(|(at, with)| {
                    assert_eq!(turned_over(with.point(&stock, None), flip), at);
                    assert_eq!((with.turn, with.flip, with.from), (turn, flip, OriginFrom::Stock));
                    at.map(|v| v as i64)
                });
                found.sort_unstable();
                let want = [[0, 10, -5], [0, 10, 20], [0, 70, -5], [0, 70, 20], [100, 10, -5], [100, 10, 20], [100, 70, -5], [100, 70, 20]];
                assert_eq!(found, want, "{turn:?} {flip}");
            }
        }
    }
}
