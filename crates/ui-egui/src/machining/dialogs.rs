//! Machining's two dialogs: the Setup dialog (modal) and the Operation dialog. Each edits a copy;
//! OK sends it to the engine in one go and Cancel drops it, so nothing changes until OK.
//!
//! The Operation dialog is not modal: faces are picked in the design while it is open.

use serde_json::{Map, Value, json};
use solidcraft_engine::Sel;
use solidcraft_feature_machining::project::default_setup_name;
use solidcraft_feature_machining::tools::{Shape, Tool, Units};
use solidcraft_feature_machining::{
    Array, Bounds, Direction, EdgeRef, FaceRef, KIND_IDS, Kind, Layout, OriginFrom, Picks, ProgramOptions, Side, StepMode, Stock, Turn, WorkOrigin,
};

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
    direction: Option<Direction>,
    numbers: Numbers,
    /// The system of the tools listed.
    units: Units,
    /// What was picked in the design when last looked at: a change is taken up at once.
    seen: Vec<Sel>,
    /// The toolpath's pass count when the dialog opened, to start a pass count from.
    passes: Option<u64>,
    tab: usize,
    error: Option<String>,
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

/// Whether a kind can use a picked face, by what `selection.get` says of it.
fn usable(kind: &Kind, face: &Value) -> bool {
    let round = face.get("surface").and_then(|s| s.get("type")).and_then(Value::as_str) == Some("cylinder");
    let flat = face.get("planar").and_then(Value::as_bool) == Some(true);
    match kind.picks() {
        Picks::Holes | Picks::Rounds => round,
        // A slot that goes right through has no floor: its walls stand for it.
        Picks::Face if matches!(kind, Kind::Slot(_)) => flat || round,
        Picks::Face | Picks::Faces | Picks::Edges => flat,
    }
}

/// The faces and edges picked in the design that `kind` can use, with their names, in the order
/// picked.
fn picked(app: &mut SolveApp, kind: &Kind) -> (Vec<FaceRef>, Vec<EdgeRef>) {
    let Ok(reply) = app.session.execute("selection.get", &json!({})) else { return Default::default() };
    let of = |what: &str| {
        let items = reply.get("items").and_then(Value::as_array).into_iter().flatten();
        items
            .filter(|item| item.get("kind").and_then(Value::as_str) == Some(what) && (what != "face" || usable(kind, item)))
            .filter_map(|item| {
                let body = item.get("body")?.as_str()?.to_string();
                let index = usize::try_from(item.get("index")?.as_u64()?).ok()?;
                let name = item.get("name").and_then(Value::as_str).map(str::to_string);
                Some(FaceRef { body, index, name })
            })
            .take(solidcraft_feature_machining::operation::MAX_PICKS)
            .collect()
    };
    (of("face"), of("edge"))
}

/// Points the dialog's kind at what is picked in the design now. Nothing it can use leaves it as it
/// was. A kind that cuts one face takes the last one picked and lets go of the others, so the view
/// shows the face it uses.
fn take_picked(app: &mut SolveApp, d: &mut OpDialog) {
    let (faces, edges) = picked(app, &d.kind);
    let edges = if d.kind.picks() == Picks::Edges { edges } else { Vec::new() };
    let unusable = faces.is_empty() && edges.is_empty() && app.session.selection.iter().any(|s| matches!(s, Sel::Face { .. } | Sel::Edge { .. }));
    d.error = unusable.then(|| tr!("ui.machining.pick_unusable", need = need(&d.kind)));
    if !(faces.is_empty() && edges.is_empty()) {
        if d.kind.picks() == Picks::Face && faces.len() > 1 {
            let last = app.session.selection.iter().rposition(|s| matches!(s, Sel::Face { .. }));
            let mut i = 0;
            app.session.selection.retain(|_| {
                i += 1;
                Some(i - 1) == last
            });
        }
        d.kind.point_at(faces, edges);
    }
    d.seen.clone_from(&app.session.selection);
}

