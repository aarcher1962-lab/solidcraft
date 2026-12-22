//! The Operation dialog's fields that only some kinds have: on the Geometry tab, what is cut; on
//! the Passes tab, how. Each edits the dialog's copy of the kind.

use serde_json::{Map, Value};
use solidcraft_feature_machining::operation::MAX_THREAD_PASSES;
use solidcraft_feature_machining::tools::{Shape, Tool};
use solidcraft_feature_machining::{FaceArea, Kind};

use super::{length_row, mm, numeric};
use crate::ui_kit;

/// What a kind is pointed at, and the settings the dialog sends by names of their own.
const SENT_APART: [&str; 10] = ["kind", "face", "faces", "edges", "side", "direction", "bottom_offset", "stock_to_leave", "clearance", "stepdown"];

/// Common threads: the name and the pitch (mm).
const THREADS: &[(&str, f64)] = &[
    ("M3 × 0.5", 0.5),
    ("M4 × 0.7", 0.7),
    ("M5 × 0.8", 0.8),
    ("M6 × 1", 1.0),
    ("M8 × 1.25", 1.25),
    ("M10 × 1.5", 1.5),
    ("M12 × 1.75", 1.75),
    ("M16 × 2", 2.0),
    ("1/4-20", 1.27),
    ("5/16-18", 25.4 / 18.0),
    ("3/8-16", 25.4 / 16.0),
    ("1/2-13", 25.4 / 13.0),
    ("5/8-11", 25.4 / 11.0),
    ("3/4-10", 2.54),
];

/// The settings only this kind has, as `machining.operation.add` takes them in `options`.
pub(super) fn options(kind: &Kind) -> Map<String, Value> {
    if matches!(kind, Kind::Contour(_) | Kind::Pocket(_) | Kind::Adaptive(_) | Kind::Drill(_)) {
        return Map::new();
    }
    match serde_json::to_value(kind) {
        Ok(Value::Object(map)) => map.into_iter().filter(|(k, _)| !SENT_APART.contains(&k.as_str())).collect(),
        _ => Map::new(),
    }
}

/// A checkbox under the fields' column.
fn check(ui: &mut egui::Ui, label: &str, value: &mut bool) {
    ui_kit::row(ui, "", |ui| ui_kit::checkbox(ui, label, value));
}

/// The Geometry tab's fields.
pub(super) fn geometry(ui: &mut egui::Ui, kind: &mut Kind) {
    match kind {
        Kind::Face(f) => {
            let mut area = usize::from(f.area == FaceArea::Face);
            let areas = [tr!("ui.machining.area_stock"), tr!("ui.machining.area_face")];
            if ui_kit::choice_row(ui, tr!("ui.machining.area"), "machining_face_area", &mut area, &areas).changed() {
                f.area = if area == 1 { FaceArea::Face } else { FaceArea::Stock };
            }
        }
        Kind::Trace(t) => {
            length_row(ui, tr!("ui.machining.trace_depth"), &mut t.depth, 0.0..=200.0);
        }
        Kind::Thread(t) => {
            // A size sets the pitch; a pitch of its own shows as Custom.
            let mut names = vec![tr!("ui.machining.thread_custom")];
            names.extend(THREADS.iter().map(|(name, _)| *name));
            let mut size = THREADS.iter().position(|(_, p)| (p - t.pitch).abs() < 1e-4).map_or(0, |i| i + 1);
            if ui_kit::choice_row(ui, tr!("ui.machining.thread_size"), "machining_thread_size", &mut size, &names).changed()
                && let Some((_, pitch)) = size.checked_sub(1).and_then(|i| THREADS.get(i))
            {
                t.pitch = *pitch;
            }
            ui_kit::row(ui, tr!("ui.machining.thread_pitch"), |ui| numeric::length(ui, &mut t.pitch, 3, 0.1..=20.0, 0.01));
            let mut hand = usize::from(t.left_hand);
            let hands = [tr!("ui.machining.right_hand"), tr!("ui.machining.left_hand")];
            if ui_kit::choice_row(ui, tr!("ui.machining.thread_hand"), "machining_thread_hand", &mut hand, &hands).changed() {
                t.left_hand = hand == 1;
            }
            ui_kit::row(ui, tr!("ui.machining.thread_depth"), |ui| numeric::length(ui, &mut t.depth, 3, 0.0..=20.0, 0.01));
            let note = tr!("ui.machining.thread_note", inside = &mm(t.cut_depth(true)), outside = &mm(t.cut_depth(false)));
            ui_kit::text(ui, &note, ui_kit::Text::Note("machining_thread_note"));
        }
        Kind::Circular(c) => {
            length_row(ui, tr!("ui.machining.around"), &mut c.around, 0.0..=500.0);
            ui_kit::text(ui, tr!("ui.machining.around_note"), ui_kit::Text::Note("machining_around_note"));
        }
        Kind::Engrave(e) => {
            length_row(ui, tr!("ui.machining.max_depth"), &mut e.max_depth, 0.0..=200.0);
            ui_kit::text(ui, tr!("ui.machining.max_depth_note"), ui_kit::Text::Note("machining_max_depth_note"));
        }
        Kind::Chamfer(c) => {
            length_row(ui, tr!("ui.machining.chamfer_width"), &mut c.width, 0.05..=50.0);
            length_row(ui, tr!("ui.machining.tip_offset"), &mut c.tip_offset, 0.0..=50.0);
            ui_kit::text(ui, tr!("ui.machining.chamfer_note"), ui_kit::Text::Note("machining_chamfer_note"));
        }
        Kind::Slot(_) => {
            ui_kit::text(ui, tr!("ui.machining.slot_note"), ui_kit::Text::Note("machining_slot_note"));
        }
        Kind::Contour(_) | Kind::Pocket(_) | Kind::Adaptive(_) | Kind::Drill(_) | Kind::Bore(_) => {}
    }
}

