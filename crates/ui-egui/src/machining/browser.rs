//! Machining's rows at the top of the Browser, above the design's, shown only in the Machining workspace: a
//! "Machining" heading, each setup under it and each setup's operations under the setup, in the
//! order they run. The rows read the engine's project (kept with the design and in its sidecar
//! file), so leaving the workspace hides them and coming back shows them again unchanged.
//!
//! Dragging an operation up or down its setup's rows changes the order it runs in, as in the card.
//! Under each operation is the tool it cuts with.
//! Each operation's eye shows or hides its toolpath in the view, as a body's does the body, and a
//! setup's its stock and all its toolpaths. While the pointer is over a setup, the view shows it.
//! Right-clicking a setup, an operation or its tool opens its menu ([`menu_items`], run by [`run_menu`]).

use egui::Pos2;
use serde_json::{Value, json};
use solidcraft_feature_machining::{Kind, Strategy};

use super::{SetupView, dialogs, refresh, setups, sim, tools};
use crate::SolveApp;
use crate::browser::{Row, Spec, is_open, node_row, toggle};
use crate::context_menu::Target;
use crate::ui_kit::Item;
use crate::ui_kit::browser::Rows;

/// The heading row's tree key.
const HEADING: &str = "machining";

/// The drag class of operation rows: no other Browser row takes it.
const DRAG: u32 = 0x4d43;

/// Menu item ids.
const EDIT_SETUP: &str = "ui.machiningEditSetup";
const NEW_OPERATION: &str = "ui.machiningNewOperation";
const SIMULATE_SETUP: &str = "ui.machiningSimulateSetup";
const DELETE_SETUP: &str = "ui.machiningDeleteSetup";
const EDIT_OPERATION: &str = "ui.machiningEditOperation";
const SHOW_OPERATION: &str = "ui.machiningShowOperation";
const SHOW_SETUP: &str = "ui.machiningShowSetup";
const EDIT_TOOL: &str = "ui.machiningEditTool";
const DELETE_OPERATION: &str = "ui.machiningDeleteOperation";

/// The icon of an operation's row: its ribbon command's.
fn kind_icon(kind: &Kind) -> &'static str {
    match kind {
        Kind::Contour(_) => "offset",
        Kind::Pocket(_) => "extrude_cut",
        Kind::Adaptive(_) => "coil",
        Kind::Drill(_) => "hole",
        Kind::Face(_) => "offset_face",
        Kind::Slot(_) => "slot",
        Kind::Trace(_) => "trace",
        Kind::Thread(_) => "thread",
        Kind::Bore(_) => "helix",
        Kind::Circular(_) => "circle",
        Kind::Engrave(_) => "text",
        Kind::Chamfer(_) => "chamfer",
        Kind::Surface(x) => match x.strategy {
            Strategy::Adaptive3d => "boundary_fill",
            Strategy::Pocket3d => "shell",
            Strategy::SteepShallow => "draft",
            Strategy::Flat => "plane",
            Strategy::Parallel => "drawing_hatch",
            Strategy::Scallop => "offset_surface",
            Strategy::Contour3d => "iso_curve",
            Strategy::Ramp => "wedge",
            Strategy::Pencil => "fillet",
            Strategy::Spiral => "equation_curve",
            Strategy::Radial => "pattern_circ",
            Strategy::MorphedSpiral => "ellipse",
            Strategy::Project => "project",
            Strategy::Blend => "blend",
            Strategy::Morph => "morph",
            Strategy::Flow => "iso_analysis",
            Strategy::Geodesic => "sphere",
            Strategy::Corner => "corner_join",
        },
    }
}

