//! `machining.post`: a setup's operations as a GRBL 1.1f program, written beside the design.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::post::{self, PostInput, PostOperation, Program};
use solidcraft_feature_machining::{
    Kind, Layout, Move, Operation, OriginCorner, OriginFrom, OriginHeight, Setup, Toolpath, Turn, WorkOrigin, turned_over,
};

use crate::ops::Cut;
use crate::{ops, parts, reply, store};

/// Largest program written (bytes): far beyond any 2.5D job, and a bound on hostile input.
const MAX_PROGRAM_BYTES: usize = 64 * 1024 * 1024;

/// Most moves a program is made of, every part's counted; about what the largest program holds.
const MAX_PROGRAM_MOVES: usize = 4_000_000;

/// `machining.post`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PostParams {
    pub setup: u32,
    /// The file to write. Missing: `<design>-<setup>.nc` beside the saved design.
    #[serde(default)]
    pub path: Option<String>,
    /// Also return the program's text.
    #[serde(default)]
    pub text: bool,
}

/// What `machining.post` returns.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PostReport {
    pub setup: u32,
    /// The file written.
    pub file: String,
    pub lines: usize,
    /// Operations in the program.
    pub operations: usize,
    /// Parts it cuts: every copy of an array.
    pub parts: u32,
    /// Why the parts are too close together: a cut round one would cut into the next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub too_close: Option<String>,
    /// Pauses for the operator to change the cutter.
    pub tool_changes: usize,
    /// Estimated running time (minutes).
    pub minutes: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The default program file: `<design stem>-<setup name>.nc` beside the design, the setup's name
/// cut down to letters, digits, `-` and `_`.
pub fn default_file(design: &Path, setup: &str) -> Option<PathBuf> {
    let stem = design.file_stem()?.to_str()?;
    if stem.is_empty() {
        return None;
    }
    let name: String = setup.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).take(60).collect();
    let name = name.trim_matches('-');
    let file = if name.is_empty() { format!("{stem}.nc") } else { format!("{stem}-{name}.nc") };
    Some(design.with_file_name(file))
}

/// The work zero in the operator's words; `at` is where it is in the design.
fn zero_notes(origin: &WorkOrigin, at: [f64; 3]) -> Vec<String> {
    let what = if origin.from == OriginFrom::Part { "part" } else { "stock" };
    let corner = match origin.corner {
        OriginCorner::FrontLeft => "front left corner",
        OriginCorner::FrontRight => "front right corner",
        OriginCorner::BackLeft => "back left corner",
        OriginCorner::BackRight => "back right corner",
        OriginCorner::Centre => "centre",
        OriginCorner::FrontCentre => "middle of the front",
        OriginCorner::BackCentre => "middle of the back",
        OriginCorner::LeftCentre => "middle of the left side",
        OriginCorner::RightCentre => "middle of the right side",
    };
    let height = match origin.height {
        OriginHeight::StockTop => "top",
        OriginHeight::StockBottom => "bottom",
        OriginHeight::Middle => "half way up",
    };
    let mut notes = vec![
        match origin.from {
            OriginFrom::Stock | OriginFrom::Part => format!("Zero X Y: {what} {corner}. Zero Z: {what} {height}"),
            OriginFrom::Design => "Zero X Y Z: the design's origin".into(),
            OriginFrom::Point => "Zero X Y Z: a point chosen in the design".into(),
        },
        format!("Design point {} {} {}", post::number(at[0]), post::number(at[1]), post::number(at[2])),
    ];
    if origin.flip {
        notes.push("Part lies upside down: machine Z+ is the design's Z-".into());
    }
    match origin.turn {
        Turn::XPlus => {}
        Turn::YPlus => notes.push("Machine X runs along the design's Y+".into()),
        Turn::XMinus => notes.push("Machine X runs along the design's X-".into()),
        Turn::YMinus => notes.push("Machine X runs along the design's Y-".into()),
    }
    notes
}

/// A comment in lines short enough for GRBL, broken between words.
fn comment_lines(text: &str) -> Vec<String> {
    const LINE: usize = 68;
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut now = String::new();
        for word in line.split_whitespace() {
            if !now.is_empty() && now.chars().count() + word.chars().count() >= LINE {
                out.push(std::mem::take(&mut now));
            }
            if !now.is_empty() {
                now.push(' ');
            }
            now.push_str(word);
        }
        if !now.is_empty() {
            out.push(now);
        }
    }
    out
}

