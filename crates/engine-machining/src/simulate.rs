//! `machining.simulate`: a setup's posted program replayed against its stock, up to a moment.
//!
//! The last simulation is kept, so asking for a later moment of the same program carries on
//! from where it stopped (a slider dragged forward costs only the new part), and an earlier one
//! goes on from the nearest state it kept. Any change to the design, the setup or the detail
//! starts afresh.

use std::sync::{Mutex, OnceLock};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::sim::{self, Check, Simulation, WarningKind};
use solidcraft_feature_machining::{Bounds, Move, Tool, turned_over};

use crate::post::{Posted, program};
use crate::reply;

/// Columns along the drawing's longer side when the caller asks for none in particular.
const DEFAULT_SIDE: usize = 160;
/// The most columns along the drawing's longer side.
const MAX_SIDE: usize = 1000;
/// The most rays `view.pick` takes a call.
const RAYS_PER_CALL: usize = 1024;

/// `machining.simulate`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimulateParams {
    pub setup: u32,
    /// Minutes into the program; missing: the end.
    #[serde(default)]
    pub minutes: Option<f64>,
    /// Columns in the stock's height map (detail); missing or 0: about a million.
    #[serde(default)]
    pub cells: Option<usize>,
    /// Columns along the longer side of the returned drawing; missing: 160.
    #[serde(default)]
    pub side: Option<usize>,
    /// Compare the stock with the design: gouges and stock left above it.
    #[serde(default)]
    pub check: bool,
    /// Also list every problem of the whole program, gouges included, whatever moment is asked for.
    #[serde(default)]
    pub problems: bool,
}

/// The stock compared with the design, on the grid of `heights`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CheckReport {
    /// One per `heights` column, row by row: 0 no part there, 1 as designed, 2 gouged (cut below
    /// the design), 3 stock left above the design.
    pub class: Vec<u8>,
    /// The design's own height (mm) in each of those columns; null where there is no part. Lowered
    /// where an operation marks the part on purpose: a trace, an engraving, a sharp edge's chamfer.
    pub design: Vec<Option<f64>>,
    /// The part's area seen from above, and how much of it is gouged or has stock left (mm²).
    pub part_area: f64,
    pub gouge_area: f64,
    pub left_area: f64,
    /// The deepest gouge and the thickest stock left (mm).
    pub gouge_depth: f64,
    pub left_depth: f64,
    /// Differences up to this are not counted (mm).
    pub tolerance: f64,
}

/// A problem the program would have on the machine.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SimWarning {
    /// `rapid_into_stock`, `above_flutes` or, in `problems`, `gouge` (a cut into the part).
    pub kind: String,
    /// The operation's name.
    pub operation: String,
    /// The tip where it starts (the setup's own coordinates).
    pub at: [f64; 3],
    /// The thickest material in the way, or how deep a gouge ends up (mm).
    pub depth: f64,
    /// Minutes into the program where it starts: simulated to there, the problem shows.
    pub minutes: f64,
    /// The problem in words.
    pub text: String,
}

/// The stock's remaining height, row by row: `ny` rows of `nx`, column centres at
/// `x0 + (i + 0.5) * cell`, `y0 + (j + 0.5) * cell` (the setup's own coordinates).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Heights {
    pub x0: f64,
    pub y0: f64,
    pub cell: f64,
    pub nx: usize,
    pub ny: usize,
    /// Heights (mm), rounded to 0.001.
    pub z: Vec<f64>,
}

/// What `machining.simulate` returns.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SimulateReport {
    pub setup: u32,
    /// The setup cuts the underside. Its own coordinates, which everything here is in, are then the
    /// design's turned half round its X axis: Y and Z negated. Otherwise they are the design's.
    pub flipped: bool,
    /// How far the replay got, and the whole program's length (minutes).
    pub minutes: f64,
    pub total_minutes: f64,
    /// The operation the cutter is in: its place in the program, from 0, its name and its tool.
    pub operation: u32,
    pub operation_name: String,
    #[schemars(with = "Option<Value>")]
    pub tool: Option<Tool>,
    /// The tip and the cutter's radius (mm).
    pub position: [f64; 3],
    pub tool_radius: f64,
    /// Material removed so far, and the stock's whole volume (mm³).
    pub removed: f64,
    pub stock_volume: f64,
    /// The stock's top and bottom heights.
    pub stock_top: f64,
    pub stock_bottom: f64,
    /// Problems so far (at most 100), and how many there were.
    pub warnings: Vec<SimWarning>,
    pub warning_count: usize,
    /// Why the parts of an array are too close together: a cut round one would cut into the next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub too_close: Option<String>,
    /// The column size simulated at (mm).
    pub detail: f64,
    pub heights: Heights,
    /// The design check, when asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckReport>,
    /// The whole program's problems in the order they happen (at most 100), when asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problems: Option<Vec<SimWarning>>,
}

