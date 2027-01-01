//! The Operation dialog's fields that only some kinds have: on the Geometry tab, what is cut; on
//! the Passes tab, how. Each edits the dialog's copy of the kind.

use serde_json::{Map, Value, json};
use solidcraft_feature_machining::operation::{MAX_SIDE_PASSES, MAX_THREAD_PASSES};
use solidcraft_feature_machining::tools::{Shape, Tool};
use solidcraft_feature_machining::{Entry, FaceArea, Kind, LiftTo, Linking, Strategy, Surfacing};

use super::{length_row, mm, numeric};
use crate::ui_kit;

/// What a kind is pointed at, and the settings the dialog sends by names of their own.
const SENT_APART: [&str; 12] =
    ["kind", "strategy", "face", "faces", "edges", "side", "direction", "bottom_offset", "stock_to_leave", "clearance", "stepdown", "finishing"];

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
    if let Kind::Contour(c) = kind {
        return [("tab_spots".to_string(), json!(c.tab_spots))].into_iter().collect();
    }
    if matches!(kind, Kind::Pocket(_) | Kind::Adaptive(_) | Kind::Drill(_)) {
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
        Kind::Surface(x) => {
            if x.strategy.centred() {
                check(ui, tr!("ui.machining.own_centre"), &mut x.own_centre);
                if x.own_centre {
                    length_row(ui, tr!("ui.machining.centre_x"), &mut x.centre_x, -1e5..=1e5);
                    length_row(ui, tr!("ui.machining.centre_y"), &mut x.centre_y, -1e5..=1e5);
                }
            }
            if matches!(x.strategy, Strategy::Spiral | Strategy::Radial) {
                length_row(ui, tr!("ui.machining.inner_radius"), &mut x.inner_radius, 0.0..=1e4);
            }
            if x.strategy.slopes() {
                degrees(ui, tr!("ui.machining.slope_from"), &mut x.slope_from, 0.0..=89.0);
                degrees(ui, tr!("ui.machining.slope_to"), &mut x.slope_to, 1.0..=90.0);
                ui_kit::text(ui, tr!("ui.machining.slope_note"), ui_kit::Text::Note("machining_slope_note"));
            }
            match x.strategy {
                Strategy::SteepShallow => {
                    degrees(ui, tr!("ui.machining.threshold"), &mut x.threshold, 1.0..=89.0);
                    degrees(ui, tr!("ui.machining.overlap"), &mut x.overlap, 0.0..=45.0);
                    ui_kit::text(ui, tr!("ui.machining.threshold_note"), ui_kit::Text::Note("machining_threshold_note"));
                }
                Strategy::Project => {
                    length_row(ui, tr!("ui.machining.project_depth"), &mut x.depth, 0.0..=200.0);
                }
                Strategy::Corner => {
                    length_row(ui, tr!("ui.machining.previous_tool"), &mut x.previous_diameter, 0.0..=500.0);
                    ui_kit::text(ui, tr!("ui.machining.previous_tool_note"), ui_kit::Text::Note("machining_previous_tool_note"));
                }
                _ => {}
            }
        }
        Kind::Contour(_) | Kind::Pocket(_) | Kind::Adaptive(_) | Kind::Drill(_) | Kind::Bore(_) => {}
    }
}

fn degrees(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>) {
    ui_kit::row(ui, label, |ui| numeric::number(ui, value, range, 1.0, "°"));
}

