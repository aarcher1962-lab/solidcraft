//! The Setup dialog's Setup and Post Process tabs, and the words they and the Stock page share.

use solidcraft_feature_machining::setup::MAX_POINT;
use solidcraft_feature_machining::{AxisPlace, OriginCorner, OriginFrom, OriginHeight, Position, ProgramOptions, Side3, Turn, WorkOrigin};

use super::dialogs::Picking;
use super::{length_row, ui_kit};
use crate::SolveApp;

/// What the zero is measured from, its points, heights and axes, in the order they are listed.
const FROM: [OriginFrom; 4] = [OriginFrom::Stock, OriginFrom::Part, OriginFrom::Design, OriginFrom::Point];
const CORNERS: [OriginCorner; 9] = [
    OriginCorner::FrontLeft,
    OriginCorner::FrontCentre,
    OriginCorner::FrontRight,
    OriginCorner::LeftCentre,
    OriginCorner::Centre,
    OriginCorner::RightCentre,
    OriginCorner::BackLeft,
    OriginCorner::BackCentre,
    OriginCorner::BackRight,
];
const HEIGHTS: [OriginHeight; 3] = [OriginHeight::StockTop, OriginHeight::Middle, OriginHeight::StockBottom];
const TURNS: [Turn; 4] = [Turn::XPlus, Turn::YPlus, Turn::XMinus, Turn::YMinus];
const SIDES: [Side3; 3] = [Side3::Low, Side3::Centre, Side3::High];
/// GRBL's first work offset, G54.
const FIRST_OFFSET: u8 = 54;

/// The words, read once a frame.
pub(super) struct Words {
    /// The dialog's tabs: Setup, Stock and Post Process.
    pub tabs: [String; 3],
    from_label: String,
    from: [String; 4],
    corner: String,
    corners: [String; 9],
    height: String,
    heights: [String; 3],
    point: [String; 3],
    pick: String,
    pub pick_note: String,
    pick_corner: String,
    pick_corner_hint: String,
    pub pick_corner_note: String,
    flip: String,
    flip_note: String,
    turn: String,
    turns: [String; 4],
    program: String,
    program_name: String,
    comment: String,
    offset: String,
    offset_note: String,
    /// The Stock page's own.
    pub offset_modes: [String; 2],
    pub shared_offsets: [String; 3],
    pub round: String,
    pub round_note: String,
    pub place_sides: String,
    axes: [String; 3],
    gaps: [String; 3],
    sides: [[String; 3]; 3],
    pub from_body: String,
    pub stock_body: String,
}

