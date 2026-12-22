//! Machining's two dialogs: the Setup dialog (modal) and the Operation dialog. Each edits a copy;
//! OK sends it to the engine in one go and Cancel drops it, so nothing changes until OK.
//!
//! The Operation dialog is not modal: faces are picked in the design while it is open.

use serde_json::{Map, Value, json};
use solidcraft_engine::Sel;
use solidcraft_feature_machining::project::default_setup_name;
use solidcraft_feature_machining::tools::Tool;
use solidcraft_feature_machining::{Adaptive, Bounds, Contour, Direction, Drill, FaceRef, Kind, Pocket, Side, StepMode, Stock, WorkOrigin};
use solidcraft_feature_machining::{Array, Layout, OriginFrom, ProgramOptions, Turn};

use super::{
    Action, BodyStock, DIRECTIONS, EDITOR_TABS, Numbers, SIDES, STEP_MODES, SetupView, TAB_GEOMETRY, TAB_HEIGHTS, TAB_PASSES, TAB_TOOL, Texts,
    chosen, chosen_operation, form, length_row, mm, numeric, plain_error, refresh, settings, setups, stock_page, tools,
};
use crate::{SolveApp, ui_kit};

/// The Setup dialog's tabs; the third is Post Process.
const TAB_SETUP: usize = 0;
const TAB_STOCK: usize = 1;

/// The Setup dialog's copy of a setup.
pub(super) struct SetupDialog {
    /// The setup it edits; `None` makes a new one.
    setup: Option<u32>,
    /// The body it cuts, and its box.
    pub(super) body: Option<String>,
    model: Option<Bounds>,
    /// The copies laid out in the stock.
    array: Array,
    name: String,
    /// What a blank name becomes.
    placeholder: String,
    stock: Stock,
    /// The body whose box `stock` is, if it is one's.
    stock_body: Option<String>,
    /// Every body with its box, to take a stock from.
    bodies: Vec<(String, Option<Bounds>)>,
    origin: WorkOrigin,
    program: ProgramOptions,
    /// The tab showing: Setup, Stock or Post Process.
    tab: usize,
    /// Put aside while a point is picked in the design for the work zero.
    pub(super) picking: bool,
    /// Why OK was refused, shown until the next OK.
    error: Option<String>,
    /// The operation kind to open once the new setup is made (the ribbon asked for an operation
    /// before there was a setup).
    then: Option<&'static str>,
}

/// The Operation dialog's copy of an operation.
pub(super) struct OpDialog {
    /// The operation it edits; `None` adds a new one.
    op: Option<u32>,
    setup: u32,
    setup_name: String,
    /// The kind with its face or holes, side and direction; the lengths are in `numbers`.
    kind: Kind,
    tool: Option<u32>,
    /// The tool the operation had when the dialog opened (an edit sends a tool only when changed).
    original_tool: Option<u32>,
    /// The operation's own copy of its tool, for one the library no longer has.
    own_tool: Option<Tool>,
    name: String,
    side: Option<Side>,
    direction: Direction,
    numbers: Numbers,
    /// The toolpath's pass count when the dialog opened, to start a pass count from.
    passes: Option<u64>,
    tab: usize,
    error: Option<String>,
}

/// The kind as `machining.operation.add` names it.
fn kind_id(kind: &Kind) -> &'static str {
    match kind {
        Kind::Contour(_) => "contour",
        Kind::Pocket(_) => "pocket",
        Kind::Drill(_) => "drill",
        Kind::Adaptive(_) => "adaptive",
    }
}

/// Runs `id`; on success the card shows the project it reports and its new setup or operation.
fn try_run(app: &mut SolveApp, id: &str, params: &Value) -> Result<Value, String> {
    let reply = app.session.execute(id, params).map_err(|e| plain_error(&e))?;
    if let Some(setup) = reply.get("setup").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
        app.machining.selected = Some(setup);
    }
    if let Some(op) = reply.get("operation").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
        app.machining.operation = Some(op);
    }
    app.machining.error = None;
    app.machining.path = None;
    app.machining.posted = None;
    app.machining.sim = None;
    app.machining.report = Some(reply.get("project").cloned().unwrap_or_else(|| reply.clone()));
    app.machining.reported_for = Some((app.session.uid, app.session.revision));
    Ok(reply)
}

