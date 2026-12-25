//! Holding tabs placed by hand: while the Operation dialog places them, the outline the contour
//! goes round is drawn over the design with a small circle at each tab. A click on the outline
//! adds one, and a click in a circle takes it out.

use egui::Pos2;
use serde_json::json;
use solidcraft_feature_machining::toolpath::TabPlan;
use solidcraft_feature_machining::{Contour, FaceRef, Profile, Side, tools::Tool, turned_over};

use crate::SolveApp;

/// A tab's circle on screen (points): a click anywhere in it takes the tab out.
const RADIUS: f32 = 7.0;
/// How near the outline a click must be (points).
const REACH: f32 = 10.0;
/// Places this near each other on screen are one behind the other: the one in front is meant.
const TOGETHER: f32 = 2.0;

/// What the plan was worked out for.
#[derive(Clone, PartialEq)]
struct For {
    side: Side,
    stock_to_leave: f64,
    width: f64,
    diameter: f64,
}

/// The outlines tabs are placed on, in design coordinates, and where there is room.
pub(super) struct Placing {
    faces: Vec<FaceRef>,
    revision: (u64, u64),
    flipped: bool,
    outlines: Vec<Profile>,
    made_for: For,
    plan: TabPlan,
    spots: Vec<[f64; 3]>,
    /// Points along each outline, and whether a tab could go at each.
    lines: Vec<Vec<([f64; 3], bool)>>,
}

impl Placing {
    /// The place on the outlines nearest to `at`, all in design coordinates.
    fn snap(&self, at: [f64; 3]) -> Option<([f64; 3], f64)> {
        self.plan.snap(turned_over(at, self.flipped)).map(|(p, away)| (turned_over(p, self.flipped), away))
    }

    fn turned(&self, spots: &[[f64; 3]]) -> Vec<[f64; 3]> {
        spots.iter().map(|s| turned_over(*s, self.flipped)).collect()
    }

    /// Whether every tab placed has room.
    pub(super) fn fits(&self) -> bool {
        self.plan.fits(&self.turned(&self.spots))
    }

    /// Works out anew where there is room, for tabs at `spots`.
    fn mark(&mut self, spots: &[[f64; 3]]) {
        self.spots = spots.to_vec();
        let set = self.turned(spots);
        let marked = |line: Vec<[f64; 3]>| line.into_iter().map(|p| (turned_over(p, self.flipped), self.plan.room(&set, p))).collect();
        self.lines = self.plan.points().into_iter().map(marked).collect();
    }
}

/// Keeps `placing` up to date with the faces cut by `setup`, the contour's settings and the tool.
/// Tabs on an outline that is no longer cut are taken out.
pub(super) fn update(
    app: &mut SolveApp,
    placing: &mut Option<Placing>,
    setup: u32,
    faces: &[FaceRef],
    c: &mut Contour,
    tool: Option<&Tool>,
) -> Result<(), String> {
    let (Some(spots), Some(tool)) = (c.tab_spots.clone(), tool.filter(|_| !faces.is_empty())) else {
        *placing = None;
        return Ok(());
    };
    let revision = (app.session.uid, app.session.revision);
    let made_for = For { side: c.side, stock_to_leave: c.stock_to_leave, width: c.tabs.width, diameter: tool.diameter };
    let read = placing.as_ref().is_some_and(|p| p.faces == faces && p.revision == revision);
    if read && placing.as_ref().is_some_and(|p| p.made_for == made_for && p.spots == spots) {
        return Ok(());
    }
    let before = placing.take();
    let (outlines, flipped) = match &before {
        Some(p) if read => (p.outlines.clone(), p.flipped),
        _ => {
            let reply = app.session.execute("machining.outlines", &json!({"setup": setup, "faces": faces})).map_err(|e| super::plain_error(&e))?;
            let outlines = reply.get("outlines").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            (outlines, reply.get("flipped").and_then(serde_json::Value::as_bool) == Some(true))
        }
    };
    let plan = TabPlan::new(&outlines, c, tool);
    let mut now = Placing { faces: faces.to_vec(), revision, flipped, outlines, made_for, plan, spots: Vec::new(), lines: Vec::new() };
    // When the dialog opens, tabs follow the outline of a part changed since. After that, only
    // those still on an outline stay.
    let changed = before.is_some_and(|p| p.faces != faces);
    let kept: Vec<[f64; 3]> = spots.iter().filter_map(|s| now.snap(*s)).filter(|(_, away)| !changed || *away < 0.05).map(|(at, _)| at).collect();
    now.mark(&kept);
    c.tab_spots = Some(kept);
    *placing = Some(now);
    Ok(())
}

/// A tab or a piece of outline as it was last drawn.
#[derive(Clone)]
struct Drawn {
    tabs: Vec<(Pos2, f64)>,
    /// Pieces of outline: each end on screen, in the design and towards the eye.
    pieces: Vec<[(Pos2, [f64; 3], f64); 2]>,
}

/// What a click is on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hit {
    Tab(usize),
    Outline([f64; 3]),
}

fn key() -> egui::Id {
    egui::Id::unique("sc_machining_tab_spots")
}

/// The nearest of `all` (how far, how near the eye, what) within `reach`; of those together, the
/// one in front.
fn front<T>(all: impl Iterator<Item = (f32, f64, T)>, reach: f32) -> Option<T> {
    let near: Vec<_> = all.filter(|(away, _, _)| *away <= reach).collect();
    let least = near.iter().map(|(away, _, _)| *away).fold(f32::INFINITY, f32::min);
    near.into_iter().filter(|(away, _, _)| *away <= least + TOGETHER).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(_, _, what)| what)
}

