//! The Machining card: its pages, the operations list and what its buttons do.

use super::*;

/// What the card asks the engine to do after drawing.
pub(super) enum Action {
    Run(&'static str, Value),
    Select(u32),
    SelectOperation(u32),
    /// Posts the setup for GRBL.
    Post(u32),
    /// Starts a new setup, which asks for its body first.
    NewSetup,
    /// Stops waiting for a new setup's body.
    CancelPick,
    /// Opens the Setup dialog on a setup.
    EditSetup(u32),
    RemoveSetup(u32),
    /// Opens the Operation dialog on an operation.
    EditOperation(u32),
    /// Opens the Operation dialog for a new operation in the setup.
    NewOperation(u32),
    /// Moves an operation to a place in its setup's run order.
    Move(u32, usize),
    /// The Stock page's draft changed; `true` sends it.
    Stock(u32, Stock, Array, bool),
    /// The stock is this body's box.
    StockBody(u32, String),
    /// Stops picking a point for the Setup dialog.
    CancelPoint,
    /// Shows a page of the card.
    Page(usize),
    /// Starts or ends dragging an operation in the list.
    Drag(Option<u32>),
}

/// The card's pages: Setups (0) and Stock.
const PAGE_STOCK: usize = 1;

/// `mm` with two decimals, trailing zeros dropped.
pub(super) fn mm(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Draws the Machining card (the project's setups and operations, and the setup's stock) and its
/// dialogs while it is open.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    save_with_design(app);
    numeric::note_enter(ctx);
    tools::show(app, ctx);
    browser::show_confirm(app, ctx);
    // The toolpaths whose eyes are open show for as long as the workspace does, card or no card.
    if (app.machining.open || active(app)) && app.machining.reported_for != Some((app.session.uid, app.session.revision)) {
        let other_design = app.machining.reported_for.is_none_or(|(uid, _)| uid != app.session.uid);
        refresh(app);
        if other_design {
            select_first(app);
        }
    }
    let hovering = app.machining.hovering.take();
    if app.machining.hovered != hovering {
        app.machining.hovered = hovering;
        ctx.request_repaint();
    }
    if !app.machining.open {
        if active(app) {
            ensure_paths(app, None);
        }
        body::update(app, ctx, None);
        let pointed = hovered(app, &setups(app.machining.report.as_ref().unwrap_or(&Value::Null)));
        show_copies(app, ctx, pointed.as_ref());
        body::point_at(app, ctx, pointed.and_then(|s| s.body));
        return;
    }
    let setup = chosen(app, &setups(app.machining.report.as_ref().unwrap_or(&Value::Null)));
    body::update(app, ctx, setup.and_then(|s| s.body));
    let report = app.machining.report.clone().unwrap_or(Value::Null);
    let all = setups(&report);
    let setup = chosen(app, &all);
    sim::forget_stale(app, setup.as_ref().map(|s| s.id));
    sim::tick(app, ctx);
    let sidecar = report.get("sidecar").and_then(Value::as_str).map(str::to_string);
    let saved = report.get("saved").and_then(Value::as_bool).unwrap_or(true);
    let kept = match (&sidecar, saved) {
        (Some(path), true) => tr!(app, "ui.machining.kept_in", file = path).to_string(),
        (Some(path), false) => tr!(app, "ui.machining.not_written", file = path).to_string(),
        (None, _) => tr!(app, "ui.machining.save_design_first").to_string(),
    };
    let text = Texts::new(app);
    // The setup's stock and copies: the Stock page's draft while one is being typed, else saved.
    let placed = setup.as_ref().map(|s| {
        let (stock, array) = drafted(app, s);
        (stock, array, s.layout(&stock, &array))
    });
    let layout = placed.as_ref().and_then(|(_, _, l)| l.as_ref().ok()).copied();
    match dialogs::setup_preview(app).map(|(body, layout, o)| (body.map(str::to_string), layout, o.flip)) {
        Some((body, layout, flip)) => copies::update(app, ctx, Some((body.as_deref(), layout, flip))),
        None => {
            let pointed = hovered(app, &all);
            show_copies(app, ctx, pointed.as_ref().or(setup.as_ref().filter(|s| !s.hidden || app.machining.sim.is_some())));
            body::point_at(app, ctx, pointed.and_then(|s| s.body));
        }
    }
    // The chosen setup's size and zero, worded with their values.
    let stock_line = layout.map(|l| {
        let [x, y, z] = l.stock.size();
        text.stock_size.replace("{x}", &mm(x)).replace("{y}", &mm(y)).replace("{z}", &mm(z))
    });
    let origin_line = setup
        .as_ref()
        .and_then(|s| s.origin_point)
        .map(|[x, y, z]| text.origin_at.replace("{x}", &mm(x)).replace("{y}", &mm(y)).replace("{z}", &mm(z)));
    let op = setup.as_ref().and_then(|s| chosen_operation(app, s));
    ensure_paths(app, op.as_ref().map(|o| o.id));
    let path = op.as_ref().and_then(|o| app.machining.path_of(o.id));
    let summary = path.map(|p| match &p.summary {
        Ok((passes, cut, minutes)) => {
            Ok(tr!(app, "ui.machining.path_summary", passes = &passes.to_string(), length = &mm(*cut), minutes = &format!("{minutes:.1}"))
                .to_string())
        }
        Err(e) => Err(e.clone()),
    });
    let too_close = path.and_then(|p| p.too_close.clone());
    let picking = app.machining.body_pick.is_some();
    let picking_point = app.machining.setup_dialog.as_ref().and_then(|d| d.picking);
    let bodies = body::bodies(app);
    let posted = app.machining.posted.clone();
    // Why the chosen operation can't be cut is said for as long as it is so, and no longer.
    let problem = summary.as_ref().and_then(|s| s.as_ref().err()).cloned();
    let error = app.machining.error.clone().or(problem);
    let page = app.machining.card_tab.min(PAGE_STOCK);
    let dragging = app.machining.dragging;
    let mut actions: Vec<Action> = Vec::new();
    let mut sim_actions: Vec<sim::SimAction> = Vec::new();
    let sim_text = sim::SimTexts::new(app);
    let sim_view = app.machining.sim.as_ref();
    let look = app.machining.look;
    // Out of the way of the stock while the Setup dialog is up: nothing in it can be used then.
    let aside = app.machining.setup_dialog.is_some() && picking_point.is_none();
    let closed = !aside
        && ui_kit::Window::new(egui::Id::unique("sc_machining"), "list", TAB_LABEL).show_body(ctx, |ui| {
            if picking {
                // Nothing else is offered until the new setup has its body.
                ui_kit::text(ui, &text.new_setup, ui_kit::Text::Heading("machining_new_setup"));
                body_row(ui, &text, None);
                ui_kit::text(ui, &text.pick_body, ui_kit::Text::Note("machining_pick_body"));
                if ui_kit::button(ui, text.cancel.as_str(), ui_kit::Button::Small).clicked() {
                    actions.push(Action::CancelPick);
                }
                return;
            }
            if let Some(what) = picking_point {
                let note = if what == dialogs::Picking::Corner { &text.form.pick_corner_note } else { &text.form.pick_note };
                ui_kit::text(ui, &text.origin, ui_kit::Text::Heading("machining_pick_point"));
                ui_kit::text(ui, note, ui_kit::Text::Note("machining_pick_point_note"));
                if ui_kit::button(ui, text.cancel.as_str(), ui_kit::Button::Small).clicked() {
                    actions.push(Action::CancelPoint);
                }
                return;
            }
            let pages = [text.page_setups.as_str(), text.page_stock.as_str()];
            let mut chosen_page = page;
            if ui_kit::segmented(ui, &mut chosen_page, &pages, ui_kit::Segments::default()) {
                actions.push(Action::Page(chosen_page));
            }
            // Above the rows, so it is seen however far they are scrolled.
            if let Some(error) = &error {
                ui_kit::text(ui, error, ui_kit::Text::Error("machining_error"));
            }
            scrolling(ui, "machining_card", |ui| {
                if page == PAGE_STOCK {
                    match (&setup, &placed) {
                        (Some(s), Some((stock, array, placed))) => {
                            // Only the saved stock is a body's box: a draft is a stock of its own.
                            let stock_body = s.stock_body.as_deref().filter(|_| *stock == s.stock);
                            let from = BodyStock { of: s.body.as_deref(), body: stock_body, all: &bodies };
                            tab_page(ui, PAGE_STOCK, |ui| {
                                stock_page(
                                    ui,
                                    &text,
                                    s.id,
                                    *stock,
                                    from,
                                    *array,
                                    placed.as_ref(),
                                    stock_line.as_deref(),
                                    s.part_as_set_up(),
                                    &mut actions,
                                );
                            });
                            if let Some(why) = &too_close {
                                ui_kit::text(ui, why, ui_kit::Text::Error("machining_too_close"));
                            }
                        }
                        _ => {
                            let note = if all.is_empty() { &text.no_setups } else { &text.choose_setup };
                            ui_kit::text(ui, note, ui_kit::Text::Note("machining_no_setups"));
                        }
                    }
                } else {
                    setups_page(ui, &text, &all, setup.as_ref(), op.as_ref(), dragging, &mut actions, |ui| {
                        for line in [&stock_line, &origin_line].into_iter().flatten() {
                            ui_kit::text(ui, line, ui_kit::Text::Note("machining_setup_line"));
                        }
                    });
                    if let Some(setup) = &setup {
                        match &summary {
                            Some(Ok(line)) => {
                                ui_kit::text(ui, line, ui_kit::Text::Note("machining_path_summary"));
                            }
                            Some(Err(why)) if error.as_ref() == Some(why) => {}
                            Some(Err(why)) => {
                                ui_kit::text(ui, why, ui_kit::Text::Error("machining_path_problem"));
                            }
                            None => {}
                        }
                        if let Some(why) = &too_close {
                            ui_kit::text(ui, why, ui_kit::Text::Error("machining_too_close"));
                        }
                        if !setup.operations.is_empty() {
                            if ui_kit::button(ui, text.post.as_str(), ui_kit::Button::Small).clicked() {
                                actions.push(Action::Post(setup.id));
                            }
                            if let Some(posted) = &posted {
                                ui_kit::text(ui, posted, ui_kit::Text::Note("machining_posted"));
                            }
                        }
                        sim::fields(ui, &sim_text, setup.id, !setup.operations.is_empty(), look, sim_view, &mut sim_actions);
                    }
                }
                ui_kit::text(ui, &kept, ui_kit::Text::Note("machining_kept"));
            });
        });
    sim::apply(app, sim_actions);
    for action in actions {
        match action {
            Action::Select(id) => {
                app.machining.selected = Some(id);
                app.machining.sim = None;
                app.machining.stock_draft = None;
                app.machining.error = None;
            }
            Action::NewSetup => body::begin_setup(app, None),
            Action::CancelPick => {
                app.machining.body_pick = None;
                app.machining.error = None;
                app.session.selection.clear();
            }
            Action::RemoveSetup(id) => remove_setup(app, id),
            Action::SelectOperation(id) => app.machining.operation = Some(id),
            Action::Run(id, params) => {
                app.machining.sim = None;
                run(app, id, &params);
            }
            Action::Post(setup) => post(app, setup),
            Action::EditSetup(id) => dialogs::open_setup(app, id),
            Action::EditOperation(id) => {
                if let Some(setup) = &setup {
                    dialogs::open_operation(app, setup, id);
                }
            }
            Action::NewOperation(id) => {
                app.machining.selected = Some(id);
                let kind = app.machining.last_kind.unwrap_or("contour");
                dialogs::open_new_operation(app, kind);
            }
            Action::Move(op, index) => move_operation(app, op, index),
            Action::Stock(id, stock, array, send) => {
                if send {
                    app.machining.stock_draft = None;
                    app.machining.sim = None;
                    run(app, "machining.setup.edit", &json!({"setup": id, "stock": stock, "array": array}));
                } else {
                    app.machining.stock_draft = Some((id, stock, array));
                }
            }
            Action::StockBody(id, name) => {
                app.machining.stock_draft = None;
                app.machining.sim = None;
                run(app, "machining.setup.edit", &json!({"setup": id, "stock_body": name}));
            }
            Action::CancelPoint => {
                if let Some(d) = &mut app.machining.setup_dialog {
                    d.picking = None;
                }
            }
            Action::Page(page) => app.machining.card_tab = page,
            Action::Drag(op) => app.machining.dragging = op,
        }
    }
    if closed {
        close_card(app);
        return;
    }
    dialogs::show(app, ctx);
}

/// The Setups page: the setups with their buttons, then the chosen setup's operations in the
/// order they run, each dragged up or down to change it.
#[allow(clippy::too_many_arguments)]
fn setups_page(
    ui: &mut egui::Ui,
    text: &Texts,
    all: &[SetupView],
    setup: Option<&SetupView>,
    op: Option<&Operation>,
    dragging: Option<u32>,
    actions: &mut Vec<Action>,
    lines: impl FnOnce(&mut egui::Ui),
) {
    ui_kit::text(ui, &text.setups, ui_kit::Text::Heading("machining_setups"));
    if all.is_empty() {
        ui_kit::text(ui, &text.no_setups, ui_kit::Text::Note("machining_no_setups"));
    }
    if let Some(setup) = setup {
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        let mut index = all.iter().position(|s| s.id == setup.id).unwrap_or(0);
        if ui_kit::choice_row(ui, &text.setup, "machining_setup", &mut index, &names).changed()
            && let Some(s) = all.get(index)
        {
            actions.push(Action::Select(s.id));
        }
        if setup.body.is_some() {
            body_row(ui, text, setup.body.as_deref());
        }
        lines(ui);
        if let Some(problem) = &setup.problem {
            ui_kit::text(ui, problem, ui_kit::Text::Error("machining_stock_problem"));
        }
    } else if !all.is_empty() {
        // One was removed and others are left: none is chosen until the user chooses.
        let names: Vec<&str> = std::iter::once(text.choose_setup.as_str()).chain(all.iter().map(|s| s.name.as_str())).collect();
        let mut index = 0;
        if ui_kit::choice_row(ui, &text.setup, "machining_setup", &mut index, &names).changed()
            && let Some(s) = index.checked_sub(1).and_then(|i| all.get(i))
        {
            actions.push(Action::Select(s.id));
        }
    }
    ui.horizontal(|ui| {
        if ui_kit::button(ui, text.new_setup.as_str(), ui_kit::Button::Small).clicked() {
            actions.push(Action::NewSetup);
        }
        if let Some(setup) = setup {
            if ui_kit::button(ui, text.edit_setup.as_str(), ui_kit::Button::Small).clicked() {
                actions.push(Action::EditSetup(setup.id));
            }
            if ui_kit::button(ui, text.remove_setup.as_str(), ui_kit::Button::Small).clicked() {
                actions.push(Action::RemoveSetup(setup.id));
            }
        }
    });
    let Some(setup) = setup else { return };
    ui_kit::text(ui, &text.operations, ui_kit::Text::Heading("machining_operations"));
    // The buttons side by side on the left, under the heading.
    ui.horizontal(|ui| {
        if ui_kit::button(ui, text.new_operation_button.as_str(), ui_kit::Button::Small).clicked() {
            actions.push(Action::NewOperation(setup.id));
        }
        if let Some(op) = op {
            if ui_kit::button(ui, text.edit_operation.as_str(), ui_kit::Button::Small).clicked() {
                actions.push(Action::EditOperation(op.id));
            }
            if ui_kit::button(ui, text.remove_operation.as_str(), ui_kit::Button::Small).clicked() {
                actions.push(Action::Run("machining.operation.remove", json!({"operation": op.id})));
            }
        }
    });
    if setup.operations.is_empty() {
        ui_kit::text(ui, &text.no_operations, ui_kit::Text::Note("machining_no_operations"));
        ui_kit::text(ui, &text.pick_face, ui_kit::Text::Note("machining_pick_face"));
        return;
    }
    operations_list(ui, setup, op.map(|o| o.id), dragging, actions);
    if setup.operations.len() > 1 {
        ui_kit::text(ui, &text.drag_note, ui_kit::Text::Note("machining_drag_note"));
    }
}

/// The setup's operations, top to bottom in the order they run on the machine and in the
/// simulation. A click chooses one; dragging one drops it at the marked place.
fn operations_list(ui: &mut egui::Ui, setup: &SetupView, chosen: Option<u32>, dragging: Option<u32>, actions: &mut Vec<Action>) {
    let mut rects: Vec<egui::Rect> = Vec::with_capacity(setup.operations.len());
    let mut released = None;
    for (n, op) in setup.operations.iter().enumerate() {
        let label = format!("{}. {}", n + 1, op.name);
        let selected = chosen == Some(op.id) || dragging == Some(op.id);
        let button = egui::Button::selectable(selected, label).sense(egui::Sense::click_and_drag());
        let r = ui.add_sized(egui::vec2(ui_kit::dimension(ui.available_width()), ui_kit::row_height()), button);
        crate::scenario::publish_rect(&format!("dialog:list:machining_op_{n}"), r.rect);
        if r.clicked() {
            actions.push(Action::SelectOperation(op.id));
        }
        if r.drag_started() {
            actions.push(Action::SelectOperation(op.id));
            actions.push(Action::Drag(Some(op.id)));
        }
        if r.drag_stopped() {
            released = Some(op.id);
        }
        rects.push(r.rect);
    }
    let Some(moving) = dragging.or(released) else { return };
    let Some(from) = setup.operations.iter().position(|o| o.id == moving) else {
        actions.push(Action::Drag(None));
        return;
    };
    let Some(pointer) = ui.ctx().pointer_latest_pos() else { return };
    let to = drop_place(ui, &rects, from, pointer, dragging.is_some() && released.is_none());
    if released.is_some() {
        actions.push(Action::Drag(None));
        if let Some(to) = to {
            actions.push(Action::Move(moving, to));
        }
    }
}

/// Shows the copies of `setup`'s array, if it has any.
fn show_copies(app: &mut SolveApp, ctx: &egui::Context, setup: Option<&SetupView>) {
    let placed = setup.and_then(|s| {
        let (stock, array) = drafted(app, s);
        Some((s.body.as_deref(), s.layout(&stock, &array).ok()?, s.origin.flip))
    });
    copies::update(app, ctx, placed);
}

/// Where row `from`, dragged with the pointer at `pointer`, would land among the `rows`: its place
/// once it is taken out of the list, `None` where it already is. `mark` draws a line there.
pub(super) fn drop_place(ui: &egui::Ui, rows: &[egui::Rect], from: usize, pointer: egui::Pos2, mark: bool) -> Option<usize> {
    // The gap the pointer is nearest: before the first row whose middle is below it.
    let gap = rows.iter().filter(|r| r.center().y < pointer.y).count();
    if mark && let Some(edge) = rows.get(gap).map(|r| r.top()).or_else(|| rows.last().map(|r| r.bottom())) {
        let across = rows.first().map_or(egui::Rangef::NOTHING, |r| r.x_range());
        ui.painter().hline(across, edge, egui::Stroke::new(2.0, solidcraft_theme::Tokens::get().accent));
        ui.ctx().request_repaint();
    }
    let to = if gap > from { gap - 1 } else { gap };
    (to != from).then_some(to)
}

/// Moves an operation to a place in its setup's run order, for the card and the Browser alike.
pub(super) fn move_operation(app: &mut SolveApp, op: u32, index: usize) {
    app.machining.sim = None;
    run(app, "machining.operation.move", &json!({"operation": op, "index": index}));
}

/// The body a setup cuts, in a box that only shows it; "Select body" until there is one.
pub(super) fn body_row(ui: &mut egui::Ui, text: &Texts, body: Option<&str>) {
    let mut shown = body.unwrap_or(&text.select_body).to_string();
    ui.add_enabled_ui(false, |ui| ui_kit::row(ui, &text.body, |ui| ui_kit::text_field_reserving(ui, &mut shown, "", 0.0)));
}