/// The kept simulation: whose it is, what it was made from, and the replay.
struct Kept {
    key: (u64, u64, String, usize),
    names: Vec<String>,
    /// Each operation's tool.
    tools: Vec<Tool>,
    /// The body the setup cuts.
    body: Option<String>,
    flip: bool,
    /// Why the parts of an array are too close together, if they are.
    too_close: Option<String>,
    stock: Bounds,
    sim: Simulation,
    /// The design's top at the check points of a drawing this many columns on its longer side.
    design: Option<(usize, Vec<Option<f64>>)>,
    /// The whole program's problems, found with a drawing this many columns on its longer side.
    problems: Option<(usize, Vec<sim::Warning>)>,
    /// The operations that cut the part's surface on purpose where the design shows no cut.
    marks: Vec<Mark>,
}

/// An operation that marks the part on purpose.
struct Mark {
    tool: Tool,
    moves: Vec<(usize, Move)>,
    /// How far below the surface it means to cut (mm), and the heights of the surfaces it marks
    /// (none for any).
    depth: f64,
    levels: Vec<f64>,
}

/// Lowers the design's tops to where `marks` cut on purpose, so the check doesn't call a groove or
/// a chamfer that was asked for a gouge. A cut deeper than asked, or in a surface at another
/// height, still is one.
fn lower_marked(
    tops: &mut [Option<f64>],
    points: &[[f64; 2]],
    stock: &Bounds,
    marks: &[Mark],
    cells: usize,
) -> solidcraft_feature_machining::Result<()> {
    for m in marks {
        let mut alone = Simulation::new(stock, &[&m.tool], &m.moves, cells)?;
        alone.seek(f64::INFINITY);
        for (top, [x, y]) in tops.iter_mut().zip(points) {
            if let (Some(z), Some(cut)) = (*top, alone.height_at(*x, *y))
                && cut < z
                && z - cut <= m.depth + sim::CHECK_TOLERANCE
                && (m.levels.is_empty() || m.levels.iter().any(|l| (l - z).abs() <= sim::CHECK_TOLERANCE))
            {
                *top = Some(cut);
            }
        }
    }
    Ok(())
}

fn kept() -> &'static Mutex<Option<Kept>> {
    static KEPT: OnceLock<Mutex<Option<Kept>>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

pub(crate) fn simulate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.simulate";
    let params: SimulateParams = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if let Some(m) = params.minutes
        && !m.is_finite()
    {
        return Err(bad(CMD, "minutes must be a number"));
    }
    let cells = params.cells.unwrap_or(0).min(sim::MAX_CELLS);
    let side = params.side.unwrap_or(DEFAULT_SIDE).clamp(2, MAX_SIDE);
    let setup = crate::store::with(s, CMD, |entry| {
        entry.project.setups.iter().find(|x| x.id == params.setup).cloned().ok_or_else(|| bad(CMD, format!("no setup {}", params.setup)))
    })?;
    // Hiding a toolpath changes nothing that is cut, so the kept simulation still holds.
    let mut cut = setup.clone();
    cut.hidden = false;
    cut.operations.iter_mut().for_each(|o| o.hidden = false);
    let fingerprint = serde_json::to_string(&cut).map_err(|e| bad(CMD, e.to_string()))?;
    let key = (s.uid, s.revision, fingerprint, cells);
    let mut guard = kept().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let wanted = params.minutes.unwrap_or(f64::INFINITY);
    let reusable = guard.as_ref().is_some_and(|k| k.key == key);
    if !reusable {
        // One part of an array is enough to see: the others are cut the same.
        let Posted { setup, layout, too_close, program, .. } = program(s, CMD, params.setup, false)?;
        let stock = layout.first_block();
        let tools: Vec<&Tool> = setup.operations.iter().map(|o| &o.tool).collect();
        let mut marks = Vec::new();
        for (i, op) in setup.operations.iter().enumerate() {
            if let Some(depth) = op.kind.marks(&op.tool) {
                let mut levels = crate::ops::mark_levels(s, CMD, op, setup.origin.flip)?;
                levels.sort_by(f64::total_cmp);
                levels.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
                let moves = program.moves.iter().filter(|(at, _)| *at == i).map(|(_, m)| (0, *m)).collect();
                marks.push(Mark { tool: op.tool.clone(), moves, depth, levels });
            }
        }
        let sim = Simulation::new(&stock, &tools, &program.moves, cells).map_err(|e| bad(CMD, e.to_string()))?;
        let names = setup.operations.iter().map(|o| o.name.clone()).collect();
        let tools = setup.operations.iter().map(|o| o.tool.clone()).collect();
        *guard = Some(Kept {
            key,
            names,
            tools,
            body: setup.body.clone(),
            flip: setup.origin.flip,
            too_close,
            stock,
            sim,
            design: None,
            problems: None,
            marks,
        });
    }
    let Some(k) = guard.as_mut() else {
        return Err(bad(CMD, "the simulation could not be kept"));
    };
    k.sim.seek(wanted);
    if (params.check || params.problems) && k.design.as_ref().is_none_or(|(s, _)| *s != side) {
        let points = k.sim.check_points(side);
        let mut tops = design_tops(s, CMD, &k.stock, k.body.as_deref(), k.flip, &points)?;
        lower_marked(&mut tops, &points, &k.stock, &k.marks, cells).map_err(|e| bad(CMD, e.to_string()))?;
        k.design = Some((side, tops));
    }
    if params.problems
        && k.problems.as_ref().is_none_or(|(s, _)| *s != side)
        && let Some((_, tops)) = &k.design
    {
        k.problems = Some((side, k.sim.problems(side, tops).map_err(|e| bad(CMD, e.to_string()))?));
    }
    let check = match (&k.design, params.check) {
        (Some((_, tops)), true) => Some(k.sim.check(side, tops).map_err(|e| bad(CMD, e.to_string()))?),
        _ => None,
    };
    let report = report(params.setup, k, side, check, params.problems);
    drop(guard);
    reply(CMD, report)
}

