//! The toolpaths the view draws, and the viewport overlay: the stock box and the work zero.

use solidcraft_feature_machining::turned_over;

use super::*;

/// Makes the toolpaths the view draws (every operation whose eye is open) and `chosen`'s, for the
/// card's summary. One whose operation, setup and design are as they were is kept.
pub(super) fn ensure_paths(app: &mut SolveApp, chosen: Option<u32>) {
    let design = (app.session.uid, app.session.revision);
    if app.machining.paths_for == Some((design, chosen)) {
        return;
    }
    let mut old = std::mem::take(&mut app.machining.paths);
    let wanted = wanted_paths(app.machining.report.as_ref().unwrap_or(&Value::Null), chosen);
    for (operation, made_of) in wanted {
        if let Some(at) = old.iter().position(|p| p.operation == operation && p.design == design && p.made_of == made_of) {
            app.machining.paths.push(old.swap_remove(at));
            continue;
        }
        let mut view = match app.session.execute("machining.toolpath", &json!({"operation": operation})) {
            Ok(reply) => read_path(&reply),
            Err(e) => PathView { summary: Err(plain_error(&e)), ..PathView::default() },
        };
        view.operation = operation;
        view.design = design;
        view.made_of = made_of;
        app.machining.paths.push(view);
    }
    app.machining.paths_for = Some((design, chosen));
}

/// The operations of a report whose toolpaths are needed, each with what its toolpath is made
/// from: its setup without the operations, and itself without its name and eye.
pub(super) fn wanted_paths(report: &Value, chosen: Option<u32>) -> Vec<(u32, String)> {
    let list = |v: &Value, k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let without = |v: &Value, keys: &[&str]| {
        let mut v = v.clone();
        if let Some(fields) = v.as_object_mut() {
            fields.retain(|k, _| !keys.contains(&k.as_str()));
        }
        v.to_string()
    };
    let mut wanted = Vec::new();
    for setup in list(report, "setups") {
        let placed = without(&setup, &["operations", "name", "hidden"]);
        let setup_hidden = setup.get("hidden").and_then(Value::as_bool).unwrap_or(false);
        for op in list(&setup, "operations") {
            let Some(id) = op.get("id").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) else { continue };
            let hidden = op.get("hidden").and_then(Value::as_bool).unwrap_or(false);
            if !(hidden || setup_hidden) || chosen == Some(id) {
                wanted.push((id, format!("{placed}{}", without(&op, &["name", "hidden"]))));
            }
        }
    }
    wanted
}

/// Shows or hides an operation's toolpath (its eye in the Browser). It cuts, posts and simulates
/// the same either way, so the card keeps what it was showing.
pub(super) fn show_path(app: &mut SolveApp, operation: u32, visible: bool) {
    show_in_view(app, "machining.operation.edit", &json!({"operation": operation, "visible": visible}));
}

/// Shows or hides a setup's stock and toolpaths (its eye in the Browser).
pub(super) fn show_setup(app: &mut SolveApp, setup: u32, visible: bool) {
    show_in_view(app, "machining.setup.edit", &json!({"setup": setup, "visible": visible}));
}

fn show_in_view(app: &mut SolveApp, id: &str, params: &Value) {
    match app.session.execute(id, params) {
        Ok(reply) => {
            app.machining.report = Some(reply.get("project").cloned().unwrap_or(reply));
            app.machining.reported_for = Some((app.session.uid, app.session.revision));
            app.machining.paths_for = None;
        }
        Err(e) => {
            let text = plain_error(&e);
            app.set_status(text.clone(), true);
            app.machining.error = Some(text);
            refresh(app);
        }
    }
}

/// A `machining.toolpath` reply as the card keeps it; a stroke it can't read is left out.
pub(super) fn read_path(reply: &Value) -> PathView {
    #[derive(Deserialize)]
    struct Stroke {
        rapid: bool,
        points: Vec<[f64; 3]>,
    }
    let strokes = reply
        .get("preview")
        .and_then(Value::as_array)
        .map(|all| all.iter().filter_map(|v| serde_json::from_value::<Stroke>(v.clone()).ok()).map(|s| (s.rapid, s.points)).collect())
        .unwrap_or_default();
    let number = |k: &str| reply.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let passes = reply.get("passes").and_then(Value::as_u64).unwrap_or(0);
    PathView {
        strokes,
        summary: Ok((passes, number("cut_length"), number("minutes"))),
        too_close: reply.get("too_close").and_then(Value::as_str).map(str::to_string),
        ..PathView::default()
    }
}

/// The colour of the part a setup cuts: its body's, else the first body shown.
pub(super) fn part_colour(app: &SolveApp, setup: &SetupView) -> egui::Color32 {
    let world = app.session.world_state().ok();
    let body = world.as_ref().and_then(|w| w.bodies.iter().find(|b| setup.body.as_ref().map_or_else(|| app.body_visible(&b.name), |n| *n == b.name)));
    body.map_or(solidcraft_theme::Tokens::get().body, |b| {
        let ([r, g, b, _], _) = crate::viewport::body_face_rgba(app, b);
        egui::Color32::from_rgb(r, g, b)
    })
}

/// In the Machining workspace, the toolpaths whose eyes are open; while the card is open, also the
/// chosen setup's stock box and its work zero's axes.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    paint_setup(app, painter, proj);
    if let Some(placing) = app.machining.op_dialog.as_ref().and_then(|d| d.placing.as_ref()) {
        tab_spots::paint(placing, painter, proj);
    }
}