/// The faces picked in the design, with their names, in the order picked.
fn picked_faces(app: &mut SolveApp) -> Vec<FaceRef> {
    let Ok(reply) = app.session.execute("selection.get", &json!({})) else { return Vec::new() };
    reply
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("kind").and_then(Value::as_str) == Some("face"))
                .filter_map(|item| {
                    let body = item.get("body")?.as_str()?.to_string();
                    let index = usize::try_from(item.get("index")?.as_u64()?).ok()?;
                    let name = item.get("name").and_then(Value::as_str).map(str::to_string);
                    Some(FaceRef { body, index, name })
                })
                .take(solidcraft_feature_machining::operation::MAX_HOLES)
                .collect()
        })
        .unwrap_or_default()
}

/// Gives the kind the faces picked: every hole wall for drilling, else the first face.
fn take_faces(kind: &mut Kind, faces: Vec<FaceRef>) {
    match kind {
        Kind::Drill(d) => d.faces = faces,
        Kind::Contour(Contour { face, .. }) | Kind::Pocket(Pocket { face, .. }) | Kind::Adaptive(Adaptive { face, .. }) => {
            if let Some(first) = faces.into_iter().next() {
                *face = first;
            }
        }
    }
}

/// Whether the kind has what it cuts: a face, or at least one hole.
fn has_geometry(kind: &Kind) -> bool {
    match kind {
        Kind::Drill(d) => !d.faces.is_empty(),
        Kind::Contour(Contour { face, .. }) | Kind::Pocket(Pocket { face, .. }) | Kind::Adaptive(Adaptive { face, .. }) => !face.body.is_empty(),
    }
}

/// Opens the Setup dialog on the setup `id`.
pub(super) fn open_setup(app: &mut SolveApp, id: u32) {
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
            picking: false,
            error: None,
            then: None,
        },
    );
}

/// Opens the Setup dialog on a new setup of `body`. `then` opens that operation's dialog once the
/// setup is made.
pub(super) fn open_new_setup(app: &mut SolveApp, body: String, then: Option<&'static str>) {
    refresh(app);
    let Some(model) = super::body::measure(app, &body) else {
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
            picking: false,
            error: then.map(|_| tr!(app, "ui.machining.setup_first").to_string()),
            then,
        },
    );
}

/// Every body with its box.
fn measured(app: &mut SolveApp) -> Vec<(String, Option<Bounds>)> {
    super::body::bodies(app).into_iter().map(|b| (b.clone(), super::body::measure(app, &b))).collect()
}

fn show_setup_dialog(app: &mut SolveApp, dialog: SetupDialog) {
    app.machining.body_pick = None;
    app.machining.op_dialog = None;
    app.machining.setup_dialog = Some(dialog);
    app.machining.open = true;
}

/// Opens the Operation dialog for a new operation of `kind` in the card's setup, with the faces
/// picked in the design. Without a setup, the Setup dialog comes first.
pub(super) fn open_new_operation(app: &mut SolveApp, kind: &'static str) {
    refresh(app);
    let report = app.machining.report.clone().unwrap_or(Value::Null);
    let all = setups(&report);
    let Some(setup) = chosen(app, &all) else {
        if all.is_empty() {
            super::body::begin_setup(app, Some(kind));
        } else {
            super::need_setup(app);
        }
        return;
    };
    app.machining.last_kind = Some(kind);
    let mut new_kind = new_kind_of(kind);
    let faces = picked_faces(app);
    take_faces(&mut new_kind, faces);
    // A new operation cuts with the chosen operation's tool, else the library's first.
    let library = tools::library(app);
    let tool = chosen_operation(app, &setup)
        .map(|o| o.tool.id)
        .filter(|id| library.iter().any(|(t, _)| t == id))
        .or_else(|| library.first().map(|(t, _)| *t));
    let (side, direction, numbers) = settings(&new_kind);
    app.machining.setup_dialog = None;
    app.machining.op_dialog = Some(OpDialog {
        op: None,
        setup: setup.id,
        setup_name: setup.name,
        kind: new_kind,
        tool,
        original_tool: None,
        own_tool: None,
        name: String::new(),
        side,
        direction,
        numbers,
        passes: None,
        tab: TAB_TOOL,
        error: None,
    });
    app.machining.open = true;
}