impl Drawn {
    fn under(&self, pointer: Pos2) -> Option<Hit> {
        let tabs = self.tabs.iter().enumerate().map(|(i, (at, near))| (at.distance(pointer), *near, Hit::Tab(i)));
        front(tabs, RADIUS + 1.0).or_else(|| {
            let pieces = self.pieces.iter().map(|[(a, from, near), (b, to, near_b)]| {
                let (along, length) = (*b - *a, a.distance_sq(*b));
                let share = if length > 0.0 { ((pointer - *a).dot(along) / length).clamp(0.0, 1.0) } else { 0.0 };
                let s = f64::from(share);
                let at = [0, 1, 2].map(|i| {
                    let (from, to) = (from.get(i).copied().unwrap_or(0.0), to.get(i).copied().unwrap_or(0.0));
                    from + (to - from) * s
                });
                ((*a + along * share).distance(pointer), near + (near_b - near) * s, Hit::Outline(at))
            });
            front(pieces, REACH)
        })
    }
}

/// Draws the outlines (dimmed where there is no room for another tab) and the tabs' circles, and
/// keeps where they are for [`click`].
pub(super) fn paint(placing: &Placing, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    let t = solidcraft_theme::Tokens::get();
    let back = proj.cam.basis().2;
    let near = |[x, y, z]: [f64; 3]| x * back.x + y * back.y + z * back.z;
    let mut drawn = Drawn { tabs: Vec::new(), pieces: Vec::new() };
    for line in &placing.lines {
        for pair in line.windows(2) {
            let [(a, room_a), (b, room_b)] = pair else { continue };
            let (Some(p), Some(q)) = (proj.on_screen_at(*a), proj.on_screen_at(*b)) else { continue };
            let stroke = if *room_a && *room_b { egui::Stroke::new(3.0, t.accent) } else { egui::Stroke::new(3.0, t.error) };
            painter.line_segment([p, q], stroke);
            drawn.pieces.push([(p, *a, near(*a)), (q, *b, near(*b))]);
        }
    }
    let ctx = painter.ctx();
    // Tabs behind the eye keep their place in the list.
    drawn.tabs = placing.spots.iter().map(|s| (proj.on_screen_at(*s).unwrap_or(Pos2::new(f32::INFINITY, 0.0)), near(*s))).collect();
    let hit = ctx.pointer_hover_pos().filter(|p| in_view(ctx, *p)).and_then(|p| drawn.under(p));
    if let Some(Hit::Outline(at)) = hit
        && let Some((at, _)) = placing.snap(at)
        && placing.plan.room(&placing.turned(&placing.spots), turned_over(at, placing.flipped))
        && let Some(p) = proj.on_screen_at(at)
    {
        // Where a click would put one.
        painter.circle_stroke(p, RADIUS, egui::Stroke::new(1.5, t.text));
    }
    for (i, (at, _)) in drawn.tabs.iter().enumerate().filter(|(_, (at, _))| at.is_finite()) {
        let edge = if hit == Some(Hit::Tab(i)) { t.error } else { t.accent };
        painter.circle(*at, RADIUS, t.text, egui::Stroke::new(2.5, edge));
        crate::scenario::publish_target(&format!("machining:tab:{i}"), egui::Rect::from_center_size(*at, egui::Vec2::splat(RADIUS * 2.0)));
    }
    // Read before taking the data: egui holds one lock for both.
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(key(), (frame, drawn)));
}

/// Whether nothing lies over the view at `p`.
pub(super) fn in_view(ctx: &egui::Context, p: Pos2) -> bool {
    ctx.layer_id_at(p).is_none_or(|l| l.order == egui::Order::Background || crate::ui_kit::container::is_canvas(l))
}

/// Takes up a click in the view: a tab added or taken out of `spots`. Refuses one with no room.
pub(super) fn click(ctx: &egui::Context, placing: &mut Placing, c: &mut Contour) -> Option<Result<(), &'static str>> {
    let pointer = ctx.input(|i| i.pointer.primary_clicked().then(|| i.pointer.interact_pos()).flatten()).filter(|p| in_view(ctx, *p))?;
    let (frame, drawn) = ctx.data(|d| d.get_temp::<(u64, Drawn)>(key()))?;
    // Drawn this frame or the one before; older ones are no longer on screen.
    if frame + 1 < ctx.cumulative_frame_nr() {
        return None;
    }
    let spots = c.tab_spots.as_mut()?;
    match drawn.under(pointer)? {
        Hit::Tab(i) if i < spots.len() => {
            spots.remove(i);
        }
        Hit::Tab(_) => return None,
        Hit::Outline(at) => {
            let (at, _) = placing.snap(at)?;
            if !placing.plan.room(&placing.turned(spots), turned_over(at, placing.flipped)) {
                return Some(Err(tr!("ui.machining.tab_no_room")));
            }
            spots.push(at);
        }
    }
    placing.mark(spots);
    ctx.request_repaint();
    Some(Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_on_a_tab_first_then_on_the_nearest_edge_in_front() {
        let end = |x: f32, y: f32, near: f64| (Pos2::new(x, y), [f64::from(x), f64::from(y), near], near);
        let drawn = Drawn {
            tabs: vec![(Pos2::new(50.0, 0.0), 0.0)],
            pieces: vec![[end(0.0, 0.0, 0.0), end(100.0, 0.0, 0.0)], [end(0.0, 1.0, 9.0), end(100.0, 1.0, 9.0)]],
        };
        assert_eq!(drawn.under(Pos2::new(53.0, 4.0)), Some(Hit::Tab(0)));
        assert_eq!(drawn.under(Pos2::new(70.0, -2.0)), Some(Hit::Outline([70.0, 1.0, 9.0])));
        assert_eq!(drawn.under(Pos2::new(70.0, 40.0)), None);
    }
}
