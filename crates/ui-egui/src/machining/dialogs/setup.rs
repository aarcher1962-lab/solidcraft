//! The Setup dialog.

use solidcraft_feature_machining::turned_over;

use super::super::corners;
use super::*;

/// Opens the Setup dialog on the setup `id`.
pub(in crate::machining) fn open_setup(app: &mut SolveApp, id: u32) {
    refresh(app);
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    let Some(s) = all.into_iter().find(|s| s.id == id) else { return };
    let bodies = measured(app);
    show_setup_dialog(
        app,
        SetupDialog {
            setup: Some(s.id),
            body: s.body,
            model: s.part_box,
            array: s.array,
            placeholder: s.name.clone(),
            name: s.name,
            stock: s.stock,
            stock_body: s.stock_body,
            bodies,
            origin: s.origin,
            program: s.program,
            tab: 0,
            picking: None,
            error: None,
            then: None,
        },
    );
}

/// Opens the Setup dialog on a new setup of `body`. `then` opens that operation's dialog once the
/// setup is made.
pub(in crate::machining) fn open_new_setup(app: &mut SolveApp, body: String, then: Option<&'static str>) {
    refresh(app);
    let Some(model) = super::super::body::measure(app, &body) else {
        app.machining.error = Some(tr!(app, "ui.machining.body_unmeasured", body = &body).to_string());
        return;
    };
    let count = setups(app.machining.report.as_ref().unwrap_or(&Value::Null)).len();
    let name = default_setup_name(count + 1, Some(&body));
    let bodies = measured(app);
    show_setup_dialog(
        app,
        SetupDialog {
            setup: None,
            body: Some(body),
            model: Some(model),
            array: Array::Single,
            placeholder: name.clone(),
            name,
            stock: Stock::ModelBox,
            stock_body: None,
            bodies,
            origin: WorkOrigin::default(),
            program: ProgramOptions::default(),
            tab: 0,
            picking: None,
            error: then.map(|_| tr!(app, "ui.machining.setup_first").to_string()),
            then,
        },
    );
}

impl SetupDialog {
    /// The parts in the stock, in the setup's own coordinates.
    fn layout(&self) -> solidcraft_feature_machining::Result<Layout> {
        self.array.layout(&self.stock, self.model.map(|m| m.turned_over(self.origin.flip)))
    }

    /// The box of body `name` as the stock; `None` when it, or the part, has none.
    fn around(&self, name: &str) -> Option<solidcraft_feature_machining::Result<Stock>> {
        let flip = self.origin.flip;
        let blank = self.bodies.iter().find(|(b, _)| b == name).and_then(|(_, b)| *b)?;
        Some(Stock::around(&self.model?.turned_over(flip), &blank.turned_over(flip)))
    }
}

fn show_setup_dialog(app: &mut SolveApp, dialog: SetupDialog) {
    app.machining.body_pick = None;
    app.machining.op_dialog = None;
    app.machining.setup_dialog = Some(dialog);
    app.machining.open = true;
}

