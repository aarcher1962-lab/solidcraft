//! The Stock page: how big the block is, where the model sits in it, and the copies cut from it.

use super::*;

/// The setup's stock and copies: the Stock page's draft of them, else the saved ones.
pub(super) fn drafted(app: &SolveApp, setup: &SetupView) -> (Stock, Array) {
    app.machining.stock_draft.filter(|(id, ..)| *id == setup.id).map_or((setup.stock, setup.array), |(_, stock, array)| (stock, array))
}

/// A stock taken from a body: the body, the one being cut, and every body there is.
#[derive(Clone, Copy)]
pub(super) struct BodyStock<'a> {
    pub(super) of: Option<&'a str>,
    pub(super) body: Option<&'a str>,
    pub(super) all: &'a [String],
}

/// The Stock page: how big the block is and where the model sits in it.
#[allow(clippy::too_many_arguments)]
pub(super) fn stock_page(
    ui: &mut egui::Ui,
    text: &Texts,
    setup: u32,
    stock: Stock,
    from: BodyStock,
    array: Array,
    placed: std::result::Result<&Layout, &solidcraft_feature_machining::MachiningError>,
    size_line: Option<&str>,
    model: Option<Bounds>,
    actions: &mut Vec<Action>,
) {
    ui_kit::text(ui, &text.stock_size_heading, ui_kit::Text::Heading("machining_stock_size"));
    let margin = 0.0..=solidcraft_feature_machining::setup::MAX_MARGIN;
    let size = solidcraft_feature_machining::setup::MIN_STOCK..=solidcraft_feature_machining::setup::MAX_STOCK;
    // Filling needs a stock of a fixed size: another kind keeps the columns and rows it filled.
    let mut send = |next: Stock, commit: bool| {
        let array = match (array, next, placed) {
            (Array::Fill { spacing_x, spacing_y, border }, Stock::ModelBox | Stock::Offset(_) | Stock::FromModel { .. }, Ok(l)) => {
                Array::Count { columns: l.columns, rows: l.rows, spacing_x, spacing_y, border }
            }
            (Array::Fill { .. }, Stock::ModelBox | Stock::Offset(_) | Stock::FromModel { .. }, Err(_)) => Array::Single,
            _ => array,
        };
        actions.push(Action::Stock(setup, next, array, commit));
    };
    // Model bounding box.
    if ui.radio(matches!(stock, Stock::ModelBox), text.stock_model_box.as_str()).clicked() && stock != Stock::ModelBox {
        send(Stock::ModelBox, true);
    }
    // The model's box plus six offsets (0 each to start).
    let offsets = stock.offsets().filter(|_| !matches!(stock, Stock::ModelBox));
    if ui.radio(offsets.is_some(), text.stock_offset.as_str()).clicked() && offsets.is_none() {
        send(Stock::Offset(Offsets::default()), true);
    }
    let mut o = offsets.unwrap_or_default();
    let on = offsets.is_some();
    ui.add_enabled_ui(on, |ui| {
        let mut changed = (false, false);
        // One offset for the four sides, or one for each; asked only while offsets are used.
        let mut each = usize::from(!matches!(stock, Stock::FromModel { .. }));
        let modes = [text.form.offset_modes[0].as_str(), text.form.offset_modes[1].as_str()];
        if on && ui_kit::segmented(ui, &mut each, &modes, ui_kit::Segments::default()) {
            changed = (true, true);
        }
        let shared: [(&str, &mut f64); 3] = [
            (&text.form.shared_offsets[0], &mut o.x_minus),
            (&text.form.shared_offsets[1], &mut o.z_plus),
            (&text.form.shared_offsets[2], &mut o.z_minus),
        ];
        for (label, value) in shared.into_iter().filter(|_| each == 0) {
            let (c, commit) = length_row(ui, label, value, margin.clone());
            changed = (changed.0 || c, changed.1 || commit);
        }
        let fields: [(&str, &mut f64); 6] = [
            (&text.offset_names[0], &mut o.x_minus),
            (&text.offset_names[1], &mut o.x_plus),
            (&text.offset_names[2], &mut o.y_minus),
            (&text.offset_names[3], &mut o.y_plus),
            (&text.offset_names[4], &mut o.z_minus),
            (&text.offset_names[5], &mut o.z_plus),
        ];
        for (label, value) in fields.into_iter().filter(|_| each == 1) {
            let (c, commit) = length_row(ui, label, value, margin.clone());
            changed = (changed.0 || c, changed.1 || commit);
        }
        if on {
            let (c, commit) = length_row(ui, &text.form.round, &mut o.round, 0.0..=solidcraft_feature_machining::setup::MAX_ROUND);
            changed = (changed.0 || c, changed.1 || commit);
            ui_kit::text(ui, &text.form.round_note, ui_kit::Text::Note("machining_round_note"));
        }
        if on && (changed.0 || changed.1) {
            let next =
                if each == 1 { Stock::Offset(o) } else { Stock::FromModel { side: o.x_minus, top: o.z_plus, bottom: o.z_minus, round: o.round } };
            send(next, changed.1);
        }
    });
    // A block of a fixed size, with the model centred in it or at its lower-left corner.
    let fixed = match stock {
        Stock::Fixed { x, y, z, place } if from.body.is_none() => Some(([x, y, z], place)),
        _ => None,
    };
    if ui.radio(fixed.is_some(), text.stock_dimensions.as_str()).clicked() && fixed.is_none() {
        // It starts at the size the stock has now, so nothing jumps.
        send(if matches!(stock, Stock::Fixed { .. }) { stock } else { fixed_at(placed.ok(), model) }, true);
    }
    let ([mut x, mut y, mut z], place) = fixed.unwrap_or(([100.0, 100.0, 20.0], StockPlace::Centre));
    ui.add_enabled_ui(fixed.is_some(), |ui| {
        let mut changed = (false, false);
        for (label, value) in [(&text.dims[0], &mut x), (&text.dims[1], &mut y), (&text.dims[2], &mut z)] {
            let (c, commit) = length_row(ui, label, value, size.clone());
            changed = (changed.0 || c, changed.1 || commit);
        }
        let mut next_place = place;
        let mut place_done = false;
        ui.indent("machining_stock_place", |ui| {
            if ui.radio(place == StockPlace::Centre, text.place_centre.as_str()).clicked() {
                next_place = StockPlace::Centre;
            }
            if ui.radio(place == StockPlace::LowerLeft, text.place_lower_left.as_str()).clicked() {
                next_place = StockPlace::LowerLeft;
            }
            let sides = matches!(place, StockPlace::At(_));
            if ui.radio(sides, text.form.place_sides.as_str()).clicked() && !sides {
                next_place = StockPlace::At(place.position());
            }
            if let StockPlace::At(mut at) = place {
                let (changed, done) = form::place_fields(ui, &text.form, &mut at);
                if changed || done {
                    next_place = StockPlace::At(at);
                    place_done = done;
                }
            }
        });
        let placed_changed = next_place != place;
        // A gap being dragged is a draft; a radio button or a side is a finished edit.
        let dragging = matches!((place, next_place), (StockPlace::At(_), StockPlace::At(_))) && !place_done;
        if fixed.is_some() && (changed.0 || changed.1 || placed_changed || place_done) {
            send(Stock::Fixed { x, y, z, place: next_place }, changed.1 || place_done || (placed_changed && !dragging));
        }
    });
    // Another body's box.
    let others: Vec<&str> = from.all.iter().map(String::as_str).filter(|b| Some(*b) != from.of).collect();
    let mut chosen_body = None;
    ui.add_enabled_ui(!others.is_empty(), |ui| {
        if ui.radio(from.body.is_some(), text.form.from_body.as_str()).clicked() && from.body.is_none() {
            chosen_body = others.first().copied();
        }
    });
    if let Some(body) = from.body {
        let mut index = others.iter().position(|b| *b == body).unwrap_or(0);
        if ui_kit::choice_row(ui, &text.form.stock_body, "machining_stock_body", &mut index, &others).changed() {
            chosen_body = others.get(index).copied();
        }
    }
    if let Some(body) = chosen_body {
        actions.push(Action::StockBody(setup, body.to_string()));
    }
    if let Some(line) = size_line {
        ui_kit::text(ui, line, ui_kit::Text::Note("machining_stock_line"));
    }
    if let Err(why) = placed {
        ui_kit::text(ui, &why.to_string(), ui_kit::Text::Error("machining_stock_problem"));
    }
    array_fields(ui, text, setup, stock, array, placed.ok(), model, actions);
}

