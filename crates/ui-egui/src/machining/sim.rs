//! The Machining card's Simulation section, and the cut stock drawn in the viewport.
//!
//! `machining.simulate` replays the setup's posted program against its stock. The card asks it
//! for a moment of the job (the slider, or the shuttle buttons moving through it) and keeps the
//! answer: the stock's height map, where the cutter is, and any crash or rub it found. It also
//! checks the stock against the design: columns cut into the part are drawn red, stock still
//! standing above the part when the program ends amber. The slider has a red tick at each problem of the whole program.
//! What an operation has cut down to the design is drawn in the part's own colour, so the finished
//! surfaces stand out from the stock. The stock, simulated or still a box, is green; [`Look`] says whether it shows and is solid.

use egui::{Color32, Pos2, Shape};
use serde_json::{Value, json};
use solidcraft_feature_machining::{Bounds, Tool, turned_over};

use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, ui_kit};

/// Height-map columns asked for: detailed enough for a hobby router, quick to replay.
const CELLS: u64 = 400_000;
/// Columns along the drawing's longer side.
const SIDE: u64 = 160;
/// Seconds Play takes to run the whole program at 1×.
const PLAY_SECONDS: f64 = 30.0;
/// The speeds offered, as multiples of that pace.
const SPEEDS: [(f64, &str); 7] = [(0.1, "0.1×"), (0.5, "0.5×"), (1.0, "1×"), (1.5, "1.5×"), (2.0, "2×"), (5.0, "5×"), (10.0, "10×")];
/// How many times faster than Play the two shuttle directions run.
const SHUTTLE: f64 = 3.0;
/// How fast the drawn cutter turns while it moves (radians a second): slow enough to follow.
const SPIN: f64 = 5.0;
/// How near (points) the pointer must be to a problem's tick to land on it.
const TICK_REACH: f32 = 5.0;
/// How opaque a translucent stock is, and the marks on it (gouges, stock left).
const STOCK_ALPHA: u8 = 120;
const MARK_ALPHA: u8 = 215;
/// Warnings listed in the card; the rest are counted.
const LISTED: usize = 5;

/// How the simulation is shown: kept while the app runs, whatever is simulated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Look {
    /// The chosen one of [`SPEEDS`].
    speed: usize,
    /// The stock is drawn.
    show_stock: bool,
    /// The part shows through it.
    translucent: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { speed: 2, show_stock: true, translucent: true }
    }
}

/// Which way the shown moment is moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Motion {
    Still,
    Play,
    Rewind,
    Forward,
}

impl Motion {
    /// Times Play's pace, backwards when negative.
    fn rate(self) -> f64 {
        match self {
            Self::Still => 0.0,
            Self::Play => 1.0,
            Self::Rewind => -SHUTTLE,
            Self::Forward => SHUTTLE,
        }
    }
}

/// A simulation as the card keeps it.
pub(super) struct SimView {
    pub setup: u32,
    /// The setup is flipped over: the map, the cutter and the problems are in its own coordinates.
    flipped: bool,
    /// The design (session and revision) it was made for.
    design: (u64, u64),
    motion: Motion,
    minutes: f64,
    total: f64,
    operation: String,
    /// The tool it uses.
    tool: Option<Tool>,
    position: [f64; 3],
    removed: f64,
    warnings: Vec<String>,
    warning_count: usize,
    /// Why the parts of an array are too close together, if they are.
    too_close: Option<String>,
    /// The whole program's problems: when each starts (minutes), where the tip is and what it is.
    problems: Vec<(f64, [f64; 3], String)>,
    map: Map,
    top: f64,
    bottom: f64,
    check: Option<CheckView>,
}

/// The stock compared with the design: a class per height-map column (0 no part, 1 as designed,
/// 2 gouged, 3 stock left) and the totals.
struct CheckView {
    class: Vec<u8>,
    /// The design's own height in each column, where there is part.
    design: Vec<Option<f64>>,
    gouge_area: f64,
    gouge_depth: f64,
    left_area: f64,
    left_depth: f64,
}

/// A column as designed.
const DONE: u8 = 1;
/// A column cut into the part.
const GOUGE: u8 = 2;
/// A column with stock left above the part.
const LEFT: u8 = 3;

/// The stock's height map: `ny` rows of `nx` columns from (`x0`, `y0`), `cell` mm square.
struct Map {
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    z: Vec<f32>,
}

/// What the card's Simulation section asks for.
pub(super) enum SimAction {
    /// Simulate the setup up to a moment (minutes; `None` for the end).
    To(u32, Option<f64>),
    Move(Motion),
    Hide,
    Look(Look),
}

