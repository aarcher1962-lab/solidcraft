//! Operation commands (`machining.operation.*`) and `machining.toolpath`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::toolpath::{self, Carving, Move};
use solidcraft_feature_machining::{
    Bounds, Direction, EdgeRef, FaceArea, FaceRef, Hole, KIND_IDS, Kind, Operation, Picks, Profile, Project, Run, Side, StepMode,
};

use crate::{ProjectReport, geometry, parts, reply, report, store, tools};

/// `machining.operation.add`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddParams {
    pub setup: u32,
    /// The faces it cuts, for kinds that take several: the round walls of holes (drill, bore,
    /// thread, circular) or bosses (thread, circular), or flat faces (engrave, trace, chamfer).
    /// Missing: every face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    /// The edges a trace or chamfer follows. Missing: every edge picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub edges: Option<Vec<EdgeRef>>,
    /// The kind's own settings by name, as `machining.project` lists them.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub options: Option<Map<String, Value>>,
    /// Drilling: the depth between lifts to clear chips (mm; 0 for none).
    #[serde(default)]
    pub peck: Option<f64>,
    /// What it cuts: contour (default), pocket, drill, adaptive, face, slot, trace, thread, bore,
    /// circular, engrave or chamfer.
    #[serde(default)]
    pub kind: Option<String>,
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

/// The parameters of the ribbon's operation buttons (`machining.contour` and the rest): `machining.operation.add` with its kind fixed, the setup
/// and tool optional.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewParams {
    /// The setup it goes in. Missing: the last setup.
    #[serde(default)]
    pub setup: Option<u32>,
    /// The library tool it cuts with. Missing: the library's first tool that can.
    #[serde(default)]
    pub tool: Option<u32>,
    /// The face it cuts: `{body, index}`. Missing: the face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub face: Option<FaceRef>,
    /// The faces it cuts, for kinds that take several. Missing: every face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    /// The edges a trace or chamfer follows. Missing: every edge picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub edges: Option<Vec<EdgeRef>>,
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
        None => {
            let blank = Kind::new(kind).ok_or_else(|| bad(cmd, format!("no operation kind {kind}")))?;
            tools::first_tool(cmd, |t| blank.suits(t))?.ok_or_else(|| bad(cmd, format!("add {} to the tool library first", needs(&blank))))?
        }
    };
    let mut params = serde_json::json!({"setup": setup, "tool": tool, "kind": kind});
    if let Value::Object(map) = &mut params {
        if let Some(face) = n.face {
            map.insert("face".into(), serde_json::to_value(face).map_err(|e| bad(cmd, e.to_string()))?);
        }
        if let Some(faces) = n.faces {
            map.insert("faces".into(), serde_json::to_value(faces).map_err(|e| bad(cmd, e.to_string()))?);
        }
        if let Some(edges) = n.edges {
            map.insert("edges".into(), serde_json::to_value(edges).map_err(|e| bad(cmd, e.to_string()))?);
        }
        if let Some(name) = n.name {
            map.insert("name".into(), Value::String(name));
        }
    }
    add(s, &params)
}

/// The tool a kind needs, in words.
fn needs(kind: &Kind) -> &'static str {
    match kind {
        Kind::Thread(_) => "a thread mill",
        Kind::Engrave(_) | Kind::Chamfer(_) => "a V-bit",
        Kind::Drill(_) => "a drill or an end mill",
        _ => "an end mill",
    }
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

pub(crate) fn new_face(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.face", "face")
}

pub(crate) fn new_slot(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.slot", "slot")
}

pub(crate) fn new_trace(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.trace", "trace")
}

pub(crate) fn new_thread(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.thread", "thread")
}

pub(crate) fn new_bore(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.bore", "bore")
}

pub(crate) fn new_circular(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.circular", "circular")
}

pub(crate) fn new_engrave(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.engrave", "engrave")
}

