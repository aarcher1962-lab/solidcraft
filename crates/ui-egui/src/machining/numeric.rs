//! Machining's number fields. A number is taken whole: while it is typed nothing else hears of it,
//! and it counts once the field is left (Enter, Tab or a click elsewhere). Escape leaves the value as
//! it was. Only digits, one decimal point and, where a value may be negative, a minus sign can be typed.

use std::ops::RangeInclusive;

use egui::emath::Numeric;
use egui::{Event, ImeEvent};

use solidcraft_feature_machining::tools::Units;

use crate::ui_kit;

/// What happened to a field: its value changed, and the change is finished (not mid-drag).
pub(super) type Edit = (bool, bool);

/// A number being typed, its text once that is known, and the pass it was last seen in.
#[derive(Clone)]
struct Typed {
    value: f64,
    text: Option<String>,
    pass: u64,
}

/// A length in millimetres.
pub(super) fn length(ui: &mut egui::Ui, value: &mut f64, decimals: u8, range: RangeInclusive<f64>, speed: f64) -> Edit {
    let negative = *range.start() < 0.0;
    field(ui, value, Takes { negative, fraction: false }, |ui, value| ui_kit::bounded_length_field(ui, value, "mm", decimals, range, speed))
}

/// A tool's length (kept in mm) in the system the tool is given in. An inch size can be typed as a
/// fraction: 1/8.
pub(super) fn tool_length(ui: &mut egui::Ui, value: &mut f64, units: Units, decimals: u8, range: RangeInclusive<f64>, speed: f64) -> Edit {
    if units == Units::Metric {
        return length(ui, value, decimals, range, speed);
    }
    field(ui, value, Takes { negative: false, fraction: true }, |ui, value| ui_kit::bounded_length_field(ui, value, "in", 4, range, speed))
}

/// A tool's feed (kept in mm/min) in the system the tool is given in.
pub(super) fn tool_feed(ui: &mut egui::Ui, value: &mut f64, units: Units, range: RangeInclusive<f64>) -> Edit {
    if units == Units::Metric {
        return number(ui, value, range, 5.0, " mm/min");
    }
    let mut inches = (*value / 25.4 * 1000.0).round() / 1000.0;
    let edit = number(ui, &mut inches, range.start() / 25.4..=range.end() / 25.4, 0.2, " in/min");
    if edit.0 {
        *value = (inches * 25.4).clamp(*range.start(), *range.end());
    }
    edit
}

/// A plain number, or a whole one when `T` is an integer.
pub(super) fn number<T: Numeric>(ui: &mut egui::Ui, value: &mut T, range: RangeInclusive<T>, speed: f64, suffix: &str) -> Edit {
    let negative = range.start().to_f64() < 0.0;
    field(ui, value, Takes { negative, fraction: false }, |ui, value| ui_kit::number_field(ui, value, range, speed, suffix))
}

/// Whether Escape was spent this frame on giving up a number, so it doesn't close the dialog too.
pub(super) fn took_escape(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(escape_key())) == Some(ctx.cumulative_pass_nr())
}

/// Notes Enter before anything is drawn: the card takes the key, and is drawn before the dialogs.
pub(super) fn note_enter(ctx: &egui::Context) {
    if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(enter_key(), pass));
    }
}

fn enter_key() -> egui::Id {
    egui::Id::unique("machining_number_enter")
}

fn escape_key() -> egui::Id {
    egui::Id::unique("machining_number_escape")
}

/// What may be typed besides digits and a decimal point.
#[derive(Clone, Copy)]
struct Takes {
    /// A minus sign.
    negative: bool,
    /// A division line, as in 1/8.
    fraction: bool,
}

