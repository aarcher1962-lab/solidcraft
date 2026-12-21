//! Machining's rows at the bottom of the Browser, shown only in the Machining workspace: a
//! "Machining" heading, each setup under it and each setup's operations under the setup, in the
//! order they run. The rows read the engine's project (kept with the design and in its sidecar
//! file), so leaving the workspace hides them and coming back shows them again unchanged.
//!
//! Right-clicking a setup or an operation opens its menu ([`menu_items`], run by [`run_menu`]).

use egui::Pos2;
use serde_json::{Value, json};
use solidcraft_feature_machining::Kind;

use super::{SetupView, dialogs, refresh, setups, sim};
use crate::SolveApp;
use crate::browser::{Row, Spec, is_open, node_row, toggle};
use crate::context_menu::Target;
use crate::ui_kit::Item;
use crate::ui_kit::browser::Rows;

/// The heading row's tree key.
const HEADING: &str = "machining";

/// Menu item ids.
const EDIT_SETUP: &str = "ui.machiningEditSetup";
const NEW_OPERATION: &str = "ui.machiningNewOperation";
const SIMULATE_SETUP: &str = "ui.machiningSimulateSetup";
const DELETE_SETUP: &str = "ui.machiningDeleteSetup";
const EDIT_OPERATION: &str = "ui.machiningEditOperation";
const DELETE_OPERATION: &str = "ui.machiningDeleteOperation";

/// The icon of an operation's row: its ribbon command's.
fn kind_icon(kind: &Kind) -> &'static str {
    match kind {
        Kind::Contour(_) => "offset",
        Kind::Pocket(_) => "extrude_cut",
        Kind::Adaptive(_) => "coil",
        Kind::Drill(_) => "hole",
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
    let r = node_row(rows, Spec { key: HEADING, ..Default::default() }, Row { depth: 0, fold: Some(open), icon: "folder", label: &heading, ..Default::default() });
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
            Row { depth: 1, fold, icon: "list", label: &setup.name, name: true, selected: chosen_setup == Some(setup.id), ..Default::default() },
        );
        if r.fold {
            toggle(app, &key, true);
        }
        if r.clicked || r.double {
            select_setup(app, setup.id);
        }
        if r.double {
            dialogs::open_setup(app, Some(setup.id), None);
        }
        if let Some(p) = r.secondary {
            menu = Some((p, Target::MachiningSetup { id: setup.id }));
        }
        if !open {
            continue;
        }
        for (n, op) in setup.operations.iter().enumerate() {
            let key = format!("machining:operation:{}", op.id);
            let label = format!("{}. {}", n + 1, op.name);
            let selected = chosen_setup == Some(setup.id) && chosen_op == Some(op.id);
            let r = node_row(
                rows,
                Spec { key: &key, ..Default::default() },
                Row { depth: 2, icon: kind_icon(&op.kind), label: &label, name: true, selected, ..Default::default() },
            );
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
                Item::sep(),
                Item::action(DELETE_SETUP, tr!(app, "ui.machining.menu_delete_setup"), "delete").with(p),
            ]
        }
        Target::MachiningOperation { id } => {
            let p = json!({"operation": id});
            vec![
                Item::action(EDIT_OPERATION, tr!(app, "cmd.machining.operation.edit"), "edit").with(p.clone()),
                Item::sep(),
                Item::action(DELETE_OPERATION, tr!(app, "ui.machining.menu_delete_operation"), "delete").with(p),
            ]
        }
        _ => Vec::new(),
    }
}

/// Whether the menu's setup or operation is still in the project.
pub(crate) fn menu_valid(app: &SolveApp, target: &Target) -> bool {
    let all = setups(app.machining.report.as_ref().unwrap_or(&Value::Null));
    match target {
        Target::MachiningSetup { id } => all.iter().any(|s| s.id == *id),
        Target::MachiningOperation { id } => all.iter().any(|s| s.operations.iter().any(|o| o.id == *id)),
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
                dialogs::open_setup(app, Some(id), None);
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
    let message =
        tr!(app, "ui.machining.delete_setup_message", name = &setup.name, count = &setup.operations.len().to_string()).to_string();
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
            app.machining.sim = None;
            app.machining.stock_draft = None;
            super::run(app, "machining.setup.remove", &json!({"setup": id}));
        }
        crate::ui_kit::Action::Cancel => app.machining.confirm_delete = None,
        _ if closed => app.machining.confirm_delete = None,
        _ => {}
    }
}
