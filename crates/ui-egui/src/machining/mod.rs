//! Machining (fork-only): the CAM workspace's ribbon tab, its card, its dialogs and its viewport
//! overlay.
//!
//! The card lists the design's machining project: its setups and each setup's operations. The
//! Setup dialog (modal) and the Operation dialog ([`dialogs`]) edit them, sending nothing until
//! OK; the engine keeps the project and its sidecar file (`crates/engine-machining`). While the
//! card is open the viewport shows the setup's stock box and its work zero. Upstream files only name this module, its state field, the tab, the
//! overlay call and the commands that open the card, so syncing with SolidCraft stays easy.

use serde::Deserialize;
use serde_json::{Value, json};
use solidcraft_feature_machining::tools::Units;
use solidcraft_feature_machining::{
    Array, Bounds, Direction, KIND_IDS, Kind, Layout, Offsets, Operation, ProgramOptions, Side, StepMode, Stepdown, Stock, StockPlace, Tabs, Turn,
    WorkOrigin,
};

use crate::context_menu::Target;
use crate::{SolveApp, ui_kit};

mod body;
mod browser;
mod copies;
mod dialogs;
mod figures;
mod form;
mod kinds;
mod numeric;
mod sim;
mod solid_figures;
mod tools;

pub(crate) use body::{hash_focus, hides, on_visibility};
pub(crate) use browser::{menu_items, menu_valid, rows as browser_rows, run_menu};
pub(crate) use copies::{bounds as copies_bounds, scene as copies_scene};
pub(crate) use figures::{illustration, tip_picture};
pub(crate) use sim::showing as simulating;

/// The ribbon tab's registry name.
pub const TAB: &str = "MACHINING";

/// The ribbon tab's label, the same in every language (fork text is English only).
pub const TAB_LABEL: &str = "Machining";

/// The workspace's id, as the switcher and `workspace::enter` name it.
pub const WORKSPACE: &str = "machining";

/// The switcher's icon for the workspace.
pub const WORKSPACE_ICON: &str = "extrude_cut";

/// Commands the Machining ribbon starts through the card, so they act on the setup and tool the
/// card has chosen (a program calling them gets data and opens nothing).
pub const OPENS_CARD: &[&str] = &[
    "machining.project",
    "machining.tools.list",
    "machining.contour",
    "machining.pocket",
    "machining.adaptive",
    "machining.drill",
    "machining.face",
    "machining.slot",
    "machining.trace",
    "machining.thread",
    "machining.bore",
    "machining.circular",
    "machining.engrave",
    "machining.chamfer",
    "machining.adaptive3d",
    "machining.pocket3d",
    "machining.steep_shallow",
    "machining.flat",
    "machining.parallel",
    "machining.scallop",
    "machining.contour3d",
    "machining.ramp",
    "machining.pencil",
    "machining.spiral",
    "machining.radial",
    "machining.morphed_spiral",
    "machining.project_curves",
    "machining.blend",
    "machining.morph",
    "machining.flow",
    "machining.geodesic",
    "machining.corner",
    "machining.simulate",
    "machining.post",
];

/// The operation editor's tabs, in order.
const EDITOR_TABS: usize = 5;
const TAB_TOOL: usize = 0;
const TAB_GEOMETRY: usize = 1;
const TAB_HEIGHTS: usize = 2;
const TAB_PASSES: usize = 3;
// The last tab, Linking, is what the editor shows past the others.

/// Whether the Machining workspace is the one showing: chosen in the switcher, and not left for
/// Render, Drawing or a plugin workspace some other way.
pub fn active(app: &SolveApp) -> bool {
    app.machining.workspace.is_some()
        && !crate::render_workspace::active(app)
        && !crate::drawing_workspace::active(app)
        && !crate::workspace::sheet_scope(app)
        && crate::plugin_workspaces::active_id(app).is_none()
}

/// Switches to the Machining workspace: the design's model with Machining's own ribbon and card.
/// The design tab that was showing comes back when the workspace is left.
pub(crate) fn enter_workspace(app: &mut SolveApp) {
    if app.machining.workspace.is_none() {
        let previous = if app.ui.tab == TAB { "MODEL".to_string() } else { app.ui.tab.clone() };
        app.machining.workspace = Some(previous);
    }
    app.ui.tab = TAB.to_string();
    app.ui.ribbon_context = None;
    app.machining.open = true;
    refresh(app);
    select_first(app);
}

/// Leaves the Machining workspace, if it was chosen: the design tab it replaced comes back and
/// the card closes.
pub(crate) fn leave_workspace(app: &mut SolveApp) {
    let Some(previous) = app.machining.workspace.take() else { return };
    if app.ui.tab == TAB {
        app.ui.tab = previous;
    }
    close_card(app);
}

/// Closes the card and forgets what it was in the middle of.
fn close_card(app: &mut SolveApp) {
    app.machining.open = false;
    app.machining.sim = None;
    app.machining.setup_dialog = None;
    app.machining.op_dialog = None;
    app.machining.body_pick = None;
    app.machining.confirm_delete = None;
    app.machining.stock_draft = None;
    app.machining.dragging = None;
    app.machining.row_dragging = None;
}

/// Fork-only messages kept in English alone: the translation checks skip them (other languages
/// fall back to English). Machining's own keys, and the fork's compact ribbon labels.
const ENGLISH_ONLY_PREFIXES: &[&str] = &["cmd.machining.", "help.machining.", "ui.machining."];
const ENGLISH_ONLY_KEYS: &[&str] = &["3D", "ACTIONS", "MACHINING", "Machining", "McMaster", "Post", "Setup"];

/// Whether `key` is a fork-only message that has no translations by design.
pub fn english_only(key: &str) -> bool {
    ENGLISH_ONLY_PREFIXES.iter().any(|p| key.starts_with(p)) || ENGLISH_ONLY_KEYS.contains(&key)
}

/// Whether the menu of `target` stays shut here: in the Machining workspace the design's bodies,
/// faces, features and sketches are only picked, so the design tools' menus don't open on them.
/// Machining's own menus, and those of the window (toolbar, views, units), still do.
pub(crate) fn blocks_menu(app: &SolveApp, target: &Target) -> bool {
    active(app)
        && matches!(
            target,
            Target::Viewport
                | Target::Body { .. }
                | Target::Sketch { .. }
                | Target::Plane { .. }
                | Target::Feature { .. }
                | Target::OriginPlane { .. }
                | Target::OriginAxis { .. }
                | Target::OriginPoint { .. }
                | Target::Origin
                | Target::Component { .. }
                | Target::Occurrence { .. }
                | Target::Group { .. }
                | Target::Folder { .. }
                | Target::Joint { .. }
                | Target::JointOrigin { .. }
                | Target::Link { .. }
                | Target::HistoryControls
                | Target::HistoryFolder
                | Target::Timeline { .. }
                | Target::NamedSelection { .. }
                | Target::Canvas { .. }
                | Target::PointCloud { .. }
                | Target::Weld { .. }
                | Target::WeldSymbol { .. }
                | Target::SketchLink { .. }
                | Target::SketchGroup { .. }
                | Target::Note { .. }
                | Target::Annotation { .. }
                | Target::AnnotationPlane { .. }
                | Target::PlaneDimension { .. }
        )
}

