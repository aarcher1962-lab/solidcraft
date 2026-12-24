//! Copies of a part laid out in one block of stock, in columns along X+ and rows along Y+ from
//! the part itself. The design never gains the copies: they are only cut and shown.

use serde::{Deserialize, Serialize};

use crate::setup::{AxisPlace, Bounds, FIT_SLACK, MAX_MARGIN, Side3, Stock};
use crate::toolpath::{Toolpath, preview};
use crate::{MachiningError, Result};

/// Most parts one stock holds, copies and all; bounds the program's size.
pub const MAX_PARTS: u32 = 1000;

/// How many parts are cut from the stock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Array {
    /// One part.
    #[default]
    Single,
    /// This many columns and rows; stock sized from the model grows to hold them all.
    Count {
        columns: u32,
        rows: u32,
        spacing_x: f64,
        spacing_y: f64,
        /// Stock left all the way round the outside of the parts, along X and Y.
        #[serde(default)]
        border: f64,
    },
    /// As many columns and rows as a stock of a fixed size holds.
    Fill {
        spacing_x: f64,
        spacing_y: f64,
        /// Stock left all the way round the outside of the parts: no part comes nearer the edge.
        #[serde(default)]
        border: f64,
    },
}

/// The stock and the parts in it, in the setup's own coordinates (see [`crate::setup`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// The box of the part itself: the first column and row.
    pub part: Option<Bounds>,
    pub stock: Bounds,
    pub columns: u32,
    pub rows: u32,
    /// The gap between neighbouring parts' boxes, along X and Y.
    pub spacing: [f64; 2],
}

impl Array {
    /// The gaps between parts along X and Y; none for a single part.
    pub fn spacing(&self) -> [f64; 2] {
        match *self {
            Array::Single => [0.0; 2],
            Array::Count { spacing_x, spacing_y, .. } | Array::Fill { spacing_x, spacing_y, .. } => [spacing_x, spacing_y],
        }
    }

    /// The stock left round the outside of the parts; none for a single part.
    pub fn border(&self) -> f64 {
        match *self {
            Array::Single => 0.0,
            Array::Count { border, .. } | Array::Fill { border, .. } => border,
        }
    }

    /// Refuses gaps and counts out of range.
    pub fn validate(&self) -> Result<()> {
        for (axis, gap) in ["X", "Y"].iter().zip(self.spacing()) {
            if !(gap.is_finite() && (0.0..=MAX_MARGIN).contains(&gap)) {
                return Err(MachiningError::Invalid(format!("the {axis} spacing must be between 0 and {MAX_MARGIN} mm (got {gap})")));
            }
        }
        let border = self.border();
        if !(border.is_finite() && (0.0..=MAX_MARGIN).contains(&border)) {
            return Err(MachiningError::Invalid(format!("the stock round the edge must be between 0 and {MAX_MARGIN} mm (got {border})")));
        }
        if let Array::Count { columns, rows, .. } = *self {
            if columns == 0 || rows == 0 {
                return Err(MachiningError::Invalid("an array needs at least 1 column and 1 row".into()));
            }
            check_parts(columns, rows)?;
        }
        Ok(())
    }