/// The section's words, read once a frame.
pub(super) struct SimTexts {
    heading: String,
    simulate: String,
    play: String,
    pause: String,
    to_start: String,
    rewind: String,
    forward: String,
    to_end: String,
    hide: String,
    time: String,
    speed: String,
    show_stock: String,
    translucent: String,
    summary: String,
    no_problems: String,
    more: String,
    gouged: String,
    no_gouges: String,
    left: String,
    as_designed: String,
}

impl SimTexts {
    pub fn new(app: &SolveApp) -> Self {
        Self {
            heading: tr!(app, "ui.machining.simulation").to_string(),
            simulate: tr!(app, "cmd.machining.simulate").to_string(),
            play: tr!(app, "ui.machining.play").to_string(),
            pause: tr!(app, "ui.machining.pause").to_string(),
            to_start: tr!(app, "ui.machining.to_start").to_string(),
            rewind: tr!(app, "ui.machining.rewind").to_string(),
            forward: tr!(app, "ui.machining.fast_forward").to_string(),
            to_end: tr!(app, "ui.machining.to_end").to_string(),
            hide: tr!(app, "ui.machining.hide_simulation").to_string(),
            time: tr!(app, "ui.machining.time").to_string(),
            speed: tr!(app, "ui.machining.speed").to_string(),
            show_stock: tr!(app, "ui.machining.show_stock").to_string(),
            translucent: tr!(app, "ui.machining.translucent_stock").to_string(),
            summary: tr!(app, "ui.machining.sim_summary", minutes = "{minutes}", total = "{total}", operation = "{operation}", removed = "{removed}")
                .to_string(),
            no_problems: tr!(app, "ui.machining.no_problems").to_string(),
            more: tr!(app, "ui.machining.more_warnings", count = "{count}").to_string(),
            gouged: tr!(app, "ui.machining.check_gouged", area = "{area}", depth = "{depth}").to_string(),
            no_gouges: tr!(app, "ui.machining.check_no_gouges").to_string(),
            left: tr!(app, "ui.machining.check_left", area = "{area}", depth = "{depth}").to_string(),
            as_designed: tr!(app, "ui.machining.check_as_designed").to_string(),
        }
    }
}

/// Drops a simulation made for another setup or an older design.
pub(super) fn forget_stale(app: &mut SolveApp, setup: Option<u32>) {
    let design = (app.session.uid, app.session.revision);
    if app.machining.sim.as_ref().is_some_and(|s| Some(s.setup) != setup || s.design != design) {
        app.machining.sim = None;
    }
}

/// While it moves, goes on (or back) by the frame's time at the chosen speed and asks for
/// another frame; it stops at either end.
pub(super) fn tick(app: &mut SolveApp, ctx: &egui::Context) {
    let Some((setup, minutes, total, motion)) = app.machining.sim.as_ref().map(|s| (s.setup, s.minutes, s.total, s.motion)) else {
        return;
    };
    if motion == Motion::Still {
        return;
    }
    let speed = SPEEDS.get(app.machining.look.speed).map_or(1.0, |(x, _)| *x);
    let dt = f64::from(ctx.input(|i| i.stable_dt)).clamp(0.0, 0.1);
    app.machining.spin = (app.machining.spin + dt * SPIN) % std::f64::consts::TAU;
    let next = (minutes + dt * total / PLAY_SECONDS * speed * motion.rate()).clamp(0.0, total);
    run(app, setup, Some(next));
    if let Some(sim) = app.machining.sim.as_mut() {
        let end = if motion == Motion::Rewind { next <= 0.0 } else { next >= total };
        if end {
            sim.motion = Motion::Still;
        } else {
            ctx.request_repaint();
        }
    }
}

/// Whether a simulation is showing, so the Simulate button hides it.
pub(crate) fn showing(app: &SolveApp) -> bool {
    app.machining.sim.is_some()
}

/// Runs `machining.simulate` for `setup` up to `minutes` and keeps the answer; a refusal is
/// shown in the card and ends the simulation.
pub(super) fn run(app: &mut SolveApp, setup: u32, minutes: Option<f64>) {
    let mut params = json!({"setup": setup, "cells": CELLS, "side": SIDE, "check": true, "problems": true});
    if let (Some(m), Some(map)) = (minutes, params.as_object_mut()) {
        map.insert("minutes".into(), json!(m));
    }
    let motion = app.machining.sim.as_ref().map_or(Motion::Still, |s| s.motion);
    match app.session.execute("machining.simulate", &params) {
        Ok(reply) => {
            let design = (app.session.uid, app.session.revision);
            app.machining.sim = read(setup, design, motion, &reply);
            app.machining.error = None;
        }
        Err(e) => {
            let text = super::plain_error(&e);
            app.set_status(text.clone(), true);
            app.machining.error = Some(text);
            app.machining.sim = None;
        }
    }
}

