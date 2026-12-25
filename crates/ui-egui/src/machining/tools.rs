//! Machining's tool library card: pick a tool, change its sizes and feeds, add or remove tools.
//! The library itself is the engine's (`machining.tools.*`), kept per user.

use serde_json::{Value, json};
use solidcraft_feature_machining::Operation;
use solidcraft_feature_machining::tools::{Shape, Tool, Units};

use super::{figures, numeric};
use crate::{SolveApp, ui_kit};

/// The shapes in the order the card lists them, with the kind `machining.tools.add` takes.
const KINDS: [&str; 5] = ["flat_end_mill", "ball_end_mill", "v_bit", "drill", "thread_mill"];

/// The card's state.
#[derive(Default)]
pub struct ToolsCard {
    open: bool,
    /// The operation whose own copy of its tool the card edits, instead of the library.
    of: Option<u32>,
    report: Option<Value>,
    error: Option<String>,
    selected: Option<u32>,
    /// A tool being changed, not yet sent.
    draft: Option<Tool>,
    /// The name being typed, sent when its field is left or with any other change.
    name: Option<(u32, String)>,
    /// A tool just made: its name is to be typed.
    name_new: Option<u32>,
    /// The part of the tool whose row the pointer is over: bright in the picture.
    lit: Option<figures::Part>,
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

/// A round button of a group of which one is chosen, with its label.
fn radio(ui: &mut egui::Ui, label: &str, on: bool) -> egui::Response {
    let t = solidcraft_theme::Tokens::get();
    let font = egui::FontId::proportional(t.font_label);
    let text = ui.painter().layout_no_wrap(label.to_string(), font, t.form_ink);
    let dot = t.space_16;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(dot + t.space_6 + text.size().x, t.control_height), egui::Sense::click());
    crate::scenario::publish_target(&format!("dialog:radio:{label}"), rect);
    let centre = egui::pos2(rect.left() + dot / 2.0, rect.center().y);
    let r = dot / 2.0 - 1.0;
    let fill = if response.hovered() { t.hover } else { t.control_fill };
    ui.painter().circle(centre, r, fill, egui::Stroke::new(1.5, if on { t.form_primary } else { t.control_border }));
    if on {
        ui.painter().circle_filled(centre, r * 0.55, t.form_primary);
    }
    ui.painter().galley(egui::pos2(rect.left() + dot + t.space_6, rect.center().y - text.size().y / 2.0), text, t.form_ink);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The two buttons that choose which tools are listed, metric or imperial; whether the choice changed.
pub(super) fn units_row(ui: &mut egui::Ui, units: &mut Units) -> bool {
    units_radios(ui, tr!("ui.machining.tool_units"), [tr!("ui.machining.metric"), tr!("ui.machining.imperial")], units)
}

/// The two buttons that say which system a tool's sizes are given in; whether the choice changed.
fn sizes_in_row(ui: &mut egui::Ui, units: &mut Units) -> bool {
    units_radios(ui, tr!("ui.machining.sold_in"), [tr!("ui.machining.metric_mm"), tr!("ui.machining.imperial_in")], units)
}

fn units_radios(ui: &mut egui::Ui, label: &str, [metric, imperial]: [&str; 2], units: &mut Units) -> bool {
    let before = *units;
    ui_kit::row(ui, label, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = solidcraft_theme::Tokens::get().space_16;
            for (label, one) in [(metric, Units::Metric), (imperial, Units::Imperial)] {
                if radio(ui, label, *units == one).clicked() {
                    *units = one;
                }
            }
        });
    });
    *units != before
}

/// The tool drop-down, `listed` in the library's order; whether another was picked. Each row
/// shows its tool's picture while the pointer is over it.
pub(super) fn tool_row(ui: &mut egui::Ui, label: &str, id: &str, index: &mut usize, listed: &[&Tool]) -> bool {
    let names: Vec<&str> = listed.iter().map(|t| t.name.as_str()).collect();
    let picked = ui_kit::row(ui, label, |ui| {
        ui_kit::dropdown_previews(ui, id, index, &names, |ui, i| {
            if let Some(t) = listed.get(i) {
                ui.set_max_width(230.0);
                figures::tool(ui, t, None);
            }
        })
    });
    picked.changed()
}