/// Draws the Machining rows. Returns the menu a right-click asked for.
pub(crate) fn rows(app: &mut SolveApp, rows: &mut Rows<'_>) -> Option<(Pos2, Target)> {
    if !super::active(app) {
        return None;
    }
    if app.machining.reported_for != Some((app.session.uid, app.session.revision)) {
        refresh(app);
    }
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    let mut menu = None;
    let heading = tr!(app, "Machining").to_string();
    let open = is_open(app, HEADING, true);
    let r = node_row(
        rows,
        Spec { key: HEADING, ..Default::default() },
        Row { depth: 0, fold: Some(open), icon: "folder", label: &heading, ..Default::default() },
    );
    if r.fold || r.clicked {
        toggle(app, HEADING, true);
    }
    if !open {
        return None;
    }
    let chosen_setup = super::chosen(app, &all).map(|s| s.id);
    let chosen_op = app.machining.operation;
    for setup in &all {
        let key = format!("machining:setup:{}", setup.id);
        let open = is_open(app, &key, true);
        let fold = (!setup.operations.is_empty()).then_some(open);
        let r = node_row(
            rows,
            Spec { key: &key, ..Default::default() },
            Row {
                depth: 1,
                fold,
                eye: Some(!setup.hidden),
                icon: "list",
                label: &setup.name,
                name: true,
                selected: chosen_setup == Some(setup.id),
                dim: setup.hidden,
                ..Default::default()
            },
        );
        if r.fold {
            toggle(app, &key, true);
        }
        if r.clicked || r.double {
            select_setup(app, setup.id);
        }
        if r.double {
            dialogs::open_setup(app, setup.id);
        }
        if let Some(p) = r.secondary {
            menu = Some((p, Target::MachiningSetup { id: setup.id }));
        }
        if r.eye {
            super::show_setup(app, setup.id, setup.hidden);
        }
        if r.hovered {
            app.machining.hovering = Some(setup.id);
        }
        if !open {
            continue;
        }
        // The rows on screen: each one's place in the run order and where it is.
        let mut shown: Vec<(usize, egui::Rect)> = Vec::with_capacity(setup.operations.len());
        let mut released = false;
        for (n, op) in setup.operations.iter().enumerate() {
            let key = format!("machining:operation:{}", op.id);
            let label = format!("{}. {}", n + 1, op.name);
            let selected = chosen_setup == Some(setup.id) && chosen_op == Some(op.id);
            // An open eye with nothing to draw says why.
            let hidden = setup.hidden.then(|| tr!(app, "ui.machining.setup_hidden").to_string()).filter(|_| !op.hidden);
            let tool_open = is_open(app, &key, true);
            let problem = app.machining.path_of(op.id).filter(|_| !op.hidden).and_then(|p| p.summary.as_ref().err().cloned()).or(hidden);
            let r = node_row(
                rows,
                Spec { key: &key, drag: Some(DRAG), ..Default::default() },
                Row {
                    depth: 2,
                    fold: Some(tool_open),
                    eye: Some(!op.hidden),
                    eye_note: problem.as_deref(),
                    icon: kind_icon(&op.kind),
                    label: &label,
                    name: true,
                    selected,
                    dim: op.hidden || setup.hidden,
                    ..Default::default()
                },
            );
            if r.fold {
                toggle(app, &key, true);
            }
            if r.eye {
                super::show_path(app, op.id, op.hidden);
            }
            if r.clicked || r.double {
                select_setup(app, setup.id);
                app.machining.operation = Some(op.id);
            }
            if r.double {
                dialogs::open_operation(app, setup, op.id);
            }
            if let Some(p) = r.secondary {
                menu = Some((p, Target::MachiningOperation { id: op.id }));
            }
            if r.drag_started {
                app.machining.row_dragging = Some(op.id);
            }
            released |= app.machining.row_dragging == Some(op.id) && r.resp.as_ref().is_some_and(egui::Response::drag_stopped);
            if let Some(rect) = r.rect {
                shown.push((n, rect));
            }
            if !tool_open {
                continue;
            }
            let key = format!("machining:tool:{}", op.id);
            let r = node_row(
                rows,
                Spec { key: &key, ..Default::default() },
                Row { depth: 3, icon: "library", label: &op.tool.name, name: true, dim: op.hidden || setup.hidden, ..Default::default() },
            );
            if r.clicked || r.double {
                select_setup(app, setup.id);
                app.machining.operation = Some(op.id);
            }
            if r.double {
                tools::open_own(app, op.id);
            }
            if let Some(p) = r.secondary {
                menu = Some((p, Target::MachiningTool { operation: op.id }));
            }
        }
        let Some(moving) = app.machining.row_dragging else { continue };
        let Some(from) = setup.operations.iter().position(|o| o.id == moving) else { continue };
        let ui = rows.ui();
        // Escape, or a button let go outside the window, leaves the order as it is.
        if !released && (!ui.input(|i| i.pointer.any_down()) || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
            app.machining.row_dragging = None;
            continue;
        }
        let (Some(pointer), Some(&(first, _))) = (ui.ctx().pointer_latest_pos(), shown.first()) else { continue };
        let rects: Vec<egui::Rect> = shown.iter().map(|(_, r)| *r).collect();
        let to = super::drop_place(ui, &rects, from.saturating_sub(first), pointer, !released);
        if released {
            app.machining.row_dragging = None;
            if let Some(to) = to {
                select_setup(app, setup.id);
                app.machining.operation = Some(moving);
                super::move_operation(app, moving, first + to);
            }
        }
    }
    menu
}

