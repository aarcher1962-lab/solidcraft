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
    Array, Bounds, Direction, KIND_IDS, Kind, Layout, Offsets, Operation, ProgramOptions, Side, StepMode, Stepdown, Stock, StockPlace, TabShape,
    Tabs, WorkOrigin,
};

use crate::context_menu::Target;
use crate::{SolveApp, ui_kit};

mod body;
mod browser;
mod card;
mod copies;
mod corners;
mod cutter;
mod dialogs;
mod figures;
mod form;
mod kinds;
mod numeric;
mod paths;
mod sim;
mod solid_figures;
mod stock;
mod tab_spots;
mod texts;
mod tools;

pub(crate) use body::{hash_focus, hides, on_visibility};
pub(crate) use browser::{menu_items, menu_valid, rows as browser_rows, run_menu};
pub use card::show;
pub(crate) use copies::{bounds as copies_bounds, scene as copies_scene};
pub(crate) use figures::{illustration, tip_picture};
pub(crate) use paths::paint;
pub(crate) use sim::showing as simulating;

use card::{Action, body_row, drop_place, mm, move_operation};
use paths::{ensure_paths, show_path, show_setup};
use stock::{BodyStock, drafted, stock_page};
use texts::Texts;

/// The ribbon tab's registry name.
pub const TAB: &str = solidcraft_engine::ribbon::MACHINING_TAB;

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
    // Whichever of its tabs was showing, a design tab ticked here included.
    if app.ui.tab == TAB || crate::workspace::choosable_tabs().any(|t| t == app.ui.tab) {
        app.ui.tab = previous;
    }
    close_card(app);
}

/// The tabs the ribbon's + lists in the workspace showing: the design's, after Machining's own
/// while that is the workspace.
pub(crate) fn choosable_tabs(app: &SolveApp) -> Vec<&'static str> {
    active(app).then_some(TAB).into_iter().chain(crate::workspace::choosable_tabs()).collect()
}

/// Whether `tab` shows in the Machining workspace: its own always, a design tab once ticked here.
/// What the Design workspace shows is its own choice (`hidden_toolbar_tabs`).
pub(crate) fn tab_turned_on(app: &SolveApp, tab: &str) -> bool {
    tab == TAB || app.preferences.machining_tabs.iter().any(|t| t == tab)
}

/// Shows or hides a design tab in the Machining workspace, kept with the preferences.
pub(crate) fn set_tab_shown(app: &mut SolveApp, tab: &str, shown: bool) {
    if !crate::workspace::choosable_tabs().any(|t| t == tab) {
        return;
    }
    app.preferences.machining_tabs.retain(|t| t != tab);
    if shown {
        app.preferences.machining_tabs.push(tab.to_string());
    }
}

/// The Machining workspace's tab row: its own tab, the design tabs ticked here in the person's
/// order, and the tab of a sketch or assembly being worked on, which has its Finish.
pub(crate) fn shown_tabs(app: &SolveApp) -> Vec<&'static str> {
    let order = &app.toolbar_custom.tab_order;
    let mut tabs: Vec<&'static str> = crate::workspace::choosable_tabs().filter(|t| tab_turned_on(app, t)).collect();
    tabs.sort_by_key(|tab| order.iter().position(|t| t == tab).unwrap_or(order.len()));
    tabs.insert(0, TAB);
    tabs.extend(crate::environment::open(app).map(|env| env.tab()));
    tabs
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
    /// How far the simulated cutter has turned (radians).
    spin: f64,
    /// The array's copies, for the view.
    copies: copies::Copies,
    /// The operation being dragged in the card's list, to change the order it runs in.
    dragging: Option<u32>,
    /// The operation being dragged in the Browser, likewise.
    row_dragging: Option<u32>,
    /// The setup whose Browser row the pointer is over, which the view shows meanwhile; and the
    /// one found so far this frame.
    hovered: Option<u32>,
    hovering: Option<u32>,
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
    hidden: bool,
    #[serde(default)]
    operations: Vec<Operation>,
}

impl SetupView {
    /// The box of the part in the setup's own coordinates.
    fn part_as_set_up(&self) -> Option<Bounds> {
        self.part_box.map(|p| p.turned_over(self.origin.flip))
    }

    /// The parts in `stock`, in the setup's own coordinates.
    fn layout(&self, stock: &Stock, array: &Array) -> solidcraft_feature_machining::Result<solidcraft_feature_machining::Layout> {
        array.layout(stock, self.part_as_set_up())
    }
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

/// The setup shown for as long as the pointer is over its row in the Browser: not while a dialog, a
/// pick or a simulation has the view.
fn hovered(app: &SolveApp, all: &[SetupView]) -> Option<SetupView> {
    let m = &app.machining;
    let busy = m.setup_dialog.is_some() || m.op_dialog.is_some() || m.body_pick.is_some() || m.row_dragging.is_some() || m.sim.is_some();
    all.iter().find(|s| !busy && active(app) && Some(s.id) == m.hovered && !s.hidden).cloned()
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

/// A length row: drags change the draft, a finished edit sends it.
fn length_row(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>) -> (bool, bool) {
    ui_kit::row(ui, label, |ui| numeric::length(ui, value, 2, range, 0.1))
}

/// The sides and directions in the order the card lists them.
const SIDES: [Side; 3] = [Side::Outside, Side::Inside, Side::On];
const DIRECTIONS: [Direction; 2] = [Direction::Climb, Direction::Conventional];
const TAB_SHAPES: [TabShape; 2] = [TabShape::Rectangular, TabShape::Triangular];

/// The operation the card edits: the chosen one in this setup, else the setup's first.
fn chosen_operation(app: &SolveApp, setup: &SetupView) -> Option<Operation> {
    let wanted = app.machining.operation;
    setup.operations.iter().find(|o| Some(o.id) == wanted).or_else(|| setup.operations.first()).cloned()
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

#[cfg(test)]
mod tests;