fn field<T: Numeric>(ui: &mut egui::Ui, value: &mut T, takes: Takes, add: impl FnOnce(&mut egui::Ui, &mut T) -> egui::Response) -> Edit {
    // The kit's fields take the next automatic id for the box that is typed in.
    let id = ui.next_auto_id();
    let key = id.with("machining_typed");
    let pass = ui.ctx().cumulative_pass_nr();
    // One left behind by a field that went away while it was typed in is not taken up again.
    let typed = ui.data(|d| d.get_temp::<Typed>(key)).filter(|t| pass <= t.pass.saturating_add(2));
    let focused = ui.memory(|m| m.has_focus(id));
    if focused {
        let mut now = typed.as_ref().and_then(|t| Written::new(ui.ctx(), id, t.text.as_deref()?));
        ui.input_mut(|i| i.events.retain_mut(|e| keep_numeric(e, &mut now, takes, T::INTEGRAL)));
    }
    let enter = focused && (ui.input(|i| i.key_pressed(egui::Key::Enter)) || ui.data(|d| d.get_temp::<u64>(enter_key())) == Some(pass));
    let mut shown = typed.as_ref().map_or(*value, |t| T::from_f64(t.value));
    let events = ui.output(|o| o.events.len());
    let r = add(ui, &mut shown);
    if enter {
        // Enter finishes the number, and does nothing else.
        ui.memory_mut(|m| m.surrender_focus(id));
        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    }
    if ui.memory(|m| m.has_focus(id)) {
        // egui says what the box holds whenever its text or its selection changes.
        let said = ui.output(|o| o.events.iter().skip(events).filter_map(|e| e.widget_info().current_text_value.clone()).next_back());
        let text = said.or_else(|| typed.and_then(|t| t.text));
        ui.data_mut(|d| d.insert_temp(key, Typed { value: shown.to_f64(), text, pass }));
        return (false, false);
    }
    ui.data_mut(|d| d.remove::<Typed>(key));
    if typed.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.data_mut(|d| d.insert_temp(escape_key(), pass));
        return (false, false);
    }
    let changed = shown.to_f64() != value.to_f64();
    *value = shown;
    (changed, r.drag_stopped() || (changed && !r.dragged()))
}

/// What a box holds, on both sides of what is selected in it.
struct Written {
    before: String,
    after: String,
}

impl Written {
    fn new(ctx: &egui::Context, id: egui::Id, text: &str) -> Option<Self> {
        let selected = egui::TextEdit::load_state(ctx, id)?.cursor.char_range()?.as_sorted_char_range();
        Some(Self { before: text.chars().take(selected.start.0).collect(), after: text.chars().skip(selected.end.0).collect() })
    }

    /// Takes `text` in place of the selection when what comes of it can still become a number.
    fn take(&mut self, text: &str) -> bool {
        let all = format!("{}{text}{}", self.before, self.after);
        let digits = all.strip_prefix('-').unwrap_or(&all);
        let fits = !digits.contains('-') && digits.matches('/').count() <= 1 && digits.split('/').all(|part| part.matches('.').count() <= 1);
        if fits {
            self.before.push_str(text);
        }
        fits
    }
}

/// Strips what is not part of a number from typed text; `false` drops the event, as when `now`, what
/// the box holds, would no longer be a number. Pasted text is taken only when all of it is one.
fn keep_numeric(event: &mut Event, now: &mut Option<Written>, takes: Takes, whole: bool) -> bool {
    let allowed = |c: char| c.is_ascii_digit() || (c == '.' && !whole) || (c == '-' && takes.negative) || (c == '/' && takes.fraction);
    let taken = match event {
        Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) => {
            text.retain(allowed);
            if text.is_empty() {
                return false;
            }
            text
        }
        Event::Paste(text) => {
            *text = text.trim().to_string();
            if !text.chars().all(allowed) || text.parse::<f64>().is_err() {
                return false;
            }
            text
        }
        Event::Ime(ImeEvent::Preedit { text, .. }) => return text.is_empty(),
        _ => return true,
    };
    now.as_mut().is_none_or(|now| now.take(taken))
}
