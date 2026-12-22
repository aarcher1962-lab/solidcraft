//! A setup's stock and work origin, and the maths that places them.
//!
//! Coordinates are the design's, in millimetres, with Z up: the machine's Z is the design's Z.
//! The work origin only moves the zero; its axes stay the design's axes.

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

/// Where a fixed-size stock sits around the model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockPlace {
    /// The model centred on the stock in X and Y, its bottom on the stock's bottom.
    #[default]
    Centre,
    /// The model's front-left-bottom corner on the stock's front-left-bottom corner.
    LowerLeft,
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
    FromModel { side: f64, top: f64, bottom: f64 },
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
        Stock::FromModel { side: 2.0, top: 1.0, bottom: 0.0 }
    }
}

impl Stock {
    /// The six offsets around the model when the stock grows from the model's box.
    pub fn offsets(&self) -> Option<Offsets> {
        match *self {
            Stock::ModelBox => Some(Offsets::default()),
            Stock::Offset(o) => Some(o),
            Stock::FromModel { side, top, bottom } => {
                Some(Offsets { x_minus: side, x_plus: side, y_minus: side, y_plus: side, z_minus: bottom, z_plus: top })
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
            Stock::Offset(o) => o.named().into_iter().try_for_each(|(name, v)| check(name, v, 0.0, MAX_MARGIN)),
            Stock::FromModel { side, top, bottom } => {
                check("side margin", side, 0.0, MAX_MARGIN)?;
                check("top margin", top, 0.0, MAX_MARGIN)?;
                check("bottom margin", bottom, 0.0, MAX_MARGIN)
            }
            Stock::Fixed { x, y, z, .. } => {
                check("X size", x, MIN_STOCK, MAX_STOCK)?;
                check("Y size", y, MIN_STOCK, MAX_STOCK)?;
                check("Z size", z, MIN_STOCK, MAX_STOCK)
            }
        }
    }

    /// The stock's box around `model` (the design's bodies; `None` when there are none).
    pub fn place(&self, model: Option<Bounds>) -> Result<Bounds> {
        self.validate()?;
        if let Some(o) = self.offsets() {
            let Some(m) = model else {
                return Err(MachiningError::Invalid("the design has no bodies to size the stock from".into()));
            };
            let b = Bounds {
                min: [m.min[0] - o.x_minus, m.min[1] - o.y_minus, m.min[2] - o.z_minus],
                max: [m.max[0] + o.x_plus, m.max[1] + o.y_plus, m.max[2] + o.z_plus],
            };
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
        let (x0, y0) = match place {
            StockPlace::Centre => ((m.min[0] + m.max[0]) / 2.0 - x / 2.0, (m.min[1] + m.max[1]) / 2.0 - y / 2.0),
            StockPlace::LowerLeft => (m.min[0], m.min[1]),
        };
        Ok(Bounds { min: [x0, y0, m.min[2]], max: [x0 + x, y0 + y, m.min[2] + z] })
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
}

/// The work origin (G54 zero) of a setup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkOrigin {
    pub corner: OriginCorner,
    pub height: OriginHeight,
}

impl WorkOrigin {
    /// The work zero on `stock`, in design coordinates.
    pub fn point(&self, stock: &Bounds) -> [f64; 3] {
        let (a, b) = (stock.min, stock.max);
        let (x, y) = match self.corner {
            OriginCorner::FrontLeft => (a[0], a[1]),
            OriginCorner::FrontRight => (b[0], a[1]),
            OriginCorner::BackLeft => (a[0], b[1]),
            OriginCorner::BackRight => (b[0], b[1]),
            OriginCorner::Centre => ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0),
        };
        let z = match self.height {
            OriginHeight::StockTop => b[2],
            OriginHeight::StockBottom => a[2],
        };
        [x, y, z]
    }
}

/// A design point in work coordinates: what the machine reads once zeroed at `origin`.
pub fn to_work(p: [f64; 3], origin: [f64; 3]) -> [f64; 3] {
    [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]]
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
        let s = Stock::FromModel { side: 2.0, top: 1.0, bottom: 0.5 }.place(Some(part())).expect("placed");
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
            Stock::FromModel { side: -1.0, top: 0.0, bottom: 0.0 },
            Stock::FromModel { side: f64::NAN, top: 0.0, bottom: 0.0 },
            Stock::FromModel { side: 0.0, top: f64::INFINITY, bottom: 0.0 },
            Stock::FromModel { side: 0.0, top: 0.0, bottom: 501.0 },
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
        let at = |corner, height| WorkOrigin { corner, height }.point(&s);
        assert_eq!(at(OriginCorner::FrontLeft, OriginHeight::StockTop), [0.0, 0.0, 20.0]);
        assert_eq!(at(OriginCorner::FrontRight, OriginHeight::StockTop), [100.0, 0.0, 20.0]);
        assert_eq!(at(OriginCorner::BackLeft, OriginHeight::StockBottom), [0.0, 60.0, -5.0]);
        assert_eq!(at(OriginCorner::BackRight, OriginHeight::StockBottom), [100.0, 60.0, -5.0]);
        assert_eq!(at(OriginCorner::Centre, OriginHeight::StockTop), [50.0, 30.0, 20.0]);
    }

    #[test]
    fn work_coordinates_put_the_stock_top_at_zero() {
        let s = Stock::default().place(Some(part())).expect("placed");
        let o = WorkOrigin::default().point(&s);
        // The part's top is 1 mm below the stock top; its front-left corner 2 mm in from the stock's.
        assert_eq!(to_work([10.0, 20.0, 18.0], o), [2.0, 2.0, -1.0]);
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
        assert_eq!(o, WorkOrigin { corner: OriginCorner::Centre, height: OriginHeight::StockTop });
        assert!(serde_json::from_str::<Stock>(r#"{"mode": "sphere"}"#).is_err());
        assert!(serde_json::from_str::<WorkOrigin>(r#"{"corner": "middle"}"#).is_err());
    }

    #[test]
    fn the_model_box_and_six_offsets_grow_the_stock_side_by_side() {
        assert_eq!(Stock::ModelBox.place(Some(part())).expect("placed"), part());
        let o = Offsets { x_minus: 1.0, x_plus: 2.0, y_minus: 3.0, y_plus: 4.0, z_minus: 5.0, z_plus: 6.0 };
        let s = Stock::Offset(o).place(Some(part())).expect("placed");
        assert_eq!(s.min, [9.0, 17.0, -5.0]);
        assert_eq!(s.max, [112.0, 84.0, 24.0]);
        assert!(Stock::Offset(Offsets { z_plus: -1.0, ..o }).validate().is_err());
        assert!(Stock::Offset(Offsets { x_minus: f64::NAN, ..o }).validate().is_err());
        assert!(Stock::ModelBox.place(None).is_err());
        // The older side/top/bottom form is the same as six offsets.
        let legacy = Stock::FromModel { side: 2.0, top: 1.0, bottom: 0.5 };
        let same = Offsets { x_minus: 2.0, x_plus: 2.0, y_minus: 2.0, y_plus: 2.0, z_minus: 0.5, z_plus: 1.0 };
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
}
