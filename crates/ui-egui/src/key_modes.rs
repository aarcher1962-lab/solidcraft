//! What a 3D mouse's own driver is told so that its keys can do something else in each mode
//! (fork-only; the desktop app passes it on, `apps/solidcraft/src/driver_keys.rs`): the mode the
//! user is in, Sketch, Model, Machining or Drawing, and the commands a key can be given in each.
//!
//! The keys are assigned in the driver's own settings. A press comes back as the id of its
//! command, and runs under the same conditions as the buttons mapped in Preferences.

use crate::SolveApp;
use crate::space_mouse::{ButtonJob, ButtonKey, behind_card, buttons_active, run_button_job};

/// The mode the keys follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMode {
    Sketch,
    Model,
    Machining,
    Drawing,
}

impl KeyMode {
    pub const ALL: [Self; 4] = [Self::Sketch, Self::Model, Self::Machining, Self::Drawing];

    /// What the driver keeps the mode's keys under: never change one, or its keys are lost.
    pub fn id(self) -> &'static str {
        match self {
            Self::Sketch => "sketch",
            Self::Model => "model",
            Self::Machining => "machining",
            Self::Drawing => "drawing",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sketch => "Sketch",
            Self::Model => "Model",
            Self::Machining => "Machining",
            Self::Drawing => "Drawing",
        }
    }

    /// Whether a ribbon tab's commands are offered in this mode. Model is all that none of the
    /// others has.
    fn offers(self, tab: &str) -> bool {
        match self {
            Self::Sketch => tab == "SKETCH",
            Self::Machining => tab == crate::machining::TAB,
            Self::Drawing => crate::workspace::drawing_tab(tab),
            Self::Model => tab != "SKETCH" && tab != crate::machining::TAB && !crate::workspace::drawing_tab(tab),
        }
    }
}

/// The mode the user is in: a sketch being edited (on a sheet too), else the workspace.
pub fn current(app: &SolveApp) -> KeyMode {
    if crate::workspace::where_now(app).first() == Some(&"SKETCH") {
        KeyMode::Sketch
    } else if crate::machining::active(app) {
        KeyMode::Machining
    } else if crate::drawing_workspace::active(app) {
        KeyMode::Drawing
    } else {
        KeyMode::Model
    }
}

/// The commands under one heading, each as its id and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyCategory {
    pub label: String,
    pub commands: Vec<(String, String)>,
}

/// The views kept on a key: held it saves the view shown, pressed it goes back to it. They are the
/// design's own named views, so they stay with it and are listed in the Browser. The driver's own
/// saved views can't be used: they need the driver to hold the camera.
const SAVED_VIEWS: [&str; 3] = ["V1", "V2", "V3"];
const SAVE_VIEW: &str = "save_view:";
const SHOW_VIEW: &str = "show_view:";

/// The saved view `id` is about, and whether it saves it.
fn saved_view(id: &str) -> Option<(&'static str, bool)> {
    let (name, save) = id.strip_prefix(SAVE_VIEW).map(|name| (name, true)).or_else(|| id.strip_prefix(SHOW_VIEW).map(|name| (name, false)))?;
    SAVED_VIEWS.iter().find(|view| **view == name).map(|view| (*view, save))
}

fn run_saved_view(app: &mut SolveApp, name: &str, save: bool) {
    // A sheet has no camera to keep.
    if crate::drawing_workspace::active(app) {
        return;
    }
    if save {
        if crate::browser::save_view(app, Some(name)).is_some() {
            app.set_status(tr!(app, "ui.machining.key_view_saved", view = name), false);
        }
    } else if app.session.doc.named_views.iter().any(|view| view.name == name) {
        crate::browser::restore_saved_view(app, name);
    } else {
        app.set_status(tr!(app, "ui.machining.key_view_none", view = name), true);
    }
}

const VIEW: &str = "view:";
const KEY: &str = "key:";
const VIEWS: [&str; 9] = ["home", "fit", "top", "front", "right", "left", "back", "bottom", "iso"];
const KEYS: [(&str, ButtonKey); 5] =
    [("esc", ButtonKey::Esc), ("enter", ButtonKey::Enter), ("delete", ButtonKey::Delete), ("tab", ButtonKey::Tab), ("space", ButtonKey::Space)];