/// The library's tools in full, read from the engine the first time they are wanted.
pub(super) fn library_tools(app: &mut SolveApp) -> Vec<Tool> {
    if app.machining.tools.report.is_none()
        && let Ok(reply) = app.session.execute("machining.tools.list", &json!({}))
    {
        app.machining.tools.report = Some(reply.get("library").cloned().unwrap_or(reply));
    }
    let mut all = app.machining.tools.report.as_ref().map(tools).unwrap_or_default();
    all.sort_by(Tool::list_order);
    all
}

/// The ribbon's Tool Library: opens the card.
pub(crate) fn start(app: &mut SolveApp) {
    close_own(app);
    app.machining.tools.open = true;
    run(app, "machining.tools.list", &json!({}));
}

/// Opens the card on the tool of `operation` alone. An operation cuts with a copy of its tool, so
/// changing it leaves the library and the other operations as they are.
pub(super) fn open_own(app: &mut SolveApp, operation: u32) {
    app.machining.op_dialog = None;
    app.machining.setup_dialog = None;
    let card = &mut app.machining.tools;
    (card.open, card.of) = (true, Some(operation));
    (card.draft, card.name, card.name_new, card.error) = (None, None, None, None);
}

/// Closes the card if it is on an operation's tool.
pub(super) fn close_own(app: &mut SolveApp) {
    let card = &mut app.machining.tools;
    if card.of.take().is_some() {
        card.open = false;
        (card.draft, card.name, card.error) = (None, None, None);
    }
}

/// The operation `id`, as last reported.
fn operation(app: &SolveApp, id: u32) -> Option<Operation> {
    super::setups(app.machining.report.as_ref()?).into_iter().flat_map(|s| s.operations).find(|o| o.id == id)
}

/// Sends a change of the operation's own tool.
fn change_own(app: &mut SolveApp, operation: u32, params: &Value) {
    let changes = params.get("changes").cloned().unwrap_or_default();
    let done = super::dialogs::try_run(app, "machining.operation.edit", &json!({"operation": operation, "tool_changes": changes}));
    let card = &mut app.machining.tools;
    card.draft = None;
    match done {
        Ok(_) => (card.error, card.name) = (None, None),
        Err(e) => {
            card.error = Some(e.clone());
            app.set_status(e, true);
        }
    }
}

fn run(app: &mut SolveApp, id: &str, params: &Value) {
    if let Some(operation) = app.machining.tools.of {
        change_own(app, operation, params);
        return;
    }
    match app.session.execute(id, params) {
        Ok(reply) => {
            let card = &mut app.machining.tools;
            card.error = None;
            if let Some(tool) = reply.get("tool").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
                card.selected = Some(tool);
            }
            card.report = Some(reply.get("library").cloned().unwrap_or(reply));
            card.name = None;
        }
        // A name being typed stays, to go with the next change.
        Err(e) => {
            let text = e.to_string();
            app.set_status(text.clone(), true);
            app.machining.tools.error = Some(text);
            if let Ok(reply) = app.session.execute("machining.tools.list", &json!({})) {
                app.machining.tools.report = Some(reply.get("library").cloned().unwrap_or(reply));
            }
        }
    }
    app.machining.tools.draft = None;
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