/// A `machining.simulate` reply as the card keeps it; `None` if it can't be read.
fn read(setup: u32, design: (u64, u64), motion: Motion, r: &Value) -> Option<SimView> {
    let num = |v: &Value| v.as_f64();
    let point = |v: &Value| serde_json::from_value::<[f64; 3]>(v.clone()).ok();
    let h = &r["heights"];
    let nx = usize::try_from(h["nx"].as_u64()?).ok()?;
    let ny = usize::try_from(h["ny"].as_u64()?).ok()?;
    let z: Vec<f32> = h["z"].as_array()?.iter().map(|v| v.as_f64().map_or(f32::NAN, |z| z as f32)).collect();
    if z.len() != nx.checked_mul(ny)? {
        return None;
    }
    let warnings = r["warnings"].as_array().map(|all| all.iter().filter_map(|w| Some(w["text"].as_str()?.to_string())).collect()).unwrap_or_default();
    let problems = r["problems"]
        .as_array()
        .map(|all| all.iter().filter_map(|w| Some((num(&w["minutes"])?, point(&w["at"])?, w["text"].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    Some(SimView {
        setup,
        flipped: r["flipped"].as_bool().unwrap_or(false),
        design,
        motion,
        minutes: num(&r["minutes"])?,
        total: num(&r["total_minutes"])?,
        operation: r["operation_name"].as_str().unwrap_or_default().to_string(),
        tool: serde_json::from_value(r["tool"].clone()).ok(),
        position: point(&r["position"])?,
        removed: num(&r["removed"]).unwrap_or(0.0),
        warnings,
        warning_count: r["warning_count"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0),
        too_close: r["too_close"].as_str().map(str::to_string),
        problems,
        map: Map { x0: num(&h["x0"])?, y0: num(&h["y0"])?, cell: num(&h["cell"])?, nx, ny, z },
        top: num(&r["stock_top"])?,
        bottom: num(&r["stock_bottom"])?,
        check: read_check(&r["check"], nx * ny),
    })
}

/// The design check in a reply, if it has one that fits the height map (`columns` long).
fn read_check(c: &Value, columns: usize) -> Option<CheckView> {
    let class: Vec<u8> = c["class"].as_array()?.iter().map(|v| v.as_u64().and_then(|k| u8::try_from(k).ok()).unwrap_or(0)).collect();
    if class.len() != columns {
        return None;
    }
    let design: Vec<Option<f64>> = c["design"].as_array().into_iter().flatten().map(Value::as_f64).collect();
    Some(CheckView {
        class,
        design,
        gouge_area: c["gouge_area"].as_f64().unwrap_or(0.0),
        gouge_depth: c["gouge_depth"].as_f64().unwrap_or(0.0),
        left_area: c["left_area"].as_f64().unwrap_or(0.0),
        left_depth: c["left_depth"].as_f64().unwrap_or(0.0),
    })
}

/// The Simulation section for `setup`; `ready` when it has operations to simulate.
pub(super) fn fields(ui: &mut egui::Ui, text: &SimTexts, setup: u32, ready: bool, look: Look, sim: Option<&SimView>, actions: &mut Vec<SimAction>) {
    ui_kit::text(ui, &text.heading, ui_kit::Text::Heading("machining_simulation"));
    if ready {
        // One button: Simulate, or Hide while a simulation shows.
        let label = if sim.is_some() { &text.hide } else { &text.simulate };
        if ui_kit::button(ui, label.as_str(), ui_kit::Button::Small).clicked() {
            actions.push(if sim.is_some() { SimAction::Hide } else { SimAction::To(setup, None) });
        }
    }
    let mut next = look;
    ui_kit::checkbox(ui, &text.show_stock, &mut next.show_stock);
    ui.add_enabled_ui(look.show_stock, |ui| ui_kit::checkbox(ui, &text.translucent, &mut next.translucent));
    if let Some(sim) = sim {
        time_slider(ui, text, setup, sim, actions);
        shuttle(ui, text, setup, sim, actions);
        let names = SPEEDS.map(|(_, name)| name);
        ui_kit::row(ui, &text.speed, |ui| {
            ui_kit::segmented(ui, &mut next.speed, &names, ui_kit::Segments { dense: true, proportional: true, ..Default::default() })
        });
    }
    if next != look {
        actions.push(SimAction::Look(next));
    }
    if let Some(sim) = sim {
        findings(ui, text, sim);
    }
}

/// The slider through the program, with a red tick where each problem starts: a click on (or
/// near) a tick goes exactly there, and hovering over it says what it is.
fn time_slider(ui: &mut egui::Ui, text: &SimTexts, setup: u32, sim: &SimView, actions: &mut Vec<SimAction>) {
    let t = solidcraft_theme::Tokens::get();
    let mut minutes = sim.minutes;
    let total = sim.total.max(1e-6);
    let slider =
        ui_kit::row(ui, &text.time, |ui| ui_kit::slider(ui, &mut minutes, 0.0..=total, ui_kit::Slider { show_value: false, ..Default::default() }));
    // The thumb's centre runs between these, as egui's slider lays it out.
    let track = slider.rect.x_range().shrink(slider.rect.height() / 2.5);
    let x_of = |m: f64| egui::lerp(track, (m / total).clamp(0.0, 1.0) as f32);
    let half = t.space_8;
    for (at, ..) in &sim.problems {
        let x = x_of(*at);
        ui.painter().vline(x, slider.rect.center().y - half..=slider.rect.center().y + half, egui::Stroke::new(t.space_2, t.error));
    }
    let near = slider.hover_pos().or(slider.interact_pointer_pos()).and_then(|p| {
        let reach = |m: f64| (x_of(m) - p.x).abs();
        sim.problems.iter().filter(|(m, ..)| reach(*m) <= TICK_REACH).min_by(|a, b| reach(a.0).total_cmp(&reach(b.0)))
    });
    if slider.changed() {
        if let Some((at, ..)) = near.filter(|_| slider.interact_pointer_pos().is_some()) {
            minutes = *at;
        }
        // Only a value the user moved counts: the slider can report a change while playing moves it.
        if (minutes - sim.minutes).abs() > total * 1e-6 {
            actions.push(SimAction::Move(Motion::Still));
            actions.push(SimAction::To(setup, Some(minutes)));
        }
    }
    if let Some((at, _, what)) = near {
        slider.backing_on_hover_text(format!("{at:.1} min: {what}"));
    }
}

/// The shuttle: to the start, rewind, play or pause, fast forward, to the end.
fn shuttle(ui: &mut egui::Ui, text: &SimTexts, setup: u32, sim: &SimView, actions: &mut Vec<SimAction>) {
    let (at_start, at_end) = (sim.minutes <= 0.0, sim.minutes >= sim.total);
    ui.horizontal(|ui| {
        if shuttle_button(ui, Glyph::ToStart, &text.to_start, false) {
            actions.push(SimAction::Move(Motion::Still));
            actions.push(SimAction::To(setup, Some(0.0)));
        }
        // Pressing the way it already runs stops it.
        let toggled = |way: Motion| if sim.motion == way { Motion::Still } else { way };
        if shuttle_button(ui, Glyph::Rewind, &text.rewind, sim.motion == Motion::Rewind) && !at_start {
            actions.push(SimAction::Move(toggled(Motion::Rewind)));
        }
        let moving = sim.motion != Motion::Still;
        let (glyph, label) = if moving { (Glyph::Pause, &text.pause) } else { (Glyph::Play, &text.play) };
        if shuttle_button(ui, glyph, label, sim.motion == Motion::Play) {
            if !moving && at_end {
                actions.push(SimAction::To(setup, Some(0.0)));
            }
            actions.push(SimAction::Move(if moving { Motion::Still } else { Motion::Play }));
        }
        if shuttle_button(ui, Glyph::Forward, &text.forward, sim.motion == Motion::Forward) && !at_end {
            actions.push(SimAction::Move(toggled(Motion::Forward)));
        }
        if shuttle_button(ui, Glyph::ToEnd, &text.to_end, false) {
            actions.push(SimAction::Move(Motion::Still));
            actions.push(SimAction::To(setup, None));
        }
    });
}

/// A shuttle button's symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glyph {
    ToStart,
    Rewind,
    Play,
    Pause,
    Forward,
    ToEnd,
}

/// One shuttle button, `label` its tooltip and accessible name; returns whether it was clicked.
fn shuttle_button(ui: &mut egui::Ui, glyph: Glyph, label: &str, on: bool) -> bool {
    let t = solidcraft_theme::Tokens::get();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(t.control_height * 1.4, t.control_height), egui::Sense::click());
    crate::scenario::publish_target(&format!("dialog:shuttle:{glyph:?}"), rect);
    let fill = if response.hovered() { t.hover } else { t.control_fill };
    ui.painter().rect(rect, t.control_radius, fill, egui::Stroke::new(1.0, if on { t.accent } else { t.control_border }), egui::StrokeKind::Inside);
    let ink = if on { t.accent } else { t.icon };
    let c = rect.center();
    let (w, h) = (t.space_8, t.space_4 + t.space_2);
    // A triangle pointing right (`way` 1) or left (-1), its flat side `x` from the middle.
    let arrow = |x: f32, way: f32| {
        let points = vec![c + egui::vec2(x, -h), c + egui::vec2(x + w * way, 0.0), c + egui::vec2(x, h)];
        ui.painter().add(Shape::convex_polygon(points, ink, egui::Stroke::NONE));
    };
    let bar = |x: f32| {
        ui.painter().rect_filled(egui::Rect::from_center_size(c + egui::vec2(x, 0.0), egui::vec2(t.space_3, h * 2.0)), 0.0, ink);
    };
    match glyph {
        Glyph::ToStart => {
            bar(-w * 0.6);
            arrow(w * 0.7, -1.0);
        }
        Glyph::Rewind => {
            arrow(0.0, -1.0);
            arrow(w, -1.0);
        }
        Glyph::Play => arrow(-w * 0.4, 1.0),
        Glyph::Pause => {
            bar(-t.space_3);
            bar(t.space_3);
        }
        Glyph::Forward => {
            arrow(-w, 1.0);
            arrow(0.0, 1.0);
        }
        Glyph::ToEnd => {
            arrow(-w * 0.7, 1.0);
            bar(w * 0.6);
        }
    }
    let clicked = response.clicked();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(label);
    clicked
}

/// Where the simulation is and what it has found so far.
fn findings(ui: &mut egui::Ui, text: &SimTexts, sim: &SimView) {
    let summary = text
        .summary
        .replace("{minutes}", &format!("{:.1}", sim.minutes))
        .replace("{total}", &format!("{:.1}", sim.total))
        .replace("{operation}", &sim.operation)
        .replace("{removed}", &format!("{:.1}", sim.removed / 1000.0));
    ui_kit::text(ui, &summary, ui_kit::Text::Note("machining_sim_summary"));
    if sim.warning_count == 0 {
        ui_kit::text(ui, &text.no_problems, ui_kit::Text::Note("machining_sim_ok"));
    }
    if let Some(why) = &sim.too_close {
        ui_kit::text(ui, why, ui_kit::Text::Error("machining_sim_too_close"));
    }
    for warning in sim.warnings.iter().take(LISTED) {
        ui_kit::text(ui, warning, ui_kit::Text::Error("machining_sim_warning"));
    }
    if sim.warning_count > LISTED {
        let more = text.more.replace("{count}", &(sim.warning_count - LISTED).to_string());
        ui_kit::text(ui, &more, ui_kit::Text::Error("machining_sim_more"));
    }
    if let Some(check) = &sim.check {
        let fill = |words: &str, area: f64, depth: f64| words.replace("{area}", &format!("{area:.0}")).replace("{depth}", &format!("{depth:.2}"));
        if check.gouge_area > 0.0 {
            ui_kit::text(ui, &fill(&text.gouged, check.gouge_area, check.gouge_depth), ui_kit::Text::Error("machining_check_gouged"));
        } else {
            ui_kit::text(ui, &text.no_gouges, ui_kit::Text::Note("machining_check_no_gouges"));
        }
        // What stands above the part is still to be cut until the program ends.
        if sim.minutes < sim.total {
            return;
        }
        if check.left_area > 0.0 {
            ui_kit::text(ui, &fill(&text.left, check.left_area, check.left_depth), ui_kit::Text::Note("machining_check_left"));
        } else if check.gouge_area == 0.0 {
            ui_kit::text(ui, &text.as_designed, ui_kit::Text::Note("machining_check_as_designed"));
        }
    }
}

/// Carries out the section's actions.
pub(super) fn apply(app: &mut SolveApp, actions: Vec<SimAction>) {
    for action in actions {
        match action {
            SimAction::To(setup, minutes) => run(app, setup, minutes),
            SimAction::Move(motion) => {
                if let Some(sim) = app.machining.sim.as_mut() {
                    sim.motion = motion;
                }
            }
            SimAction::Look(look) => app.machining.look = look,
            SimAction::Hide => app.machining.sim = None,
        }
    }
}

/// `a` with a share `k` of `b` in it.
pub(super) fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) * (1.0 - k) + f32::from(y) * k) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// `c` on a face with normal `n`, lit from the eye (`back` points to it): one turned away is
/// darker. `alpha` 255 is solid.
fn shaded(c: Color32, n: [f64; 3], back: [f64; 3], alpha: u8) -> Color32 {
    let k = (0.5 + 0.5 * (n[0] * back[0] + n[1] * back[1] + n[2] * back[2]).abs()) as f32;
    let dim = |v: u8| (f32::from(v) * k) as u8;
    Color32::from_rgba_unmultiplied(dim(c.r()), dim(c.g()), dim(c.b()), alpha)
}