/// The commands a key can be given in `mode`: undo, redo and save, the views and the keyboard's
/// keys, then the mode's commands under their places in the ribbon.
pub fn commands(app: &SolveApp, mode: KeyMode) -> Vec<KeyCategory> {
    let named = |id: String| {
        if let Some((view, save)) = saved_view(&id) {
            return (id, if save { format!("Save View {view}") } else { format!("Restore View {view}") });
        }
        let label = job(&id).map(|job| crate::prefs::button_job_label(app, false, Some(&job))).unwrap_or_default();
        (id, label)
    };
    let category = |label: &str, ids: Vec<String>| KeyCategory { label: label.to_owned(), commands: ids.into_iter().map(named).collect() };
    let mut categories = vec![
        category("Edit", ["edit.undo", "edit.redo", "file.save"].into_iter().filter(|id| known(id)).map(String::from).collect()),
        category("Views", VIEWS.iter().map(|view| format!("{VIEW}{view}")).collect()),
        category("Keys", KEYS.iter().map(|(key, _)| format!("{KEY}{key}")).collect()),
    ];
    if mode != KeyMode::Drawing {
        let ids = [SHOW_VIEW, SAVE_VIEW].into_iter().flat_map(|action| SAVED_VIEWS.map(|view| format!("{action}{view}")));
        categories.push(category("Saved Views", ids.collect()));
    }
    for spec in solidcraft_engine::command_specs() {
        let Some((tab, panel)) = crate::workspace::destination(spec).filter(|(tab, _)| mode.offers(tab)) else { continue };
        if !known(spec.id) {
            continue;
        }
        let label = format!("{} › {}", app.tr_label(crate::workspace::tab_label(tab)), app.tr_label(panel));
        let command = (spec.id.to_owned(), app.tr_command(spec.id, spec.label).to_owned());
        match categories.iter_mut().find(|category| category.label == label) {
            Some(category) => category.commands.push(command),
            None => categories.push(KeyCategory { label, commands: vec![command] }),
        }
    }
    categories
}

/// Whether the command `id` exists and does something. The Drawing ribbon's tools do, though the
/// engine lists them as planned: their buttons open the tool's panel.
fn known(id: &str) -> bool {
    solidcraft_engine::find_command(id).is_some_and(|spec| spec.planned.is_none()) || opens_in_drawing(id)
}

fn opens_in_drawing(id: &str) -> bool {
    solidcraft_engine::find_command(id).is_some() && crate::drawing_workspace::can_open_options(id)
}

/// What the command `id` of [`commands`] does; nothing for an id that is none of them.
fn job(id: &str) -> Option<ButtonJob> {
    if let Some(view) = id.strip_prefix(VIEW) {
        VIEWS.contains(&view).then(|| ButtonJob::View(view.to_owned()))
    } else if let Some(name) = id.strip_prefix(KEY) {
        KEYS.iter().find(|(key, _)| *key == name).map(|(_, key)| ButtonJob::Key(*key))
    } else {
        known(id).then(|| ButtonJob::Command(id.to_owned()))
    }
}