/// Picks in the design what an operation is pointed at, so that a click adds to it or changes it.
fn show_picks(app: &mut SolveApp, kind: &Kind) {
    let mut found = Vec::new();
    for (items, command, list, edge) in [(kind.faces(), "model.faces", "faces", false), (kind.edges().to_vec(), "model.edges", "edges", true)] {
        let mut rows: Option<(String, Value)> = None;
        for item in items {
            if rows.as_ref().is_none_or(|(body, _)| *body != item.body) {
                let listed = app.session.execute(command, &json!({"body": item.body})).unwrap_or(Value::Null);
                rows = Some((item.body.clone(), listed));
            }
            let all = rows.as_ref().and_then(|(_, r)| r.get(list)).and_then(Value::as_array);
            // Its name still finds it after a rebuild that numbers the faces anew.
            let named = item.name.as_deref().filter(|n| !n.is_empty()).and_then(|n| {
                let row = all?.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(n))?;
                row.get("index").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok())
            });
            let (body, index, point) = (item.body, named.unwrap_or(item.index), Default::default());
            found.push(if edge { Sel::Edge { body, index, point } } else { Sel::Face { body, index, point } });
        }
    }
    app.session.selection = found;
}

/// Whether the kind has what it cuts.
fn has_geometry(kind: &Kind) -> bool {
    !kind.faces().is_empty() || !kind.edges().is_empty()
}

/// The tool to start `kind` with: `now` when it can cut it, else the library's first that can.
fn suited(kind: &Kind, now: Option<u32>, library: &[Tool], units: Option<Units>) -> Option<u32> {
    let current = now.and_then(|id| library.iter().find(|t| t.id == id));
    if let Some(t) = current.filter(|t| kind.suits(t)) {
        return Some(t.id);
    }
    let fits = |t: &&Tool| kind.suits(t);
    // Holes are drilled when there is a drill.
    let drill = |t: &&Tool| matches!(kind, Kind::Drill(_)) && matches!(t.shape, Shape::Drill { .. });
    (library.iter().find(drill))
        .or_else(|| library.iter().filter(fits).find(|t| units.is_some_and(|u| u == t.units())))
        .or_else(|| library.iter().find(fits))
        .or(current)
        .or(library.first())
        .map(|t| t.id)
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
    let Some(new_kind) = Kind::new(kind) else { return };
    // A new operation cuts with the chosen operation's tool when it can, else one that suits it.
    let library = tools::library_tools(app);
    let before = chosen_operation(app, &setup).map(|o| o.tool.id);
    let tool = suited(&new_kind, before, &library, app.machining.units);
    let units = tool.and_then(|id| library.iter().find(|t| t.id == id)).map(Tool::units).or(app.machining.units).unwrap_or(Units::Metric);
    let (side, direction, numbers) = settings(&new_kind);
    app.machining.setup_dialog = None;
    let mut dialog = OpDialog {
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
        units,
        seen: Vec::new(),
        passes: None,
        tab: TAB_TOOL,
        error: None,
    };
    take_picked(app, &mut dialog);
    // What was picked before may be for something else: only a pick made now is refused.
    dialog.error = None;
    app.machining.op_dialog = Some(dialog);
    app.machining.open = true;
}

