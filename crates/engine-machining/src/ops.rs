//! Operation commands (`machining.operation.*`) and `machining.toolpath`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::toolpath::{self, Move};
use solidcraft_feature_machining::{Adaptive, Contour, Direction, Drill, FaceRef, Kind, Operation, Pocket, Project, Side, StepMode};

use crate::{ProjectReport, geometry, parts, reply, report, store, tools};

/// `machining.operation.add`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddParams {
    pub setup: u32,
    /// Drilling: every hole's round wall. Missing: every face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    /// Drilling: the depth between lifts to clear chips (mm; 0 for none).
    #[serde(default)]
    pub peck: Option<f64>,
    /// What it cuts: a contour (default), a pocket, drilling or adaptive clearing.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub kind: Option<OpKind>,
    /// The library tool it cuts with; a copy is kept in the operation.
    pub tool: u32,
    /// The face whose outline is cut: `{body, index}`. Missing: the face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub face: Option<FaceRef>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub side: Option<Side>,
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub direction: Option<Direction>,
    #[serde(default)]
    pub bottom_offset: Option<f64>,
    #[serde(default)]
    pub stock_to_leave: Option<f64>,
    #[serde(default)]
    pub clearance: Option<f64>,
    /// Holding tabs: any of count, width, height (mm).
    #[serde(default)]
    pub tabs: Option<TabsChange>,
    /// Adaptive clearing: the widest sideways bite (mm; 0 for a tenth of the tool).
    #[serde(default)]
    pub load: Option<f64>,
    /// Adaptive clearing: the deepest level cut in one go (mm; 0 for twice the tool, within its
    /// flutes). The same as `stepdown` {mode: depth, depth} (0: {mode: auto}).
    #[serde(default)]
    pub level_depth: Option<f64>,
    /// How the depth is split into passes: any of mode (auto|passes|depth), passes, depth (mm).
    #[serde(default)]
    pub stepdown: Option<StepdownChange>,
}

/// The parameters of the ribbon's New Contour, New Pocket, New Adaptive and New Drill
/// (`machining.contour` and the rest): `machining.operation.add` with its kind fixed, the setup
/// and tool optional.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewParams {
    /// The setup it goes in. Missing: the last setup.
    #[serde(default)]
    pub setup: Option<u32>,
    /// The library tool it cuts with. Missing: the library's first tool.
    #[serde(default)]
    pub tool: Option<u32>,
    /// The face it cuts: `{body, index}`. Missing: the face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub face: Option<FaceRef>,
    /// Drilling: the holes' round walls. Missing: every face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    #[serde(default)]
    pub name: Option<String>,
}

/// `machining.operation.add` for one kind, filling in the setup and tool when they are missing.
fn add_kind(s: &mut Session, p: &Value, cmd: &str, kind: &str) -> Result<Value> {
    let n: NewParams = parse(cmd, p)?;
    let setup = match n.setup {
        Some(id) => id,
        None => store::with(s, cmd, |entry| Ok(entry.project.setups.last().map(|setup| setup.id)))?
            .ok_or_else(|| bad(cmd, "add a setup first: it says where the stock is"))?,
    };
    let tool = match n.tool {
        Some(id) => id,
        None => tools::first_tool(cmd)?.ok_or_else(|| bad(cmd, "add a tool to the tool library first"))?,
    };
    let mut params = serde_json::json!({"setup": setup, "tool": tool, "kind": kind});
    if let Value::Object(map) = &mut params {
        if let Some(face) = n.face {
            map.insert("face".into(), serde_json::to_value(face).map_err(|e| bad(cmd, e.to_string()))?);
        }
        if let Some(faces) = n.faces {
            map.insert("faces".into(), serde_json::to_value(faces).map_err(|e| bad(cmd, e.to_string()))?);
        }
        if let Some(name) = n.name {
            map.insert("name".into(), Value::String(name));
        }
    }
    add(s, &params)
}

pub(crate) fn new_contour(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.contour", "contour")
}

pub(crate) fn new_pocket(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.pocket", "pocket")
}

pub(crate) fn new_adaptive(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.adaptive", "adaptive")
}

