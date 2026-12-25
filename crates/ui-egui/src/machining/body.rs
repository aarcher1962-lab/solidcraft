//! The body a setup cuts: choosing it for a new setup, and showing it alone in the view.
//!
//! New Setup first asks for a body: the only one shown, else the one clicked. While a setup is
//! worked on, the view leaves out the other bodies. That is the view's own doing: what the
//! design shows and hides, its undo steps and its file stay as they are, so the other bodies come
//! back by themselves. A body the user shows meanwhile is shown.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_feature_machining::Bounds;

use super::dialogs;
use crate::SolveApp;

/// A new setup waiting for its body.
pub(super) struct BodyPick {
    /// The operation kind to open once the setup is made.
    pub then: Option<&'static str>,
}

/// The body shown alone, if any.
#[derive(Default)]
pub(super) struct Focus {
    body: Option<String>,
    /// The body of the setup pointed at in the Browser: shown alone meanwhile.
    hover: Option<String>,
    /// Bodies the user has shown since.
    shown: BTreeSet<String>,
    /// The bodies the design hid when last looked at, to notice one shown again.
    hidden: Vec<String>,
}

/// Whether the view leaves body `name` out because a setup of another one is worked on.
pub(crate) fn hides(app: &SolveApp, name: &str) -> bool {
    let f = &app.machining.focus;
    if let Some(only) = &f.hover {
        return only != name;
    }
    f.body.as_ref().is_some_and(|b| b != name && !f.shown.contains(name))
}

/// Adds what [`hides`] answers from to a scene's key.
pub(crate) fn hash_focus(app: &SolveApp, h: &mut impl Hasher) {
    app.machining.focus.hover.hash(h);
    app.machining.focus.body.hash(h);
    app.machining.focus.shown.hash(h);
}

/// A show or hide command is about to run: the bodies it shows are shown here too.
pub(crate) fn on_visibility(app: &mut SolveApp, id: &str, p: &Value) {
    if app.machining.focus.body.is_none() || (id == "browser.visibility" && p.get("visible") != Some(&Value::Bool(true))) {
        return;
    }
    match p.get("items").and_then(Value::as_array) {
        Some(items) => app.machining.focus.shown.extend(items.iter().filter_map(Value::as_str).map(str::to_string)),
        None if id == "browser.show_all" || p.get("folder").is_some() || p.get("tree_folders").is_some() => {
            app.machining.focus.shown.extend(bodies(app));
        }
        None => {}
    }
}

/// Every body's name.
pub(super) fn bodies(app: &SolveApp) -> Vec<String> {
    app.session.world_state().map(|w| w.bodies.iter().map(|b| b.name.clone()).collect()).unwrap_or_default()
}

/// The bodies the design shows.
fn shown_bodies(app: &SolveApp) -> Vec<String> {
    bodies(app).into_iter().filter(|b| app.session.body_visible(b)).collect()
}

/// The box of body `name`, measured exactly.
pub(super) fn measure(app: &mut SolveApp, name: &str) -> Option<Bounds> {
    let reply = app.session.execute("inspect.measure", &json!({"bodies": [name]})).ok()?;
    let bbox = reply.get("bodies")?.get(0)?.get("bbox")?;
    let corner = |k: &str| serde_json::from_value::<[f64; 3]>(bbox.get(k)?.clone()).ok();
    Bounds::new(corner("min")?, corner("max")?)
}

/// The body a picked item is, or is on.
fn picked_body(sel: &Sel) -> Option<&str> {
    match sel {
        Sel::Body { name } => Some(name),
        Sel::Face { body, .. } | Sel::Edge { body, .. } | Sel::Vertex { body, .. } => Some(body),
        _ => None,
    }
}

/// Starts a new setup: asks for its body, or goes on at once when only one is shown.
pub(super) fn begin_setup(app: &mut SolveApp, then: Option<&'static str>) {
    let m = &mut app.machining;
    m.open = true;
    m.setup_dialog = None;
    m.op_dialog = None;
    m.sim = None;
    m.stock_draft = None;
    m.error = None;
    m.body_pick = Some(BodyPick { then });
    // A face picked for the operation says which body; otherwise nothing is chosen to start with.
    if then.is_none() {
        app.session.selection.clear();
    }
    pick(app);
}

/// Takes the body once there is one: the only one shown, else the one picked.
fn pick(app: &mut SolveApp) {
    let Some(then) = app.machining.body_pick.as_ref().map(|p| p.then) else { return };
    let shown = shown_bodies(app);
    let body = match shown.as_slice() {
        [only] => Some(only.clone()),
        _ => app.session.selection.iter().filter_map(picked_body).find(|n| shown.iter().any(|s| s == n)).map(str::to_string),
    };
    let Some(body) = body else { return };
    app.machining.body_pick = None;
    app.machining.error = None;
    if then.is_none() {
        // The click chose the body, not a face for the first operation.
        app.session.selection.clear();
    }
    dialogs::open_new_setup(app, body, then);
}

/// Each frame: takes a body picked for a new setup, and keeps the view on the setup's body.
pub(super) fn update(app: &mut SolveApp, ctx: &egui::Context, setup_body: Option<String>) {
    if app.machining.body_pick.is_some() {
        pick(app);
    }
    let wanted = if !app.machining.open || !super::active(app) || app.machining.body_pick.is_some() {
        None
    } else if let Some(d) = &app.machining.setup_dialog {
        d.body.clone()
    } else {
        setup_body
    };
    // A body that is gone would leave nothing to see.
    let wanted = wanted.filter(|name| app.session.world_state().is_ok_and(|w| w.bodies.iter().any(|b| b.name == *name)));
    let hidden = &app.session.visibility.hidden_bodies;
    let focus = &mut app.machining.focus;
    if focus.body != wanted {
        *focus = Focus { body: wanted, hover: None, shown: BTreeSet::new(), hidden: hidden.clone() };
        ctx.request_repaint();
    } else if focus.body.is_some() && focus.hidden != *hidden {
        // Shown again some other way (an undo, a program): it is shown here too.
        focus.shown.extend(focus.hidden.iter().filter(|b| !hidden.contains(b)).cloned());
        focus.hidden.clone_from(hidden);
        ctx.request_repaint();
    }
}

/// Shows `body`, of the setup pointed at in the Browser, alone for as long as it is; `None` goes
/// back to the body of the setup worked on.
pub(super) fn point_at(app: &mut SolveApp, ctx: &egui::Context, body: Option<String>) {
    let other = body.filter(|b| app.machining.focus.body.as_ref() != Some(b));
    let wanted = other.filter(|name| app.session.world_state().is_ok_and(|w| w.bodies.iter().any(|b| b.name == *name)));
    if app.machining.focus.hover != wanted {
        app.machining.focus.hover = wanted;
        ctx.request_repaint();
    }
}