/// A stock of a fixed size, as big as the stock is now, so nothing jumps.
fn fixed_at(layout: Option<&Layout>, model: Option<Bounds>) -> Stock {
    let [x, y, z] = layout.map(|l| l.stock).or(model).map_or([100.0, 100.0, 20.0], |b| b.size());
    let at_least = |v: f64| v.max(solidcraft_feature_machining::setup::MIN_STOCK);
    Stock::Fixed { x: at_least(x), y: at_least(y), z: at_least(z), place: StockPlace::Centre }
}

/// The gap a new array starts with (mm).
const SPACING: f64 = 10.0;

/// The Stock page's Multipart Array: copies of the part cut from the same stock, either so many
/// columns and rows, which size the stock, or as many as a stock of a given size holds.
#[allow(clippy::too_many_arguments)]
fn array_fields(
    ui: &mut egui::Ui,
    text: &Texts,
    setup: u32,
    stock: Stock,
    array: Array,
    layout: Option<&Layout>,
    model: Option<Bounds>,
    actions: &mut Vec<Action>,
) {
    use solidcraft_feature_machining::array::MAX_PARTS;
    ui_kit::text(ui, &text.array, ui_kit::Text::Heading("machining_array"));
    let mut send = |stock: Stock, array: Array, commit: bool| actions.push(Action::Stock(setup, stock, array, commit));
    let gap = 0.0..=solidcraft_feature_machining::setup::MAX_MARGIN;
    let [mut spacing_x, mut spacing_y] = if array == Array::Single { [SPACING; 2] } else { array.spacing() };
    if ui.radio(array == Array::Single, text.array_modes[0].as_str()).clicked() && array != Array::Single {
        send(stock, Array::Single, true);
    }
    let mut border = array.border();
    let counting = matches!(array, Array::Count { .. });
    if ui.radio(counting, text.array_modes[1].as_str()).clicked() && !counting {
        let (columns, rows) = match (array, layout) {
            (Array::Fill { .. }, Some(l)) => (l.columns, l.rows),
            _ => (2, 2),
        };
        // The parts size the stock now: a fixed one keeps only what it had above the part.
        let stock = match (stock, model) {
            (Stock::Fixed { z, .. }, Some(m)) => Stock::Offset(Offsets { z_plus: (z - m.size()[2]).max(0.0), ..Offsets::default() }),
            (Stock::Fixed { .. }, None) => Stock::ModelBox,
            _ => stock,
        };
        send(stock, Array::Count { columns, rows, spacing_x, spacing_y, border }, true);
    }
    if let Array::Count { mut columns, mut rows, .. } = array {
        let mut changed = (false, false);
        ui.indent("machining_array_count", |ui| {
            for (label, value) in [(&text.columns, &mut columns), (&text.rows, &mut rows)] {
                let (c, commit) = ui_kit::row(ui, label, |ui| numeric::number(ui, value, 1..=MAX_PARTS, 0.05, ""));
                changed = (changed.0 || c, changed.1 || commit);
            }
            changed = spacing_rows(ui, text, [&mut spacing_x, &mut spacing_y, &mut border], &gap, changed);
        });
        if changed.0 || changed.1 {
            send(stock, Array::Count { columns, rows, spacing_x, spacing_y, border }, changed.1);
        }
        if let Some(l) = layout {
            let [x, y, z] = l.stock.size();
            let line = text.stock_needed.replace("{count}", &l.parts().to_string());
            let line = line.replace("{x}", &mm(x)).replace("{y}", &mm(y)).replace("{z}", &mm(z));
            ui_kit::text(ui, &line, ui_kit::Text::Note("machining_stock_needed"));
        }
    }
    let filling = matches!(array, Array::Fill { .. });
    if ui.radio(filling, text.array_modes[2].as_str()).clicked() && !filling {
        let stock = if matches!(stock, Stock::Fixed { .. }) { stock } else { fixed_at(layout, model) };
        send(stock, Array::Fill { spacing_x, spacing_y, border }, true);
    }
    if let (Array::Fill { .. }, Stock::Fixed { mut x, mut y, mut z, place }) = (array, stock) {
        let size = solidcraft_feature_machining::setup::MIN_STOCK..=solidcraft_feature_machining::setup::MAX_STOCK;
        let mut changed = (false, false);
        ui.indent("machining_array_fill", |ui| {
            for (label, value) in text.stock_dims.iter().zip([&mut x, &mut y, &mut z]) {
                let (c, commit) = length_row(ui, label, value, size.clone());
                changed = (changed.0 || c, changed.1 || commit);
            }
            changed = spacing_rows(ui, text, [&mut spacing_x, &mut spacing_y, &mut border], &gap, changed);
        });
        if changed.0 || changed.1 {
            send(Stock::Fixed { x, y, z, place }, Array::Fill { spacing_x, spacing_y, border }, changed.1);
        }
        if let Some(l) = layout {
            let line = text.parts_fit.replace("{count}", &l.parts().to_string());
            let line = line.replace("{columns}", &l.columns.to_string()).replace("{rows}", &l.rows.to_string());
            ui_kit::text(ui, &line, ui_kit::Text::Note("machining_parts_fit"));
        }
    }
}

/// The gaps between parts and the stock left round them; returns `changed` with theirs added (changed, and finished).
fn spacing_rows(
    ui: &mut egui::Ui,
    text: &Texts,
    spacing: [&mut f64; 3],
    range: &std::ops::RangeInclusive<f64>,
    mut changed: (bool, bool),
) -> (bool, bool) {
    for (label, value) in text.spacing.iter().zip(spacing) {
        let (c, commit) = length_row(ui, label, value, range.clone());
        changed = (changed.0 || c, changed.1 || commit);
    }
    changed
}