/// The card's state, kept on the app.
#[derive(Default)]
pub struct Machining {
    /// The card is showing.
    open: bool,
    /// The last project report, refreshed after each command and when the design changes.
    report: Option<Value>,
    /// The design (session and revision) the report was made for.
    reported_for: Option<(u64, u64)>,
    /// The last refusal, shown in the card until the next command.
    error: Option<String>,
    /// The setup the card edits.
    selected: Option<u32>,
    /// The tool library card.
    tools: tools::ToolsCard,
    /// Metric or imperial tools, as last chosen.
    units: Option<Units>,
    /// The design (session and file) last seen, so a first save or Save As writes the project too.
    seen_file: Option<(u64, Option<String>)>,
    /// The operation the card edits.
    operation: Option<u32>,
    /// The toolpaths the view draws, and the chosen operation's for the summary line.
    paths: Vec<PathView>,
    /// The design (session and revision) and chosen operation `paths` were last checked for;
    /// `None` when the project changed since.
    paths_for: Option<((u64, u64), Option<u32>)>,
    /// What the last post wrote, worded for the card.
    posted: Option<String>,
    /// The simulation being shown, if any.
    sim: Option<sim::SimView>,
    /// The simulation's speed and how the stock is drawn.
    look: sim::Look,
    /// While the Machining workspace is chosen: the design tab to go back to on leaving it.
    workspace: Option<String>,
    /// The Setup dialog, while it is open.
    setup_dialog: Option<dialogs::SetupDialog>,
    /// The Operation dialog, while it is open.
    op_dialog: Option<dialogs::OpDialog>,
    /// The kind of the last new operation, which the next New Operation starts from.
    last_kind: Option<&'static str>,
    /// The setup whose Delete warning is showing.
    confirm_delete: Option<u32>,
    /// The card's page: Setups or Stock.
    card_tab: usize,
    /// The Stock page's stock and copies while they are being typed or dragged, for their setup;
    /// sent when an edit finishes.
    stock_draft: Option<(u32, Stock, Array)>,
    /// New Setup, while it waits for a body.
    body_pick: Option<body::BodyPick>,
    /// The body the view shows alone.
    focus: body::Focus,
    /// The array's copies, for the view.
    copies: copies::Copies,
    /// The operation being dragged in the card's list, to change the order it runs in.
    dragging: Option<u32>,
    /// The operation being dragged in the Browser, likewise.
    row_dragging: Option<u32>,
}

/// A toolpath as the card keeps it: what it was made for, its strokes and its summary.
struct PathView {
    operation: u32,
    /// The design (session and revision) it was made for.
    design: (u64, u64),
    /// What it was made from ([`wanted_paths`]).
    made_of: String,
    /// Each stroke: a rapid move or a cut, and its points.
    strokes: Vec<(bool, Vec<[f64; 3]>)>,
    /// Passes, cut length and minutes; or why there is no toolpath.
    summary: Result<(u64, f64, f64), String>,
    /// Why the parts of an array are too close together for it, if they are.
    too_close: Option<String>,
}

impl Default for PathView {
    fn default() -> Self {
        Self { operation: 0, design: (0, 0), made_of: String::new(), strokes: Vec::new(), summary: Ok((0, 0.0, 0.0)), too_close: None }
    }
}

impl Machining {
    /// The toolpath kept for an operation, if it is one that was needed.
    fn path_of(&self, operation: u32) -> Option<&PathView> {
        self.paths.iter().find(|p| p.operation == operation)
    }

    /// The card is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }
}

/// A setup as the card reads it from the engine's report.
#[derive(Debug, Clone, Deserialize)]
struct SetupView {
    id: u32,
    name: String,
    #[serde(default)]
    body: Option<String>,
    /// The box of the part it cuts.
    #[serde(default)]
    part_box: Option<Bounds>,
    #[serde(default)]
    array: Array,
    stock: Stock,
    /// The body whose box is the stock; `stock` is then that box.
    #[serde(default)]
    stock_body: Option<String>,
    origin: WorkOrigin,
    #[serde(default)]
    program: ProgramOptions,
    #[serde(default)]
    stock_box: Option<Bounds>,
    #[serde(default)]
    origin_point: Option<[f64; 3]>,
    #[serde(default)]
    problem: Option<String>,
    #[serde(default)]
    operations: Vec<Operation>,
}

/// A ribbon command for Machining: runs it and opens the card on the result.
pub(crate) fn start(app: &mut SolveApp, id: &str) {
    // One way in: a Machining command started from elsewhere (the search, a shortcut) switches to
    // the Machining workspace first.
    if !active(app)
        && let Err(e) = crate::workspace::enter(app, WORKSPACE)
    {
        app.set_status(e, true);
        return;
    }
    if id == "machining.tools.list" {
        tools::start(app);
        return;
    }
    app.machining.open = true;
    // A new setup needs its body before anything else is done.
    if app.machining.body_pick.is_some() && id != "machining.project" {
        app.machining.error = Some(tr!(app, "ui.machining.pick_body").to_string());
        return;
    }
    let kind = match id {
        "machining.simulate" | "machining.post" => {
            refresh(app);
            let report = app.machining.report.clone().unwrap_or(Value::Null);
            match chosen(app, &setups(&report)) {
                Some(setup) if id == "machining.post" => post(app, setup.id),
                // A second press hides it again.
                Some(_) if sim::showing(app) => app.machining.sim = None,
                Some(setup) => {
                    app.machining.error = None;
                    sim::run(app, setup.id, None);
                }
                None => need_setup(app),
            }
            return;
        }
        // The ribbon's Setup: a new setup, once it has a body.
        "machining.project" => {
            body::begin_setup(app, None);
            return;
        }
        _ => match KIND_IDS.iter().find(|kind| id.strip_prefix("machining.") == Some(**kind)) {
            Some(kind) => *kind,
            None => {
                run(app, id, &json!({}));
                return;
            }
        },
    };
    app.machining.sim = None;
    dialogs::open_new_operation(app, kind);
}