pub(crate) fn new_drill(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.drill", "drill")
}

/// The kinds of operation `machining.operation.add` makes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    #[default]
    Contour,
    Pocket,
    Drill,
    Adaptive,
}

/// Holding-tab values to change; missing ones keep their value.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabsChange {
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
}

/// Stepdown values to change; missing ones keep their value.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StepdownChange {
    /// auto (the operation's own choice), passes (that many equal passes) or depth (equal
    /// passes no deeper than that).
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub mode: Option<StepMode>,
    #[serde(default)]
    pub passes: Option<u32>,
    #[serde(default)]
    pub depth: Option<f64>,
}

/// `machining.operation.edit`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditParams {
    pub operation: u32,
    /// Drilling: the holes' round walls, replacing the operation's.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    #[serde(default)]
    pub peck: Option<f64>,
    #[serde(default)]
    pub name: Option<String>,
    /// A library tool to copy in, replacing the operation's copy.
    #[serde(default)]
    pub tool: Option<u32>,
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub face: Option<FaceRef>,
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub side: Option<Side>,
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub direction: Option<Direction>,
    #[serde(default)]
    pub bottom_offset: Option<f64>,
    #[serde(default)]
    pub stock_to_leave: Option<f64>,
    #[serde(default)]
    pub clearance: Option<f64>,
    /// Holding tabs: any of count, width, height (mm).
    #[serde(default)]
    pub tabs: Option<TabsChange>,
    /// Adaptive clearing: the widest sideways bite (mm; 0 for a tenth of the tool).
    #[serde(default)]
    pub load: Option<f64>,
    /// Adaptive clearing: the deepest level cut in one go (mm; 0 for twice the tool, within its
    /// flutes). The same as `stepdown` {mode: depth, depth} (0: {mode: auto}).
    #[serde(default)]
    pub level_depth: Option<f64>,
    /// How the depth is split into passes: any of mode (auto|passes|depth), passes, depth (mm).
    #[serde(default)]
    pub stepdown: Option<StepdownChange>,
}

/// `machining.operation.remove`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveParams {
    pub operation: u32,
}

/// `machining.operation.move`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveParams {
    pub operation: u32,
    /// The new place in the setup's run order, 0 first; past the end means last.
    pub index: u32,
}

/// `machining.toolpath`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolpathParams {
    pub operation: u32,
    /// Also return every move (G0/G1/G2/G3), not just the drawing.
    #[serde(default)]
    pub moves: bool,
}

/// What the operation commands return.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct OperationChanged {
    pub operation: u32,
    pub project: ProjectReport,
}

/// One stroke of the toolpath drawing.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Stroke {
    /// A rapid move (G0), not a cut.
    pub rapid: bool,
    pub points: Vec<[f64; 3]>,
}

/// What `machining.toolpath` returns.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolpathReport {
    pub operation: u32,
    /// Depth passes.
    pub passes: usize,
    /// Distance cut at a feed (mm).
    pub cut_length: f64,
    /// Distance at the rapid rate (mm).
    pub rapid_length: f64,
    /// Estimated running time (minutes).
    pub minutes: f64,
    /// Why the parts of an array are too close together for this toolpath: it would cut into the next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub too_close: Option<String>,
    /// The toolpath as strokes to draw, in design coordinates.
    pub preview: Vec<Stroke>,
    /// Every move, when asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<Value>>")]
    pub moves: Option<Vec<Move>>,
}

/// An operation's toolpath from the model as it is now, below a stock top at `stock_top`.
pub(crate) fn compute(s: &mut Session, cmd: &str, op: &Operation, stock_top: f64) -> Result<toolpath::Toolpath> {
    match &op.kind {
        Kind::Contour(c) => {
            let profile = geometry::face_profile(s, cmd, &c.face)?;
            toolpath::contour(&profile, c, &op.tool, stock_top)
        }
        Kind::Pocket(p) => {
            let (outer, islands) = geometry::face_region(s, cmd, &p.face, true)?;
            toolpath::pocket(&outer, &islands, p, &op.tool, stock_top)
        }
        Kind::Drill(d) => {
            let holes = d.faces.iter().map(|f| geometry::hole(s, cmd, f)).collect::<Result<Vec<_>>>()?;
            toolpath::drill(&holes, d, &op.tool, stock_top)
        }
        Kind::Adaptive(a) => {
            let (outer, islands) = geometry::face_region(s, cmd, &a.face, true)?;
            toolpath::adaptive(&outer, &islands, a, &op.tool, stock_top)
        }
    }
    .map_err(|e| bad(cmd, format!("{}: {e}", op.name)))
}