pub(super) fn show_setup(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.machining.setup_dialog.take() else { return };
    let text = Texts::new(app);
    if let Some(what) = d.picking {
        // The card says what to click meanwhile; the dialog comes back with the point.
        let pressed = ctx.input(|i| i.pointer.primary_clicked().then(|| i.pointer.interact_pos()).flatten());
        let in_view = |p: &egui::Pos2| ctx.layer_id_at(*p).is_none_or(|l| l.order == egui::Order::Background || ui_kit::container::is_canvas(l));
        if what == Picking::Corner {
            if let Some(origin) = pressed.filter(in_view).and_then(|p| corners::at(ctx, p)) {
                d.origin = origin;
                d.picking = None;
                ctx.request_repaint();
            }
            // The click may also have picked what is behind the corner.
            app.session.selection.clear();
        } else if let Some(point) = app.session.selection.iter().find_map(|sel| match sel {
            Sel::Vertex { point, .. } => Some([point.x, point.y, point.z]),
            _ => None,
        }) {
            d.origin.point = point;
            d.picking = None;
            app.session.selection.clear();
            ctx.request_repaint();
        }
        app.machining.setup_dialog = Some(d);
        return;
    }
    let placed = d.layout();
    let title = if d.setup.is_some() { text.edit_setup.clone() } else { text.new_setup.clone() };
    // A design with no body to measure can still take a stock of any size.
    let invalid = match &placed {
        Err(e) if d.model.is_some() => Some(e.to_string()),
        _ => d.stock.validate().err().map(|e| e.to_string()),
    };
    let size_line = placed.as_ref().ok().map(|l| {
        let [x, y, z] = l.stock.size();
        text.stock_size.replace("{x}", &mm(x)).replace("{y}", &mm(y)).replace("{z}", &mm(z))
    });
    let zero = placed.as_ref().ok().map(|l| turned_over(d.origin.point(&l.stock, l.part), d.origin.flip));
    let names: Vec<String> = d.bodies.iter().map(|(name, _)| name.clone()).collect();
    let mut actions: Vec<Action> = Vec::new();
    let mut pick = None;
    let flip = d.origin.flip;
    let (close, action, outside) =
        modal(ctx, egui::Id::unique("sc_machining_setup_dialog"), &title, &text.ok, &text.cancel, invalid.is_none(), |ui| {
            let tabs: Vec<&str> = text.form.tabs.iter().map(String::as_str).collect();
            let mut tab = d.tab.min(tabs.len() - 1);
            let turned = ui_kit::segmented(ui, &mut tab, &tabs, ui_kit::Segments::default());
            d.tab = tab;
            // One height for every tab, so the tabs stay under the pointer; never past the window.
            let room = (solidcraft_theme::Tokens::get().control_height * 14.0).min(ui.ctx().content_rect().height() * 0.65);
            let mut rows = egui::ScrollArea::vertical().id_salt(("machining_setup_tab", tab)).max_height(room).auto_shrink([false, false]);
            if turned {
                // A page starts at its top, not where it was left in another setup.
                rows = rows.vertical_scroll_offset(0.0);
            }
            rows.show(ui, |ui| {
                super::super::tab_page(ui, tab, |ui| match tab {
                    TAB_SETUP => {
                        if d.body.is_some() {
                            super::super::body_row(ui, &text, d.body.as_deref());
                        }
                        ui_kit::row(ui, &text.setup_name, |ui| ui_kit::text_field_reserving(ui, &mut d.name, &d.placeholder, 0.0));
                        if let Some(line) = &size_line {
                            ui_kit::text(ui, line, ui_kit::Text::Note("machining_stock_size"));
                        }
                        ui_kit::text(ui, &text.origin, ui_kit::Text::Heading("machining_origin"));
                        pick = form::origin_fields(ui, &text.form, &mut d.origin, zero);
                        if let Some([x, y, z]) = zero {
                            let line = text.origin_at.replace("{x}", &mm(x)).replace("{y}", &mm(y)).replace("{z}", &mm(z));
                            ui_kit::text(ui, &line, ui_kit::Text::Note("machining_origin_at"));
                        }
                    }
                    TAB_STOCK => {
                        let from = BodyStock { of: d.body.as_deref(), body: d.stock_body.as_deref(), all: &names };
                        stock_page(
                            ui,
                            &text,
                            0,
                            d.stock,
                            from,
                            d.array,
                            placed.as_ref(),
                            size_line.as_deref(),
                            d.model.map(|m| m.turned_over(flip)),
                            &mut actions,
                        );
                    }
                    _ => form::program_fields(ui, &text.form, &mut d.program, if d.name.trim().is_empty() { &d.placeholder } else { d.name.trim() }),
                })
            });
            // The Stock tab says what is wrong beside the sizes.
            if let Some(why) = invalid.as_ref().filter(|_| tab != TAB_STOCK) {
                ui_kit::text(ui, why, ui_kit::Text::Error("machining_setup_problem"));
            }
            if let Some(error) = &d.error {
                ui_kit::text(ui, error, ui_kit::Text::Error("machining_setup_error"));
            }
        });
    for action in actions {
        match action {
            Action::Stock(_, stock, array, _) => {
                (d.stock, d.array, d.stock_body, d.error) = (stock, array, None, None);
            }
            Action::StockBody(_, name) => match d.around(&name) {
                Some(Ok(stock)) => (d.stock, d.stock_body, d.error) = (stock, Some(name), None),
                Some(Err(e)) => d.error = Some(e.to_string()),
                None => d.error = Some(tr!(app, "ui.machining.body_unmeasured", body = &name).to_string()),
            },
            _ => {}
        }
    }
    // Another body's box lies the other way up too.
    if d.origin.flip != flip
        && let Some(Ok(stock)) = d.stock_body.as_ref().and_then(|name| d.around(name))
    {
        d.stock = stock;
    }
    if let Some(origin) = outside.filter(|_| d.tab == TAB_SETUP).and_then(|p| corners::at(ctx, p)) {
        d.origin = origin;
    }
    if pick.is_some() && action == ui_kit::Action::None {
        d.picking = pick;
        app.session.selection.clear();
    }
    match action {
        ui_kit::Action::Ok if invalid.is_none() => match apply_setup(app, &d) {
            Ok(()) => {
                if let Some(kind) = d.then {
                    open_new_operation(app, kind);
                }
            }
            Err(e) => {
                d.error = Some(e);
                app.machining.setup_dialog = Some(d);
            }
        },
        ui_kit::Action::Cancel if !numeric::took_escape(ctx) => {}
        _ if close && !numeric::took_escape(ctx) => {}
        _ => app.machining.setup_dialog = Some(d),
    }
}

