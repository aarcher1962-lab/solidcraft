//! Machining's two dialogs: the Setup dialog (modal) and the Operation dialog. Each edits a copy;
//! OK sends it to the engine in one go and Cancel drops it, so nothing changes until OK.
//!
//! The Operation dialog is not modal: faces are picked in the design while it is open.

use serde_json::{Map, Value, json};
use solidcraft_engine::Sel;
use solidcraft_feature_machining::project::default_setup_name;
use solidcraft_feature_machining::tools::{Tool, Units};
use solidcraft_feature_machining::{
    Array, Bounds, Direction, EdgeRef, FaceRef, KIND_IDS, Kind, Layout, Linking, Picks, ProgramOptions, Side, StepMode, Stock, Strategy, Surfacing,
    WorkOrigin,
};

use super::tab_spots::{self, Placing};
use super::{
    Action, BodyStock, DIRECTIONS, EDITOR_TABS, Numbers, SIDES, STEP_MODES, SetupView, TAB_GEOMETRY, TAB_HEIGHTS, TAB_PASSES, TAB_SHAPES, TAB_TOOL,
    Texts, chosen, chosen_operation, form, length_row, mm, numeric, plain_error, refresh, settings, setups, stock_page, tools,
};
use crate::{SolveApp, ui_kit};

mod operation;
mod setup;
use operation::show_operation;
pub(super) use operation::{open_new_operation, open_operation};
use setup::show_setup;
pub(super) use setup::{open_new_setup, open_setup, picking_corner, setup_preview};

/// The Setup dialog's tabs; the third is Post Process.
const TAB_SETUP: usize = 0;
const TAB_STOCK: usize = 1;

/// What the Setup dialog is waiting for in the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Picking {
    /// A corner of the stock box.
    Corner,
    /// A corner of the part.
    Point,
}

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
    /// Put aside while the work zero is picked in the view.
    pub(super) picking: Option<Picking>,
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
    /// The operation's own copy of its tool, which it cuts with whatever became of the library's.
    own_tool: Option<Tool>,
    /// That copy is the tool chosen, not the library's of the same number.
    own: bool,
    name: String,
    side: Option<Side>,
    direction: Option<Direction>,
    numbers: Numbers,
    /// How it moves between its cuts.
    linking: Linking,
    /// The system of the tools listed.
    units: Units,
    /// What was picked in the design when last looked at: a change is taken up at once.
    seen: Vec<Sel>,
    /// Also cuts what is like the faces picked: on the same plane, or as wide a hole.
    alike: bool,
    /// The faces and edges shown as picked in the design: all it cuts.
    shown: (Vec<FaceRef>, Vec<EdgeRef>),
    /// The toolpath's pass count when the dialog opened, to start a pass count from.
    passes: Option<u64>,
    tab: usize,
    error: Option<String>,
    /// While holding tabs are placed by hand: the outlines they go on.
    pub(super) placing: Option<Placing>,
}

/// Runs `id`; on success the card shows the project it reports and its new setup or operation.
pub(super) fn try_run(app: &mut SolveApp, id: &str, params: &Value) -> Result<Value, String> {
    let reply = app.session.execute(id, params).map_err(|e| plain_error(&e))?;
    if let Some(setup) = reply.get("setup").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
        app.machining.selected = Some(setup);
    }
    if let Some(op) = reply.get("operation").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
        app.machining.operation = Some(op);
    }
    app.machining.error = None;
    app.machining.paths_for = None;
    app.machining.posted = None;
    app.machining.sim = None;
    app.machining.report = Some(reply.get("project").cloned().unwrap_or_else(|| reply.clone()));
    app.machining.reported_for = Some((app.session.uid, app.session.revision));
    Ok(reply)
}

/// Every body with its box.
fn measured(app: &mut SolveApp) -> Vec<(String, Option<Bounds>)> {
    super::body::bodies(app).into_iter().map(|b| (b.clone(), super::body::measure(app, &b))).collect()
}

/// A modal card with the kit's header and OK/Cancel footer, dragged about by its title bar.
/// Returns whether it was closed (its close button or Esc), the footer's action, and where the view
/// outside it was clicked.
fn modal(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    ok: &str,
    cancel: &str,
    valid: bool,
    body: impl FnOnce(&mut egui::Ui),
) -> (bool, ui_kit::Action, Option<egui::Pos2>) {
    let t = solidcraft_theme::Tokens::get();
    let window = ui_kit::Window::new(id, "list", title).fields().actions(ok, cancel, None);
    let frame = ui_kit::Container::new(ctx, ui_kit::Surface::Window).frame(ctx, t.dialog_body, crate::frame::Side::Right).inner_margin(0.0);
    let width = (t.form_card_width * 1.5).min(ctx.content_rect().width()) - frame.total_margin().sum().x;
    // How far it has been dragged from the middle of the window.
    let moved = id.with("moved");
    let offset: egui::Vec2 = ctx.data(|d| d.get_temp(moved)).unwrap_or_default();
    let mut dragged = egui::Vec2::ZERO;
    let shown = ui_kit::Container::new(ctx, ui_kit::Surface::Window)
        .modal(id)
        .offset(offset)
        .backdrop_color(t.tab_on_fill_dark.gamma_multiply(0.35))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width.max(0.0));
            let corner = ui.cursor().min;
            let result = window.content(ui, valid, body, |_| {});
            // The title bar, short of its close button.
            let bar = egui::vec2((width - t.form_close_size - t.space_8 * 2.0).max(0.0), t.form_header_height);
            let title = ui.interact(egui::Rect::from_min_size(corner, bar), id.with("title"), egui::Sense::drag());
            crate::scenario::publish_target("dialog:title", title.rect);
            dragged = title.drag_delta();
            title.on_hover_cursor(egui::CursorIcon::Move);
            ui_kit::Container::finish_content(ui, frame);
            result
        });
    crate::scenario::publish_rect("dialog:window", shown.response.rect);
    if dragged != egui::Vec2::ZERO {
        // Never past the window's edges, so the title bar stays in reach.
        let room = ((ctx.content_rect().size() - shown.response.rect.size()) / 2.0).max(egui::Vec2::ZERO);
        ctx.data_mut(|d| d.insert_temp(moved, (offset + dragged).clamp(-room, room)));
        ctx.request_repaint();
    }
    let outside = shown.backdrop_response.clicked().then(|| shown.backdrop_response.interact_pointer_pos()).flatten();
    let (close, action) = shown.inner;
    // A click outside means the view, not Cancel: near misses must not lose what was typed.
    let closed = !shown.backdrop_response.clicked() && shown.should_close();
    (close || closed, action, outside)
}

/// Draws whichever dialog is open.
pub(super) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    show_setup(app, ctx);
    show_operation(app, ctx);
}