/// The values a command gives an operation; each missing one keeps its value.
#[derive(Debug, Clone, Copy, Default)]
struct Changes {
    side: Option<Side>,
    direction: Option<Direction>,
    bottom_offset: Option<f64>,
    stock_to_leave: Option<f64>,
    clearance: Option<f64>,
    tabs: Option<TabsChange>,
    peck: Option<f64>,
    load: Option<f64>,
    level_depth: Option<f64>,
    stepdown: Option<StepdownChange>,
}

/// Applies `ch` to an operation's kind; refuses values its kind doesn't have.
fn apply(kind: &mut Kind, ch: &Changes) -> std::result::Result<(), String> {
    if (ch.load.is_some() || ch.level_depth.is_some()) && !matches!(kind, Kind::Adaptive(_)) {
        return Err("only adaptive clearing has a load width and level depth".into());
    }
    match kind {
        Kind::Contour(c) => {
            if let Some(t) = ch.tabs {
                if let Some(v) = t.count {
                    c.tabs.count = v;
                }
                if let Some(v) = t.width {
                    c.tabs.width = v;
                }
                if let Some(v) = t.height {
                    c.tabs.height = v;
                }
            }
            if let Some(v) = ch.side {
                c.side = v;
            }
            if ch.peck.is_some() {
                return Err("only drilling pecks".into());
            }
            set(&mut c.direction, &mut c.bottom_offset, &mut c.stock_to_leave, &mut c.clearance, ch);
        }
        Kind::Pocket(p) => {
            if ch.side.is_some() {
                return Err("a pocket has no cut side: it clears inside its floor's outline".into());
            }
            if ch.tabs.is_some() {
                return Err("a pocket has no holding tabs: they are for contours that cut through".into());
            }
            if ch.peck.is_some() {
                return Err("only drilling pecks".into());
            }
            set(&mut p.direction, &mut p.bottom_offset, &mut p.stock_to_leave, &mut p.clearance, ch);
        }
        Kind::Drill(d) => {
            if ch.side.is_some() || ch.tabs.is_some() || ch.stock_to_leave.is_some() {
                return Err("drilling has no cut side, holding tabs or stock to leave: holes are cut to their size".into());
            }
            if let Some(v) = ch.peck {
                d.peck = v;
            }
            let mut leave = 0.0;
            set(&mut d.direction, &mut d.bottom_offset, &mut leave, &mut d.clearance, ch);
        }
        Kind::Adaptive(a) => {
            if ch.side.is_some() {
                return Err("adaptive clearing has no cut side: it clears inside its floor's outline".into());
            }
            if ch.tabs.is_some() {
                return Err("adaptive clearing has no holding tabs: they are for contours that cut through".into());
            }
            if ch.peck.is_some() {
                return Err("only drilling pecks".into());
            }
            if let Some(v) = ch.load {
                a.load = v;
            }
            set(&mut a.direction, &mut a.bottom_offset, &mut a.stock_to_leave, &mut a.clearance, ch);
        }
    }
    let step = kind.stepdown_mut();
    if let Some(v) = ch.level_depth {
        step.mode = if v == 0.0 { StepMode::Auto } else { StepMode::Depth };
        step.depth = v;
    }
    if let Some(c) = ch.stepdown {
        if let Some(v) = c.mode {
            step.mode = v;
        }
        if let Some(v) = c.passes {
            step.passes = v;
        }
        if let Some(v) = c.depth {
            step.depth = v;
        }
    }
    Ok(())
}

