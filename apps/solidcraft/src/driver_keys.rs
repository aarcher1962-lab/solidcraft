//! The 3Dconnexion driver is told whether the user is in a sketch, the model, Machining or Drawing, so the
//! numbered keys of a SpaceMouse Enterprise can do something else in each (fork-only, Windows;
//! docs/3d-mouse.md). The keys are assigned in 3Dconnexion Settings; what they can do is
//! `solidcraft_ui_egui::key_modes`. The cap is not part of this: `space_mouse.rs` reads it.

use std::sync::{Arc, Mutex};

use solidcraft_3dx_client::{Category, Command, CommandSet, Modes};
use solidcraft_ui_egui::SolveApp;
use solidcraft_ui_egui::key_modes::{self, KeyMode};

/// How the driver lists the app: it keeps the keys under this name, so it stays.
const NAME: &str = "SolidCraft";
/// The most presses kept while no frame takes them.
const MAX_PRESSED: usize = 16;

#[derive(Default)]
pub struct DriverKeys {
    modes: Option<Modes>,
    /// The mode the driver was last told.
    told: Option<KeyMode>,
    /// The driver was looked for and is not there, so it isn't looked for again.
    missing: bool,
    /// The commands whose keys were pressed since the last frame.
    pressed: Arc<Mutex<Vec<String>>>,
}

impl DriverKeys {
    /// Each frame: tells the driver the mode when it changed. "Navigate with the 3D mouse" off
    /// disconnects, and the driver goes back to the keys it had for SolidCraft without this.
    pub fn tick(&mut self, app: &SolveApp, ctx: &egui::Context) {
        if !app.preferences.space_mouse_enabled {
            (self.modes, self.told) = (None, None);
            return;
        }
        if self.missing {
            return;
        }
        let modes = match &self.modes {
            Some(modes) => modes,
            None => match self.start(app, ctx) {
                Ok(modes) => self.modes.insert(modes),
                Err(error) => {
                    log::info!("3D mouse keys: {error}");
                    self.missing = true;
                    return;
                }
            },
        };
        let mode = key_modes::current(app);
        if self.told != Some(mode) {
            modes.show(mode.id());
            self.told = Some(mode);
        }
    }

    fn start(&self, app: &SolveApp, ctx: &egui::Context) -> Result<Modes, solidcraft_3dx_client::Error> {
        let sets = KeyMode::ALL.map(|mode| CommandSet {
            id: mode.id().to_owned(),
            label: mode.label().to_owned(),
            categories: key_modes::commands(app, mode)
                .into_iter()
                .map(|category| Category {
                    label: category.label,
                    commands: category.commands.into_iter().map(|(id, label)| Command { id, label }).collect(),
                })
                .collect(),
        });
        let (pressed, ctx) = (self.pressed.clone(), ctx.clone());
        Modes::start(NAME, sets.into(), move |id| {
            if let Ok(mut pressed) = pressed.lock()
                && pressed.len() < MAX_PRESSED
            {
                pressed.push(id.to_owned());
            }
            ctx.request_repaint();
        })
    }

    /// Before the app reads the frame's input: does what the pressed keys are for.
    pub fn raw_input_hook(&mut self, app: &mut SolveApp, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let pressed = self.pressed.lock().map(|mut pressed| std::mem::take(&mut *pressed)).unwrap_or_default();
        if !pressed.is_empty() {
            key_modes::run(app, ctx, &pressed, raw);
        }
    }
}