/// The operation kinds a new operation can be, in the order the dialog offers them.
const KINDS: [&str; 4] = ["contour", "pocket", "adaptive", "drill"];

/// A new operation of `kind`, with its kind's starting settings.
fn new_kind_of(kind: &str) -> Kind {
    match kind {
        "pocket" => Kind::Pocket(Pocket::default()),
        "adaptive" => Kind::Adaptive(Adaptive::default()),
        "drill" => Kind::Drill(Drill::default()),
        _ => Kind::Contour(Contour::default()),
    }
}

/// The faces a kind cuts, to carry over when a new operation's kind is changed.
fn faces_of(kind: &Kind) -> Vec<FaceRef> {
    match kind {
        Kind::Drill(d) => d.faces.clone(),
        Kind::Contour(Contour { face, .. }) | Kind::Pocket(Pocket { face, .. }) | Kind::Adaptive(Adaptive { face, .. }) => {
            if face.body.is_empty() {
                Vec::new()
            } else {
                vec![face.clone()]
            }
        }
    }
}

/// Opens the Operation dialog on the operation `id` of `setup`.
pub(super) fn open_operation(app: &mut SolveApp, setup: &SetupView, id: u32) {
    let Some(op) = setup.operations.iter().find(|o| o.id == id).cloned() else { return };
    let (side, direction, numbers) = settings(&op.kind);
    let passes = app.machining.path.as_ref().filter(|p| p.key.0 == id).and_then(|p| p.summary.as_ref().ok().map(|(n, _, _)| *n));
    app.machining.setup_dialog = None;
    app.machining.op_dialog = Some(OpDialog {
        op: Some(op.id),
        setup: setup.id,
        setup_name: setup.name.clone(),
        kind: op.kind,
        tool: Some(op.tool.id),
        original_tool: Some(op.tool.id),
        own_tool: Some(op.tool),
        name: op.name,
        side,
        direction,
        numbers,
        passes,
        tab: TAB_TOOL,
        error: None,
    });
    app.machining.open = true;
}

/// A modal card with the kit's header and OK/Cancel footer. Returns whether it was closed (its
/// close button, Esc or a click outside) and the footer's action.
fn modal(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    ok: &str,
    cancel: &str,
    valid: bool,
    body: impl FnOnce(&mut egui::Ui),
) -> (bool, ui_kit::Action) {
    let t = solidcraft_theme::Tokens::get();
    let window = ui_kit::Window::new(id, "list", title).fields().actions(ok, cancel, None);
    let frame = ui_kit::Container::new(ctx, ui_kit::Surface::Window).frame(ctx, t.dialog_body, crate::frame::Side::Right).inner_margin(0.0);
    let width = (t.form_card_width * 1.5).min(ctx.content_rect().width()) - frame.total_margin().sum().x;
    let shown = ui_kit::Container::new(ctx, ui_kit::Surface::Window)
        .modal(id)
        .backdrop_color(t.tab_on_fill_dark.gamma_multiply(0.35))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width.max(0.0));
            let result = window.content(ui, valid, body, |_| {});
            ui_kit::Container::finish_content(ui, frame);
            result
        });
    crate::scenario::publish_rect("dialog:window", shown.response.rect);
    let (close, action) = shown.inner;
    (close || shown.should_close(), action)
}

/// Draws whichever dialog is open.
pub(super) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    show_setup(app, ctx);
    show_operation(app, ctx);
}