/// What the program is called: its own name, else the setup's.
fn program_name(setup: &Setup) -> &str {
    if setup.program.name.is_empty() { &setup.name } else { &setup.program.name }
}

/// A setup's program as the post writes it, with what it was made from.
pub(crate) struct Posted {
    pub setup: Setup,
    /// The stock and the parts in it (the setup's own coordinates).
    pub layout: Layout,
    /// Why the parts are too close together, if they are.
    pub too_close: Option<String>,
    /// Each operation's toolpath on the first part, in the setup's order.
    pub paths: Vec<Toolpath>,
    pub program: Program,
}

/// `path` moved sideways by `by`, for a copy of the part.
fn moved(path: &Toolpath, by: [f64; 2]) -> Toolpath {
    let at = |p: [f64; 3]| [p[0] + by[0], p[1] + by[1], p[2]];
    let moves = path
        .moves
        .iter()
        .map(|m| match *m {
            Move::Rapid { to } => Move::Rapid { to: at(to) },
            Move::Line { to, feed } => Move::Line { to: at(to), feed },
            Move::Arc { to, centre, anticlockwise, feed } => {
                Move::Arc { to: at(to), centre: [centre[0] + by[0], centre[1] + by[1]], anticlockwise, feed }
            }
        })
        .collect();
    Toolpath { moves, ..*path }
}

/// Why `path`, `op`'s, would cut into a neighbouring part of the array, if it would.
pub(crate) fn too_close(layout: &Layout, op: &Operation, path: &Toolpath) -> Option<String> {
    // Facing levels the parts together: running on over the next one is what it is for.
    if matches!(op.kind, Kind::Face(_)) {
        return None;
    }
    let (axis, need) = layout.too_close(path, op.tool.diameter)?;
    // Rounded up, so that a gap of what it says is enough.
    let need = ((need - 1e-6) * 100.0).ceil() / 100.0;
    Some(format!("{} would cut into the next part: the parts need at least {need:.2} mm between them in {axis}", op.name))
}

/// The setup's program, worked out from the model as it is now: for every part of its array, or
/// for the first alone (`every_part` false).
pub(crate) fn program(s: &mut Session, cmd: &str, setup: u32, every_part: bool) -> Result<Posted> {
    let setup: Setup = store::with(s, cmd, |entry| {
        entry.project.setups.iter().find(|x| x.id == setup).cloned().ok_or_else(|| bad(cmd, format!("no setup {setup}")))
    })?;
    if setup.operations.is_empty() {
        return Err(bad(cmd, format!("{} has no operations", setup.name)));
    }
    let layout = parts(s).layout(&setup).map_err(|e| bad(cmd, format!("the setup's stock can't be placed: {e}")))?;
    let stock = layout.stock;
    let origin = setup.origin.point(&stock, layout.part);
    // One part alone is cut from its own share of the stock.
    let block = if every_part { stock } else { layout.first_block() };
    let mut paths = Vec::with_capacity(setup.operations.len());
    let mut safe_z = stock.max[2];
    for op in &setup.operations {
        safe_z = safe_z.max(stock.max[2] + op.kind.clearance());
        let stock = crate::surfacing::stock_for(&layout, op, &block);
        paths.push(ops::compute(s, cmd, op, &stock, Cut::of(&setup))?);
    }
    let too_close = setup.operations.iter().zip(&paths).find_map(|(op, path)| too_close(&layout, op, path));
    let offsets = if every_part { layout.offsets() } else { vec![[0.0; 2]] };
    // Facing the whole stock is done once for every part.
    let times = |op: &Operation| if op.kind.whole_stock() { 1 } else { offsets.len() };
    let moves = setup.operations.iter().zip(&paths).fold(0_usize, |n, (op, p)| n.saturating_add(p.moves.len().saturating_mul(times(op))));
    if moves > MAX_PROGRAM_MOVES {
        return Err(bad(cmd, format!("a program for all {} parts would be too long: lay out fewer parts", offsets.len())));
    }
    // Every part's share of an operation before the next operation, so the cutter is changed least.
    let copies: Vec<(usize, String, Toolpath)> = setup
        .operations
        .iter()
        .zip(&paths)
        .enumerate()
        .flat_map(|(i, (op, path))| {
            let many = times(op) > 1;
            offsets.iter().take(times(op)).enumerate().map(move |(n, by)| {
                let name = if many { format!("{} part {}", op.name, n + 1) } else { op.name.clone() };
                (i, name, moved(path, *by))
            })
        })
        .collect();
    let operations: Vec<PostOperation> =
        copies.iter().filter_map(|(i, name, path)| Some(PostOperation { name, tool: &setup.operations.get(*i)?.tool, path })).collect();
    let design = s.path.as_deref().and_then(|d| Path::new(d).file_stem()).and_then(|n| n.to_str()).unwrap_or("unsaved design").to_string();
    let title = format!("{design}, {}", program_name(&setup));
    let mut notes = zero_notes(&setup.origin, turned_over(origin, setup.origin.flip));
    notes.extend(comment_lines(&setup.program.comment));
    if offsets.len() > 1 {
        let [x, y, z] = stock.size();
        notes.push(format!("Stock X{} Y{} Z{}", post::number(x), post::number(y), post::number(z)));
        notes.push(format!("{} parts: {} columns in X, {} rows in Y", layout.parts(), layout.columns, layout.rows));
    }
    let input = PostInput {
        title: &title,
        zero_notes: &notes,
        origin,
        turn: setup.origin.setup_turn(),
        work_offset: setup.program.work_offset,
        safe_z,
        operations: &operations,
    };
    let program = post::grbl(&input).map_err(|e| bad(cmd, e.to_string()))?;
    Ok(Posted { setup, layout, too_close, paths, program })
}