/// Opens the Operation dialog on the operation `id` of `setup`.
pub(super) fn open_operation(app: &mut SolveApp, setup: &SetupView, id: u32) {
    let Some(op) = setup.operations.iter().find(|o| o.id == id).cloned() else { return };
    let (side, direction, numbers) = settings(&op.kind);
    let passes = app.machining.path.as_ref().filter(|p| p.key.0 == id).and_then(|p| p.summary.as_ref().ok().map(|(n, _, _)| *n));
    app.machining.setup_dialog = None;
    show_picks(app, &op.kind);
    app.machining.op_dialog = Some(OpDialog {
        op: Some(op.id),
        setup: setup.id,
        setup_name: setup.name.clone(),
        kind: op.kind,
        tool: Some(op.tool.id),
        original_tool: Some(op.tool.id),
        units: op.tool.units(),
        seen: app.session.selection.clone(),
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
    // Picking in the design while the dialog is open changes what it cuts.
    if app.session.selection != d.seen {
        take_picked(app, &mut d);
    }
    let text = Texts::new(app);
    let library = tools::library_tools(app);
    let tool: Option<Tool> =
        d.tool.and_then(|id| library.iter().find(|t| t.id == id).cloned().or_else(|| d.own_tool.clone().filter(|own| own.id == id)));
    let kinds: Vec<&str> = KIND_IDS.iter().map(|id| kind_label(id)).collect();
    let kind_label = kind_label(d.kind.id());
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
                let mut index = KIND_IDS.iter().position(|k| *k == d.kind.id()).unwrap_or(0);
                let chosen = ui_kit::row(ui, &text.operation_type, |ui| {
                    ui_kit::dropdown_previews(ui, "machining_op_kind", &mut index, &kinds, |ui, i| {
                        if let Some(id) = KIND_IDS.get(i) {
                            about(ui, id);
                        }
                    })
                });
                if chosen.changed() {
                    new_kind = KIND_IDS.get(index).copied();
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
                    if let Some(offset) = &mut d.numbers.bottom_offset {
                        length_row(ui, &text.bottom_offset, offset, -1000.0..=1000.0);
                    }
                    ui_kit::text(ui, &text.heights_note, ui_kit::Text::Note("machining_heights_note"));
                }
                TAB_PASSES => passes_tab(ui, &text, &mut d, tool.as_ref()),
                _ => {
                    ui_kit::text(ui, &text.linking_note, ui_kit::Text::Note("machining_linking_note"));
                }
            });
            if !has_geometry(&d.kind) {
                ui_kit::text(ui, need(&d.kind), ui_kit::Text::Note("machining_need_geometry"));
            }
            if let Some(error) = &d.error {
                ui_kit::text(ui, error, ui_kit::Text::Error("machining_op_error"));
            }
        });
    if let Some(kind) = new_kind
        && let Some(blank) = Kind::new(kind)
    {
        let before = std::mem::replace(&mut d.kind, blank);
        d.kind.point_at(before.faces(), before.edges().to_vec());
        take_picked(app, &mut d);
        d.error = None;
        (d.side, d.direction, d.numbers) = settings(&d.kind);
        d.tool = suited(&d.kind, d.tool, &library, Some(d.units));
        d.units = d.tool.and_then(|id| library.iter().find(|t| t.id == id)).map_or(d.units, Tool::units);
        app.machining.last_kind = Some(kind);
    }
    if use_picked {
        take_picked(app, &mut d);
    }
    app.machining.units = Some(d.units);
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

/// What the operation `id` does, as its tooltip shows it: its name, a few words and a picture.
fn about(ui: &mut egui::Ui, id: &str) {
    let t = solidcraft_theme::Tokens::get();
    ui.set_max_width(280.0);
    ui.label(egui::RichText::new(kind_label(id)).strong());
    let command = format!("machining.{id}");
    if let Some(help) = crate::command_help::help(&command) {
        ui.label(egui::RichText::new(help).color(t.text_dim));
    }
    super::figures::illustration(ui, &command);
}

/// The name of the kind `id`.
pub(super) fn kind_label(id: &str) -> &'static str {
    match id {
        "face" => tr!("cmd.machining.face"),
        "adaptive" => tr!("cmd.machining.adaptive"),
        "pocket" => tr!("cmd.machining.pocket"),
        "slot" => tr!("cmd.machining.slot"),
        "trace" => tr!("cmd.machining.trace"),
        "thread" => tr!("cmd.machining.thread"),
        "bore" => tr!("cmd.machining.bore"),
        "circular" => tr!("cmd.machining.circular"),
        "engrave" => tr!("cmd.machining.engrave"),
        "chamfer" => tr!("cmd.machining.chamfer"),
        "drill" => tr!("cmd.machining.drill"),
        _ => tr!("cmd.machining.contour"),
    }
}

/// What to pick for `kind`, while it has nothing.
fn need(kind: &Kind) -> &'static str {
    match kind.picks() {
        Picks::Face if matches!(kind, Kind::Slot(_)) => tr!("ui.machining.need_slot"),
        Picks::Face => tr!("ui.machining.need_face"),
        Picks::Faces => tr!("ui.machining.need_faces"),
        Picks::Holes => tr!("ui.machining.need_holes"),
        Picks::Rounds => tr!("ui.machining.need_rounds"),
        Picks::Edges => tr!("ui.machining.need_edges"),
    }
}