/// Draws the setup worked on: its stock, toolpaths and zero.
fn paint_setup(app: &SolveApp, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    let t = solidcraft_theme::Tokens::get();
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    let pointed = hovered(app, &all);
    let alone = pointed.is_some();
    if !app.machining.open && !alone {
        if active(app) {
            draw_paths(app, painter, proj, &t, &all, None);
        }
        return;
    }
    let look = app.machining.look;
    // The Setup dialog's stock and zero, before OK.
    if let Some((_, layout, origin)) = dialogs::setup_preview(app) {
        sim::paint_box(look, &layout.stock.turned_over(origin.flip), painter, proj);
        if dialogs::picking_corner(app) {
            corners::paint(painter, proj, &layout.stock, &origin);
        }
        draw_zero(painter, proj, &layout.stock, &origin, layout.part, &t);
        return;
    }
    // The setup pointed at in the Browser takes the place of the one worked on.
    let Some(setup) = pointed.or_else(|| chosen(app, &all)) else {
        draw_paths(app, painter, proj, &t, &all, None);
        return;
    };
    let simulated = app.machining.sim.as_ref().filter(|s| s.setup == setup.id);
    if setup.hidden && simulated.is_none() {
        draw_paths(app, painter, proj, &t, &all, None);
        return;
    }
    // The Stock page's draft while it is being typed, else the saved stock.
    let (stock, array) = drafted(app, &setup);
    let flip = setup.origin.flip;
    let layout = setup.layout(&stock, &array).ok();
    let Some(as_set_up) = layout.map(|l| l.stock).or(setup.stock_box.map(|b| b.turned_over(flip))) else {
        return;
    };
    let stock = as_set_up.turned_over(flip);
    if let Some(sim) = simulated {
        sim::paint(sim, look, app.machining.spin, part_colour(app, &setup), painter, proj);
        sim::paint_edges(look, &stock, painter, proj);
    } else {
        sim::paint_box(look, &stock, painter, proj);
    }
    // A simulation shows the cut stock instead.
    if simulated.is_none() {
        let only = std::slice::from_ref(&setup);
        draw_paths(app, painter, proj, &t, if alone { only } else { &all }, layout.map(|l| (setup.id, l)));
    }
    draw_zero(painter, proj, &as_set_up, &setup.origin, setup.part_as_set_up(), &t);
}

/// Most points drawn for the copies of an array; past it their curves are drawn coarser.
const MAX_COPY_POINTS: usize = 200_000;

/// The toolpath of every operation of `all` whose eye, and its setup's, is open. Those of the setup
/// in `spread` are drawn on every part of its layout, each where the machine cuts it.
fn draw_paths(
    app: &SolveApp,
    painter: &egui::Painter,
    proj: &crate::viewport::Proj,
    t: &solidcraft_theme::Tokens,
    all: &[SetupView],
    spread: Option<(u32, Layout)>,
) {
    // Cuts in orange, which stands out from the green stock; rapids thin and dim.
    let cut = egui::Stroke::new(1.5, sim::mix(t.warning, t.error, 0.4));
    let rapid = egui::Stroke::new(1.0, t.text_dim);
    for setup in all.iter().filter(|s| !s.hidden) {
        let shown: Vec<(&Operation, &PathView)> =
            setup.operations.iter().filter(|o| !o.hidden).filter_map(|o| Some((o, app.machining.path_of(o.id)?))).collect();
        let layout = spread.as_ref().filter(|(id, l)| *id == setup.id && l.parts() > 1).map(|(_, l)| l);
        let parts = layout.map_or_else(|| vec![[0.0; 2]], Layout::offsets);
        let points: usize = shown.iter().flat_map(|(_, p)| &p.strokes).map(|(_, points)| points.len()).sum();
        let coarser = points.saturating_mul(parts.len().saturating_sub(1)).div_ceil(MAX_COPY_POINTS).max(1);
        for (n, by) in parts.into_iter().enumerate() {
            let [dx, dy, _] = turned_over([by[0], by[1], 0.0], setup.origin.flip);
            let every = if n == 0 { 1 } else { coarser };
            // Facing the whole stock is done once for every part.
            for (_, path) in shown.iter().filter(|(o, _)| n == 0 || !o.kind.whole_stock()) {
                for (is_rapid, points) in &path.strokes {
                    let stroke = if *is_rapid { rapid } else { cut };
                    let last = points.len().saturating_sub(1);
                    let mut from = None;
                    for (_, [x, y, z]) in points.iter().enumerate().filter(|(i, _)| i % every == 0 || *i == last) {
                        let to = proj.on_screen_at([x + dx, y + dy, *z]);
                        if let (Some(a), Some(b)) = (from, to) {
                            painter.line_segment([a, b], stroke);
                        }
                        from = to;
                    }
                }
            }
        }
    }
}

/// The work zero's axes, sized to the stock; `stock` and `part` are in the setup's own coordinates.
fn draw_zero(
    painter: &egui::Painter,
    proj: &crate::viewport::Proj,
    stock: &Bounds,
    origin: &WorkOrigin,
    part: Option<Bounds>,
    t: &solidcraft_theme::Tokens,
) {
    let o = turned_over(origin.point(stock, part), origin.flip);
    let size = stock.size();
    let reach = (size[0].max(size[1]).max(size[2]) * 0.2).clamp(5.0, 100.0);
    let Some(at) = proj.on_screen_at(o) else {
        return;
    };
    for (axis, colour) in origin.design_axes().map(|a| a.map(|v| v * reach)).into_iter().zip([t.axis_x, t.axis_y, t.axis_z]) {
        if let Some(tip) = proj.on_screen_at([o[0] + axis[0], o[1] + axis[1], o[2] + axis[2]]) {
            painter.line_segment([at, tip], egui::Stroke::new(2.0, colour));
        }
    }
    painter.circle_filled(at, 3.5, t.accent);
}
