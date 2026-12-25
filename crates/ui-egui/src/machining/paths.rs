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
        let placed = without(&setup, &["operations", "name"]);
        for op in list(&setup, "operations") {
            let Some(id) = op.get("id").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) else { continue };
            let hidden = op.get("hidden").and_then(Value::as_bool).unwrap_or(false);
            if !hidden || chosen == Some(id) {
                wanted.push((id, format!("{placed}{}", without(&op, &["name", "hidden"]))));
            }
        }
    }
    wanted
}

/// Shows or hides an operation's toolpath (its eye in the Browser). It cuts, posts and simulates
/// the same either way, so the card keeps what it was showing.
pub(super) fn show_path(app: &mut SolveApp, operation: u32, visible: bool) {
    match app.session.execute("machining.operation.edit", &json!({"operation": operation, "visible": visible})) {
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
    if !app.machining.open {
        if active(app) {
            draw_paths(app, painter, proj, &t);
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
    let Some(report) = &app.machining.report else {
        return;
    };
    let all = setups(report);
    let Some(setup) = chosen(app, &all) else {
        draw_paths(app, painter, proj, &t);
        return;
    };
    // The Stock page's draft while it is being typed, else the saved stock.
    let (stock, array) = drafted(app, &setup);
    let flip = setup.origin.flip;
    let Some(as_set_up) = setup.layout(&stock, &array).ok().map(|l| l.stock).or(setup.stock_box.map(|b| b.turned_over(flip))) else {
        return;
    };
    let stock = as_set_up.turned_over(flip);
    let simulated = app.machining.sim.as_ref().filter(|s| s.setup == setup.id);
    if let Some(sim) = simulated {
        sim::paint(sim, look, app.machining.spin, part_colour(app, &setup), painter, proj);
        sim::paint_edges(look, &stock, painter, proj);
    } else {
        sim::paint_box(look, &stock, painter, proj);
    }
    // A simulation shows the cut stock instead.
    if simulated.is_none() {
        draw_paths(app, painter, proj, &t);
    }
    draw_zero(painter, proj, &as_set_up, &setup.origin, setup.part_as_set_up(), &t);
}

/// The toolpath of every operation whose eye is open, in every setup.
fn draw_paths(app: &SolveApp, painter: &egui::Painter, proj: &crate::viewport::Proj, t: &solidcraft_theme::Tokens) {
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    // Cuts in the sketch colour (the stock is green), rapids thin and dim.
    let cut = egui::Stroke::new(1.5, t.sketch_accent);
    let rapid = egui::Stroke::new(1.0, t.text_dim);
    let shown = all.iter().flat_map(|s| &s.operations).filter(|o| !o.hidden).filter_map(|o| app.machining.path_of(o.id));
    for (is_rapid, points) in shown.flat_map(|p| &p.strokes) {
        let stroke = if *is_rapid { rapid } else { cut };
        for pair in points.windows(2) {
            if let [a, b] = pair
                && let (Some(a), Some(b)) = (proj.on_screen_at(*a), proj.on_screen_at(*b))
            {
                painter.line_segment([a, b], stroke);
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