/// Says what is missing when no setup is chosen: one to choose, or any at all.
fn need_setup(app: &mut SolveApp) {
    let none = setups(app.machining.report.as_ref().unwrap_or(&Value::Null)).is_empty();
    let text = if none { tr!(app, "ui.machining.no_setups") } else { tr!(app, "ui.machining.choose_setup") }.to_string();
    app.machining.error = Some(text);
}

/// Chooses the first setup when none of the project's is chosen.
fn select_first(app: &mut SolveApp) {
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    if !all.iter().any(|s| Some(s.id) == app.machining.selected) {
        app.machining.selected = all.first().map(|s| s.id);
    }
}

/// Removes a setup. When it is the one worked on, the card goes back to how it began: every body
/// showing, nothing chosen.
fn remove_setup(app: &mut SolveApp, id: u32) {
    let worked_on = app.machining.selected == Some(id);
    app.machining.sim = None;
    app.machining.stock_draft = None;
    run(app, "machining.setup.remove", &json!({"setup": id}));
    if worked_on && app.machining.error.is_none() {
        app.machining.selected = None;
        app.machining.operation = None;
        app.machining.posted = None;
        app.session.selection.clear();
    }
}

/// Runs `id` and refreshes the card from the project it reports.
fn run(app: &mut SolveApp, id: &str, params: &Value) {
    match app.session.execute(id, params) {
        Ok(reply) => {
            app.machining.error = None;
            if let Some(setup) = reply.get("setup").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
                app.machining.selected = Some(setup);
            }
            if let Some(op) = reply.get("operation").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
                app.machining.operation = Some(op);
            }
            app.machining.paths_for = None;
            app.machining.posted = None;
            app.machining.report = Some(reply.get("project").cloned().unwrap_or(reply));
            app.machining.reported_for = Some((app.session.uid, app.session.revision));
        }
        Err(e) => {
            let text = plain_error(&e);
            app.set_status(text.clone(), true);
            app.machining.error = Some(text);
            refresh(app);
        }
    }
}

/// Writes the setup's GRBL program beside the design, and says where.
fn post(app: &mut SolveApp, setup: u32) {
    match app.session.execute("machining.post", &json!({"setup": setup})) {
        Ok(reply) => {
            let file = reply.get("file").and_then(Value::as_str).unwrap_or_default();
            let lines = reply.get("lines").and_then(Value::as_u64).unwrap_or(0);
            let minutes = reply.get("minutes").and_then(Value::as_f64).unwrap_or(0.0);
            let changes = reply.get("tool_changes").and_then(Value::as_u64).unwrap_or(0);
            let mut text = tr!(app, "ui.machining.posted", file = file, lines = &lines.to_string(), minutes = &format!("{minutes:.1}")).to_string();
            if changes > 0 {
                text.push(' ');
                text.push_str(&tr!(app, "ui.machining.posted_changes", count = &changes.to_string()));
            }
            let parts = reply.get("parts").and_then(Value::as_u64).unwrap_or(1);
            if parts > 1 {
                text.push(' ');
                text.push_str(&tr!(app, "ui.machining.posted_parts", count = &parts.to_string()));
            }
            app.set_status(text.clone(), false);
            app.machining.error = None;
            app.machining.posted = Some(text);
        }
        Err(e) => {
            let text = plain_error(&e);
            app.set_status(text.clone(), true);
            app.machining.error = Some(text);
            app.machining.posted = None;
        }
    }
}

/// A refusal in the card's words: a parameter refusal without the command id in front.
fn plain_error(e: &solidcraft_engine::EngineError) -> String {
    match e {
        solidcraft_engine::EngineError::BadParams { msg, .. } => msg.clone(),
        other => other.to_string(),
    }
}

/// The machining project saves with the design: edits are written straight away once the design
/// has a file, so only the design's first save (or a Save As to a new file) is left to catch here.
/// Only a project this session has used is written, so a design that never opened Machining gets
/// no project file beside it.
fn save_with_design(app: &mut SolveApp) {
    let now = (app.session.uid, app.session.path.clone());
    if app.machining.seen_file.as_ref() == Some(&now) {
        return;
    }
    let before = app.machining.seen_file.replace(now.clone());
    let same_design = before.is_some_and(|(uid, _)| uid == now.0);
    let used = app.machining.reported_for.is_some_and(|(uid, _)| uid == now.0);
    if same_design && used && now.1.is_some() {
        run(app, "machining.save", &json!({}));
    }
}

/// Reads the project again (after a refusal, or when the design changed).
fn refresh(app: &mut SolveApp) {
    if let Ok(reply) = app.session.execute("machining.project", &json!({})) {
        app.machining.report = Some(reply);
        app.machining.paths_for = None;
    }
    app.machining.reported_for = Some((app.session.uid, app.session.revision));
}

/// The setups in a report; a setup the card can't read is left out.
fn setups(report: &Value) -> Vec<SetupView> {
    report
        .get("setups")
        .and_then(Value::as_array)
        .map(|s| s.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect())
        .unwrap_or_default()
}

/// The card's rows: each setup's name.
#[cfg(test)]
fn setup_names(report: &Value) -> Vec<String> {
    setups(report).into_iter().map(|s| s.name).collect()
}

/// The setup the card edits; none while a new one waits for its body, or after one was removed.
fn chosen(app: &SolveApp, all: &[SetupView]) -> Option<SetupView> {
    let selected = app.machining.selected.filter(|_| app.machining.body_pick.is_none());
    all.iter().find(|s| Some(s.id) == selected).cloned()
}