/// The values every kind has.
fn set(direction: &mut Direction, bottom_offset: &mut f64, stock_to_leave: &mut f64, clearance: &mut f64, ch: &Changes) {
    if let Some(v) = ch.direction {
        *direction = v;
    }
    if let Some(v) = ch.bottom_offset {
        *bottom_offset = v;
    }
    if let Some(v) = ch.stock_to_leave {
        *stock_to_leave = v;
    }
    if let Some(v) = ch.clearance {
        *clearance = v;
    }
}

/// Points an operation of `kind` at `face`.
fn set_face(kind: &mut Kind, face: FaceRef) {
    match kind {
        Kind::Contour(c) => c.face = face,
        Kind::Pocket(p) => p.face = face,
        Kind::Drill(d) => d.faces = vec![face],
        Kind::Adaptive(a) => a.face = face,
    }
}

fn parse<T: serde::de::DeserializeOwned>(cmd: &str, p: &Value) -> Result<T> {
    serde_json::from_value(p.clone()).map_err(|e| bad(cmd, e.to_string()))
}

pub(crate) fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.operation.add";
    let a: AddParams = parse(CMD, p)?;
    let what = a.kind.unwrap_or_default();
    let tool = tools::tool(CMD, a.tool)?;
    let mut kind = if what == OpKind::Drill {
        let faces = match (a.faces, a.face) {
            (Some(f), _) => f,
            (None, Some(f)) => vec![f],
            (None, None) => geometry::selected_faces(s),
        };
        if faces.is_empty() {
            return Err(bad(CMD, "select the holes' round walls first, then add the drilling"));
        }
        if faces.len() > solidcraft_feature_machining::operation::MAX_HOLES {
            return Err(bad(CMD, format!("one drilling operation cuts at most {} holes", solidcraft_feature_machining::operation::MAX_HOLES)));
        }
        // Read every hole now, so a face that isn't one is refused before anything is added.
        for f in &faces {
            geometry::hole(s, CMD, f)?;
        }
        Kind::Drill(Drill { faces, ..Drill::default() })
    } else {
        let face = match a.face {
            Some(f) => f,
            None if what == OpKind::Pocket => {
                geometry::selected_face(s).ok_or_else(|| bad(CMD, "select the pocket's flat floor first, then add the pocket"))?
            }
            None if what == OpKind::Adaptive => {
                geometry::selected_face(s).ok_or_else(|| bad(CMD, "select the flat floor to clear first, then add the adaptive clearing"))?
            }
            None => geometry::selected_face(s).ok_or_else(|| bad(CMD, "select the flat face to cut round first, then add the contour"))?,
        };
        // Read the outline now, so a face that can't be cut is refused before anything is added.
        geometry::face_profile(s, CMD, &face)?;
        match what {
            OpKind::Pocket => Kind::Pocket(Pocket { face, ..Pocket::default() }),
            OpKind::Adaptive => Kind::Adaptive(Adaptive { face, ..Adaptive::default() }),
            _ => Kind::Contour(Contour { face, ..Contour::default() }),
        }
    };
    let changes = Changes {
        side: a.side,
        direction: a.direction,
        bottom_offset: a.bottom_offset,
        stock_to_leave: a.stock_to_leave,
        clearance: a.clearance,
        tabs: a.tabs,
        peck: a.peck,
        load: a.load,
        level_depth: a.level_depth,
        stepdown: a.stepdown,
    };
    apply(&mut kind, &changes).map_err(|e| bad(CMD, e))?;
    let parts = parts(s);
    let (operation, entry) = store::edit(s, CMD, |project: &mut Project| {
        project.add_operation(a.setup, a.name.as_deref(), tool, kind).map_err(|e| bad(CMD, e.to_string()))
    })?;
    reply(CMD, OperationChanged { operation, project: report(&entry, &parts) })
}

