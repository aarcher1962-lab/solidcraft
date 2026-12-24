//! The eight corners of the stock box, drawn as large points in the view while the Setup dialog
//! places the work zero: a click on one puts the zero there.

use egui::Pos2;
use solidcraft_feature_machining::{Bounds, OriginFrom, WorkOrigin};

/// A point's radius, and that of the one under the pointer or holding the zero (points).
const RADIUS: f32 = 7.0;
const RADIUS_LIT: f32 = 10.0;
/// How near a click must be to a corner (points).
const REACH: f32 = 14.0;
/// Corners this near each other on screen are one behind the other: the one in front is meant.
const TOGETHER: f32 = 4.0;

/// A corner as it was last drawn.
#[derive(Clone, Copy)]
struct Shown {
    at: Pos2,
    /// How far towards the eye it is (mm).
    near: f64,
    /// The work origin with its zero there.
    origin: WorkOrigin,
}

fn key() -> egui::Id {
    egui::Id::unique("sc_machining_stock_corners")
}

/// The one of `all` that `pointer` is on.
fn under(all: &[Shown], pointer: Pos2) -> Option<usize> {
    let away = |s: &Shown| s.at.distance(pointer);
    let nearest = all.iter().map(away).fold(f32::INFINITY, f32::min);
    let close = all.iter().enumerate().filter(|(_, s)| nearest <= REACH && away(s) <= nearest + TOGETHER);
    close.max_by(|(_, a), (_, b)| a.near.total_cmp(&b.near)).map(|(i, _)| i)
}

/// Draws the corners of `stock` (in the setup's own coordinates), the one holding the zero of
/// `origin` filled in, and keeps where they are for [`at`].
pub(super) fn paint(painter: &egui::Painter, proj: &crate::viewport::Proj, stock: &Bounds, origin: &WorkOrigin) {
    let t = solidcraft_theme::Tokens::get();
    let back = proj.cam.basis().2;
    let shown: Vec<Shown> = (origin.stock_corners(stock).into_iter())
        .filter_map(|([x, y, z], origin)| Some(Shown { at: proj.on_screen_at([x, y, z])?, near: x * back.x + y * back.y + z * back.z, origin }))
        .collect();
    let ctx = painter.ctx();
    let lit = ctx.pointer_hover_pos().and_then(|p| under(&shown, p));
    // Farthest first, so the ones in front cover them.
    let mut order: Vec<(usize, &Shown)> = shown.iter().enumerate().collect();
    order.sort_by(|a, b| a.1.near.total_cmp(&b.1.near));
    for (i, s) in order {
        let chosen = origin.from == OriginFrom::Stock && *origin == s.origin;
        let radius = if chosen || lit == Some(i) { RADIUS_LIT } else { RADIUS };
        let (fill, edge) = if chosen { (t.accent, t.text) } else { (t.text, t.accent) };
        painter.circle(s.at, radius, fill, egui::Stroke::new(2.0, edge));
        crate::scenario::publish_target(&format!("machining:corner:{i}"), egui::Rect::from_center_size(s.at, egui::Vec2::splat(radius * 2.0)));
    }
    // Read before taking the data: egui holds one lock for both.
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(key(), (frame, shown)));
}

/// The work origin with its zero at the corner under `pointer`, as the corners were last drawn.
pub(super) fn at(ctx: &egui::Context, pointer: Pos2) -> Option<WorkOrigin> {
    let (frame, shown) = ctx.data(|d| d.get_temp::<(u64, Vec<Shown>)>(key()))?;
    // Drawn this frame or the one before; older ones are no longer on screen.
    if frame + 1 < ctx.cumulative_frame_nr() {
        return None;
    }
    under(&shown, pointer).and_then(|i| shown.get(i)).map(|s| s.origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_takes_the_nearest_corner_and_of_two_in_line_the_one_in_front() {
        let shown = |x: f32, near: f64| Shown { at: Pos2::new(x, 0.0), near, origin: WorkOrigin::default() };
        let all = [shown(0.0, 1.0), shown(1.0, 5.0), shown(100.0, 9.0)];
        assert_eq!(under(&all, Pos2::new(0.0, 0.0)), Some(1));
        assert_eq!(under(&all, Pos2::new(95.0, 3.0)), Some(2));
        assert_eq!(under(&all, Pos2::new(50.0, 0.0)), None);
        assert_eq!(under(&[], Pos2::ZERO), None);
    }
}