/// A 3D operation's fields on the Passes tab.
fn surface_passes(ui: &mut egui::Ui, x: &mut Surfacing, tool: Option<&Tool>) {
    let s = x.strategy;
    if s == Strategy::Parallel {
        degrees(ui, tr!("ui.machining.pass_angle"), &mut x.angle, -360.0..=360.0);
        check(ui, tr!("ui.machining.one_way"), &mut x.one_way);
        check(ui, tr!("ui.machining.cross_passes"), &mut x.cross);
    }
    if matches!(s, Strategy::Blend | Strategy::Flow) {
        check(ui, tr!("ui.machining.across"), &mut x.across);
    }
    if s == Strategy::SteepShallow {
        check(ui, tr!("ui.machining.shallow_lines"), &mut x.shallow_lines);
    }
    if s == Strategy::Pencil {
        ui_kit::row(ui, tr!("ui.machining.side_passes"), |ui| numeric::number(ui, &mut x.side_passes, 0..=MAX_SIDE_PASSES, 0.05, ""));
    }
    if s.steps_over() && (s != Strategy::Pencil || x.side_passes > 0) {
        length_row(ui, tr!("ui.machining.stepover_mm"), &mut x.stepover, 0.0..=100.0);
        if x.stepover == 0.0
            && let Some(t) = tool
        {
            let note = tr!("ui.machining.stepover_auto_3d", step = &mm(x.step_over(t)));
            ui_kit::text(ui, &note, ui_kit::Text::Note("machining_stepover_auto"));
        }
    }
    if s == Strategy::Adaptive3d {
        length_row(ui, tr!("ui.machining.load_3d"), &mut x.load, 0.0..=100.0);
    }
    if !s.clears() && s != Strategy::Flat {
        ui_kit::row(ui, tr!("ui.machining.tolerance"), |ui| numeric::length(ui, &mut x.tolerance, 3, 0.002..=0.5, 0.001));
    }
    length_row(ui, tr!("ui.machining.floor_to_leave"), &mut x.floor_to_leave, 0.0..=10.0);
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
        Kind::Surface(x) => surface_passes(ui, x, tool),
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

/// The Passes tab's finishing pass. Turning one on for a 3D roughing operation stops it leaving
/// stock for another operation, as it now finishes by itself; true when it changed that.
pub(super) fn finishing(ui: &mut egui::Ui, kind: &mut Kind) -> bool {
    let Some(f) = kind.finishing_mut() else { return false };
    let changed = ui_kit::checkbox(ui, tr!("ui.machining.finishing_pass"), &mut f.on).changed();
    let on = f.on;
    if on {
        length_row(ui, tr!("ui.machining.finish_amount"), &mut f.amount, 0.01..=5.0);
    }
    let clears = matches!(kind, Kind::Surface(x) if x.strategy.clears());
    if on {
        let note = match kind {
            _ if clears => tr!("ui.machining.finishing_note_3d_rough"),
            Kind::Surface(_) => tr!("ui.machining.finishing_note_3d"),
            Kind::Contour(_) | Kind::Bore(_) => tr!("ui.machining.finishing_note_wall"),
            Kind::Face(_) => tr!("ui.machining.finishing_note_floor"),
            _ => tr!("ui.machining.finishing_note"),
        };
        ui_kit::text(ui, note, ui_kit::Text::Note("machining_finishing_note"));
    }
    changed && clears
}

/// The Linking tab: how it lifts and comes down, its ramps and its leads.
pub(super) fn linking(ui: &mut egui::Ui, kind: &mut Kind, link: &mut Linking, along_line: bool) {
    let mut lift = usize::from(link.lift == LiftTo::Clearance);
    let lifts = [tr!("ui.machining.lift_stock"), tr!("ui.machining.lift_clearance")];
    if ui_kit::choice_row(ui, tr!("ui.machining.lift_to"), "machining_lift_to", &mut lift, &lifts).changed() {
        link.lift = if lift == 1 { LiftTo::Clearance } else { LiftTo::Stock };
    }
    length_row(ui, tr!("ui.machining.plunge_from"), &mut link.plunge_from, 0.1..=100.0);
    ui_kit::text(ui, tr!("ui.machining.plunge_from_note"), ui_kit::Text::Note("machining_plunge_from_note"));
    if kind.ramps() {
        let mut entry = usize::from(link.entry == Entry::Ramp);
        let entries = [tr!("ui.machining.entry_plunge"), tr!("ui.machining.entry_ramp")];
        if ui_kit::choice_row(ui, tr!("ui.machining.entry"), "machining_entry", &mut entry, &entries).changed() {
            link.entry = if entry == 1 { Entry::Ramp } else { Entry::Plunge };
        }
        if link.entry == Entry::Ramp {
            degrees(ui, tr!("ui.machining.ramp_angle"), &mut link.ramp_angle, 0.5..=45.0);
            ui_kit::text(ui, tr!("ui.machining.ramp_note"), ui_kit::Text::Note("machining_ramp_note"));
        }
    }
    let finishes = kind.finishing().is_some_and(|f| f.on);
    let contour = matches!(kind, Kind::Contour(_));
    if let Some(leads) = kind.leads_mut().filter(|_| !along_line) {
        // A pocket's walls are led onto by its finishing pass.
        let label = if contour { tr!("ui.machining.leads") } else { tr!("ui.machining.leads_finishing") };
        ui.add_enabled_ui(contour || finishes, |ui| {
            ui_kit::checkbox(ui, label, &mut leads.on);
        });
        if !contour && !finishes {
            ui_kit::text(ui, tr!("ui.machining.leads_need_finishing"), ui_kit::Text::Note("machining_leads_need_finishing"));
        } else if leads.on {
            length_row(ui, tr!("ui.machining.lead_radius"), &mut leads.radius, 0.1..=50.0);
            ui_kit::text(ui, tr!("ui.machining.leads_note"), ui_kit::Text::Note("machining_leads_note"));
        }
    }
}