pub(crate) fn new_chamfer(s: &mut Session, p: &Value) -> Result<Value> {
    add_kind(s, p, "machining.chamfer", "chamfer")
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
    /// Whether the view draws its toolpath. A hidden one still cuts, posts and simulates.
    #[serde(default)]
    pub visible: Option<bool>,
    /// The faces it cuts, for kinds that take several, replacing the operation's.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    /// The edges a trace or chamfer follows, replacing the operation's.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub edges: Option<Vec<EdgeRef>>,
    /// The kind's own settings to change, by name, as `machining.project` lists them.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub options: Option<Map<String, Value>>,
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

/// Everything an operation cuts, read from the model as it is now.
enum Shapes {
    Face(Profile),
    Region(Profile, Vec<Profile>),
    Rounds(Vec<(Hole, bool)>),
    Runs(Vec<Run>),
    Carvings(Vec<Carving>),
}

/// Reads what `kind` is pointed at, refusing what it can't cut.
fn shapes(s: &mut Session, cmd: &str, kind: &Kind) -> Result<Shapes> {
    let faces = kind.faces();
    let first = || faces.first().ok_or_else(|| bad(cmd, "pick the face this operation cuts"));
    Ok(match kind {
        Kind::Contour(_) | Kind::Face(_) => Shapes::Face(geometry::face_profile(s, cmd, first()?)?),
        Kind::Slot(_) => Shapes::Face(geometry::slot_profile(s, cmd, first()?)?),
        Kind::Pocket(_) | Kind::Adaptive(_) => {
            let (outer, islands) = geometry::face_region(s, cmd, first()?, true)?;
            Shapes::Region(outer, islands)
        }
        Kind::Drill(_) | Kind::Bore(_) => {
            Shapes::Rounds(faces.iter().map(|f| geometry::hole(s, cmd, f).map(|h| (h, true))).collect::<Result<Vec<_>>>()?)
        }
        Kind::Thread(_) | Kind::Circular(_) => Shapes::Rounds(faces.iter().map(|f| geometry::round_wall(s, cmd, f)).collect::<Result<Vec<_>>>()?),
        Kind::Trace(_) => Shapes::Runs(geometry::runs(s, cmd, kind.edges(), &faces, false)?),
        Kind::Chamfer(_) => Shapes::Runs(geometry::runs(s, cmd, kind.edges(), &faces, true)?),
        Kind::Engrave(_) => Shapes::Carvings(faces.iter().map(|f| geometry::carving(s, cmd, f)).collect::<Result<Vec<_>>>()?),
    })
}

/// An operation's toolpath from the model as it is now, in `stock`.
pub(crate) fn compute(s: &mut Session, cmd: &str, op: &Operation, stock: &Bounds) -> Result<toolpath::Toolpath> {
    let top = stock.max[2];
    let tool = &op.tool;
    let holes = |rounds: Vec<(Hole, bool)>| rounds.into_iter().map(|(h, _)| h).collect::<Vec<_>>();
    match (&op.kind, shapes(s, cmd, &op.kind)?) {
        (Kind::Contour(c), Shapes::Face(profile)) => toolpath::contour(&profile, c, tool, top),
        (Kind::Pocket(p), Shapes::Region(outer, islands)) => toolpath::pocket(&outer, &islands, p, tool, top),
        (Kind::Adaptive(a), Shapes::Region(outer, islands)) => toolpath::adaptive(&outer, &islands, a, tool, top),
        (Kind::Drill(d), Shapes::Rounds(r)) => toolpath::drill(&holes(r), d, tool, top),
        (Kind::Bore(b), Shapes::Rounds(r)) => toolpath::bore(&holes(r), b, tool, top),
        (Kind::Circular(c), Shapes::Rounds(r)) => toolpath::circular(&r, c, tool, top),
        (Kind::Thread(t), Shapes::Rounds(r)) => toolpath::thread(&r, t, tool, top),
        (Kind::Slot(x), Shapes::Face(profile)) => toolpath::slot(&profile, x, tool, top),
        (Kind::Face(f), Shapes::Face(profile)) => {
            let whole = ([stock.min[0], stock.min[1]], [stock.max[0], stock.max[1]]);
            let (min, max) = match f.area {
                FaceArea::Stock => whole,
                FaceArea::Face => profile.bounds().unwrap_or(whole),
            };
            toolpath::facing(min, max, profile.z, f, tool, top)
        }
        (Kind::Trace(t), Shapes::Runs(r)) => toolpath::trace(&r, t, tool, top),
        (Kind::Chamfer(c), Shapes::Runs(r)) => toolpath::chamfer(&r, c, tool, top),
        (Kind::Engrave(e), Shapes::Carvings(c)) => toolpath::engrave(&c, e, tool, top),
        _ => return Err(bad(cmd, format!("{}: what it cuts could not be read", op.name))),
    }
    .map_err(|e| bad(cmd, format!("{}: {e}", op.name)))
}

/// The heights an operation marks the design's surface at on purpose (see [`Kind::marks`]).
pub(crate) fn mark_levels(s: &mut Session, cmd: &str, op: &Operation) -> Result<Vec<f64>> {
    Ok(match shapes(s, cmd, &op.kind)? {
        Shapes::Runs(runs) => runs.iter().flat_map(|r| r.points.iter().map(|p| p.at[2])).collect(),
        Shapes::Carvings(c) => c.iter().map(|c| c.top).collect(),
        _ => Vec::new(),
    })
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
        _ => {
            if ch.tabs.is_some() {
                return Err("only a contour has holding tabs: they are for contours that cut through".into());
            }
            if ch.peck.is_some() {
                return Err("only drilling pecks".into());
            }
            let mut given = Map::new();
            let mut put = |key: &str, v: Option<Value>| v.map(|v| given.insert(key.into(), v));
            put("side", ch.side.and_then(|v| serde_json::to_value(v).ok()));
            put("direction", ch.direction.and_then(|v| serde_json::to_value(v).ok()));
            put("bottom_offset", ch.bottom_offset.map(Value::from));
            put("stock_to_leave", ch.stock_to_leave.map(Value::from));
            put("clearance", ch.clearance.map(Value::from));
            set_options(kind, &given)?;
        }
    }
    if ch.level_depth.is_none() && ch.stepdown.is_none() {
        return Ok(());
    }
    let step = kind.stepdown_mut().ok_or("a thread is cut to its whole depth in Z: set its passes instead of a stepdown")?;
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

/// Lays `options` over a kind's settings, by name. Refuses a name it doesn't have, and what it is
/// pointed at, which has parameters of its own.
fn set_options(kind: &mut Kind, options: &Map<String, Value>) -> std::result::Result<(), String> {
    let mut v = serde_json::to_value(&*kind).map_err(|e| e.to_string())?;
    let Value::Object(map) = &mut v else { return Err("the operation could not be read".into()) };
    for (key, value) in options {
        if matches!(key.as_str(), "kind" | "face" | "faces" | "edges") {
            return Err(format!("`{key}` isn't one of `options`: give it as a parameter"));
        }
        match map.get_mut(key) {
            Some(Value::Object(old)) if value.is_object() => {
                for (k, v) in value.as_object().into_iter().flatten() {
                    if old.insert(k.clone(), v.clone()).is_none() {
                        return Err(format!("`{key}` has no `{k}`"));
                    }
                }
            }
            Some(old) => old.clone_from(value),
            None => return Err(format!("a {} operation has no `{key}`", kind.id())),
        }
    }
    *kind = serde_json::from_value(v).map_err(|e| e.to_string())?;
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

fn parse<T: serde::de::DeserializeOwned>(cmd: &str, p: &Value) -> Result<T> {
    serde_json::from_value(p.clone()).map_err(|e| bad(cmd, e.to_string()))
}

/// Points `kind` at what was picked; refuses nothing, too much, or edges it doesn't follow.
fn point_at(cmd: &str, kind: &mut Kind, faces: Vec<FaceRef>, edges: Vec<EdgeRef>) -> Result<()> {
    let edges = if kind.picks() == Picks::Edges { edges } else { Vec::new() };
    if faces.is_empty() && edges.is_empty() {
        return Err(bad(
            cmd,
            match kind {
                Kind::Contour(_) => "select the flat face to cut round first, then add the contour",
                Kind::Pocket(_) => "select the pocket's flat floor first, then add the pocket",
                Kind::Adaptive(_) => "select the flat floor to clear first, then add the adaptive clearing",
                Kind::Face(_) => "select the flat face to face down to first, then add the facing",
                Kind::Slot(_) => "select the slot's flat floor, or a wall of a slot that goes right through, first",
                Kind::Drill(_) | Kind::Bore(_) => "select the holes' round walls first",
                Kind::Thread(_) | Kind::Circular(_) => "select the round walls of holes or bosses first",
                Kind::Engrave(_) => "select the flat faces to engrave first",
                Kind::Trace(_) => "select the edges to follow, or flat faces, first",
                Kind::Chamfer(_) => "select the edges to chamfer, or flat faces, first",
            },
        ));
    }
    let most = match kind.picks() {
        Picks::Holes | Picks::Rounds => solidcraft_feature_machining::operation::MAX_HOLES,
        _ => solidcraft_feature_machining::operation::MAX_PICKS,
    };
    if faces.len().saturating_add(edges.len()) > most {
        return Err(bad(cmd, format!("one operation takes at most {most} picks")));
    }
    kind.point_at(faces, edges);
    Ok(())
}

pub(crate) fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.operation.add";
    let a: AddParams = parse(CMD, p)?;
    let id = a.kind.as_deref().unwrap_or("contour");
    let mut kind = Kind::new(id).ok_or_else(|| bad(CMD, format!("unknown `kind` `{id}` (expected one of {})", KIND_IDS.join(", "))))?;
    let tool = tools::tool(CMD, a.tool)?;
    let given = a.face.is_some() || a.faces.is_some() || a.edges.is_some();
    let (faces, edges) = if given {
        (a.faces.unwrap_or_else(|| a.face.into_iter().collect()), a.edges.unwrap_or_default())
    } else if kind.picks() == Picks::Face {
        (geometry::selected_face(s).into_iter().collect(), Vec::new())
    } else {
        (geometry::selected_faces(s), geometry::selected_edges(s))
    };
    point_at(CMD, &mut kind, faces, edges)?;
    // Read it now, so what can't be cut is refused before anything is added.
    shapes(s, CMD, &kind)?;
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
    set_options(&mut kind, &a.options.unwrap_or_default()).map_err(|e| bad(CMD, e))?;
    let parts = parts(s);
    let (operation, entry) = store::edit(s, CMD, |project: &mut Project| {
        project.add_operation(a.setup, a.name.as_deref(), tool, kind).map_err(|e| bad(CMD, e.to_string()))
    })?;
    reply(CMD, OperationChanged { operation, project: report(&entry, &parts) })
}

pub(crate) fn edit(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.operation.edit";
    let e: EditParams = parse(CMD, p)?;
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
    if e.faces.is_some() && kind.picks() == Picks::Face {
        return Err(bad(CMD, "this operation takes one `face`, not a list of them"));
    }
    if e.edges.is_some() && kind.picks() != Picks::Edges {
        return Err(bad(CMD, "only a trace or a chamfer follows edges"));
    }
    if e.face.is_some() || e.faces.is_some() || e.edges.is_some() {
        let faces = e.faces.or_else(|| e.face.map(|f| vec![f])).unwrap_or_else(|| kind.faces());
        let edges = e.edges.unwrap_or_else(|| kind.edges().to_vec());
        point_at(CMD, &mut kind, faces, edges)?;
        shapes(s, CMD, &kind)?;
    }
    apply(&mut kind, &changes).map_err(|err| bad(CMD, err))?;
    set_options(&mut kind, &e.options.unwrap_or_default()).map_err(|err| bad(CMD, err))?;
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
                if let Some(visible) = e.visible {
                    op.hidden = !visible;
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
    let path = compute(s, CMD, &op, &layout.stock)?;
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