pub(crate) fn post(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.post";
    let params: PostParams = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let Posted { setup, layout, too_close, paths, program } = program(s, CMD, params.setup, true)?;
    let file = match (&params.path, s.path.as_deref()) {
        (Some(path), _) if !path.trim().is_empty() => PathBuf::from(path),
        (_, Some(design)) => {
            default_file(Path::new(design), program_name(&setup)).ok_or_else(|| bad(CMD, "the design's file name can't name a program"))?
        }
        _ => return Err(bad(CMD, "save the design first: the program is written beside it (or give `path`)")),
    };
    if program.text.len() > MAX_PROGRAM_BYTES {
        return Err(bad(CMD, "the program is too large to write"));
    }
    write(&file, &program.text).map_err(|e| bad(CMD, format!("could not write {}: {e}", file.display())))?;
    reply(
        CMD,
        PostReport {
            setup: setup.id,
            file: file.display().to_string(),
            lines: program.lines,
            operations: setup.operations.len(),
            parts: layout.parts(),
            too_close,
            tool_changes: program.tool_changes,
            minutes: (setup.operations.iter().zip(&paths))
                .map(|(op, p)| p.minutes * if op.kind.whole_stock() { 1.0 } else { f64::from(layout.parts()) })
                .sum(),
            text: params.text.then_some(program.text),
        },
    )
}

/// Writes through a temporary file, so a failed write never leaves half a program.
fn write(file: &Path, text: &str) -> std::io::Result<()> {
    let tmp = file.with_extension("nc.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_named_after_the_design_and_setup() {
        let f = default_file(Path::new("/work/plate.solidcraft"), "Setup 1").expect("named");
        assert_eq!(f, Path::new("/work/plate-Setup-1.nc"));
        let f = default_file(Path::new("/work/plate.solidcraft"), "../../etc/passwd").expect("named");
        assert_eq!(f.parent(), Some(Path::new("/work")), "a setup name can't leave the folder");
        assert_eq!(default_file(Path::new("/work/plate.solidcraft"), "()").expect("named"), Path::new("/work/plate.nc"));
    }

    #[test]
    fn zero_notes_fit_a_grbl_comment_whole() {
        for corner in [OriginCorner::FrontLeft, OriginCorner::FrontRight, OriginCorner::BackLeft, OriginCorner::BackRight, OriginCorner::RightCentre]
        {
            for height in [OriginHeight::StockTop, OriginHeight::Middle] {
                for note in zero_notes(
                    &WorkOrigin { corner, height, turn: Turn::YMinus, flip: true, ..WorkOrigin::default() },
                    [-12345.678, -12345.678, -12345.678],
                ) {
                    assert_eq!(post::comment(&note), format!("({note})"), "cut short: {note}");
                }
            }
        }
    }
}