/// The view, for points in the design or in a flipped setup's own coordinates.
#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    proj: &'a crate::viewport::Proj,
    flip: bool,
}

impl View<'_> {
    fn on_screen_at(self, p: [f64; 3]) -> Option<Pos2> {
        self.proj.on_screen_at(turned_over(p, self.flip))
    }

    /// The direction to the eye.
    fn back(self) -> [f64; 3] {
        let b = self.proj.cam.basis().2;
        turned_over([b.x, b.y, b.z], self.flip)
    }

    fn eye(self) -> [f64; 3] {
        let e = self.proj.cam.eye();
        turned_over([e.x, e.y, e.z], self.flip)
    }

    /// The directions to the right, up, and to the eye.
    pub(super) fn axes(self) -> ([f64; 3], [f64; 3], [f64; 3]) {
        let (r, u, _) = self.proj.cam.basis();
        (turned_over([r.x, r.y, r.z], self.flip), turned_over([u.x, u.y, u.z], self.flip), self.back())
    }

    /// The way from `p` to the eye, of any length.
    pub(super) fn to_eye(self, p: [f64; 3]) -> [f64; 3] {
        if self.proj.cam.fov > 0.0 {
            let e = self.eye();
            [e[0] - p[0], e[1] - p[1], e[2] - p[2]]
        } else {
            self.back()
        }
    }

    /// Greater for a point nearer the eye.
    pub(super) fn nearness(self, p: [f64; 3]) -> f64 {
        if self.proj.cam.fov > 0.0 {
            let [x, y, z] = self.to_eye(p);
            -(x * x + y * y + z * z)
        } else {
            let b = self.back();
            p[0] * b[0] + p[1] * b[1] + p[2] * b[2]
        }
    }

    /// Screen points to a mm at `p`; 0 behind the eye.
    pub(super) fn scale(self, p: [f64; 3]) -> f64 {
        let (r, ..) = self.axes();
        let beside = [p[0] + r[0], p[1] + r[1], p[2] + r[2]];
        self.on_screen_at(p).zip(self.on_screen_at(beside)).map_or(0.0, |(a, b)| f64::from(a.distance(b)))
    }
}