/// Runs the commands whose keys were pressed since the last frame, before the app reads the
/// frame's input. They do nothing where a 3D mouse's buttons do nothing (`buttons_active`).
pub fn run(app: &mut SolveApp, ctx: &egui::Context, pressed: &[String], raw: &mut egui::RawInput) {
    for id in pressed {
        if let Some((view, save)) = saved_view(id) {
            if buttons_active(app, ctx, raw.focused) {
                run_saved_view(app, view, save);
            }
            continue;
        }
        if let Some(job) = job(id)
            && buttons_active(app, ctx, raw.focused)
            && !behind_card(ctx, &job)
        {
            // A Drawing tool starts as from its ribbon button, which doesn't ask the engine either.
            if crate::drawing_workspace::active(app) && opens_in_drawing(id) {
                app.start(id);
            } else {
                run_button_job(app, &job, app.space_mouse.keyboard, raw);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ids(app: &SolveApp, mode: KeyMode) -> Vec<String> {
        commands(app, mode).into_iter().flat_map(|category| category.commands).map(|(id, _)| id).collect()
    }

    #[test]
    fn the_mode_follows_the_sketch_and_the_workspace() {
        let mut h = crate::scenario::Harness::new();
        assert_eq!(current(&h.app), KeyMode::Model);
        crate::machining::enter_workspace(&mut h.app);
        assert_eq!(current(&h.app), KeyMode::Machining);
        h.app.run("sketch.create", json!({"plane": "XY"})).unwrap();
        assert_eq!(current(&h.app), KeyMode::Sketch, "a sketch being edited comes first");
    }

    #[test]
    fn each_mode_offers_its_own_commands_and_every_one_has_a_job_and_a_name() {
        let h = crate::scenario::Harness::new();
        for (mode, own, other) in [
            (KeyMode::Sketch, "sketch.line", "solid.extrude"),
            (KeyMode::Model, "solid.extrude", "machining.contour"),
            (KeyMode::Machining, "machining.contour", "sketch.line"),
            (KeyMode::Drawing, "drawing.view.base.planned", "solid.extrude"),
        ] {
            let offered = ids(&h.app, mode);
            assert!(offered.iter().any(|id| id == own) && !offered.iter().any(|id| id == other), "{mode:?}");
            for id in ["edit.undo", "view:fit", "key:esc"] {
                assert!(offered.iter().any(|offered| offered == id), "{mode:?} {id}");
            }
            for (id, label) in commands(&h.app, mode).into_iter().flat_map(|category| category.commands) {
                assert!((job(&id).is_some() || saved_view(&id).is_some()) && !label.is_empty(), "{id}");
            }
        }
        assert_eq!(job("view:sideways"), None);
        assert_eq!(job("no.such_command"), None);
    }

    #[test]
    fn a_held_key_saves_the_view_with_the_design_and_a_press_goes_back_to_it() {
        let mut h = crate::scenario::Harness::new();
        h.app.preferences.navigation.look_at_anim = false;
        h.app.home.open = false;
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput { focused: true, ..Default::default() };
        let camera = h.app.cam;
        run(&mut h.app, &ctx, &["show_view:V1".into()], &mut raw);
        assert_eq!(h.app.cam, camera, "nothing saved yet: the view stays");
        run(&mut h.app, &ctx, &["save_view:V1".into()], &mut raw);
        h.app.animate_view("top");
        assert_ne!(h.app.cam, camera);
        run(&mut h.app, &ctx, &["show_view:V1".into()], &mut raw);
        h.frames(3);
        assert!((h.app.cam.yaw - camera.yaw).abs() < 1e-9 && (h.app.cam.pitch - camera.pitch).abs() < 1e-9);
        run(&mut h.app, &ctx, &["save_view:V1".into()], &mut raw);
        assert_eq!(h.app.session.doc.named_views.len(), 1, "saving again replaces it");
        assert_eq!(saved_view("save_view:V9"), None);
    }

    /// The keys the Drawing profile starts with: each is offered, and Base View's opens its panel.
    #[test]
    fn a_drawing_tools_key_opens_it_as_its_ribbon_button_does() {
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        h.app.run("solid.box", json!({"length": 40, "width": 20, "height": 3})).unwrap();
        crate::drawing_workspace::enter(&mut h.app, true).unwrap();
        h.app.run("drawing.create", json!({})).unwrap();
        h.frames(4);
        assert_eq!(current(&h.app), KeyMode::Drawing);
        let offered = ids(&h.app, KeyMode::Drawing);
        for id in [
            "drawing.view.base.planned",
            "drawing.view.section.planned",
            "drawing.view.detail.planned",
            "drawing.dimension",
            "drawing.centre_mark",
            "drawing.centre_line",
            "drawing.note",
            "drawing.balloon",
            "drawing.parts_list",
            "drawing.update.planned",
            "edit.undo",
            "drawing.export",
        ] {
            assert!(offered.iter().any(|offered| offered == id), "{id}");
        }
        assert!(!offered.iter().any(|id| id == "drawing.hatch"), "not built yet");
        let mut raw = egui::RawInput { focused: true, ..Default::default() };
        run(&mut h.app, &egui::Context::default(), &["drawing.view.base.planned".into()], &mut raw);
        h.frames(3);
        assert!(h.widget("Finish").is_some(), "Base View's panel is open");
    }

    #[test]
    fn a_pressed_key_runs_its_command_only_while_the_window_has_the_focus() {
        let mut h = crate::scenario::Harness::new();
        let ctx = egui::Context::default();
        let pressed = ["key:esc".to_string(), "no.such_command".to_string()];
        let mut raw = egui::RawInput { focused: false, ..Default::default() };
        run(&mut h.app, &ctx, &pressed, &mut raw);
        assert!(raw.events.is_empty());
        raw.focused = true;
        run(&mut h.app, &ctx, &pressed, &mut raw);
        assert_eq!(raw.events.len(), 2, "Esc down and up");
    }
}