/// The design's top at each point, as the setup sees it: where a ray straight down from above
/// everything first meets `body` (or any shown body, without one), decided on exact geometry; `None` where it meets none.
fn design_tops(s: &mut Session, cmd: &str, stock: &Bounds, body: Option<&str>, flip: bool, points: &[[f64; 2]]) -> Result<Vec<Option<f64>>> {
    let above = crate::parts(s).all.map_or(stock.max[2], |m| m.turned_over(flip).max[2].max(stock.max[2])) + 1.0;
    let mut tops = Vec::with_capacity(points.len());
    for batch in points.chunks(RAYS_PER_CALL) {
        let ray = |[x, y]: &[f64; 2]| serde_json::json!({"origin": turned_over([*x, *y, above], flip), "dir": turned_over([0.0, 0.0, -1.0], flip)});
        let rays: Vec<Value> = batch.iter().map(ray).collect();
        let picked = s
            .execute("view.pick", &serde_json::json!({"rays": rays, "bodies": body.map(|b| [b])}))
            .map_err(|e| bad(cmd, format!("the design could not be read: {e}")))?;
        let hits = picked.get("hits").and_then(Value::as_array).ok_or_else(|| bad(cmd, "the design could not be read"))?;
        if hits.len() != batch.len() {
            return Err(bad(cmd, "the design could not be read"));
        }
        tops.extend(hits.iter().map(|h| {
            h.get("point").and_then(|p| p.get(2)).and_then(Value::as_f64).filter(|z| z.is_finite()).map(|z| turned_over([0.0, 0.0, z], flip)[2])
        }));
    }
    Ok(tops)
}

fn report(setup: u32, k: &Kept, side: usize, check: Option<sim::DesignCheck>, problems: bool) -> SimulateReport {
    let name = |i: usize| k.names.get(i).cloned().unwrap_or_default();
    let (position, op) = k.sim.position();
    let (warnings, warning_count) = k.sim.warnings();
    let worded = |w: &sim::Warning| {
        let op = name(w.operation);
        let (kind, text) = match w.kind {
            WarningKind::RapidIntoStock => ("rapid_into_stock", format!("{op}: a rapid move goes {:.2} mm into the stock", w.depth)),
            WarningKind::AboveFlutes => ("above_flutes", format!("{op}: {:.2} mm of stock stands above the flutes, so the shank rubs", w.depth)),
            WarningKind::Gouge => ("gouge", format!("{op}: cuts {:.2} mm into the part", w.depth)),
        };
        SimWarning { kind: kind.into(), operation: op, at: w.at, depth: w.depth, minutes: w.minutes, text }
    };
    let warnings = warnings.iter().map(worded).collect();
    let problems = k.problems.as_ref().filter(|_| problems).map(|(_, all)| all.iter().map(worded).collect());
    let map = k.sim.heights(side);
    let size = k.stock.size();
    SimulateReport {
        setup,
        flipped: k.flip,
        minutes: k.sim.minutes(),
        total_minutes: k.sim.total_minutes(),
        operation: u32::try_from(op).unwrap_or(u32::MAX),
        operation_name: name(op),
        tool: k.tools.get(op).cloned(),
        position,
        tool_radius: k.sim.radius(op).unwrap_or(0.0),
        removed: k.sim.removed(),
        stock_volume: size[0] * size[1] * size[2],
        stock_top: k.stock.max[2],
        stock_bottom: k.stock.min[2],
        warnings,
        warning_count,
        too_close: k.too_close.clone(),
        detail: k.sim.cell(),
        heights: Heights {
            x0: map.x0,
            y0: map.y0,
            cell: map.cell,
            nx: map.nx,
            ny: map.ny,
            z: map.z.iter().map(|z| (f64::from(*z) * 1000.0).round() / 1000.0).collect(),
        },
        check: check.map(|c| CheckReport {
            class: c
                .class
                .iter()
                .map(|k| match k {
                    Check::Outside => 0,
                    Check::Ok => 1,
                    Check::Gouge => 2,
                    Check::Left => 3,
                })
                .collect(),
            design: k.design.as_ref().map(|(_, t)| t.iter().map(|z| z.map(|z| (z * 1000.0).round() / 1000.0)).collect()).unwrap_or_default(),
            part_area: c.part_area,
            gouge_area: c.gouge_area,
            left_area: c.left_area,
            gouge_depth: c.gouge_depth,
            left_depth: c.left_depth,
            tolerance: c.tolerance,
        }),
        problems,
    }
}
