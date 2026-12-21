//! Machining's tool library card: pick a tool, change its sizes and feeds, add or remove tools.
//! The library itself is the engine's (`machining.tools.*`), kept per user.

use serde_json::{Value, json};
use solidcraft_feature_machining::tools::{Shape, Tool};

use crate::{SolveApp, ui_kit};

/// The shapes in the order the card lists them, with the kind `machining.tools.add` takes.
const KINDS: [&str; 4] = ["flat_end_mill", "ball_end_mill", "v_bit", "drill"];

/// The card's state.
#[derive(Default)]
pub struct ToolsCard {
    open: bool,
    report: Option<Value>,
    error: Option<String>,
    selected: Option<u32>,
    /// A tool being changed, not yet sent.
    draft: Option<Tool>,
    /// The name being typed, sent on Enter.
    name: Option<(u32, String)>,
}

/// The tools in a report (each without its reported chip load); one the card can't read is left out.
fn tools(report: &Value) -> Vec<Tool> {
    report
        .get("tools")
        .and_then(Value::as_array)
        .map(|all| {
            all.iter()
                .filter_map(|v| {
                    let mut v = v.clone();
                    if let Value::Object(map) = &mut v {
                        map.remove("chip_load");
                    }
                    serde_json::from_value(v).ok()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The library's tools as `(id, name)`, read from the engine the first time they are wanted.
pub(super) fn library(app: &mut SolveApp) -> Vec<(u32, String)> {
    library_tools(app).into_iter().map(|t| (t.id, t.name)).collect()
}

/// The library's tools in full, read from the engine the first time they are wanted.
pub(super) fn library_tools(app: &mut SolveApp) -> Vec<Tool> {
    if app.machining.tools.report.is_none()
        && let Ok(reply) = app.session.execute("machining.tools.list", &json!({}))
    {
        app.machining.tools.report = Some(reply.get("library").cloned().unwrap_or(reply));
    }
    app.machining.tools.report.as_ref().map(tools).unwrap_or_default()
}

/// The ribbon's Tool Library: opens the card.
pub(crate) fn start(app: &mut SolveApp) {
    app.machining.tools.open = true;
    run(app, "machining.tools.list", &json!({}));
}

fn run(app: &mut SolveApp, id: &str, params: &Value) {
    match app.session.execute(id, params) {
        Ok(reply) => {
            let card = &mut app.machining.tools;
            card.error = None;
            if let Some(tool) = reply.get("tool").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
                card.selected = Some(tool);
            }
            card.report = Some(reply.get("library").cloned().unwrap_or(reply));
        }
        Err(e) => {
            let text = e.to_string();
            app.set_status(text.clone(), true);
            app.machining.tools.error = Some(text);
            if let Ok(reply) = app.session.execute("machining.tools.list", &json!({})) {
                app.machining.tools.report = Some(reply);
            }
        }
    }
    app.machining.tools.draft = None;
    app.machining.tools.name = None;
}

/// `mm`-style number: up to `places` decimals, trailing zeros dropped.
fn short(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// A finished edit of a field: the whole tool, sent as its changes.
fn send(tool: &Tool) -> Value {
    let mut changes = serde_json::to_value(tool).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut changes {
        map.remove("id");
    }
    json!({"tool": tool.id, "changes": changes})
}

/// Draws the tool library card while it is open.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    if !app.machining.tools.open {
        return;
    }
    let report = app.machining.tools.report.clone().unwrap_or(Value::Null);
    let all = tools(&report);
    let selected = app.machining.tools.selected;
    let current = all.iter().find(|t| Some(t.id) == selected).or_else(|| all.first()).cloned();
    let mut tool = app.machining.tools.draft.clone().filter(|d| current.as_ref().is_some_and(|c| c.id == d.id)).or_else(|| current.clone());
    let mut name = app
        .machining
        .tools
        .name
        .clone()
        .filter(|(id, _)| tool.as_ref().is_some_and(|t| t.id == *id))
        .map(|(_, n)| n)
        .or_else(|| tool.as_ref().map(|t| t.name.clone()))
        .unwrap_or_default();
    let kept = report.get("path").and_then(Value::as_str).map(|p| tr!(app, "ui.machining.kept_in", file = p).to_string());
    let summary =
        tool.as_ref().map(|t| tr!(app, "ui.machining.tool_summary", load = &short(t.chip_load(), 4), step = &short(t.stepover_mm(), 2)).to_string());
    let w = Words::new(app);
    let title = tr!(app, "cmd.machining.tools.list").to_string();
    let error = app.machining.tools.error.clone();
    let mut action: Option<(&'static str, Value)> = None;
    let mut select: Option<u32> = None;
    let mut draft_changed = false;
    let mut name_typed = false;
    let closed = ui_kit::Window::new(egui::Id::unique("sc_machining_tools"), "library", &title).show_body(ctx, |ui| {
        super::scrolling(ui, "machining_tools_card", |ui| {
            if let Some(t) = &tool {
                let names: Vec<&str> = all.iter().map(|t| t.name.as_str()).collect();
                let mut index = all.iter().position(|x| x.id == t.id).unwrap_or(0);
                if ui_kit::choice_row(ui, &w.tool, "machining_tool", &mut index, &names).changed()
                    && let Some(next) = all.get(index)
                {
                    select = Some(next.id);
                }
            } else {
                ui_kit::text(ui, &w.no_tools, ui_kit::Text::Note("machining_no_tools"));
            }
            ui.horizontal(|ui| {
                if ui_kit::button(ui, w.new_tool.as_str(), ui_kit::Button::Small).clicked() {
                    action = Some(("machining.tools.add", json!({})));
                }
                if let Some(t) = &tool
                    && ui_kit::button(ui, w.remove_tool.as_str(), ui_kit::Button::Small).clicked()
                {
                    action = Some(("machining.tools.remove", json!({"tool": t.id})));
                }
            });
            if let Some(error) = &error {
                ui_kit::text(ui, error, ui_kit::Text::Error("machining_tool_error"));
            }
            if let Some(kept) = &kept {
                ui_kit::text(ui, kept, ui_kit::Text::Note("machining_tool_kept"));
            }
            let Some(t) = tool.as_mut() else {
                return;
            };
            let (enter, typed) = ui_kit::text_row(ui, &w.name, &mut name, "");
            name_typed = typed;
            if enter {
                let mut named = t.clone();
                named.name = name.clone();
                action = Some(("machining.tools.edit", send(&named)));
            }
            let kinds: Vec<&str> = w.kinds.iter().map(String::as_str).collect();
            let mut kind = match t.shape {
                Shape::FlatEndMill => 0,
                Shape::BallEndMill => 1,
                Shape::VBit { .. } => 2,
                Shape::Drill { .. } => 3,
            };
            if ui_kit::choice_row(ui, &w.kind, "machining_tool_kind", &mut kind, &kinds).changed() {
                let mut reshaped = t.clone();
                reshaped.shape = match KINDS.get(kind).copied() {
                    Some("ball_end_mill") => Shape::BallEndMill,
                    Some("v_bit") => Shape::VBit { tip_angle: 90.0, tip_diameter: 0.0 },
                    Some("drill") => Shape::Drill { point_angle: 118.0 },
                    _ => Shape::FlatEndMill,
                };
                action = Some(("machining.tools.edit", send(&reshaped)));
                return;
            }
            let mut fin = false;
            let mut track = |r: egui::Response| {
                draft_changed |= r.changed();
                fin |= r.drag_stopped() || (r.changed() && !r.dragged());
            };
            ui_kit::text(ui, &w.geometry, ui_kit::Text::Heading("machining_tool_geometry"));
            track(ui_kit::row(ui, &w.diameter, |ui| ui_kit::bounded_length_field(ui, &mut t.diameter, "mm", 3, 0.1..=50.0, 0.01)));
            track(ui_kit::row(ui, &w.flutes, |ui| ui_kit::number_field(ui, &mut t.flutes, 1..=12, 0.05, "")));
            track(ui_kit::row(ui, &w.flute_length, |ui| ui_kit::bounded_length_field(ui, &mut t.flute_length, "mm", 2, 0.1..=200.0, 0.1)));
            track(ui_kit::row(ui, &w.stickout, |ui| ui_kit::bounded_length_field(ui, &mut t.stickout, "mm", 2, 0.1..=300.0, 0.1)));
            match &mut t.shape {
                Shape::VBit { tip_angle, tip_diameter } => {
                    track(ui_kit::row(ui, &w.tip_angle, |ui| ui_kit::number_field(ui, tip_angle, 10.0..=170.0, 0.5, "°")));
                    track(ui_kit::row(ui, &w.tip_diameter, |ui| ui_kit::bounded_length_field(ui, tip_diameter, "mm", 2, 0.0..=50.0, 0.01)));
                }
                Shape::Drill { point_angle } => {
                    track(ui_kit::row(ui, &w.point_angle, |ui| ui_kit::number_field(ui, point_angle, 60.0..=180.0, 0.5, "°")));
                }
                Shape::FlatEndMill | Shape::BallEndMill => {}
            }
            ui_kit::text(ui, &w.feeds, ui_kit::Text::Heading("machining_tool_feeds"));
            let c = &mut t.cutting;
            track(ui_kit::row(ui, &w.spindle, |ui| ui_kit::number_field(ui, &mut c.spindle_rpm, 1.0..=60_000.0, 10.0, " rpm")));
            track(ui_kit::row(ui, &w.feed, |ui| ui_kit::number_field(ui, &mut c.feed, 1.0..=20_000.0, 5.0, " mm/min")));
            track(ui_kit::row(ui, &w.plunge, |ui| ui_kit::number_field(ui, &mut c.plunge_feed, 1.0..=20_000.0, 5.0, " mm/min")));
            track(ui_kit::row(ui, &w.stepdown, |ui| ui_kit::bounded_length_field(ui, &mut c.stepdown, "mm", 2, 0.01..=200.0, 0.01)));
            let mut percent = c.stepover * 100.0;
            let r = ui_kit::row(ui, &w.stepover, |ui| ui_kit::number_field(ui, &mut percent, 1.0..=100.0, 0.5, " %"));
            c.stepover = percent / 100.0;
            track(r);
            if let Some(summary) = &summary {
                ui_kit::text(ui, summary, ui_kit::Text::Note("machining_tool_summary"));
            }
            if fin && action.is_none() {
                action = Some(("machining.tools.edit", send(t)));
            }
        });
    });
    let card = &mut app.machining.tools;
    if draft_changed {
        card.draft = tool.clone();
    }
    if name_typed && let Some(t) = &tool {
        card.name = Some((t.id, name));
    }
    if let Some(id) = select {
        card.selected = Some(id);
        card.draft = None;
        card.name = None;
    }
    if let Some((id, params)) = action {
        run(app, id, &params);
    }
    if closed {
        app.machining.tools.open = false;
        app.machining.tools.draft = None;
        app.machining.tools.name = None;
    }
}

/// The card's words, read once a frame.
struct Words {
    tool: String,
    no_tools: String,
    new_tool: String,
    remove_tool: String,
    name: String,
    kind: String,
    kinds: [String; 4],
    geometry: String,
    diameter: String,
    flutes: String,
    flute_length: String,
    stickout: String,
    tip_angle: String,
    tip_diameter: String,
    point_angle: String,
    feeds: String,
    spindle: String,
    feed: String,
    plunge: String,
    stepdown: String,
    stepover: String,
}

impl Words {
    fn new(app: &SolveApp) -> Self {
        Words {
            tool: tr!(app, "ui.machining.tool").to_string(),
            no_tools: tr!(app, "ui.machining.no_tools").to_string(),
            new_tool: tr!(app, "cmd.machining.tools.add").to_string(),
            remove_tool: tr!(app, "cmd.machining.tools.remove").to_string(),
            name: tr!(app, "ui.machining.tool_name").to_string(),
            kind: tr!(app, "ui.machining.tool_kind").to_string(),
            kinds: [
                tr!(app, "ui.machining.flat_end_mill").to_string(),
                tr!(app, "ui.machining.ball_end_mill").to_string(),
                tr!(app, "ui.machining.v_bit").to_string(),
                tr!(app, "ui.machining.drill").to_string(),
            ],
            geometry: tr!(app, "ui.machining.tool_geometry").to_string(),
            diameter: tr!(app, "ui.machining.diameter").to_string(),
            flutes: tr!(app, "ui.machining.flutes").to_string(),
            flute_length: tr!(app, "ui.machining.flute_length").to_string(),
            stickout: tr!(app, "ui.machining.stickout").to_string(),
            tip_angle: tr!(app, "ui.machining.tip_angle").to_string(),
            tip_diameter: tr!(app, "ui.machining.tip_diameter").to_string(),
            point_angle: tr!(app, "ui.machining.point_angle").to_string(),
            feeds: tr!(app, "ui.machining.feeds_speeds").to_string(),
            spindle: tr!(app, "ui.machining.spindle_speed").to_string(),
            feed: tr!(app, "ui.machining.cutting_feed").to_string(),
            plunge: tr!(app, "ui.machining.plunge_feed").to_string(),
            stepdown: tr!(app, "ui.machining.stepdown").to_string(),
            stepover: tr!(app, "ui.machining.stepover").to_string(),
        }
    }
}