impl Words {
    pub(super) fn new(app: &SolveApp) -> Self {
        let middle = tr!(app, "ui.machining.middle").to_string();
        let (top, bottom) = (tr!(app, "ui.machining.top").to_string(), tr!(app, "ui.machining.bottom").to_string());
        Words {
            tabs: [
                tr!(app, "ui.machining.setup").to_string(),
                tr!(app, "ui.machining.page_stock").to_string(),
                tr!(app, "ui.machining.tab_post").to_string(),
            ],
            from_label: tr!(app, "ui.machining.origin_from").to_string(),
            from: [
                tr!(app, "ui.machining.from_stock").to_string(),
                tr!(app, "ui.machining.from_part").to_string(),
                tr!(app, "ui.machining.from_design").to_string(),
                tr!(app, "ui.machining.from_point").to_string(),
            ],
            corner: tr!(app, "ui.machining.origin_corner").to_string(),
            corners: [
                tr!(app, "ui.machining.front_left").to_string(),
                tr!(app, "ui.machining.front_centre").to_string(),
                tr!(app, "ui.machining.front_right").to_string(),
                tr!(app, "ui.machining.left_centre").to_string(),
                tr!(app, "ui.machining.centre").to_string(),
                tr!(app, "ui.machining.right_centre").to_string(),
                tr!(app, "ui.machining.back_left").to_string(),
                tr!(app, "ui.machining.back_centre").to_string(),
                tr!(app, "ui.machining.back_right").to_string(),
            ],
            height: tr!(app, "ui.machining.origin_height").to_string(),
            heights: [top.clone(), middle.clone(), bottom.clone()],
            point: [
                tr!(app, "ui.machining.zero_x").to_string(),
                tr!(app, "ui.machining.zero_y").to_string(),
                tr!(app, "ui.machining.zero_z").to_string(),
            ],
            pick: tr!(app, "ui.machining.pick_point").to_string(),
            pick_note: tr!(app, "ui.machining.pick_point_note").to_string(),
            pick_corner: tr!(app, "ui.machining.pick_corner").to_string(),
            pick_corner_hint: tr!(app, "ui.machining.pick_corner_hint").to_string(),
            pick_corner_note: tr!(app, "ui.machining.pick_corner_note").to_string(),
            flip: tr!(app, "ui.machining.flip_z").to_string(),
            flip_note: tr!(app, "ui.machining.flip_z_note").to_string(),
            turn: tr!(app, "ui.machining.turn").to_string(),
            turns: [
                tr!(app, "ui.machining.turn_x_plus").to_string(),
                tr!(app, "ui.machining.turn_y_plus").to_string(),
                tr!(app, "ui.machining.turn_x_minus").to_string(),
                tr!(app, "ui.machining.turn_y_minus").to_string(),
            ],
            program: tr!(app, "ui.machining.program").to_string(),
            program_name: tr!(app, "ui.machining.program_name").to_string(),
            comment: tr!(app, "ui.machining.program_comment").to_string(),
            offset: tr!(app, "ui.machining.work_offset").to_string(),
            offset_note: tr!(app, "ui.machining.work_offset_note").to_string(),
            offset_modes: [tr!(app, "ui.machining.offset_shared").to_string(), tr!(app, "ui.machining.offset_each").to_string()],
            shared_offsets: [
                tr!(app, "ui.machining.offset_sides").to_string(),
                tr!(app, "ui.machining.offset_top").to_string(),
                tr!(app, "ui.machining.offset_bottom").to_string(),
            ],
            round: tr!(app, "ui.machining.round").to_string(),
            round_note: tr!(app, "ui.machining.round_note").to_string(),
            place_sides: tr!(app, "ui.machining.place_sides").to_string(),
            axes: [
                tr!(app, "ui.machining.place_x").to_string(),
                tr!(app, "ui.machining.place_y").to_string(),
                tr!(app, "ui.machining.place_z").to_string(),
            ],
            gaps: [
                tr!(app, "ui.machining.gap_x").to_string(),
                tr!(app, "ui.machining.gap_y").to_string(),
                tr!(app, "ui.machining.gap_z").to_string(),
            ],
            sides: [
                [tr!(app, "ui.machining.left").to_string(), middle.clone(), tr!(app, "ui.machining.right").to_string()],
                [tr!(app, "ui.machining.front").to_string(), middle.clone(), tr!(app, "ui.machining.back").to_string()],
                [bottom, middle, top],
            ],
            from_body: tr!(app, "ui.machining.from_body").to_string(),
            stock_body: tr!(app, "ui.machining.stock_body").to_string(),
        }
    }
}

fn refs(words: &[String]) -> Vec<&str> {
    words.iter().map(String::as_str).collect()
}

/// A drop-down over `all`, named `names`, holding `value`.
fn choose<T: Copy + PartialEq>(ui: &mut egui::Ui, label: &str, id: &str, value: &mut T, all: &[T], names: &[String]) {
    let mut index = all.iter().position(|x| x == value).unwrap_or(0);
    if ui_kit::choice_row(ui, label, id, &mut index, &refs(names)).changed()
        && let Some(next) = all.get(index)
    {
        *value = *next;
    }
}