/// The Tool tab: the library's tools of the system chosen (plus the operation's own copy when the
/// library no longer has it), and the chosen tool's sizes, feeds and picture.
fn tool_tab(ui: &mut egui::Ui, text: &Texts, d: &mut OpDialog, library: &[Tool], tool: Option<&Tool>) {
    let own = d.own_tool.clone().filter(|own| !library.iter().any(|t| t.id == own.id));
    let mut all: Vec<&Tool> = library.iter().chain(own.as_ref()).collect();
    all.sort_by(|a, b| a.list_order(b));
    if all.is_empty() {
        ui_kit::text(ui, &text.library_empty, ui_kit::Text::Note("machining_library_empty"));
        return;
    }
    let changed = tools::units_row(ui, &mut d.units);
    let listed: Vec<&Tool> = all.iter().copied().filter(|t| t.units() == d.units).collect();
    if changed && let Some(t) = tool.filter(|t| t.units() != d.units) {
        // The nearest tool of the other system, one that can cut this when there is one.
        let able: Vec<&Tool> = listed.iter().copied().filter(|t| d.kind.suits(t)).collect();
        d.tool = t.nearest(able).or_else(|| t.nearest(listed.iter().copied())).map(|t| t.id);
    }
    if listed.is_empty() {
        ui_kit::text(ui, tr!("ui.machining.no_tools_in_units"), ui_kit::Text::Note("machining_no_tools_in_units"));
        return;
    }
    let mut index = d.tool.and_then(|id| listed.iter().position(|t| t.id == id)).unwrap_or(usize::MAX);
    if tools::tool_row(ui, &text.tool, "machining_op_tool", &mut index, &listed) || d.tool.is_none() {
        d.tool = listed.get(index).or(listed.first()).map(|t| t.id);
    }
    if let Some(t) = tool {
        if !d.kind.suits(t) {
            let wants = match &d.kind {
                Kind::Thread(_) => tr!("ui.machining.wants_thread_mill"),
                Kind::Engrave(_) | Kind::Chamfer(_) => tr!("ui.machining.wants_v_bit"),
                Kind::Drill(_) => tr!("ui.machining.wants_drill"),
                _ => tr!("ui.machining.wants_end_mill"),
            };
            ui_kit::text(ui, wants, ui_kit::Text::Error("machining_tool_wrong"));
        }
        let sizes =
            text.tool_sizes.replace("{diameter}", &mm(t.diameter)).replace("{flutes}", &t.flutes.to_string()).replace("{flute}", &mm(t.flute_length));
        ui_kit::text(ui, &sizes, ui_kit::Text::Note("machining_tool_sizes"));
        let feeds = text
            .tool_feeds
            .replace("{rpm}", &format!("{:.0}", t.cutting.spindle_rpm))
            .replace("{feed}", &format!("{:.0}", t.cutting.feed))
            .replace("{plunge}", &format!("{:.0}", t.cutting.plunge_feed));
        ui_kit::text(ui, &feeds, ui_kit::Text::Note("machining_tool_feeds"));
        super::figures::tool(ui, t, None);
    }
}

/// The Geometry tab: what it cuts, the side and the holding tabs. Returns whether Use Selected
/// was clicked.
fn geometry_tab(ui: &mut egui::Ui, text: &Texts, d: &mut OpDialog) -> bool {
    let (faces, edges) = (d.kind.faces(), d.kind.edges());
    match (d.kind.picks(), faces.first()) {
        (Picks::Face, Some(face)) => {
            let which = face.name.clone().unwrap_or_else(|| (face.index + 1).to_string());
            ui_kit::text(ui, &text.face_cut.replace("{face}", &which).replace("{body}", &face.body), ui_kit::Text::Note("machining_face"));
        }
        (Picks::Face, None) => {}
        (Picks::Holes, _) => {
            ui_kit::text(ui, &text.holes.replace("{count}", &faces.len().to_string()), ui_kit::Text::Note("machining_holes"));
        }
        (Picks::Rounds, _) => {
            ui_kit::text(ui, &tr!("ui.machining.rounds", count = &faces.len().to_string()), ui_kit::Text::Note("machining_rounds"));
        }
        (Picks::Faces, _) => {
            ui_kit::text(ui, &tr!("ui.machining.faces_cut", count = &faces.len().to_string()), ui_kit::Text::Note("machining_faces"));
        }
        (Picks::Edges, _) => {
            ui_kit::text(
                ui,
                &tr!("ui.machining.edges_cut", edges = &edges.len().to_string(), faces = &faces.len().to_string()),
                ui_kit::Text::Note("machining_edges"),
            );
        }
    }
    ui_kit::text(ui, tr!("ui.machining.pick_any_time"), ui_kit::Text::Note("machining_pick_any_time"));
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
    super::kinds::geometry(ui, &mut d.kind);
    picked
}