pub(crate) fn edit(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.operation.edit";
    let e: EditParams = parse(CMD, p)?;
    let drilling = store::with(s, CMD, |entry| Ok(entry.project.operation(e.operation).is_some_and(|(_, o)| matches!(o.kind, Kind::Drill(_)))))?;
    if let Some(face) = &e.face {
        if drilling {
            geometry::hole(s, CMD, face)?;
        } else {
            geometry::face_profile(s, CMD, face)?;
        }
    }
    if let Some(faces) = &e.faces {
        if !drilling {
            return Err(bad(CMD, "only drilling takes a list of faces"));
        }
        if faces.is_empty() || faces.len() > solidcraft_feature_machining::operation::MAX_HOLES {
            return Err(bad(CMD, "drilling needs between 1 and 1000 holes"));
        }
        for f in faces {
            geometry::hole(s, CMD, f)?;
        }
    }
    let tool = e.tool.map(|id| tools::tool(CMD, id)).transpose()?;
    let changes = Changes {
        side: e.side,
        direction: e.direction,
        bottom_offset: e.bottom_offset,
        stock_to_leave: e.stock_to_leave,
        clearance: e.clearance,
        tabs: e.tabs,
        peck: e.peck,
        load: e.load,
        level_depth: e.level_depth,
        stepdown: e.stepdown,
    };
    // Try the changes on a copy first, so a value its kind doesn't have changes nothing.
    let mut kind = store::with(s, CMD, |entry| {
        entry.project.operation(e.operation).map(|(_, o)| o.kind.clone()).ok_or_else(|| bad(CMD, format!("no operation {}", e.operation)))
    })?;
    apply(&mut kind, &changes).map_err(|err| bad(CMD, err))?;
    let parts = parts(s);
    let ((), entry) = store::edit(s, CMD, |project: &mut Project| {
        project
            .edit_operation(e.operation, |op| {
                if let Some(name) = &e.name {
                    op.name.clone_from(name);
                }
                if let Some(tool) = tool {
                    op.tool = tool;
                }
                if let Some(face) = e.face {
                    set_face(&mut kind, face);
                }
                if let (Some(faces), Kind::Drill(d)) = (e.faces, &mut kind) {
                    d.faces = faces;
                }
                op.kind = kind;
            })
            .map_err(|err| bad(CMD, err.to_string()))
    })?;
    reply(CMD, OperationChanged { operation: e.operation, project: report(&entry, &parts) })
}

pub(crate) fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.operation.remove";
    let r: RemoveParams = parse(CMD, p)?;
    let parts = parts(s);
    let ((), entry) = store::edit(s, CMD, |project: &mut Project| project.remove_operation(r.operation).map_err(|e| bad(CMD, e.to_string())))?;
    reply(CMD, OperationChanged { operation: r.operation, project: report(&entry, &parts) })
}

/// Moves an operation within its setup's run order.
pub(crate) fn move_to(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.operation.move";
    let m: MoveParams = parse(CMD, p)?;
    let parts = parts(s);
    let index = usize::try_from(m.index).unwrap_or(usize::MAX);
    let ((), entry) = store::edit(s, CMD, |project: &mut Project| project.move_operation(m.operation, index).map_err(|e| bad(CMD, e.to_string())))?;
    reply(CMD, OperationChanged { operation: m.operation, project: report(&entry, &parts) })
}

/// The toolpath of an operation, worked out from the model as it is now.
pub(crate) fn toolpath(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.toolpath";
    let t: ToolpathParams = parse(CMD, p)?;
    let (setup, op) = store::with(s, CMD, |entry| {
        entry.project.operation(t.operation).map(|(s, o)| (s.clone(), o.clone())).ok_or_else(|| bad(CMD, format!("no operation {}", t.operation)))
    })?;
    let parts = parts(s);
    let layout = parts.layout(&setup).map_err(|e| bad(CMD, format!("the setup's stock can't be placed: {e}")))?;
    let path = compute(s, CMD, &op, layout.stock.max[2])?;
    let preview = toolpath::preview(&path, 0.05).into_iter().map(|(rapid, points)| Stroke { rapid, points }).collect();
    reply(
        CMD,
        ToolpathReport {
            operation: op.id,
            passes: path.passes,
            cut_length: path.cut_length,
            rapid_length: path.rapid_length,
            minutes: path.minutes,
            too_close: crate::post::too_close(&layout, &op, &path),
            preview,
            moves: t.moves.then_some(path.moves),
        },
    )
}