/// What the card asks the engine to do after drawing.
enum Action {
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
fn mm(v: f64) -> String {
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
    if !app.machining.open {
        if active(app) {
            ensure_paths(app, None);
        }
        body::update(app, ctx, None);
        copies::update(app, ctx, None);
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
        (stock, array, array.layout(&stock, s.part_box))
    });
    let layout = placed.as_ref().and_then(|(_, _, l)| l.as_ref().ok()).copied();
    match dialogs::setup_preview(app).map(|(body, layout, ..)| (body.map(str::to_string), layout)) {
        Some((body, layout)) => copies::update(app, ctx, Some((body.as_deref(), layout))),
        None => copies::update(app, ctx, setup.as_ref().zip(layout).map(|(s, l)| (s.body.as_deref(), l))),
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
    let picking_point = app.machining.setup_dialog.as_ref().is_some_and(|d| d.picking);
    let bodies = body::bodies(app);
    let posted = app.machining.posted.clone();
    let error = app.machining.error.clone();
    let page = app.machining.card_tab.min(PAGE_STOCK);
    let dragging = app.machining.dragging;
    let mut actions: Vec<Action> = Vec::new();
    let mut sim_actions: Vec<sim::SimAction> = Vec::new();
    let sim_text = sim::SimTexts::new(app);
    let sim_view = app.machining.sim.as_ref();
    let look = app.machining.look;
    let closed = ui_kit::Window::new(egui::Id::unique("sc_machining"), "list", TAB_LABEL).show_body(ctx, |ui| {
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
        if picking_point {
            ui_kit::text(ui, &text.origin, ui_kit::Text::Heading("machining_pick_point"));
            ui_kit::text(ui, &text.form.pick_note, ui_kit::Text::Note("machining_pick_point_note"));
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
                            stock_page(ui, &text, s.id, *stock, from, *array, placed.as_ref(), stock_line.as_deref(), s.part_box, &mut actions);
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
                    d.picking = false;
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

/// Where row `from`, dragged with the pointer at `pointer`, would land among the `rows`: its place
/// once it is taken out of the list, `None` where it already is. `mark` draws a line there.
fn drop_place(ui: &egui::Ui, rows: &[egui::Rect], from: usize, pointer: egui::Pos2, mark: bool) -> Option<usize> {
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
fn move_operation(app: &mut SolveApp, op: u32, index: usize) {
    app.machining.sim = None;
    run(app, "machining.operation.move", &json!({"operation": op, "index": index}));
}

/// The setup's stock and copies: the Stock page's draft of them, else the saved ones.
fn drafted(app: &SolveApp, setup: &SetupView) -> (Stock, Array) {
    app.machining.stock_draft.filter(|(id, ..)| *id == setup.id).map_or((setup.stock, setup.array), |(_, stock, array)| (stock, array))
}

/// The body a setup cuts, in a box that only shows it; "Select body" until there is one.
fn body_row(ui: &mut egui::Ui, text: &Texts, body: Option<&str>) {
    let mut shown = body.unwrap_or(&text.select_body).to_string();
    ui.add_enabled_ui(false, |ui| ui_kit::row(ui, &text.body, |ui| ui_kit::text_field_reserving(ui, &mut shown, "", 0.0)));
}

/// A stock taken from a body: the body, the one being cut, and every body there is.
#[derive(Clone, Copy)]
struct BodyStock<'a> {
    of: Option<&'a str>,
    body: Option<&'a str>,
    all: &'a [String],
}

/// The Stock page: how big the block is and where the model sits in it.
#[allow(clippy::too_many_arguments)]
fn stock_page(
    ui: &mut egui::Ui,
    text: &Texts,
    setup: u32,
    stock: Stock,
    from: BodyStock,
    array: Array,
    placed: std::result::Result<&Layout, &solidcraft_feature_machining::MachiningError>,
    size_line: Option<&str>,
    model: Option<Bounds>,
    actions: &mut Vec<Action>,
) {
    ui_kit::text(ui, &text.stock_size_heading, ui_kit::Text::Heading("machining_stock_size"));
    let margin = 0.0..=solidcraft_feature_machining::setup::MAX_MARGIN;
    let size = solidcraft_feature_machining::setup::MIN_STOCK..=solidcraft_feature_machining::setup::MAX_STOCK;
    // Filling needs a stock of a fixed size: another kind keeps the columns and rows it filled.
    let mut send = |next: Stock, commit: bool| {
        let array = match (array, next, placed) {
            (Array::Fill { spacing_x, spacing_y }, Stock::ModelBox | Stock::Offset(_) | Stock::FromModel { .. }, Ok(l)) => {
                Array::Count { columns: l.columns, rows: l.rows, spacing_x, spacing_y }
            }
            (Array::Fill { .. }, Stock::ModelBox | Stock::Offset(_) | Stock::FromModel { .. }, Err(_)) => Array::Single,
            _ => array,
        };
        actions.push(Action::Stock(setup, next, array, commit));
    };
    // Model bounding box.
    if ui.radio(matches!(stock, Stock::ModelBox), text.stock_model_box.as_str()).clicked() && stock != Stock::ModelBox {
        send(Stock::ModelBox, true);
    }
    // The model's box plus six offsets (0 each to start).
    let offsets = stock.offsets().filter(|_| !matches!(stock, Stock::ModelBox));
    if ui.radio(offsets.is_some(), text.stock_offset.as_str()).clicked() && offsets.is_none() {
        send(Stock::Offset(Offsets::default()), true);
    }
    let mut o = offsets.unwrap_or_default();
    let on = offsets.is_some();
    ui.add_enabled_ui(on, |ui| {
        let mut changed = (false, false);
        // One offset for the four sides, or one for each; asked only while offsets are used.
        let mut each = usize::from(!matches!(stock, Stock::FromModel { .. }));
        let modes = [text.form.offset_modes[0].as_str(), text.form.offset_modes[1].as_str()];
        if on && ui_kit::segmented(ui, &mut each, &modes, ui_kit::Segments::default()) {
            changed = (true, true);
        }
        let shared: [(&str, &mut f64); 3] = [
            (&text.form.shared_offsets[0], &mut o.x_minus),
            (&text.form.shared_offsets[1], &mut o.z_plus),
            (&text.form.shared_offsets[2], &mut o.z_minus),
        ];
        for (label, value) in shared.into_iter().filter(|_| each == 0) {
            let (c, commit) = length_row(ui, label, value, margin.clone());
            changed = (changed.0 || c, changed.1 || commit);
        }
        let fields: [(&str, &mut f64); 6] = [
            (&text.offset_names[0], &mut o.x_minus),
            (&text.offset_names[1], &mut o.x_plus),
            (&text.offset_names[2], &mut o.y_minus),
            (&text.offset_names[3], &mut o.y_plus),
            (&text.offset_names[4], &mut o.z_minus),
            (&text.offset_names[5], &mut o.z_plus),
        ];
        for (label, value) in fields.into_iter().filter(|_| each == 1) {
            let (c, commit) = length_row(ui, label, value, margin.clone());
            changed = (changed.0 || c, changed.1 || commit);
        }
        if on {
            let (c, commit) = length_row(ui, &text.form.round, &mut o.round, 0.0..=solidcraft_feature_machining::setup::MAX_ROUND);
            changed = (changed.0 || c, changed.1 || commit);
            ui_kit::text(ui, &text.form.round_note, ui_kit::Text::Note("machining_round_note"));
        }
        if on && (changed.0 || changed.1) {
            let next =
                if each == 1 { Stock::Offset(o) } else { Stock::FromModel { side: o.x_minus, top: o.z_plus, bottom: o.z_minus, round: o.round } };
            send(next, changed.1);
        }
    });
    // A block of a fixed size, with the model centred in it or at its lower-left corner.
    let fixed = match stock {
        Stock::Fixed { x, y, z, place } if from.body.is_none() => Some(([x, y, z], place)),
        _ => None,
    };
    if ui.radio(fixed.is_some(), text.stock_dimensions.as_str()).clicked() && fixed.is_none() {
        // It starts at the size the stock has now, so nothing jumps.
        send(if matches!(stock, Stock::Fixed { .. }) { stock } else { fixed_at(placed.ok(), model) }, true);
    }
    let ([mut x, mut y, mut z], place) = fixed.unwrap_or(([100.0, 100.0, 20.0], StockPlace::Centre));
    ui.add_enabled_ui(fixed.is_some(), |ui| {
        let mut changed = (false, false);
        for (label, value) in [(&text.dims[0], &mut x), (&text.dims[1], &mut y), (&text.dims[2], &mut z)] {
            let (c, commit) = length_row(ui, label, value, size.clone());
            changed = (changed.0 || c, changed.1 || commit);
        }
        let mut next_place = place;
        let mut place_done = false;
        ui.indent("machining_stock_place", |ui| {
            if ui.radio(place == StockPlace::Centre, text.place_centre.as_str()).clicked() {
                next_place = StockPlace::Centre;
            }
            if ui.radio(place == StockPlace::LowerLeft, text.place_lower_left.as_str()).clicked() {
                next_place = StockPlace::LowerLeft;
            }
            let sides = matches!(place, StockPlace::At(_));
            if ui.radio(sides, text.form.place_sides.as_str()).clicked() && !sides {
                next_place = StockPlace::At(place.position());
            }
            if let StockPlace::At(mut at) = place {
                let (changed, done) = form::place_fields(ui, &text.form, &mut at);
                if changed || done {
                    next_place = StockPlace::At(at);
                    place_done = done;
                }
            }
        });
        let placed_changed = next_place != place;
        // A gap being dragged is a draft; a radio button or a side is a finished edit.
        let dragging = matches!((place, next_place), (StockPlace::At(_), StockPlace::At(_))) && !place_done;
        if fixed.is_some() && (changed.0 || changed.1 || placed_changed || place_done) {
            send(Stock::Fixed { x, y, z, place: next_place }, changed.1 || place_done || (placed_changed && !dragging));
        }
    });
    // Another body's box.
    let others: Vec<&str> = from.all.iter().map(String::as_str).filter(|b| Some(*b) != from.of).collect();
    let mut chosen_body = None;
    ui.add_enabled_ui(!others.is_empty(), |ui| {
        if ui.radio(from.body.is_some(), text.form.from_body.as_str()).clicked() && from.body.is_none() {
            chosen_body = others.first().copied();
        }
    });
    if let Some(body) = from.body {
        let mut index = others.iter().position(|b| *b == body).unwrap_or(0);
        if ui_kit::choice_row(ui, &text.form.stock_body, "machining_stock_body", &mut index, &others).changed() {
            chosen_body = others.get(index).copied();
        }
    }
    if let Some(body) = chosen_body {
        actions.push(Action::StockBody(setup, body.to_string()));
    }
    if let Some(line) = size_line {
        ui_kit::text(ui, line, ui_kit::Text::Note("machining_stock_line"));
    }
    if let Err(why) = placed {
        ui_kit::text(ui, &why.to_string(), ui_kit::Text::Error("machining_stock_problem"));
    }
    array_fields(ui, text, setup, stock, array, placed.ok(), model, actions);
}

/// A stock of a fixed size, as big as the stock is now, so nothing jumps.
fn fixed_at(layout: Option<&Layout>, model: Option<Bounds>) -> Stock {
    let [x, y, z] = layout.map(|l| l.stock).or(model).map_or([100.0, 100.0, 20.0], |b| b.size());
    let at_least = |v: f64| v.max(solidcraft_feature_machining::setup::MIN_STOCK);
    Stock::Fixed { x: at_least(x), y: at_least(y), z: at_least(z), place: StockPlace::Centre }
}

/// The gap a new array starts with (mm).
const SPACING: f64 = 10.0;

/// The Stock page's Multipart Array: copies of the part cut from the same stock, either so many
/// columns and rows, which size the stock, or as many as a stock of a given size holds.
#[allow(clippy::too_many_arguments)]
fn array_fields(
    ui: &mut egui::Ui,
    text: &Texts,
    setup: u32,
    stock: Stock,
    array: Array,
    layout: Option<&Layout>,
    model: Option<Bounds>,
    actions: &mut Vec<Action>,
) {
    use solidcraft_feature_machining::array::MAX_PARTS;
    ui_kit::text(ui, &text.array, ui_kit::Text::Heading("machining_array"));
    let mut send = |stock: Stock, array: Array, commit: bool| actions.push(Action::Stock(setup, stock, array, commit));
    let gap = 0.0..=solidcraft_feature_machining::setup::MAX_MARGIN;
    let [mut spacing_x, mut spacing_y] = if array == Array::Single { [SPACING; 2] } else { array.spacing() };
    if ui.radio(array == Array::Single, text.array_modes[0].as_str()).clicked() && array != Array::Single {
        send(stock, Array::Single, true);
    }
    let counting = matches!(array, Array::Count { .. });
    if ui.radio(counting, text.array_modes[1].as_str()).clicked() && !counting {
        let (columns, rows) = match (array, layout) {
            (Array::Fill { .. }, Some(l)) => (l.columns, l.rows),
            _ => (2, 2),
        };
        // The parts size the stock now: a fixed one keeps only what it had above the part.
        let stock = match (stock, model) {
            (Stock::Fixed { z, .. }, Some(m)) => Stock::Offset(Offsets { z_plus: (z - m.size()[2]).max(0.0), ..Offsets::default() }),
            (Stock::Fixed { .. }, None) => Stock::ModelBox,
            _ => stock,
        };
        send(stock, Array::Count { columns, rows, spacing_x, spacing_y }, true);
    }
    if let Array::Count { mut columns, mut rows, .. } = array {
        let mut changed = (false, false);
        ui.indent("machining_array_count", |ui| {
            for (label, value) in [(&text.columns, &mut columns), (&text.rows, &mut rows)] {
                let (c, commit) = ui_kit::row(ui, label, |ui| numeric::number(ui, value, 1..=MAX_PARTS, 0.05, ""));
                changed = (changed.0 || c, changed.1 || commit);
            }
            changed = spacing_rows(ui, text, [&mut spacing_x, &mut spacing_y], &gap, changed);
        });
        if changed.0 || changed.1 {
            send(stock, Array::Count { columns, rows, spacing_x, spacing_y }, changed.1);
        }
        if let Some(l) = layout {
            let [x, y, z] = l.stock.size();
            let line = text.stock_needed.replace("{count}", &l.parts().to_string());
            let line = line.replace("{x}", &mm(x)).replace("{y}", &mm(y)).replace("{z}", &mm(z));
            ui_kit::text(ui, &line, ui_kit::Text::Note("machining_stock_needed"));
        }
    }
    let filling = matches!(array, Array::Fill { .. });
    if ui.radio(filling, text.array_modes[2].as_str()).clicked() && !filling {
        let stock = if matches!(stock, Stock::Fixed { .. }) { stock } else { fixed_at(layout, model) };
        send(stock, Array::Fill { spacing_x, spacing_y }, true);
    }
    if let (Array::Fill { .. }, Stock::Fixed { mut x, mut y, mut z, place }) = (array, stock) {
        let size = solidcraft_feature_machining::setup::MIN_STOCK..=solidcraft_feature_machining::setup::MAX_STOCK;
        let mut changed = (false, false);
        ui.indent("machining_array_fill", |ui| {
            for (label, value) in text.stock_dims.iter().zip([&mut x, &mut y, &mut z]) {
                let (c, commit) = length_row(ui, label, value, size.clone());
                changed = (changed.0 || c, changed.1 || commit);
            }
            changed = spacing_rows(ui, text, [&mut spacing_x, &mut spacing_y], &gap, changed);
        });
        if changed.0 || changed.1 {
            send(Stock::Fixed { x, y, z, place }, Array::Fill { spacing_x, spacing_y }, changed.1);
        }
        if let Some(l) = layout {
            let line = text.parts_fit.replace("{count}", &l.parts().to_string());
            let line = line.replace("{columns}", &l.columns.to_string()).replace("{rows}", &l.rows.to_string());
            ui_kit::text(ui, &line, ui_kit::Text::Note("machining_parts_fit"));
        }
    }
}

/// The gaps between parts; returns `changed` with theirs added (changed, and finished).
fn spacing_rows(
    ui: &mut egui::Ui,
    text: &Texts,
    spacing: [&mut f64; 2],
    range: &std::ops::RangeInclusive<f64>,
    mut changed: (bool, bool),
) -> (bool, bool) {
    for (label, value) in text.spacing.iter().zip(spacing) {
        let (c, commit) = length_row(ui, label, value, range.clone());
        changed = (changed.0 || c, changed.1 || commit);
    }
    changed
}

/// One tab's rows, with ids of their own: a field must not take over the keyboard, or a number half
/// typed, from the field in its place on another tab.
pub(super) fn tab_page(ui: &mut egui::Ui, tab: usize, body: impl FnOnce(&mut egui::Ui)) {
    ui.push_id(("machining_page", tab), body);
}

/// A card's rows, scrolling when they would run past the window's bottom edge. The card's own
/// body only scrolls once it is taller than the whole window, but the card starts lower down.
pub(super) fn scrolling(ui: &mut egui::Ui, id: &str, body: impl FnOnce(&mut egui::Ui)) {
    let t = solidcraft_theme::Tokens::get();
    let room = (ui.ctx().content_rect().bottom() - ui.cursor().top() - t.space_24 * 2.0).max(t.control_height * 4.0);
    egui::ScrollArea::vertical().id_salt(id).max_height(room).auto_shrink([false, true]).show(ui, body);
}

/// The card's words, read once a frame.
struct Texts {
    ok: String,
    cancel: String,
    edit_setup: String,
    edit_operation: String,
    new_operation: String,
    in_setup: String,
    operation_name: String,
    library_empty: String,
    stock_size: String,
    origin_at: String,
    editor_tabs: [String; EDITOR_TABS],
    tool_sizes: String,
    tool_sizes_in: String,
    tool_feeds: String,
    tool_feeds_in: String,
    face_cut: String,
    heights_note: String,
    linking_note: String,
    setups: String,
    setup: String,
    setup_name: String,
    no_setups: String,
    new_setup: String,
    remove_setup: String,
    operations: String,
    no_operations: String,
    origin: String,
    form: form::Words,
    load: String,
    stepdown: String,
    step_modes: [String; 3],
    pass_count: String,
    pass_depth: String,
    step_auto: String,
    step_auto_adaptive: String,
    step_auto_drill: String,
    step_auto_bore: String,
    automatic: String,
    peck: String,
    holes: String,
    remove_operation: String,
    tool: String,
    pick_face: String,
    cut_side: String,
    sides: [String; 3],
    direction: String,
    directions: [String; 2],
    bottom_offset: String,
    stock_to_leave: String,
    clearance: String,
    tabs: String,
    tab_width: String,
    tab_height: String,
    post: String,
    page_setups: String,
    page_stock: String,
    new_operation_button: String,
    drag_note: String,
    stock_size_heading: String,
    stock_model_box: String,
    stock_offset: String,
    stock_dimensions: String,
    offset_names: [String; 6],
    dims: [String; 3],
    place_centre: String,
    place_lower_left: String,
    operation_type: String,
    body: String,
    select_body: String,
    pick_body: String,
    choose_setup: String,
    array: String,
    array_modes: [String; 3],
    columns: String,
    rows: String,
    spacing: [String; 2],
    stock_dims: [String; 3],
    stock_needed: String,
    parts_fit: String,
}

impl Texts {
    fn new(app: &SolveApp) -> Self {
        Texts {
            ok: tr!(app, "ui.heading_ok").to_string(),
            cancel: tr!(app, "ui.cancel").to_string(),
            edit_setup: tr!(app, "cmd.machining.setup.edit").to_string(),
            edit_operation: tr!(app, "cmd.machining.operation.edit").to_string(),
            new_operation: tr!(app, "ui.machining.new_operation", kind = "{kind}").to_string(),
            in_setup: tr!(app, "ui.machining.in_setup", setup = "{setup}").to_string(),
            operation_name: tr!(app, "ui.machining.operation_name").to_string(),
            library_empty: tr!(app, "ui.machining.library_empty").to_string(),
            stock_size: tr!(app, "ui.machining.stock_size", x = "{x}", y = "{y}", z = "{z}").to_string(),
            origin_at: tr!(app, "ui.machining.origin_at", x = "{x}", y = "{y}", z = "{z}").to_string(),
            setups: tr!(app, "ui.machining.setups").to_string(),
            setup: tr!(app, "ui.machining.setup").to_string(),
            setup_name: tr!(app, "ui.machining.setup_name").to_string(),
            no_setups: tr!(app, "ui.machining.no_setups").to_string(),
            editor_tabs: [
                tr!(app, "ui.machining.tab_tool").to_string(),
                tr!(app, "ui.machining.tab_geometry").to_string(),
                tr!(app, "ui.machining.tab_heights").to_string(),
                tr!(app, "ui.machining.tab_passes").to_string(),
                tr!(app, "ui.machining.tab_linking").to_string(),
            ],
            tool_sizes: tr!(app, "ui.machining.tool_sizes", diameter = "{diameter}", flutes = "{flutes}", flute = "{flute}").to_string(),
            tool_sizes_in: tr!(app, "ui.machining.tool_sizes_in", diameter = "{diameter}", flutes = "{flutes}", flute = "{flute}").to_string(),
            tool_feeds: tr!(app, "ui.machining.tool_feeds", rpm = "{rpm}", feed = "{feed}", plunge = "{plunge}").to_string(),
            tool_feeds_in: tr!(app, "ui.machining.tool_feeds_in", rpm = "{rpm}", feed = "{feed}", plunge = "{plunge}").to_string(),
            face_cut: tr!(app, "ui.machining.face_cut", face = "{face}", body = "{body}").to_string(),
            heights_note: tr!(app, "ui.machining.heights_note").to_string(),
            linking_note: tr!(app, "ui.machining.linking_note").to_string(),
            new_setup: tr!(app, "cmd.machining.setup.add").to_string(),
            remove_setup: tr!(app, "cmd.machining.setup.remove").to_string(),
            operations: tr!(app, "ui.machining.operations").to_string(),
            no_operations: tr!(app, "ui.machining.no_operations").to_string(),
            origin: tr!(app, "ui.machining.work_origin").to_string(),
            form: form::Words::new(app),
            load: tr!(app, "ui.machining.load").to_string(),
            stepdown: tr!(app, "ui.machining.stepdown").to_string(),
            step_modes: [
                tr!(app, "ui.machining.step_auto").to_string(),
                tr!(app, "ui.machining.step_passes").to_string(),
                tr!(app, "ui.machining.step_depth").to_string(),
            ],
            pass_count: tr!(app, "ui.machining.pass_count").to_string(),
            pass_depth: tr!(app, "ui.machining.pass_depth").to_string(),
            step_auto: tr!(app, "ui.machining.step_auto_note", depth = "{depth}").to_string(),
            step_auto_adaptive: tr!(app, "ui.machining.step_auto_adaptive", depth = "{depth}").to_string(),
            step_auto_drill: tr!(app, "ui.machining.step_auto_drill", depth = "{depth}").to_string(),
            step_auto_bore: tr!(app, "ui.machining.step_auto_bore", depth = "{depth}").to_string(),
            automatic: tr!(app, "ui.machining.automatic_note").to_string(),
            peck: tr!(app, "ui.machining.peck").to_string(),
            holes: tr!(app, "ui.machining.holes", count = "{count}").to_string(),
            remove_operation: tr!(app, "cmd.machining.operation.remove").to_string(),
            tool: tr!(app, "ui.machining.tool").to_string(),
            pick_face: tr!(app, "ui.machining.pick_face").to_string(),
            cut_side: tr!(app, "ui.machining.cut_side").to_string(),
            sides: [
                tr!(app, "ui.machining.outside").to_string(),
                tr!(app, "ui.machining.inside").to_string(),
                tr!(app, "ui.machining.on_line").to_string(),
            ],
            direction: tr!(app, "ui.machining.direction").to_string(),
            directions: [tr!(app, "ui.machining.climb").to_string(), tr!(app, "ui.machining.conventional").to_string()],
            bottom_offset: tr!(app, "ui.machining.bottom_offset").to_string(),
            stock_to_leave: tr!(app, "ui.machining.stock_to_leave").to_string(),
            clearance: tr!(app, "ui.machining.clearance").to_string(),
            tabs: tr!(app, "ui.machining.tabs").to_string(),
            tab_width: tr!(app, "ui.machining.tab_width").to_string(),
            tab_height: tr!(app, "ui.machining.tab_height").to_string(),
            post: tr!(app, "cmd.machining.post").to_string(),
            page_setups: tr!(app, "ui.machining.page_setups").to_string(),
            page_stock: tr!(app, "ui.machining.page_stock").to_string(),
            new_operation_button: tr!(app, "cmd.machining.operation.add").to_string(),
            drag_note: tr!(app, "ui.machining.drag_note").to_string(),
            stock_size_heading: tr!(app, "ui.machining.stock_size_heading").to_string(),
            stock_model_box: tr!(app, "ui.machining.stock_model_box").to_string(),
            stock_offset: tr!(app, "ui.machining.stock_offset").to_string(),
            stock_dimensions: tr!(app, "ui.machining.stock_dimensions").to_string(),
            offset_names: [
                tr!(app, "ui.machining.offset_x_minus").to_string(),
                tr!(app, "ui.machining.offset_x_plus").to_string(),
                tr!(app, "ui.machining.offset_y_minus").to_string(),
                tr!(app, "ui.machining.offset_y_plus").to_string(),
                tr!(app, "ui.machining.offset_z_minus").to_string(),
                tr!(app, "ui.machining.offset_z_plus").to_string(),
            ],
            dims: [
                tr!(app, "ui.machining.dim_x").to_string(),
                tr!(app, "ui.machining.dim_y").to_string(),
                tr!(app, "ui.machining.dim_z").to_string(),
            ],
            place_centre: tr!(app, "ui.machining.place_centre").to_string(),
            place_lower_left: tr!(app, "ui.machining.place_lower_left").to_string(),
            operation_type: tr!(app, "ui.machining.operation_type").to_string(),
            body: tr!(app, "ui.machining.body").to_string(),
            select_body: tr!(app, "ui.machining.select_body").to_string(),
            pick_body: tr!(app, "ui.machining.pick_body").to_string(),
            choose_setup: tr!(app, "ui.machining.choose_setup").to_string(),
            array: tr!(app, "ui.machining.array").to_string(),
            array_modes: [
                tr!(app, "ui.machining.array_single").to_string(),
                tr!(app, "ui.machining.array_count").to_string(),
                tr!(app, "ui.machining.array_fill").to_string(),
            ],
            columns: tr!(app, "ui.machining.array_columns").to_string(),
            rows: tr!(app, "ui.machining.array_rows").to_string(),
            spacing: [tr!(app, "ui.machining.spacing_x").to_string(), tr!(app, "ui.machining.spacing_y").to_string()],
            stock_dims: [
                tr!(app, "ui.machining.stock_x").to_string(),
                tr!(app, "ui.machining.stock_y").to_string(),
                tr!(app, "ui.machining.stock_z").to_string(),
            ],
            stock_needed: tr!(app, "ui.machining.stock_needed", count = "{count}", x = "{x}", y = "{y}", z = "{z}").to_string(),
            parts_fit: tr!(app, "ui.machining.parts_fit", count = "{count}", columns = "{columns}", rows = "{rows}").to_string(),
        }
    }
}

/// A length row: drags change the draft, a finished edit sends it.
fn length_row(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>) -> (bool, bool) {
    ui_kit::row(ui, label, |ui| numeric::length(ui, value, 2, range, 0.1))
}

/// The sides and directions in the order the card lists them.
const SIDES: [Side; 3] = [Side::Outside, Side::Inside, Side::On];
const DIRECTIONS: [Direction; 2] = [Direction::Climb, Direction::Conventional];

/// The operation the card edits: the chosen one in this setup, else the setup's first.
fn chosen_operation(app: &SolveApp, setup: &SetupView) -> Option<Operation> {
    let wanted = app.machining.operation;
    setup.operations.iter().find(|o| Some(o.id) == wanted).or_else(|| setup.operations.first()).cloned()
}

/// Makes the toolpaths the view draws (every operation whose eye is open) and `chosen`'s, for the
/// card's summary. One whose operation, setup and design are as they were is kept.
fn ensure_paths(app: &mut SolveApp, chosen: Option<u32>) {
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
fn wanted_paths(report: &Value, chosen: Option<u32>) -> Vec<(u32, String)> {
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
fn show_path(app: &mut SolveApp, operation: u32, visible: bool) {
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
fn read_path(reply: &Value) -> PathView {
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

/// The stepdown choices, in the order the card offers them.
const STEP_MODES: [StepMode; 3] = [StepMode::Auto, StepMode::Passes, StepMode::Depth];

/// An operation's lengths as the card edits them; each `None` is a value its kind doesn't have.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Numbers {
    bottom_offset: Option<f64>,
    stock_to_leave: Option<f64>,
    clearance: f64,
    tabs: Option<Tabs>,
    peck: Option<f64>,
    /// Adaptive clearing: the load width (0 = automatic).
    load: Option<f64>,
    stepdown: Option<Stepdown>,
}

/// An operation's side, direction and lengths, each where its kind has one. What only some kinds
/// have is in [`kinds`].
fn settings(kind: &Kind) -> (Option<Side>, Option<Direction>, Numbers) {
    let n = |bottom_offset: Option<f64>, stock_to_leave: Option<f64>| Numbers {
        bottom_offset,
        stock_to_leave,
        clearance: kind.clearance(),
        stepdown: kind.stepdown(),
        ..Numbers::default()
    };
    match kind {
        Kind::Contour(c) => (Some(c.side), Some(c.direction), Numbers { tabs: Some(c.tabs), ..n(Some(c.bottom_offset), Some(c.stock_to_leave)) }),
        Kind::Pocket(p) => (None, Some(p.direction), n(Some(p.bottom_offset), Some(p.stock_to_leave))),
        Kind::Drill(d) => (None, Some(d.direction), Numbers { peck: Some(d.peck), ..n(Some(d.bottom_offset), None) }),
        Kind::Adaptive(a) => (None, Some(a.direction), Numbers { load: Some(a.load), ..n(Some(a.bottom_offset), Some(a.stock_to_leave)) }),
        Kind::Face(f) => (None, Some(f.direction), n(Some(f.bottom_offset), None)),
        Kind::Slot(s) => (None, Some(s.direction), n(Some(s.bottom_offset), None)),
        Kind::Trace(t) => (Some(t.side), Some(t.direction), n(None, None)),
        Kind::Thread(t) => (None, Some(t.direction), n(Some(t.bottom_offset), None)),
        Kind::Bore(b) => (None, Some(b.direction), n(Some(b.bottom_offset), Some(b.stock_to_leave))),
        Kind::Circular(c) => (None, Some(c.direction), n(Some(c.bottom_offset), Some(c.stock_to_leave))),
        Kind::Engrave(_) => (None, None, n(None, None)),
        Kind::Chamfer(c) => (None, Some(c.direction), n(None, None)),
        Kind::Surface(x) => {
            use solidcraft_feature_machining::Strategy;
            // These run as they are picked or lie, whichever way that is.
            let either = matches!(x.strategy, Strategy::Pencil | Strategy::Project | Strategy::Blend | Strategy::Morph | Strategy::Flow);
            (None, (!either).then_some(x.direction), n(Some(x.bottom_offset), Some(x.stock_to_leave)))
        }
    }
}

/// The colour of the part a setup cuts: its body's, else the first body shown.
fn part_colour(app: &SolveApp, setup: &SetupView) -> egui::Color32 {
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
    let t = solidcraft_theme::Tokens::get();
    if !app.machining.open {
        if active(app) {
            draw_paths(app, painter, proj, &t);
        }
        return;
    }
    let look = app.machining.look;
    // The Setup dialog's stock and zero, before OK.
    if let Some((_, layout, origin, turn)) = dialogs::setup_preview(app) {
        let stock = layout.stock;
        sim::paint_box(look, &stock, painter, proj);
        draw_zero(painter, proj, &stock, origin, turn, &t);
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
    let Some(stock) = array.layout(&stock, setup.part_box).ok().map(|l| l.stock).or(setup.stock_box) else {
        return;
    };
    let origin = Some(setup.origin.point(&stock, setup.part_box));
    let simulated = app.machining.sim.as_ref().filter(|s| s.setup == setup.id);
    if let Some(sim) = simulated {
        sim::paint(sim, look, part_colour(app, &setup), painter, proj);
        sim::paint_edges(look, &stock, painter, proj);
    } else {
        sim::paint_box(look, &stock, painter, proj);
    }
    // A simulation shows the cut stock instead.
    if simulated.is_none() {
        draw_paths(app, painter, proj, &t);
    }
    if let Some(o) = origin {
        draw_zero(painter, proj, &stock, o, setup.origin.turn, &t);
    }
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

/// The work zero's axes, sized to the stock.
fn draw_zero(painter: &egui::Painter, proj: &crate::viewport::Proj, stock: &Bounds, o: [f64; 3], turn: Turn, t: &solidcraft_theme::Tokens) {
    let size = stock.size();
    let reach = (size[0].max(size[1]).max(size[2]) * 0.2).clamp(5.0, 100.0);
    let Some(at) = proj.on_screen_at(o) else {
        return;
    };
    let [x, y] = turn.axes().map(|[x, y]| [x * reach, y * reach, 0.0]);
    for (axis, colour) in [(x, t.axis_x), (y, t.axis_y), ([0.0, 0.0, reach], t.axis_z)] {
        if let Some(tip) = proj.on_screen_at([o[0] + axis[0], o[1] + axis[1], o[2] + axis[2]]) {
            painter.line_segment([at, tip], egui::Stroke::new(2.0, colour));
        }
    }
    painter.circle_filled(at, 3.5, t.accent);
}

#[cfg(test)]
mod tests;