/// The Passes tab: direction, stock to leave, stepdown, peck and load.
fn passes_tab(ui: &mut egui::Ui, text: &Texts, d: &mut OpDialog, tool: Option<&Tool>) {
    let directions: Vec<&str> = text.directions.iter().map(String::as_str).collect();
    if let Some(saved) = d.direction {
        let mut direction = DIRECTIONS.iter().position(|x| *x == saved).unwrap_or(0);
        if ui_kit::choice_row(ui, &text.direction, "machining_op_direction", &mut direction, &directions).changed() {
            d.direction = DIRECTIONS.get(direction).copied();
        }
    }
    super::kinds::passes(ui, &mut d.kind, tool);
    if let Some(leave) = &mut d.numbers.stock_to_leave {
        length_row(ui, &text.stock_to_leave, leave, 0.0..=100.0);
    }
    // The stepdown: automatic, a number of passes or a pass depth.
    let Some(stepdown) = &mut d.numbers.stepdown else { return };
    let auto_depth = match (&d.kind, tool) {
        (Kind::Adaptive(_), Some(t)) => (2.0 * t.diameter).min(t.flute_length),
        (Kind::Chamfer(c), Some(_)) => c.width,
        (_, Some(t)) => t.cutting.stepdown,
        (_, None) => 1.0,
    };
    let mut mode = STEP_MODES.iter().position(|m| *m == stepdown.mode).unwrap_or(0);
    let modes: Vec<&str> = text.step_modes.iter().map(String::as_str).collect();
    let picked = ui_kit::row(ui, &text.stepdown, |ui| ui_kit::segmented(ui, &mut mode, &modes, ui_kit::Segments::default()));
    if picked && let Some(next) = STEP_MODES.get(mode) {
        // A count or depth not typed yet starts at what the operation cuts now.
        let step = &mut *stepdown;
        step.mode = *next;
        if step.passes == 0 {
            step.passes = d.passes.and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).unwrap_or(1);
        }
        if step.depth == 0.0 {
            step.depth = auto_depth;
        }
    }
    match stepdown.mode {
        StepMode::Auto => {
            let note = match &d.kind {
                Kind::Adaptive(_) => text.step_auto_adaptive.as_str(),
                Kind::Drill(_) => &text.step_auto_drill,
                Kind::Bore(_) => &text.step_auto_bore,
                Kind::Chamfer(_) => tr!("ui.machining.step_auto_chamfer"),
                _ => &text.step_auto,
            };
            ui_kit::text(ui, &note.replace("{depth}", &format!("{auto_depth:.2}")), ui_kit::Text::Note("machining_step_auto"));
            if let Some(peck) = &mut d.numbers.peck {
                length_row(ui, &text.peck, peck, 0.0..=100.0);
            }
        }
        StepMode::Passes => {
            ui_kit::row(ui, &text.pass_count, |ui| {
                numeric::number(ui, &mut stepdown.passes, 1..=solidcraft_feature_machining::operation::MAX_STEP_PASSES, 0.05, "")
            });
        }
        StepMode::Depth => {
            length_row(ui, &text.pass_depth, &mut stepdown.depth, 0.01..=500.0);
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
            p.insert("kind".into(), json!(d.kind.id()));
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
    let faces = d.kind.faces();
    if d.kind.picks() == Picks::Face {
        p.insert("face".into(), json!(faces.first()));
    } else {
        p.insert("faces".into(), json!(faces));
    }
    if d.kind.picks() == Picks::Edges {
        p.insert("edges".into(), json!(d.kind.edges()));
    }
    let own = super::kinds::options(&d.kind);
    if !own.is_empty() {
        p.insert("options".into(), Value::Object(own));
    }
    if let Some(side) = d.side {
        p.insert("side".into(), json!(side));
    }
    if let Some(direction) = d.direction {
        p.insert("direction".into(), json!(direction));
    }
    let n = &d.numbers;
    if let Some(offset) = n.bottom_offset {
        p.insert("bottom_offset".into(), json!(offset));
    }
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
    if let Some(step) = n.stepdown {
        p.insert("stepdown".into(), json!(step));
    }
    let id = if d.op.is_some() { "machining.operation.edit" } else { "machining.operation.add" };
    try_run(app, id, &Value::Object(p)).map(|_| ())
}

/// While the Setup dialog is open: the body, stock and work zero it would make, for the viewport.
pub(super) fn setup_preview(app: &SolveApp) -> Option<(Option<&str>, Layout, [f64; 3], Turn)> {
    let d = app.machining.setup_dialog.as_ref()?;
    let layout = d.array.layout(&d.stock, d.model).ok()?;
    Some((d.body.as_deref(), layout, d.origin.point(&layout.stock, layout.part), d.origin.turn))
}