/// Makes `id` the card's setup, opening the card on it.
fn select_setup(app: &mut SolveApp, id: u32) {
    if app.machining.selected != Some(id) {
        app.machining.sim = None;
        app.machining.stock_draft = None;
    }
    app.machining.selected = Some(id);
    app.machining.body_pick = None;
    app.machining.open = true;
}

/// The setups as the engine reports them now.
fn current(app: &mut SolveApp) -> Vec<SetupView> {
    refresh(app);
    setups(app.machining.report.as_ref().unwrap_or(&Value::Null))
}

/// The setup and operation menus.
pub(crate) fn menu_items(app: &SolveApp, target: &Target) -> Vec<Item> {
    match target {
        Target::MachiningSetup { id } => {
            let p = json!({"setup": id});
            vec![
                Item::action(EDIT_SETUP, tr!(app, "ui.machining.menu_edit_setup"), "edit").with(p.clone()),
                Item::action(NEW_OPERATION, tr!(app, "cmd.machining.operation.add"), "new").with(p.clone()),
                Item::action(SIMULATE_SETUP, tr!(app, "ui.machining.menu_simulate_setup"), "play").with(p.clone()),
                Item::action(SHOW_SETUP, tr!(app, "ui.machining.menu_show_setup"), "eye").with(p.clone()),
                Item::sep(),
                Item::action(DELETE_SETUP, tr!(app, "ui.machining.menu_delete_setup"), "delete").with(p),
            ]
        }
        Target::MachiningOperation { id } => {
            let p = json!({"operation": id});
            vec![
                Item::action(EDIT_OPERATION, tr!(app, "cmd.machining.operation.edit"), "edit").with(p.clone()),
                Item::action(SHOW_OPERATION, tr!(app, "ui.machining.menu_show_operation"), "eye").with(p.clone()),
                Item::sep(),
                Item::action(DELETE_OPERATION, tr!(app, "ui.machining.menu_delete_operation"), "delete").with(p),
            ]
        }
        Target::MachiningTool { operation } => {
            vec![Item::action(EDIT_TOOL, tr!(app, "ui.machining.menu_edit_tool"), "edit").with(json!({"operation": operation}))]
        }
        _ => Vec::new(),
    }
}

/// Whether the menu's setup or operation is still in the project.
pub(crate) fn menu_valid(app: &SolveApp, target: &Target) -> bool {
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    match target {
        Target::MachiningSetup { id } => all.iter().any(|s| s.id == *id),
        Target::MachiningOperation { id } | Target::MachiningTool { operation: id } => all.iter().any(|s| s.operations.iter().any(|o| o.id == *id)),
        _ => false,
    }
}