/// Sends the Setup dialog's copy: a new setup is added, then given its name, stock and origin.
/// When the new setup can't take them, it is removed again, so Cancel leaves nothing behind.
fn apply_setup(app: &mut SolveApp, d: &SetupDialog) -> Result<(), String> {
    let mut changes = json!({"stock": d.stock, "array": d.array, "origin": d.origin, "program": d.program});
    let name = d.name.trim();
    if !name.is_empty()
        && let Value::Object(map) = &mut changes
    {
        map.insert("name".into(), json!(name));
    }
    if let (Some(body), Value::Object(map)) = (&d.stock_body, &mut changes) {
        map.insert("stock_body".into(), json!(body));
    }
    let (id, added) = match d.setup {
        Some(id) => (id, false),
        None => {
            let reply = try_run(app, "machining.setup.add", &json!({"body": d.body}))?;
            let id = reply.get("setup").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| "no setup was made".to_string())?;
            (id, true)
        }
    };
    if let Value::Object(map) = &mut changes {
        map.insert("setup".into(), json!(id));
    }
    match try_run(app, "machining.setup.edit", &changes) {
        Ok(_) => Ok(()),
        Err(e) => {
            if added {
                let _ = try_run(app, "machining.setup.remove", &json!({"setup": id}));
            }
            Err(e)
        }
    }
}

/// While the Setup dialog is open: the body, the parts in their stock (in the setup's own
/// coordinates) and the work origin it would make, for the viewport.
pub(in crate::machining) fn setup_preview(app: &SolveApp) -> Option<(Option<&str>, Layout, WorkOrigin)> {
    let d = app.machining.setup_dialog.as_ref()?;
    Some((d.body.as_deref(), d.layout().ok()?, d.origin))
}

/// Whether the stock's corners can be clicked for the work zero.
pub(in crate::machining) fn picking_corner(app: &SolveApp) -> bool {
    app.machining.setup_dialog.as_ref().is_some_and(|d| d.tab == TAB_SETUP && d.picking != Some(Picking::Point))
}