    /// The parts laid out in `stock`, starting from `part` (the part's box; `None` when there is
    /// no part). Refused when the stock can't hold them.
    pub fn layout(&self, stock: &Stock, part: Option<Bounds>) -> Result<Layout> {
        self.validate()?;
        let spacing = self.spacing();
        let Some(p) = part.filter(|_| *self != Array::Single) else {
            return Ok(Layout { part, stock: stock.place(part)?, columns: 1, rows: 1, spacing });
        };
        let size = p.size();
        let border = self.border();
        let (columns, rows) = match *self {
            Array::Single => (1, 1),
            Array::Count { columns, rows, .. } => (columns, rows),
            Array::Fill { .. } => {
                let Stock::Fixed { x, y, place, .. } = *stock else {
                    return Err(MachiningError::Invalid("filling the stock needs a stock of a fixed size".into()));
                };
                stock.validate()?;
                // Parts set in from a side of the stock leave that much less room.
                let at = place.position();
                let room = |size: f64, p: AxisPlace| if p.side == Side3::Centre { size } else { size - p.offset } - 2.0 * border;
                (fitting(room(x, at.x), size[0], spacing[0])?, fitting(room(y, at.y), size[1], spacing[1])?)
            }
        };
        check_parts(columns, rows)?;
        let across = |n: u32, axis: usize| f64::from(n - 1) * (size[axis] + spacing[axis]);
        let all = Bounds {
            min: [p.min[0] - border, p.min[1] - border, p.min[2]],
            max: [p.max[0] + across(columns, 0) + border, p.max[1] + across(rows, 1) + border, p.max[2]],
        };
        Ok(Layout { part, stock: stock.place(Some(all))?, columns, rows, spacing })
    }
}

/// How many parts `size` long, `gap` apart, fit in `room`; at least 1, so that a stock too small
/// for even one is refused where the stock is placed, with its sizes.
fn fitting(room: f64, size: f64, gap: f64) -> Result<u32> {
    let step = size + gap;
    if !(step > FIT_SLACK && step.is_finite()) {
        return Err(MachiningError::Invalid("the part has no size to lay out".into()));
    }
    let n = ((room + gap + FIT_SLACK) / step).floor();
    // The cast is in range: it is between 1 and one past the limit.
    Ok(n.clamp(1.0, f64::from(MAX_PARTS) + 1.0) as u32)
}

fn check_parts(columns: u32, rows: u32) -> Result<()> {
    if columns.saturating_mul(rows) > MAX_PARTS {
        return Err(MachiningError::Invalid(format!("{columns} columns of {rows} is more than the {MAX_PARTS} parts one setup cuts")));
    }
    Ok(())
}

impl Layout {
    /// How many parts there are.
    pub fn parts(&self) -> u32 {
        self.columns.saturating_mul(self.rows)
    }

    /// From one column and row to the next.
    pub fn step(&self) -> [f64; 2] {
        let size = self.part.map_or([0.0; 3], |p| p.size());
        [size[0] + self.spacing[0], size[1] + self.spacing[1]]
    }

    /// Where each part is from the first, which comes first: along the first row, back along the
    /// second and so on, so the cutter travels least.
    pub fn offsets(&self) -> Vec<[f64; 2]> {
        let step = self.step();
        (0..self.rows)
            .flat_map(|r| (0..self.columns).map(move |c| (if r % 2 == 0 { c } else { self.columns - 1 - c }, r)))
            .map(|(c, r)| [f64::from(c) * step[0], f64::from(r) * step[1]])
            .collect()
    }

    /// The stock round the first part alone: up to its neighbours, and to the stock's edge on
    /// the sides that have none.
    pub fn first_block(&self) -> Bounds {
        let mut b = self.stock;
        if let Some(p) = self.part {
            for (axis, n) in [self.columns, self.rows].into_iter().enumerate() {
                if n > 1 {
                    b.max[axis] = (p.max[axis] + self.spacing[axis]).min(self.stock.max[axis]);
                }
            }
        }
        b
    }