/// Runs a Machining menu item. Returns whether `item` was one.
pub(crate) fn run_menu(app: &mut SolveApp, item: &Item, p: &Value) -> bool {
    let number = |k: &str| p.get(k).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
    match item.id.as_str() {
        EDIT_SETUP => {
            if let Some(id) = number("setup") {
                select_setup(app, id);
                dialogs::open_setup(app, id);
            }
        }
        NEW_OPERATION => {
            if let Some(id) = number("setup") {
                select_setup(app, id);
                let kind = app.machining.last_kind.unwrap_or("contour");
                dialogs::open_new_operation(app, kind);
            }
        }
        SIMULATE_SETUP => {
            if let Some(id) = number("setup") {
                select_setup(app, id);
                app.machining.error = None;
                sim::run(app, id, None);
            }
        }
        DELETE_SETUP => {
            if let Some(id) = number("setup") {
                app.machining.confirm_delete = Some(id);
            }
        }
        EDIT_OPERATION => {
            if let Some(id) = number("operation")
                && let Some(setup) = current(app).into_iter().find(|s| s.operations.iter().any(|o| o.id == id))
            {
                select_setup(app, setup.id);
                app.machining.operation = Some(id);
                dialogs::open_operation(app, &setup, id);
            }
        }
        SHOW_OPERATION => {
            if let Some(id) = number("operation")
                && let Some(op) = current(app).into_iter().flat_map(|s| s.operations).find(|o| o.id == id)
            {
                super::show_path(app, id, op.hidden);
            }
        }
        SHOW_SETUP => {
            if let Some(id) = number("setup")
                && let Some(setup) = current(app).into_iter().find(|s| s.id == id)
            {
                super::show_setup(app, id, setup.hidden);
            }
        }
        EDIT_TOOL => {
            if let Some(id) = number("operation")
                && let Some(setup) = current(app).into_iter().find(|s| s.operations.iter().any(|o| o.id == id))
            {
                select_setup(app, setup.id);
                app.machining.operation = Some(id);
                tools::open_own(app, id);
            }
        }
        DELETE_OPERATION => {
            if let Some(id) = number("operation") {
                app.machining.sim = None;
                super::run(app, "machining.operation.remove", &json!({"operation": id}));
            }
        }
        _ => return false,
    }
    true
}

/// The warning before a setup is deleted: Delete must be chosen, and Cancel is the default.
pub(super) fn show_confirm(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(id) = app.machining.confirm_delete else { return };
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    let Some(setup) = all.iter().find(|s| s.id == id) else {
        app.machining.confirm_delete = None;
        return;
    };
    let title = tr!(app, "ui.machining.menu_delete_setup").to_string();
    let message = tr!(app, "ui.machining.delete_setup_message", name = &setup.name, count = &setup.operations.len().to_string()).to_string();
    let detail = tr!(app, "ui.machining.cannot_undo").to_string();
    let delete = tr!(app, "ui.machining.delete").to_string();
    let cancel = tr!(app, "ui.cancel").to_string();
    let (closed, answer) = crate::ui_kit::Confirm::new(egui::Id::unique(("sc_machining_delete_setup", id)), "delete", &title)
        .tone(crate::ui_kit::Tone::Warning)
        .actions(&delete, &cancel, None)
        .selected(crate::ui_kit::Action::Cancel)
        .detail(&detail)
        .show(ctx, true, |ui| {
            ui.label(&message);
        });
    match answer {
        crate::ui_kit::Action::Ok => {
            app.machining.confirm_delete = None;
            super::remove_setup(app, id);
        }
        crate::ui_kit::Action::Cancel => app.machining.confirm_delete = None,
        _ if closed => app.machining.confirm_delete = None,
        _ => {}
    }
}