fn show_setup(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.machining.setup_dialog.take() else { return };
    let text = Texts::new(app);
    if d.picking {
        // The card says what to click meanwhile; the dialog comes back with the point.
        if let Some(point) = app.session.selection.iter().find_map(|sel| match sel {
            Sel::Vertex { point, .. } => Some([point.x, point.y, point.z]),
            _ => None,
        }) {
            d.origin.point = point;
            d.picking = false;
            app.session.selection.clear();
            ctx.request_repaint();
        }
        app.machining.setup_dialog = Some(d);
        return;
    }
    let placed = d.array.layout(&d.stock, d.model);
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
    let zero = placed.as_ref().ok().map(|l| d.origin.point(&l.stock, l.part));
    let names: Vec<String> = d.bodies.iter().map(|(name, _)| name.clone()).collect();
    let mut actions: Vec<Action> = Vec::new();
    let mut pick = false;
    let (close, action) = modal(ctx, egui::Id::unique("sc_machining_setup_dialog"), &title, &text.ok, &text.cancel, invalid.is_none(), |ui| {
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
            super::tab_page(ui, tab, |ui| match tab {
                TAB_SETUP => {
                    if d.body.is_some() {
                        super::body_row(ui, &text, d.body.as_deref());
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
                    stock_page(ui, &text, 0, d.stock, from, d.array, placed.as_ref(), size_line.as_deref(), d.model, &mut actions);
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
            Action::StockBody(_, name) => {
                let blank = d.bodies.iter().find(|(b, _)| *b == name).and_then(|(_, b)| *b);
                match blank.zip(d.model).map(|(blank, part)| Stock::around(&part, &blank)) {
                    Some(Ok(stock)) => (d.stock, d.stock_body, d.error) = (stock, Some(name), None),
                    Some(Err(e)) => d.error = Some(e.to_string()),
                    None => d.error = Some(tr!(app, "ui.machining.body_unmeasured", body = &name).to_string()),
                }
            }
            _ => {}
        }
    }
    if pick && action == ui_kit::Action::None {
        d.origin.from = OriginFrom::Point;
        d.picking = true;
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

fn show_operation(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.machining.op_dialog.take() else { return };
    let text = Texts::new(app);
    let library = tools::library_tools(app);
    let tool: Option<Tool> =
        d.tool.and_then(|id| library.iter().find(|t| t.id == id).cloned().or_else(|| d.own_tool.clone().filter(|own| own.id == id)));
    let kind_label = match &d.kind {
        Kind::Contour(_) => &text.kind_contour,
        Kind::Pocket(_) => &text.kind_pocket,
        Kind::Drill(_) => &text.kind_drill,
        Kind::Adaptive(_) => &text.kind_adaptive,
    };
    let title = if d.op.is_some() { d.name.clone() } else { text.new_operation.replace("{kind}", kind_label) };
    let valid = tool.is_some() && has_geometry(&d.kind);
    let mut use_picked = false;
    let mut new_kind: Option<&'static str> = None;
    let (close, action) = ui_kit::Window::new(egui::Id::unique("sc_machining_op_dialog"), "list", &title)
        .fields()
        .actions(&text.ok, &text.cancel, None)
        .show(ctx, valid, |ui| {
            ui_kit::text(ui, &text.in_setup.replace("{setup}", &d.setup_name), ui_kit::Text::Note("machining_op_setup"));
            if d.op.is_none() {
                // A new operation's type: the last one chosen to start with.
                let names = [text.kind_contour.as_str(), text.kind_pocket.as_str(), text.kind_adaptive.as_str(), text.kind_drill.as_str()];
                let mut index = KINDS.iter().position(|k| *k == kind_id(&d.kind)).unwrap_or(0);
                if ui_kit::choice_row(ui, &text.operation_type, "machining_op_kind", &mut index, &names).changed() {
                    new_kind = KINDS.get(index).copied();
                }
            }
            ui_kit::row(ui, &text.operation_name, |ui| ui_kit::text_field_reserving(ui, &mut d.name, kind_label, 0.0));
            let tab_names: Vec<&str> = text.editor_tabs.iter().map(String::as_str).collect();
            let mut tab = d.tab.min(EDITOR_TABS - 1);
            if ui_kit::segmented(ui, &mut tab, &tab_names, ui_kit::Segments::default()) {
                d.tab = tab;
            }
            super::tab_page(ui, tab, |ui| match tab {
                TAB_TOOL => tool_tab(ui, &text, &mut d, &library, tool.as_ref()),
                TAB_GEOMETRY => use_picked = geometry_tab(ui, &text, &mut d),
                TAB_HEIGHTS => {
                    length_row(ui, &text.clearance, &mut d.numbers.clearance, 0.5..=500.0);
                    length_row(ui, &text.bottom_offset, &mut d.numbers.bottom_offset, -1000.0..=1000.0);
                    ui_kit::text(ui, &text.heights_note, ui_kit::Text::Note("machining_heights_note"));
                }
                TAB_PASSES => passes_tab(ui, &text, &mut d, tool.as_ref()),
                _ => {
                    ui_kit::text(ui, &text.linking_note, ui_kit::Text::Note("machining_linking_note"));
                }
            });
            if !has_geometry(&d.kind) {
                let need = if matches!(d.kind, Kind::Drill(_)) { &text.need_holes } else { &text.need_face };
                ui_kit::text(ui, need, ui_kit::Text::Note("machining_need_geometry"));
            }
            if let Some(error) = &d.error {
                ui_kit::text(ui, error, ui_kit::Text::Error("machining_op_error"));
            }
        });
    if let Some(kind) = new_kind {
        let faces = faces_of(&d.kind);
        d.kind = new_kind_of(kind);
        take_faces(&mut d.kind, faces);
        (d.side, d.direction, d.numbers) = settings(&d.kind);
        app.machining.last_kind = Some(kind);
    }
    if use_picked {
        let faces = picked_faces(app);
        if !faces.is_empty() {
            take_faces(&mut d.kind, faces);
        }
    }
    match action {
        ui_kit::Action::Ok if valid => match apply_operation(app, &d) {
            Ok(()) => {}
            Err(e) => {
                d.error = Some(e);
                app.machining.op_dialog = Some(d);
            }
        },
        ui_kit::Action::Cancel if !numeric::took_escape(ctx) => {}
        _ if close && !numeric::took_escape(ctx) => {}
        _ => app.machining.op_dialog = Some(d),
    }
}

/// The Tool tab: the library's tools (plus the operation's own copy when the library no longer
/// has it), and the chosen tool's sizes and feeds.
fn tool_tab(ui: &mut egui::Ui, text: &Texts, d: &mut OpDialog, library: &[Tool], tool: Option<&Tool>) {
    let mut ids: Vec<u32> = library.iter().map(|t| t.id).collect();
    let mut names: Vec<&str> = library.iter().map(|t| t.name.as_str()).collect();
    if let Some(own) = d.own_tool.as_ref().filter(|own| !ids.contains(&own.id)) {
        ids.push(own.id);
        names.push(own.name.as_str());
    }
    if names.is_empty() {
        ui_kit::text(ui, &text.library_empty, ui_kit::Text::Note("machining_library_empty"));
        return;
    }
    let mut index = d.tool.and_then(|id| ids.iter().position(|t| *t == id)).unwrap_or(0);
    if ui_kit::choice_row(ui, &text.tool, "machining_op_tool", &mut index, &names).changed() || d.tool.is_none() {
        d.tool = ids.get(index).copied();
    }
    if let Some(t) = tool {
        let sizes =
            text.tool_sizes.replace("{diameter}", &mm(t.diameter)).replace("{flutes}", &t.flutes.to_string()).replace("{flute}", &mm(t.flute_length));
        ui_kit::text(ui, &sizes, ui_kit::Text::Note("machining_tool_sizes"));
        let feeds = text
            .tool_feeds
            .replace("{rpm}", &format!("{:.0}", t.cutting.spindle_rpm))
            .replace("{feed}", &format!("{:.0}", t.cutting.feed))
            .replace("{plunge}", &format!("{:.0}", t.cutting.plunge_feed));
        ui_kit::text(ui, &feeds, ui_kit::Text::Note("machining_tool_feeds"));
    }
}

/// The Geometry tab: what it cuts, the side and the holding tabs. Returns whether Use Selected
/// was clicked.
fn geometry_tab(ui: &mut egui::Ui, text: &Texts, d: &mut OpDialog) -> bool {
    match &d.kind {
        Kind::Drill(drill) => {
            ui_kit::text(ui, &text.holes.replace("{count}", &drill.faces.len().to_string()), ui_kit::Text::Note("machining_holes"));
        }
        Kind::Contour(Contour { face, .. }) | Kind::Pocket(Pocket { face, .. }) | Kind::Adaptive(Adaptive { face, .. }) => {
            if !face.body.is_empty() {
                let which = face.name.clone().unwrap_or_else(|| (face.index + 1).to_string());
                ui_kit::text(ui, &text.face_cut.replace("{face}", &which).replace("{body}", &face.body), ui_kit::Text::Note("machining_face"));
            }
        }
    }
    let picked = ui_kit::button(ui, text.use_selected.as_str(), ui_kit::Button::Small).clicked();
    if let Some(saved) = d.side {
        let sides: Vec<&str> = text.sides.iter().map(String::as_str).collect();
        let mut side = SIDES.iter().position(|s| *s == saved).unwrap_or(0);
        if ui_kit::choice_row(ui, &text.cut_side, "machining_op_side", &mut side, &sides).changed() {
            d.side = SIDES.get(side).copied();
        }
    }
    if let Some(tabs) = &mut d.numbers.tabs {
        ui_kit::row(ui, &text.tabs, |ui| numeric::number(ui, &mut tabs.count, 0..=solidcraft_feature_machining::operation::MAX_TABS, 0.05, ""));
        if tabs.count > 0 {
            length_row(ui, &text.tab_width, &mut tabs.width, 0.5..=100.0);
            length_row(ui, &text.tab_height, &mut tabs.height, 0.1..=100.0);
        }
    }
    picked
}

/// The Passes tab: direction, stock to leave, stepdown, peck and load.
fn passes_tab(ui: &mut egui::Ui, text: &Texts, d: &mut OpDialog, tool: Option<&Tool>) {
    let directions: Vec<&str> = text.directions.iter().map(String::as_str).collect();
    let mut direction = DIRECTIONS.iter().position(|x| *x == d.direction).unwrap_or(0);
    if ui_kit::choice_row(ui, &text.direction, "machining_op_direction", &mut direction, &directions).changed() {
        d.direction = DIRECTIONS.get(direction).copied().unwrap_or_default();
    }
    if let Some(leave) = &mut d.numbers.stock_to_leave {
        length_row(ui, &text.stock_to_leave, leave, 0.0..=100.0);
    }
    // The stepdown: automatic, a number of passes or a pass depth.
    let auto_depth = match (&d.kind, tool) {
        (Kind::Adaptive(_), Some(t)) => (2.0 * t.diameter).min(t.flute_length),
        (_, Some(t)) => t.cutting.stepdown,
        (_, None) => 1.0,
    };
    let mut mode = STEP_MODES.iter().position(|m| *m == d.numbers.stepdown.mode).unwrap_or(0);
    let modes: Vec<&str> = text.step_modes.iter().map(String::as_str).collect();
    let picked = ui_kit::row(ui, &text.stepdown, |ui| ui_kit::segmented(ui, &mut mode, &modes, ui_kit::Segments::default()));
    if picked && let Some(next) = STEP_MODES.get(mode) {
        // A count or depth not typed yet starts at what the operation cuts now.
        let step = &mut d.numbers.stepdown;
        step.mode = *next;
        if step.passes == 0 {
            step.passes = d.passes.and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).unwrap_or(1);
        }
        if step.depth == 0.0 {
            step.depth = auto_depth;
        }
    }
    match d.numbers.stepdown.mode {
        StepMode::Auto => {
            let note = match &d.kind {
                Kind::Adaptive(_) => &text.step_auto_adaptive,
                Kind::Drill(_) => &text.step_auto_drill,
                _ => &text.step_auto,
            };
            ui_kit::text(ui, &note.replace("{depth}", &format!("{auto_depth:.2}")), ui_kit::Text::Note("machining_step_auto"));
            if let Some(peck) = &mut d.numbers.peck {
                length_row(ui, &text.peck, peck, 0.0..=100.0);
            }
        }
        StepMode::Passes => {
            ui_kit::row(ui, &text.pass_count, |ui| {
                numeric::number(ui, &mut d.numbers.stepdown.passes, 1..=solidcraft_feature_machining::operation::MAX_STEP_PASSES, 0.05, "")
            });
        }
        StepMode::Depth => {
            length_row(ui, &text.pass_depth, &mut d.numbers.stepdown.depth, 0.01..=500.0);
        }
    }
    if let Some(load) = &mut d.numbers.load {
        length_row(ui, &text.load, load, 0.0..=100.0);
        ui_kit::text(ui, &text.automatic, ui_kit::Text::Note("machining_automatic"));
    }
}

/// Sends the Operation dialog's copy: `machining.operation.add` for a new operation, else
/// `machining.operation.edit`, with every setting at once.
fn apply_operation(app: &mut SolveApp, d: &OpDialog) -> Result<(), String> {
    let mut p = Map::new();
    let tool = d.tool.ok_or_else(|| tr!(app, "ui.machining.library_empty").to_string())?;
    match d.op {
        None => {
            p.insert("setup".into(), json!(d.setup));
            p.insert("kind".into(), json!(kind_id(&d.kind)));
            p.insert("tool".into(), json!(tool));
        }
        Some(id) => {
            p.insert("operation".into(), json!(id));
            if d.original_tool != Some(tool) {
                p.insert("tool".into(), json!(tool));
            }
        }
    }
    let name = d.name.trim();
    if !name.is_empty() {
        p.insert("name".into(), json!(name));
    }
    match &d.kind {
        Kind::Drill(drill) => {
            p.insert("faces".into(), json!(drill.faces));
        }
        Kind::Contour(Contour { face, .. }) | Kind::Pocket(Pocket { face, .. }) | Kind::Adaptive(Adaptive { face, .. }) => {
            p.insert("face".into(), json!(face));
        }
    }
    if let Some(side) = d.side {
        p.insert("side".into(), json!(side));
    }
    p.insert("direction".into(), json!(d.direction));
    let n = &d.numbers;
    p.insert("bottom_offset".into(), json!(n.bottom_offset));
    p.insert("clearance".into(), json!(n.clearance));
    if let Some(leave) = n.stock_to_leave {
        p.insert("stock_to_leave".into(), json!(leave));
    }
    if let Some(tabs) = n.tabs {
        p.insert("tabs".into(), json!(tabs));
    }
    if let Some(peck) = n.peck {
        p.insert("peck".into(), json!(peck));
    }
    if let Some(load) = n.load {
        p.insert("load".into(), json!(load));
    }
    p.insert("stepdown".into(), json!(n.stepdown));
    let id = if d.op.is_some() { "machining.operation.edit" } else { "machining.operation.add" };
    try_run(app, id, &Value::Object(p)).map(|_| ())
}

/// While the Setup dialog is open: the body, stock and work zero it would make, for the viewport.
pub(super) fn setup_preview(app: &SolveApp) -> Option<(Option<&str>, Layout, [f64; 3], Turn)> {
    let d = app.machining.setup_dialog.as_ref()?;
    let layout = d.array.layout(&d.stock, d.model).ok()?;
    Some((d.body.as_deref(), layout, d.origin.point(&layout.stock, layout.part), d.origin.turn))
}