/// Adds the face with these corners to `mesh`; one with a corner behind the eye is left out.
fn add_face(mesh: &mut egui::Mesh, proj: View<'_>, corners: [[f64; 3]; 4], colour: Color32) {
    add_shaded(mesh, proj, corners, [colour; 4]);
}

/// [`add_face`] with a colour for each corner.
pub(super) fn add_shaded(mesh: &mut egui::Mesh, proj: View<'_>, corners: [[f64; 3]; 4], colours: [Color32; 4]) {
    let mut on_screen = [Pos2::ZERO; 4];
    for (out, c) in on_screen.iter_mut().zip(corners) {
        match proj.on_screen_at(c) {
            Some(p) => *out = p,
            None => return,
        }
    }
    let base = mesh.vertices.len() as u32;
    for (p, colour) in on_screen.into_iter().zip(colours) {
        mesh.colored_vertex(p, colour);
    }
    mesh.add_triangle(base, base + 1, base + 2);
    mesh.add_triangle(base, base + 2, base + 3);
}

/// Draws the whole stock box, green, as [`Look`] says: the faces towards the eye, then the edges.
pub(super) fn paint_box(look: Look, stock: &Bounds, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    if !look.show_stock {
        return;
    }
    let green = solidcraft_theme::Tokens::get().sel_face_kept;
    let view = View { proj, flip: false };
    let (back, eye) = (view.back(), view.eye());
    let alpha = if look.translucent { STOCK_ALPHA } else { 255 };
    let mut mesh = egui::Mesh::default();
    for axis in 0..3 {
        for (far, side) in [(false, -1.0), (true, 1.0)] {
            let at = if far { stock.max[axis] } else { stock.min[axis] };
            let faces_eye = if proj.cam.fov > 0.0 { (eye[axis] - at) * side > 0.0 } else { back[axis] * side > 0.0 };
            if !faces_eye {
                continue;
            }
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let corner = |high_u: bool, high_v: bool| {
                let mut p = [at; 3];
                p[u] = if high_u { stock.max[u] } else { stock.min[u] };
                p[v] = if high_v { stock.max[v] } else { stock.min[v] };
                p
            };
            let mut n = [0.0; 3];
            n[axis] = side;
            add_face(
                &mut mesh,
                view,
                [corner(false, false), corner(true, false), corner(true, true), corner(false, true)],
                shaded(green, n, back, alpha),
            );
        }
    }
    painter.add(Shape::mesh(mesh));
    paint_edges(look, stock, painter, proj);
}