/// The machine's axes and the work zero. Returns what is to be picked in the view, if anything is.
pub(super) fn origin_fields(ui: &mut egui::Ui, w: &Words, o: &mut WorkOrigin, at: Option<[f64; 3]>) -> Option<Picking> {
    // The axes first: the zero's corners are named as seen along them.
    choose(ui, &w.turn, "machining_origin_turn", &mut o.turn, &TURNS, &w.turns);
    ui_kit::checkbox(ui, &w.flip, &mut o.flip);
    if o.flip {
        ui_kit::text(ui, &w.flip_note, ui_kit::Text::Note("machining_flip_note"));
    }
    let before = o.from;
    choose(ui, &w.from_label, "machining_origin_from", &mut o.from, &FROM, &w.from);
    if o.from == OriginFrom::Point
        && before != OriginFrom::Point
        && let Some(at) = at
    {
        // A chosen point starts where the zero was, so nothing jumps.
        o.point = at;
    }
    let mut pick = None;
    match o.from {
        OriginFrom::Stock | OriginFrom::Part => {
            choose(ui, &w.corner, "machining_origin_corner", &mut o.corner, &CORNERS, &w.corners);
            choose(ui, &w.height, "machining_origin_height", &mut o.height, &HEIGHTS, &w.heights);
            if o.from == OriginFrom::Stock {
                if ui_kit::button(ui, w.pick_corner.as_str(), ui_kit::Button::Small).clicked() {
                    pick = Some(Picking::Corner);
                }
                ui_kit::text(ui, &w.pick_corner_hint, ui_kit::Text::Note("machining_pick_corner_hint"));
            }
        }
        OriginFrom::Point => {
            for (label, value) in w.point.iter().zip(&mut o.point) {
                length_row(ui, label, value, -MAX_POINT..=MAX_POINT);
            }
            if ui_kit::button(ui, w.pick.as_str(), ui_kit::Button::Small).clicked() {
                pick = Some(Picking::Point);
            }
        }
        OriginFrom::Design => {}
    }
    pick
}

/// What the posted program is called, says and runs in. `name` stands in for a blank name.
pub(super) fn program_fields(ui: &mut egui::Ui, w: &Words, p: &mut ProgramOptions, name: &str) {
    ui_kit::text(ui, &w.program, ui_kit::Text::Heading("machining_program"));
    ui_kit::row(ui, &w.program_name, |ui| ui_kit::text_field_reserving(ui, &mut p.name, name, 0.0));
    ui_kit::row(ui, &w.comment, |ui| ui_kit::text_field_reserving(ui, &mut p.comment, "", 0.0));
    let offsets: Vec<u8> = (FIRST_OFFSET..FIRST_OFFSET + 6).collect();
    let names: Vec<String> = offsets.iter().map(|n| format!("G{n}")).collect();
    choose(ui, &w.offset, "machining_work_offset", &mut p.work_offset, &offsets, &names);
    ui_kit::text(ui, &w.offset_note, ui_kit::Text::Note("machining_work_offset_note"));
}

/// Where the part sits in a stock of a fixed size, axis by axis: a side and the gap from it.
/// Returns whether it changed, and whether the change is finished.
pub(super) fn place_fields(ui: &mut egui::Ui, w: &Words, place: &mut Position) -> (bool, bool) {
    let mut changed = (false, false);
    let axes: [&mut AxisPlace; 3] = [&mut place.x, &mut place.y, &mut place.z];
    for (((axis, label), gap), names) in axes.into_iter().zip(&w.axes).zip(&w.gaps).zip(&w.sides) {
        let mut side = SIDES.iter().position(|s| *s == axis.side).unwrap_or(0);
        if ui_kit::row(ui, label, |ui| ui_kit::segmented(ui, &mut side, &refs(names), ui_kit::Segments::default()))
            && let Some(next) = SIDES.get(side)
        {
            axis.side = *next;
            changed = (true, true);
        }
        if axis.side != Side3::Centre {
            let (c, done) = length_row(ui, gap, &mut axis.offset, 0.0..=solidcraft_feature_machining::setup::MAX_STOCK);
            changed = (changed.0 || c, changed.1 || done);
        }
    }
    changed
}