    /// The least gap (mm) `path` needs along X or Y, when it is cut with a cutter of `diameter`
    /// and the parts are closer than that: it would cut into a neighbour.
    pub fn too_close(&self, path: &Toolpath, diameter: f64) -> Option<(&'static str, f64)> {
        let part = self.part?;
        let mut need = [0.0_f64; 2];
        for (_, points) in preview(path, 0.05).iter().filter(|(rapid, _)| !rapid) {
            for p in points {
                for (axis, need) in need.iter_mut().enumerate() {
                    *need = need.max(p[axis] - part.max[axis]).max(part.min[axis] - p[axis]);
                }
            }
        }
        ["X", "Y"].into_iter().zip([self.columns, self.rows]).enumerate().find_map(|(axis, (name, n))| {
            let need = need[axis] + diameter / 2.0;
            (n > 1 && need > self.spacing[axis] + 1e-3).then_some((name, need))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::{Offsets, StockPlace};
    use crate::toolpath::Move;

    fn part() -> Bounds {
        Bounds::new([10.0, 20.0, 0.0], [90.0, 70.0, 22.0]).expect("valid")
    }

    fn fixed(x: f64, y: f64) -> Stock {
        Stock::Fixed { x, y, z: 22.0, place: StockPlace::LowerLeft }
    }

    #[test]
    fn columns_and_rows_size_the_stock() {
        let a = Array::Count { columns: 3, rows: 2, spacing_x: 10.0, spacing_y: 5.0, border: 0.0 };
        let l = a.layout(&Stock::ModelBox, Some(part())).expect("laid out");
        // 3 × 80 + 2 × 10, and 2 × 50 + 5.
        assert_eq!(l.stock.size(), [260.0, 105.0, 22.0]);
        assert_eq!(l.stock.min, part().min, "the part itself is the first, copies go X+ and Y+");
        assert_eq!(l.parts(), 6);
        assert_eq!(l.offsets(), vec![[0.0, 0.0], [90.0, 0.0], [180.0, 0.0], [180.0, 55.0], [90.0, 55.0], [0.0, 55.0]]);
        // Offsets go round the whole array.
        let o = Stock::Offset(Offsets { x_minus: 1.0, x_plus: 2.0, ..Offsets::default() });
        assert_eq!(a.layout(&o, Some(part())).expect("laid out").stock.size(), [263.0, 105.0, 22.0]);
    }

    #[test]
    fn a_fixed_stock_is_filled_with_as_many_as_fit() {
        let a = Array::Fill { spacing_x: 10.0, spacing_y: 5.0, border: 0.0 };
        let count = |x: f64, y: f64| a.layout(&fixed(x, y), Some(part())).map(|l| (l.columns, l.rows));
        assert_eq!(count(260.0, 105.0), Ok((3, 2)), "exactly enough");
        assert_eq!(count(259.9, 159.9), Ok((2, 2)), "a hair too little for the next");
        assert_eq!(count(80.0, 50.0), Ok((1, 1)), "no gap needed past the last part");
        assert!(count(79.0, 50.0).is_err(), "not even one");
        assert!(a.layout(&Stock::ModelBox, Some(part())).is_err(), "nothing to fill");
        assert!(count(10_000.0, 10_000.0).is_err() || count(10_000.0, 10_000.0).is_ok_and(|(c, r)| c * r <= MAX_PARTS));
    }

    #[test]
    fn a_border_is_left_round_the_outside() {
        let a = Array::Count { columns: 3, rows: 2, spacing_x: 10.0, spacing_y: 5.0, border: 12.0 };
        let l = a.layout(&Stock::ModelBox, Some(part())).expect("laid out");
        // 260 × 105 without it, and 12 more on each of the four sides; none above or below.
        assert_eq!(l.stock, Bounds { min: [-2.0, 8.0, 0.0], max: [282.0, 137.0, 22.0] });
        assert_eq!(l.offsets()[1], [90.0, 0.0], "the gaps between parts stay");
        // A stock of a fixed size keeps its size: the parts keep off its edge.
        let count = |x: f64, y: f64| {
            let a = Array::Fill { spacing_x: 10.0, spacing_y: 5.0, border: 12.0 };
            a.layout(&fixed(x, y), Some(part())).map(|l| (l.columns, l.rows, l.stock.min))
        };
        assert_eq!(count(284.0, 129.0), Ok((3, 2, [-2.0, 8.0, 0.0])), "exactly enough");
        assert_eq!(count(283.9, 129.0).map(|c| c.0), Ok(2), "a hair too little for the next");
        assert!(count(100.0, 100.0).is_err(), "not even one with its border");
        for border in [-1.0, f64::NAN, f64::INFINITY, 1e300] {
            assert!(Array::Fill { spacing_x: 0.0, spacing_y: 0.0, border }.layout(&fixed(500.0, 500.0), Some(part())).is_err());
        }
        // Projects saved before it have none.
        let old: Array = serde_json::from_str(r#"{"mode": "fill", "spacing_x": 1.0, "spacing_y": 2.0}"#).expect("reads");
        assert_eq!(old, Array::Fill { spacing_x: 1.0, spacing_y: 2.0, border: 0.0 });
    }

    #[test]
    fn a_single_part_is_placed_as_before() {
        for stock in [Stock::ModelBox, Stock::default(), fixed(100.0, 60.0)] {
            let l = Array::Single.layout(&stock, Some(part())).expect("laid out");
            assert_eq!(Ok(l.stock), stock.place(Some(part())));
            assert_eq!((l.parts(), l.offsets(), l.first_block()), (1, vec![[0.0, 0.0]], l.stock));
        }
    }

    #[test]
    fn bad_arrays_are_refused() {
        for a in [
            Array::Count { columns: 0, rows: 1, spacing_x: 0.0, spacing_y: 0.0, border: 0.0 },
            Array::Count { columns: u32::MAX, rows: u32::MAX, spacing_x: 0.0, spacing_y: 0.0, border: 0.0 },
            Array::Count { columns: 1, rows: 1, spacing_x: -1.0, spacing_y: 0.0, border: 0.0 },
            Array::Fill { spacing_x: f64::NAN, spacing_y: 0.0, border: 0.0 },
            Array::Fill { spacing_x: 0.0, spacing_y: 1e300, border: 0.0 },
        ] {
            assert!(a.layout(&fixed(100.0, 100.0), Some(part())).is_err(), "{a:?}");
        }
        let flat = Bounds::new([0.0; 3], [0.0; 3]).expect("a point");
        assert!(Array::Fill { spacing_x: 0.0, spacing_y: 0.0, border: 0.0 }.layout(&fixed(100.0, 100.0), Some(flat)).is_err());
    }

    #[test]
    fn the_first_block_stops_at_the_neighbours() {
        let a = Array::Count { columns: 2, rows: 1, spacing_x: 10.0, spacing_y: 5.0, border: 0.0 };
        let o = Stock::Offset(Offsets { x_minus: 3.0, x_plus: 3.0, y_minus: 3.0, y_plus: 3.0, ..Offsets::default() });
        let b = a.layout(&o, Some(part())).expect("laid out").first_block();
        assert_eq!((b.min, b.max), ([7.0, 17.0, 0.0], [100.0, 73.0, 22.0]));
    }

    #[test]
    fn a_cut_wider_than_the_gap_is_found() {
        // A 6 mm cutter running 3 mm outside the part clears 6 mm.
        let ring = [[7.0, 17.0], [93.0, 17.0], [93.0, 73.0], [7.0, 73.0], [7.0, 17.0]];
        let moves = ring.iter().map(|[x, y]| Move::Line { to: [*x, *y, 0.0], feed: 500.0 }).collect();
        let path = Toolpath { moves, ..Toolpath::default() };
        let gap = |x: f64, y: f64| {
            let a = Array::Count { columns: 2, rows: 2, spacing_x: x, spacing_y: y, border: 0.0 };
            a.layout(&Stock::ModelBox, Some(part())).expect("laid out").too_close(&path, 6.0)
        };
        assert_eq!(gap(6.0, 6.0), None);
        assert_eq!(gap(5.0, 6.0), Some(("X", 6.0)));
        assert_eq!(gap(6.0, 2.0), Some(("Y", 6.0)));
    }
}