/// The stock box's edges, a darker green.
pub(super) fn paint_edges(look: Look, stock: &Bounds, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    if !look.show_stock {
        return;
    }
    let edge = egui::Stroke::new(1.25, mix(solidcraft_theme::Tokens::get().sel_face_kept, Color32::BLACK, 0.35));
    for (a, b) in stock.edges() {
        if let (Some(a), Some(b)) = (proj.on_screen_at(a), proj.on_screen_at(b)) {
            painter.line_segment([a, b], edge);
        }
    }
}

/// Draws the stock as cut so far (when [`Look`] shows it), the finished surfaces in the colour
/// `part`, the cutter turned by `spin`, and where each problem was.
pub(super) fn paint(sim: &SimView, look: Look, spin: f64, part: Color32, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    let view = View { proj, flip: sim.flipped };
    let (behind, in_front) = if look.show_stock { stock_meshes(sim, look, part, view) } else { Default::default() };
    painter.add(Shape::mesh(behind));
    if let Some(tool) = &sim.tool {
        painter.add(Shape::mesh(super::cutter::mesh(tool, sim.position, spin, sim.top, view)));
    }
    painter.add(Shape::mesh(in_front));
    paint_problems(sim, painter, view);
}

/// The stock as cut so far. Columns are drawn farthest first, so nearer ones cover them (a height
/// map needs no depth buffer). Two parts: what the cutter covers, and what covers the cutter.
fn stock_meshes(sim: &SimView, look: Look, part: Color32, view: View<'_>) -> (egui::Mesh, egui::Mesh) {
    let t = solidcraft_theme::Tokens::get();
    let m = &sim.map;
    let back = view.back();
    let (alpha, mark_alpha) = if look.translucent { (STOCK_ALPHA, MARK_ALPHA) } else { (255, 255) };
    let shade = |c: Color32, n: [f64; 3], alpha: u8| shaded(c, n, back, alpha);
    // Stock is green; what the cutter has cut is a paler green until it is down to the part.
    let stock = t.sel_face_kept;
    let cut = mix(stock, Color32::WHITE, 0.4);
    let gouge = mix(stock, t.error, 0.9);
    let left = mix(stock, t.warning, 0.8);
    let class = |i: usize, j: usize| sim.check.as_ref().and_then(|c| c.class.get(j * m.nx + i).copied()).unwrap_or(0);
    let uncut = (sim.top - 1e-3) as f32;
    let finished = sim.minutes >= sim.total;
    // The design's height in a column; the stock's bottom where there is no part.
    let design = |i: usize, j: usize| sim.check.as_ref().and_then(|c| c.design.get(j * m.nx + i).copied().flatten()).unwrap_or(sim.bottom);
    let height = |i: usize, j: usize| m.z.get(j * m.nx + i).copied().filter(|z| z.is_finite()).map_or(sim.bottom, f64::from);
    let (mut behind, mut in_front) = (egui::Mesh::default(), egui::Mesh::default());
    // The design's lowest and highest in a column and those round it: the stock's edge and the
    // design's can fall a column apart, most of all along a curve.
    let near = |i: usize, j: usize| {
        let columns = (j.saturating_sub(1)..=(j + 1).min(m.ny.saturating_sub(1)))
            .flat_map(|j| (i.saturating_sub(1)..=(i + 1).min(m.nx.saturating_sub(1))).map(move |i| (i, j)));
        columns.map(|(i, j)| design(i, j)).fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), z| (low.min(z), high.max(z)))
    };
    // A wall from `h` down to its neighbour, `next` (none: the stock's own outside, which stays
    // stock-coloured). The stretch where the design has a wall too is finished; the rest is cut.
    let wall = |h: f64, at: (usize, usize), next: Option<(usize, usize)>| -> [(f64, f64, Color32, u8); 3] {
        let Some((ni, nj)) = next else { return [(sim.bottom, h, stock, alpha), (h, h, stock, alpha), (h, h, stock, alpha)] };
        let below = height(ni, nj);
        if h <= below {
            return [(h, h, cut, alpha); 3];
        }
        let to = near(at.0, at.1).1.clamp(below, h);
        let from = near(ni, nj).0.clamp(below, h).min(to);
        [(below, from, cut, alpha), (from, to, part, 255), (to, h, cut, alpha)]
    };
    // How bright a column's walls are, by the way the stock falls away round it: walls stand out
    // from the level tops, and a round wall shades smoothly though its columns are square.
    let tone = |i: usize, j: usize| {
        let (mut fx, mut fy) = (0.0, 0.0);
        for b in j.saturating_sub(2)..=(j + 2).min(m.ny.saturating_sub(1)) {
            for a in i.saturating_sub(2)..=(i + 2).min(m.nx.saturating_sub(1)) {
                let z = height(a, b);
                fx -= (a as f64 - i as f64) * z;
                fy -= (b as f64 - j as f64) * z;
            }
        }
        let steep = cad_geom::det::hypot(fx, fy);
        if steep < 1e-9 { 0.8 } else { (0.78 + 0.16 * (0.8 * fx - 0.6 * fy) / steep) as f32 }
    };
    let walls = |c: Color32, i: usize, j: usize| mix(Color32::BLACK, c, tone(i, j));
    // Farthest first. A column can only hide those farther from the eye along both X and Y, so
    // drawing by that distance (in columns, summed over X and Y) never draws one over a column
    // in front of it. Under perspective that is from the eye's own spot; looking along a
    // direction (orthographic), from far along it.
    let perspective = view.proj.cam.fov > 0.0;
    let eye = view.eye();
    let (ex, ey) = ((eye[0] - m.x0) / m.cell - 0.5, (eye[1] - m.y0) / m.cell - 0.5);
    let side = |b: f64| if b >= 0.0 { 1.0 } else { -1.0 };
    let distance = |i: usize, j: usize| {
        let (i, j) = (i as f64, j as f64);
        if perspective { (i - ex).abs() + (j - ey).abs() } else { -(side(back[0]) * i + side(back[1]) * j) }
    };
    let mut order: Vec<(usize, usize)> = (0..m.ny).flat_map(|j| (0..m.nx).map(move |i| (i, j))).collect();
    order.sort_by(|a, b| distance(b.0, b.1).total_cmp(&distance(a.0, a.1)));
    // Which of a column's sides face the eye: towards +X (and +Y) or away.
    let plus_x = |i: usize| if perspective { ex > i as f64 } else { back[0] > 0.0 };
    let plus_y = |j: usize| if perspective { ey > j as f64 } else { back[1] > 0.0 };
    // Towards the eye from the cutter, seen from above; a column nearer the eye than the cutter's
    // own footprint covers it. From below, all of the stock does.
    let radius = sim.tool.as_ref().map_or(0.0, |t| t.diameter / 2.0);
    let [tx, ty, tz] = sim.position;
    let [bx, by, bz] = view.to_eye([tx, ty, tz]);
    let level = cad_geom::det::hypot(bx, by);
    let from_below = if perspective { eye[2] < sim.bottom } else { bz < 0.0 };
    let covers = |i: usize, j: usize| {
        let (x, y) = (m.x0 + (i as f64 + 0.5) * m.cell - tx, m.y0 + (j as f64 + 0.5) * m.cell - ty);
        let (along, aside) = ((x * bx + y * by) / level.max(1e-9), (x * by - y * bx) / level.max(1e-9));
        from_below || (level > 1e-6 && along > cad_geom::det::sqrt((radius * radius - aside * aside).max(0.0)))
    };
    for (i, j) in order {
        let h = height(i, j);
        let mesh = if covers(i, j) { &mut in_front } else { &mut behind };
        let mut quad = |corners: [[f64; 3]; 4], colour: Color32| add_face(mesh, view, corners, colour);
        let (xa, ya) = (m.x0 + i as f64 * m.cell, m.y0 + j as f64 * m.cell);
        let (xb, yb) = (xa + m.cell, ya + m.cell);
        // The sides that face the eye, down to the neighbour (or the stock bottom).
        let toward_x = if plus_x(i) { (i + 1 < m.nx).then_some((i + 1, j)) } else { i.checked_sub(1).map(|n| (n, j)) };
        let x_face = if plus_x(i) { xb } else { xa };
        let n = [if plus_x(i) { 1.0 } else { -1.0 }, 0.0, 0.0];
        for (low, high, colour, alpha) in wall(h, (i, j), toward_x) {
            if high > low + 1e-4 {
                quad([[x_face, ya, low], [x_face, yb, low], [x_face, yb, high], [x_face, ya, high]], shade(walls(colour, i, j), n, alpha));
            }
        }
        let toward_y = if plus_y(j) { (j + 1 < m.ny).then_some((i, j + 1)) } else { j.checked_sub(1).map(|n| (i, n)) };
        let y_face = if plus_y(j) { yb } else { ya };
        let n = [0.0, if plus_y(j) { 1.0 } else { -1.0 }, 0.0];
        for (low, high, colour, alpha) in wall(h, (i, j), toward_y) {
            if high > low + 1e-4 {
                quad([[xa, y_face, low], [xb, y_face, low], [xb, y_face, high], [xa, y_face, high]], shade(walls(colour, i, j), n, alpha));
            }
        }
        let (colour, alpha) = match class(i, j) {
            GOUGE => (gouge, mark_alpha),
            // Part way through, stock is still to be cut: what is left counts once the job is done.
            LEFT if finished => (left, alpha),
            _ if (h as f32) >= uncut => (stock, alpha),
            DONE => (part, 255),
            _ => (cut, alpha),
        };
        quad([[xa, ya, h], [xb, ya, h], [xb, yb, h], [xa, yb, h]], shade(colour, [0.0, 0.0, 1.0], alpha));
    }
    (behind, in_front)
}

/// A cross where the tip was at each problem so far.
fn paint_problems(sim: &SimView, painter: &egui::Painter, proj: View<'_>) {
    let t = solidcraft_theme::Tokens::get();
    let cross = egui::Stroke::new(2.0, t.error);
    for (_, at, _) in sim.problems.iter().filter(|(minutes, ..)| *minutes <= sim.minutes + 1e-6) {
        if let Some(p) = proj.on_screen_at(*at) {
            painter.line_segment([p + egui::vec2(-6.0, -6.0), p + egui::vec2(6.0, 6.0)], cross);
            painter.line_segment([p + egui::vec2(-6.0, 6.0), p + egui::vec2(6.0, -6.0)], cross);
        }
    }
}