/// The Passes tab's fields.
pub(super) fn passes(ui: &mut egui::Ui, kind: &mut Kind, tool: Option<&Tool>) {
    let stepover = |ui: &mut egui::Ui, value: &mut f64| {
        length_row(ui, tr!("ui.machining.stepover_mm"), value, 0.0..=100.0);
        if *value == 0.0
            && let Some(t) = tool
        {
            let note = tr!("ui.machining.stepover_auto", step = &mm(t.stepover_mm()));
            ui_kit::text(ui, &note, ui_kit::Text::Note("machining_stepover_auto"));
        }
    };
    match kind {
        Kind::Face(f) => {
            check(ui, tr!("ui.machining.one_way"), &mut f.one_way);
            ui_kit::row(ui, tr!("ui.machining.pass_angle"), |ui| numeric::number(ui, &mut f.angle, 0.0..=180.0, 1.0, "°"));
            stepover(ui, &mut f.stepover);
            length_row(ui, tr!("ui.machining.extension"), &mut f.extension, 0.0..=500.0);
        }
        Kind::Slot(s) => check(ui, tr!("ui.machining.ramp"), &mut s.ramp),
        Kind::Thread(t) => {
            ui_kit::row(ui, tr!("ui.machining.thread_passes"), |ui| numeric::number(ui, &mut t.passes, 1..=MAX_THREAD_PASSES, 0.05, ""));
        }
        Kind::Bore(b) => {
            check(ui, tr!("ui.machining.clear_middle"), &mut b.clear_middle);
            check(ui, tr!("ui.machining.repeat_wall"), &mut b.repeat);
        }
        Kind::Circular(c) => stepover(ui, &mut c.stepover),
        Kind::Engrave(e) => {
            check(ui, tr!("ui.machining.clear_wide"), &mut e.clear_middle);
            if let Some(Shape::VBit { tip_angle, .. }) = tool.map(|t| t.shape) {
                let note = tr!("ui.machining.engrave_note", angle = &mm(tip_angle));
                ui_kit::text(ui, &note, ui_kit::Text::Note("machining_engrave_note"));
            }
        }
        Kind::Contour(_) | Kind::Pocket(_) | Kind::Adaptive(_) | Kind::Drill(_) | Kind::Trace(_) | Kind::Chamfer(_) => {}
    }
}