/// A new tool's name until it is given one: "New tool", numbered when that is taken.
fn unused_name(all: &[Tool]) -> String {
    let base = tr!("ui.machining.new_tool_name");
    let taken = |name: &str| all.iter().any(|t| t.name == name);
    if !taken(base) {
        return base.to_string();
    }
    (2..=all.len() + 2).map(|n| format!("{base} {n}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

/// `t` with its sizes given in `units`. The tool stays the same size; a new one not changed yet
/// becomes the usual size of that system.
fn retagged(t: &Tool, units: Units) -> Tool {
    let usual = |units: Units| Tool { id: t.id, name: t.name.clone(), ..Tool::new(t.shape, units) };
    if *t == usual(t.units()) { usual(units) } else { Tool { units: Some(units), ..t.clone() } }
}

/// Draws the tool library card while it is open.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    if !app.machining.tools.open {
        return;
    }
    let report = app.machining.tools.report.clone().unwrap_or(Value::Null);
    let of = app.machining.tools.of.map(|id| operation(app, id));
    if matches!(of, Some(None)) {
        // The operation is gone.
        close_own(app);
        return;
    }
    let of = of.flatten();
    let mut all = of.as_ref().map_or_else(|| tools(&report), |o| vec![o.tool.clone()]);
    all.sort_by(Tool::list_order);
    let selected = of.as_ref().map(|o| o.tool.id).or(app.machining.tools.selected);
    let chosen = all.iter().find(|t| Some(t.id) == selected);
    // The system listed: the chosen tool's, else the one last picked.
    let mut units = chosen.map(Tool::units).or(app.machining.units).or_else(|| all.first().map(Tool::units)).unwrap_or(Units::Metric);
    let current = chosen.or_else(|| all.iter().find(|t| t.units() == units)).cloned();
    let lit = app.machining.tools.lit;
    let mut now_lit = None;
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
    let kept = report.get("path").filter(|_| of.is_none()).and_then(Value::as_str).map(|p| tr!(app, "ui.machining.kept_in", file = p).to_string());
    let summary = tool.as_ref().map(|t| match t.units() {
        Units::Metric => tr!(app, "ui.machining.tool_summary", load = &short(t.chip_load(), 4), step = &short(t.stepover_mm(), 2)).to_string(),
        Units::Imperial => {
            let (load, step) = (short(t.chip_load() / 25.4, 5), short(t.stepover_mm() / 25.4, 4));
            tr!(app, "ui.machining.tool_summary_in", load = &load, step = &step).to_string()
        }
    });
    let w = Words::new(app);
    let title = match &of {
        Some(o) => tr!(app, "ui.machining.tool_of", operation = &o.name).to_string(),
        None => tr!(app, "cmd.machining.tools.list").to_string(),
    };
    let error = app.machining.tools.error.clone();
    let mut action: Option<(&'static str, Value)> = None;
    let mut select: Option<u32> = None;
    let mut draft_changed = false;
    let mut name_typed = false;
    let mut name_dropped = false;
    let name_new = app.machining.tools.name_new;
    let closed = ui_kit::Window::new(egui::Id::unique("sc_machining_tools"), "library", &title).show_body(ctx, |ui| {
        // Above the rows and out of their scrolling, so the picture stays while they are read.
        let listed: Vec<&Tool>;
        if of.is_some() {
            ui_kit::text(ui, tr!("ui.machining.tool_of_note"), ui_kit::Text::Note("machining_tool_of_note"));
            listed = Vec::new();
        } else if units_row(ui, &mut units) {
            listed = all.iter().filter(|t| t.units() == units).collect();
            select = tool.as_ref().and_then(|t| t.nearest(listed.iter().copied())).or(listed.first().copied()).map(|t| t.id).or(Some(0));
        } else {
            listed = all.iter().filter(|t| t.units() == units).collect();
        }
        if let Some(t) = &tool {
            let mut index = listed.iter().position(|x| x.id == t.id).unwrap_or(usize::MAX);
            if of.is_none() && tool_row(ui, &w.tool, "machining_tool", &mut index, &listed) {
                select = listed.get(index).map(|t| t.id).or(select);
            }
            figures::tool(ui, t, lit);
        }
        super::scrolling(ui, "machining_tools_card", |ui| {
            if tool.is_none() {
                let none = if all.is_empty() { w.no_tools.as_str() } else { tr!("ui.machining.no_tools_in_units") };
                ui_kit::text(ui, none, ui_kit::Text::Note("machining_no_tools"));
            }
            // An operation always has its one tool.
            if of.is_none() {
                ui.horizontal(|ui| {
                    if ui_kit::button(ui, w.new_tool.as_str(), ui_kit::Button::Small).clicked() {
                        action = Some(("machining.tools.add", json!({"units": units, "name": unused_name(&all)})));
                    }
                    if let Some(t) = &tool
                        && ui_kit::button(ui, w.remove_tool.as_str(), ui_kit::Button::Small).clicked()
                    {
                        action = Some(("machining.tools.remove", json!({"tool": t.id})));
                    }
                });
            }
            if let Some(error) = &error {
                ui_kit::text(ui, error, ui_kit::Text::Error("machining_tool_error"));
            }
            if let Some(kept) = &kept {
                ui_kit::text(ui, kept, ui_kit::Text::Note("machining_tool_kept"));
            }
            let Some(t) = tool.as_mut() else {
                return;
            };
            let (enter, field) = ui_kit::row(ui, &w.name, |ui| ui_kit::text_field_reserving(ui, &mut name, "", 0.0));
            name_typed = field.changed();
            if name_new == Some(t.id) {
                // Ready to be typed over.
                field.request_focus();
                ui_kit::select_all_text(ui.ctx(), field.id, &name);
            }
            // Left by Escape, the name stays as it was. Left any other way, it is kept.
            name_dropped = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            if !name_dropped && !name.trim().is_empty() && name.trim() != t.name {
                // Every change below is sent with it.
                t.name = name.trim().to_string();
                if (enter || field.lost_focus()) && action.is_none() {
                    action = Some(("machining.tools.edit", send(t)));
                }
            }
            let kinds: Vec<&str> = w.kinds.iter().map(String::as_str).collect();
            let mut kind = match t.shape {
                Shape::FlatEndMill => 0,
                Shape::BallEndMill => 1,
                Shape::VBit { .. } => 2,
                Shape::Drill { .. } => 3,
                Shape::ThreadMill { .. } => 4,
            };
            if ui_kit::choice_row(ui, &w.kind, "machining_tool_kind", &mut kind, &kinds).changed() {
                let mut reshaped = t.clone();
                reshaped.shape = match KINDS.get(kind).copied() {
                    Some("ball_end_mill") => Shape::BallEndMill,
                    Some("v_bit") => Shape::VBit { tip_angle: 90.0, tip_diameter: 0.0 },
                    Some("drill") => Shape::Drill { point_angle: 118.0 },
                    Some("thread_mill") => Shape::ThreadMill { tooth_angle: 60.0, neck_diameter: t.diameter * 0.6 },
                    _ => Shape::FlatEndMill,
                };
                action = Some(("machining.tools.edit", send(&reshaped)));
                return;
            }
            // The tool's own system: which list it is in, and what its sizes are shown in.
            let mut given = t.units();
            if sizes_in_row(ui, &mut given) {
                action = Some(("machining.tools.edit", send(&retagged(t, given))));
                return;
            }
            let mut fin = false;
            let mut track = |(changed, done): numeric::Edit| {
                draft_changed |= changed;
                fin |= done;
            };
            ui_kit::text(ui, &w.geometry, ui_kit::Text::Heading("machining_tool_geometry"));
            use figures::Part;
            // A row whose part of the tool is lit while the pointer is over it.
            let mut part = |ui: &mut egui::Ui, which: Part, label: &str, add: &mut dyn FnMut(&mut egui::Ui) -> numeric::Edit| {
                let top = ui.cursor().top();
                track(ui_kit::row(ui, label, |ui| add(ui)));
                let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.min_rect().bottom());
                crate::scenario::publish_rect(&format!("dialog:machining_part:{which:?}"), rect);
                if ui.rect_contains_pointer(rect) {
                    now_lit = Some(which);
                }
            };
            part(ui, Part::Diameter, &w.diameter, &mut |ui| numeric::tool_length(ui, &mut t.diameter, given, 3, 0.1..=50.0, 0.01));
            let mut shank = t.shank();
            part(ui, Part::Shank, tr!("ui.machining.shank_diameter"), &mut |ui| {
                let edit = numeric::tool_length(ui, &mut shank, given, 3, 0.1..=50.0, 0.01);
                if edit.0 || edit.1 {
                    t.shank_diameter = shank;
                }
                edit
            });
            part(ui, Part::Flutes, &w.flutes, &mut |ui| numeric::number(ui, &mut t.flutes, 1..=12, 0.05, ""));
            part(ui, Part::FluteLength, &w.flute_length, &mut |ui| numeric::tool_length(ui, &mut t.flute_length, given, 2, 0.1..=200.0, 0.1));
            part(ui, Part::Stickout, &w.stickout, &mut |ui| numeric::tool_length(ui, &mut t.stickout, given, 2, 0.1..=300.0, 0.1));
            match &mut t.shape {
                Shape::VBit { tip_angle, tip_diameter } => {
                    part(ui, Part::Angle, &w.tip_angle, &mut |ui| numeric::number(ui, tip_angle, 10.0..=170.0, 0.5, "°"));
                    part(ui, Part::TipDiameter, &w.tip_diameter, &mut |ui| numeric::tool_length(ui, tip_diameter, given, 2, 0.0..=50.0, 0.01));
                }
                Shape::Drill { point_angle } => {
                    part(ui, Part::Angle, &w.point_angle, &mut |ui| numeric::number(ui, point_angle, 60.0..=180.0, 0.5, "°"));
                }
                Shape::ThreadMill { tooth_angle, neck_diameter } => {
                    part(ui, Part::Angle, tr!("ui.machining.tooth_angle"), &mut |ui| numeric::number(ui, tooth_angle, 30.0..=90.0, 0.5, "°"));
                    part(ui, Part::Neck, tr!("ui.machining.neck_diameter"), &mut |ui| {
                        numeric::tool_length(ui, neck_diameter, given, 2, 0.1..=50.0, 0.01)
                    });
                }
                Shape::FlatEndMill | Shape::BallEndMill => {}
            }
            ui_kit::text(ui, &w.feeds, ui_kit::Text::Heading("machining_tool_feeds"));
            let c = &mut t.cutting;
            track(ui_kit::row(ui, &w.spindle, |ui| numeric::number(ui, &mut c.spindle_rpm, 1.0..=60_000.0, 10.0, " rpm")));
            track(ui_kit::row(ui, &w.feed, |ui| numeric::tool_feed(ui, &mut c.feed, given, 1.0..=20_000.0)));
            track(ui_kit::row(ui, &w.plunge, |ui| numeric::tool_feed(ui, &mut c.plunge_feed, given, 1.0..=20_000.0)));
            track(ui_kit::row(ui, &w.stepdown, |ui| numeric::tool_length(ui, &mut c.stepdown, given, 2, 0.01..=200.0, 0.01)));
            let mut percent = c.stepover * 100.0;
            let r = ui_kit::row(ui, &w.stepover, |ui| numeric::number(ui, &mut percent, 1.0..=100.0, 0.5, " %"));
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
    if of.is_none() {
        app.machining.units = Some(units);
    }
    if now_lit != lit {
        ctx.request_repaint();
    }
    let card = &mut app.machining.tools;
    card.lit = now_lit;
    if draft_changed {
        card.draft = tool.clone();
    }
    if name_typed && let Some(t) = &tool {
        card.name = Some((t.id, name));
    }
    if name_dropped {
        card.name = None;
    }
    card.name_new = None;
    // Going to another tool, or away, keeps what was typed for this one.
    let leaving = select.is_some() || closed || action.as_ref().is_some_and(|(id, _)| *id == "machining.tools.add");
    let typed = card.draft.is_some() || card.name.is_some();
    if leaving
        && typed
        && let Some(t) = &tool
    {
        run(app, "machining.tools.edit", &send(t));
    }
    if let Some(id) = select {
        let card = &mut app.machining.tools;
        card.selected = Some(id);
        card.draft = None;
        card.name = None;
    }
    if let Some((id, params)) = action {
        run(app, id, &params);
        if id == "machining.tools.add" && app.machining.tools.error.is_none() {
            app.machining.tools.name_new = app.machining.tools.selected;
        }
    }
    if closed {
        app.machining.tools.open = false;
        app.machining.tools.of = None;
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
    kinds: [String; 5],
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
                tr!(app, "ui.machining.thread_mill").to_string(),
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
