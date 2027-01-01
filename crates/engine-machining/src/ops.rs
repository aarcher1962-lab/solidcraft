//! Operation commands (`machining.operation.*`) and `machining.toolpath`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::toolpath::{self, Carving, Move};
use solidcraft_feature_machining::{
    Bounds, Contour, Direction, EdgeRef, Entry, FaceArea, FaceRef, Hole, KIND_IDS, Kind, LiftTo, Linking, Operation, Picks, Profile, Project, Run,
    Setup, Side, StepMode, Strategy, TabShape, turned_over,
};

use crate::{ProjectReport, geometry, parts, reply, report, store, surfacing, tools};

/// `machining.operation.add`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddParams {
    pub setup: u32,
    /// Also cut what is like the faces given, found in the design each time: every flat face on the
    /// same plane of the same body, or every hole (or boss) of the same diameter.
    #[serde(default)]
    pub alike: bool,
    /// The faces it cuts: the round walls of holes (drill, bore, thread, circular) or bosses
    /// (thread, circular), or flat faces at any height (the rest). A 3D operation cuts the setup's whole body, or
    /// only where it touches the faces given, of any shape.
    /// Missing: every face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    /// The edges a trace, chamfer, project, blend, morph or geodesic follows. Missing: every edge picked in the design.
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
    /// circular, engrave or chamfer; or a 3D one: adaptive3d, pocket3d, steep_shallow,
    /// flat, parallel, scallop, contour3d, ramp, pencil, spiral, radial, morphed_spiral,
    /// project_curves, blend, morph, flow, geodesic or corner.
    #[serde(default)]
    pub kind: Option<String>,
    /// The library tool it cuts with; a copy is kept in the operation.
    pub tool: u32,
    /// `faces` with one face: `{body, index}`.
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
    /// Holding tabs: any of count, width, height (mm), shape (rectangular|triangular).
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
    /// A last pass at the finished size, which the passes before it leave a little for: any of on,
    /// amount (mm). For contours, pockets, adaptive clearing, facing, slots, bores, circular milling
    /// and most 3D operations.
    #[serde(default)]
    pub finishing: Option<FinishingChange>,
    /// Curving onto the wall and off it: any of on, radius (mm). For contours, and for the
    /// finishing pass of a pocket or adaptive clearing.
    #[serde(default)]
    pub leads: Option<LeadsChange>,
    /// How it moves between its cuts: any of lift (stock|clearance), plunge_from (mm above the
    /// stock), entry (plunge|ramp), ramp_angle (degrees).
    #[serde(default)]
    pub linking: Option<LinkingChange>,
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
    /// `faces` with one face: `{body, index}`.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub face: Option<FaceRef>,
    /// The faces it cuts. Missing: every face picked in the design.
    #[serde(default)]
    #[schemars(with = "Option<Vec<Value>>")]
    pub faces: Option<Vec<FaceRef>>,
    /// The edges a trace, chamfer, project, blend, morph or geodesic follows. Missing: every edge picked in the design.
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
            let best = tools::first_tool(cmd, |t| blank.suits(t) && blank.prefers(t))?;
            best.map_or_else(|| tools::first_tool(cmd, |t| blank.suits(t)), |t| Ok(Some(t)))?
                .ok_or_else(|| bad(cmd, format!("add {} to the tool library first", needs(&blank))))?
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
        Kind::Surface(x) if x.strategy.clears() || x.strategy == Strategy::Flat => "a flat end mill",
        Kind::Surface(_) => "a ball end mill",
        _ => "an end mill",
    }
}

/// One command for each kind of 3D operation.
macro_rules! new_3d {
    ($($name:ident $kind:literal $command:literal;)*) => {
        $(pub(crate) fn $name(s: &mut Session, p: &Value) -> Result<Value> {
            add_kind(s, p, $command, $kind)
        })*
    };
}

new_3d! {
    new_adaptive3d "adaptive3d" "machining.adaptive3d";
    new_pocket3d "pocket3d" "machining.pocket3d";
    new_steep_shallow "steep_shallow" "machining.steep_shallow";
    new_flat "flat" "machining.flat";
    new_parallel "parallel" "machining.parallel";
    new_scallop "scallop" "machining.scallop";
    new_contour3d "contour3d" "machining.contour3d";
    new_ramp "ramp" "machining.ramp";
    new_pencil "pencil" "machining.pencil";
    new_spiral "spiral" "machining.spiral";
    new_radial "radial" "machining.radial";
    new_morphed_spiral "morphed_spiral" "machining.morphed_spiral";
    new_project_curves "project_curves" "machining.project_curves";
    new_blend "blend" "machining.blend";
    new_morph "morph" "machining.morph";
    new_flow "flow" "machining.flow";
    new_geodesic "geodesic" "machining.geodesic";
    new_corner "corner" "machining.corner";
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
    #[schemars(with = "Option<String>")]
    pub shape: Option<TabShape>,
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

/// Finishing-pass values to change; missing ones keep their value.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FinishingChange {
    #[serde(default)]
    pub on: Option<bool>,
    /// What the roughing leaves and the last pass takes off (mm).
    #[serde(default)]
    pub amount: Option<f64>,
}

/// Lead values to change; missing ones keep their value.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LeadsChange {
    #[serde(default)]
    pub on: Option<bool>,
    /// The curve's radius (mm); made smaller where there isn't room.
    #[serde(default)]
    pub radius: Option<f64>,
}

/// Linking values to change; missing ones keep their value.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkingChange {
    /// How high it lifts between cuts: stock (just clear of it) or clearance (the clearance height).
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub lift: Option<LiftTo>,
    /// How far above the stock the rapid down ends and the plunge starts (mm).
    #[serde(default)]
    pub plunge_from: Option<f64>,
    /// How it goes down to a cut: plunge (straight down) or ramp (sloping along the cut).
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub entry: Option<Entry>,
    #[serde(default)]
    pub ramp_angle: Option<f64>,
}

impl LinkingChange {
    fn apply(self, l: &mut Linking) {
        l.lift = self.lift.unwrap_or(l.lift);
        l.plunge_from = self.plunge_from.unwrap_or(l.plunge_from);
        l.entry = self.entry.unwrap_or(l.entry);
        l.ramp_angle = self.ramp_angle.unwrap_or(l.ramp_angle);
    }
}

/// `machining.operation.edit`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditParams {
    pub operation: u32,
    /// Whether the view draws its toolpath. A hidden one still cuts, posts and simulates.
    #[serde(default)]
    pub visible: Option<bool>,
    /// Also cut what is like the faces given, found in the design each time: every flat face on the
    /// same plane of the same body, or every hole (or boss) of the same diameter.
    #[serde(default)]
    pub alike: Option<bool>,
    /// The faces it cuts, replacing the operation's.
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
    /// Changes to the operation's own copy of its tool; the library's stays as it is.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub tool_changes: Option<Map<String, Value>>,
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
    /// Holding tabs: any of count, width, height (mm), shape (rectangular|triangular).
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
    /// A last pass at the finished size, which the passes before it leave a little for: any of on,
    /// amount (mm). For contours, pockets, adaptive clearing, facing, slots, bores, circular milling
    /// and most 3D operations.
    #[serde(default)]
    pub finishing: Option<FinishingChange>,
    /// Curving onto the wall and off it: any of on, radius (mm). For contours, and for the
    /// finishing pass of a pocket or adaptive clearing.
    #[serde(default)]
    pub leads: Option<LeadsChange>,
    /// How it moves between its cuts: any of lift (stock|clearance), plunge_from (mm above the
    /// stock), entry (plunge|ramp), ramp_angle (degrees).
    #[serde(default)]
    pub linking: Option<LinkingChange>,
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
    /// Every move, when asked for, in design coordinates too.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<Value>>")]
    pub moves: Option<Vec<Move>>,
}

/// What a setup cuts: a body (`None` for every one), turned over or not.
#[derive(Debug, Clone, Copy, Default)]
pub struct Cut<'a> {
    pub body: Option<&'a str>,
    pub flip: bool,
}

impl<'a> Cut<'a> {
    pub fn of(setup: &'a Setup) -> Self {
        Cut { body: setup.body.as_deref(), flip: setup.origin.flip }
    }
}

/// Everything an operation cuts, read from the model as it is now.
enum Shapes {
    Flats(Vec<Profile>),
    Regions(Vec<(Profile, Vec<Profile>)>),
    Rounds(Vec<(Hole, bool)>),
    Runs(Vec<Run>),
    Carvings(Vec<Carving>),
    /// A 3D operation's, which `surfacing` reads itself.
    Surface,
}

/// `machining.alike`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlikeParams {
    /// The operation kind that would cut them, as `machining.operation.add` names it.
    pub kind: String,
    /// The faces picked: `{body, index, name?}`.
    #[schemars(with = "Vec<Value>")]
    pub faces: Vec<FaceRef>,
    /// The setup that would cut them: one flipped over looks from below. Missing: from above.
    #[serde(default)]
    pub setup: Option<u32>,
}

/// What `machining.alike` returns.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AlikeReport {
    /// The faces given, then those like them.
    #[schemars(with = "Vec<Value>")]
    pub faces: Vec<FaceRef>,
}

/// The faces an operation with `alike` set would cut.
pub(crate) fn alike(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.alike";
    let a: AlikeParams = parse(CMD, p)?;
    let mut kind = kind_of(CMD, &a.kind)?;
    if a.faces.len() > most(&kind) {
        return Err(bad(CMD, format!("one operation takes at most {} faces", most(&kind))));
    }
    kind.point_at(a.faces, Vec::new());
    let flip = store::with(s, CMD, |entry| Ok(a.setup.and_then(|id| entry.project.setup(id)).is_some_and(|x| x.origin.flip)))?;
    let faces = faces_cut(s, CMD, &kind, true, flip)?;
    reply(CMD, AlikeReport { faces })
}

/// `machining.outlines`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutlinesParams {
    /// The setup that cuts them: one flipped over looks from below.
    pub setup: u32,
    /// The flat faces: `{body, index, name?}`.
    #[schemars(with = "Vec<Value>")]
    pub faces: Vec<FaceRef>,
}

/// What `machining.outlines` returns.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct OutlinesReport {
    /// The setup is flipped: the design's point is (x, -y, -z).
    pub flipped: bool,
    /// Each face's outer outline, `{z, vertices: [{x, y, bulge}]}`, in the setup's own coordinates.
    #[schemars(with = "Vec<Value>")]
    pub outlines: Vec<Profile>,
}

/// The outlines a contour of some faces goes round.
pub(crate) fn outlines(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.outlines";
    let a: OutlinesParams = parse(CMD, p)?;
    if a.faces.len() > solidcraft_feature_machining::operation::MAX_PICKS {
        return Err(bad(CMD, format!("one operation takes at most {} faces", solidcraft_feature_machining::operation::MAX_PICKS)));
    }
    let flipped =
        store::with(s, CMD, |entry| entry.project.setup(a.setup).map(|x| x.origin.flip).ok_or_else(|| bad(CMD, format!("no setup {}", a.setup))))?;
    let outlines = a.faces.iter().map(|f| geometry::face_profile(s, CMD, f, flipped)).collect::<Result<Vec<_>>>()?;
    reply(CMD, OutlinesReport { flipped, outlines })
}

fn kind_of(cmd: &str, id: &str) -> Result<Kind> {
    Kind::new(id).ok_or_else(|| bad(cmd, format!("unknown `kind` `{id}` (expected one of {})", KIND_IDS.join(", "))))
}

/// The faces a kind cuts: the ones it is pointed at, with `alike` also those like them.
fn faces_cut(s: &mut Session, cmd: &str, kind: &Kind, alike: bool, flip: bool) -> Result<Vec<FaceRef>> {
    let faces = if alike { geometry::alike(s, cmd, kind, &kind.faces(), flip)? } else { kind.faces() };
    if faces.len() > most(kind) {
        return Err(bad(cmd, format!("one operation takes at most {} faces", most(kind))));
    }
    Ok(faces)
}

/// Most faces and edges one operation of a kind takes.
fn most(kind: &Kind) -> usize {
    match kind.picks() {
        Picks::Holes | Picks::Rounds => solidcraft_feature_machining::operation::MAX_HOLES,
        _ => solidcraft_feature_machining::operation::MAX_PICKS,
    }
}

/// Reads what `kind` cuts, refusing what it can't.
fn shapes(s: &mut Session, cmd: &str, kind: &Kind, alike: bool, cut: Cut) -> Result<Shapes> {
    let flip = cut.flip;
    if let Kind::Surface(x) = kind {
        surfacing::read(s, cmd, x, cut)?;
        return Ok(Shapes::Surface);
    }
    let faces = faces_cut(s, cmd, kind, alike, flip)?;
    if faces.is_empty() && kind.edges().is_empty() {
        return Err(bad(cmd, "pick what this operation cuts"));
    }
    Ok(match kind {
        Kind::Surface(_) => Shapes::Surface,
        Kind::Contour(_) | Kind::Face(_) => Shapes::Flats(faces.iter().map(|f| geometry::face_profile(s, cmd, f, flip)).collect::<Result<Vec<_>>>()?),
        Kind::Slot(_) => {
            let mut slots: Vec<Profile> = Vec::new();
            for f in &faces {
                // Both walls of a slot that goes right through stand for the one slot.
                let slot = geometry::slot_profile(s, cmd, f, flip)?;
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
            Shapes::Flats(slots)
        }
        Kind::Pocket(_) | Kind::Adaptive(_) => {
            Shapes::Regions(faces.iter().map(|f| geometry::face_region(s, cmd, f, true, flip)).collect::<Result<Vec<_>>>()?)
        }
        Kind::Drill(_) | Kind::Bore(_) => Shapes::Rounds(geometry::rounds(s, cmd, &faces, true, flip)?),
        Kind::Thread(_) | Kind::Circular(_) => Shapes::Rounds(geometry::rounds(s, cmd, &faces, false, flip)?),
        Kind::Trace(_) => Shapes::Runs(geometry::runs(s, cmd, kind.edges(), &faces, false, flip)?),
        Kind::Chamfer(_) => Shapes::Runs(geometry::runs(s, cmd, kind.edges(), &faces, true, flip)?),
        Kind::Engrave(_) => Shapes::Carvings(faces.iter().map(|f| geometry::carving(s, cmd, f, flip)).collect::<Result<Vec<_>>>()?),
    })
}

/// An operation's toolpath from the model as it is now, in `stock`, both in its setup's own
/// coordinates; `cut` is what its setup cuts.
pub(crate) fn compute(s: &mut Session, cmd: &str, op: &Operation, stock: &Bounds, cut: Cut) -> Result<toolpath::Toolpath> {
    let path = cuts(s, cmd, op, stock, cut)?;
    toolpath::linked(path, &op.linking, op.kind.clearance(), op.kind.ramps()).map_err(|e| bad(cmd, format!("{}: {e}", op.name)))
}

/// Its cuts, with the usual moves between them.
fn cuts(s: &mut Session, cmd: &str, op: &Operation, stock: &Bounds, cut: Cut) -> Result<toolpath::Toolpath> {
    if let Kind::Surface(x) = &op.kind {
        return surfacing::compute(s, cmd, op, x, cut, stock);
    }
    let top = stock.max[2];
    let tool = &op.tool;
    let holes = |rounds: Vec<(Hole, bool)>| rounds.into_iter().map(|(h, _)| h).collect::<Vec<_>>();
    match (&op.kind, shapes(s, cmd, &op.kind, op.alike, cut)?) {
        (Kind::Contour(c), Shapes::Flats(all)) => {
            let own = toolpath::shared_out(c, &all, cut.flip);
            let each: Vec<(Profile, Contour)> = all.into_iter().zip(own).collect();
            toolpath::in_turn(&each, |(p, _)| p, |(p, c)| toolpath::contour(p, c, tool, top))
        }
        (Kind::Pocket(p), Shapes::Regions(all)) => {
            toolpath::in_turn(&all, |r| &r.0, |(outer, islands)| toolpath::pocket(outer, islands, p, tool, top))
        }
        (Kind::Adaptive(a), Shapes::Regions(all)) => {
            toolpath::in_turn(&all, |r| &r.0, |(outer, islands)| toolpath::adaptive(outer, islands, a, tool, top))
        }
        (Kind::Drill(d), Shapes::Rounds(r)) => toolpath::drill(&holes(r), d, tool, top),
        (Kind::Bore(b), Shapes::Rounds(r)) => toolpath::bore(&holes(r), b, tool, top),
        (Kind::Circular(c), Shapes::Rounds(r)) => toolpath::circular(&r, c, tool, top),
        (Kind::Thread(t), Shapes::Rounds(r)) => toolpath::thread(&r, t, tool, top),
        (Kind::Slot(x), Shapes::Flats(all)) => toolpath::in_turn(&all, |p| p, |p| toolpath::slot(p, x, tool, top)),
        (Kind::Face(f), Shapes::Flats(all)) => {
            let whole = ([stock.min[0], stock.min[1]], [stock.max[0], stock.max[1]]);
            let first = all.first().map_or(0.0, |p| p.z);
            match f.area {
                // One go over the whole stock faces them all, when they are at one height.
                FaceArea::Stock if all.iter().all(|p| (p.z - first).abs() < 1e-4) => toolpath::facing(whole.0, whole.1, first, f, tool, top),
                FaceArea::Stock => {
                    return Err(bad(
                        cmd,
                        format!(
                            "{}: facing the whole stock goes down to one height, and the faces are at several: set the area to the picked faces",
                            op.name
                        ),
                    ));
                }
                FaceArea::Face => toolpath::in_turn(
                    &all,
                    |p| p,
                    |p| {
                        let (min, max) = p.bounds().unwrap_or(whole);
                        toolpath::facing(min, max, p.z, f, tool, top)
                    },
                ),
            }
        }
        (Kind::Trace(t), Shapes::Runs(r)) => toolpath::trace(&r, t, tool, top),
        (Kind::Chamfer(c), Shapes::Runs(r)) => toolpath::chamfer(&r, c, tool, top),
        (Kind::Engrave(e), Shapes::Carvings(c)) => toolpath::engrave(&c, e, tool, top),
        _ => return Err(bad(cmd, format!("{}: what it cuts could not be read", op.name))),
    }
    .map_err(|e| bad(cmd, format!("{}: {e}", op.name)))
}

/// The heights an operation marks the design's surface at on purpose (see [`Kind::marks`]); none
/// when it follows the surface at any height.
pub(crate) fn mark_levels(s: &mut Session, cmd: &str, op: &Operation, flip: bool) -> Result<Vec<f64>> {
    if matches!(op.kind, Kind::Surface(_)) {
        return Ok(Vec::new());
    }
    Ok(match shapes(s, cmd, &op.kind, op.alike, Cut { body: None, flip })? {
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
    finishing: Option<FinishingChange>,
    leads: Option<LeadsChange>,
}

/// Applies `ch` to an operation's kind; refuses values its kind doesn't have.
fn apply(kind: &mut Kind, ch: &Changes) -> std::result::Result<(), String> {
    let adaptive = matches!(kind, Kind::Adaptive(_)) || matches!(kind, Kind::Surface(x) if x.strategy == Strategy::Adaptive3d);
    if (ch.load.is_some() || ch.level_depth.is_some()) && !adaptive {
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
                if let Some(v) = t.shape {
                    c.tabs.shape = v;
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
            put("load", ch.load.map(Value::from));
            set_options(kind, &given)?;
        }
    }
    if let Some(c) = ch.finishing {
        let f = kind.finishing_mut().ok_or("this operation has no finishing pass: it has no wall or floor to leave material on")?;
        f.on = c.on.unwrap_or(f.on);
        f.amount = c.amount.unwrap_or(f.amount);
    }
    if let Some(c) = ch.leads {
        let l = kind.leads_mut().ok_or("only contours, pockets and adaptive clearing curve onto a wall")?;
        l.on = c.on.unwrap_or(l.on);
        l.radius = c.radius.unwrap_or(l.radius);
    }
    if ch.level_depth.is_none() && ch.stepdown.is_none() {
        return Ok(());
    }
    let step = kind.stepdown_mut().ok_or("this operation isn't cut in layers, so it has no stepdown")?;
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
        if matches!(key.as_str(), "kind" | "strategy" | "face" | "faces" | "edges") {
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

/// The tab count of a contour whose tabs are placed by hand is how many there are.
fn count_placed(kind: &mut Kind) {
    if let Kind::Contour(c) = kind
        && let Some(spots) = &c.tab_spots
    {
        c.tabs.count = u32::try_from(spots.len()).unwrap_or(u32::MAX);
    }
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
    let edges = if kind.picks().edges() { edges } else { Vec::new() };
    let mut pointed = kind.clone();
    pointed.point_at(faces.clone(), edges.clone());
    if !pointed.has_picks() {
        return Err(bad(
            cmd,
            match kind {
                Kind::Contour(_) => "select the flat faces to cut round first, then add the contour",
                Kind::Pocket(_) => "select the pockets' flat floors first, then add the pocket",
                Kind::Adaptive(_) => "select the flat floors to clear first, then add the adaptive clearing",
                Kind::Face(_) => "select the flat face to face down to first, then add the facing",
                Kind::Slot(_) => "select the slot's flat floor, or a wall of a slot that goes right through, first",
                Kind::Drill(_) | Kind::Bore(_) => "select the holes' round walls first",
                Kind::Thread(_) | Kind::Circular(_) => "select the round walls of holes or bosses first",
                Kind::Engrave(_) => "select the flat faces to engrave first",
                Kind::Trace(_) => "select the edges to follow, or flat faces, first",
                Kind::Chamfer(_) => "select the edges to chamfer, or flat faces, first",
                Kind::Surface(x) => match x.strategy {
                    Strategy::Project => "select the edges to drop onto the surface, or flat faces for their outlines, first",
                    Strategy::Flow => "select the faces whose shape the passes follow first",
                    _ => "select the edges of the two curves to go between first",
                },
            },
        ));
    }
    let most = most(kind);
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
    let mut kind = kind_of(CMD, id)?;
    let tool = tools::tool(CMD, a.tool)?;
    let given = a.face.is_some() || a.faces.is_some() || a.edges.is_some();
    let (faces, edges) = if given {
        (a.faces.unwrap_or_else(|| a.face.into_iter().collect()), a.edges.unwrap_or_default())
    } else {
        (geometry::selected_faces(s), geometry::selected_edges(s))
    };
    point_at(CMD, &mut kind, faces, edges)?;
    // Read it now, so what can't be cut is refused before anything is added.
    let (body, flip) = store::with(s, CMD, |entry| Ok(entry.project.setup(a.setup).map(|x| (x.body.clone(), x.origin.flip)).unwrap_or_default()))?;
    shapes(s, CMD, &kind, a.alike, Cut { body: body.as_deref(), flip })?;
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
        finishing: a.finishing,
        leads: a.leads,
    };
    apply(&mut kind, &changes).map_err(|e| bad(CMD, e))?;
    set_options(&mut kind, &a.options.unwrap_or_default()).map_err(|e| bad(CMD, e))?;
    count_placed(&mut kind);
    let parts = parts(s);
    let (operation, entry) = store::edit(s, CMD, |project: &mut Project| {
        let id = project.add_operation(a.setup, a.name.as_deref(), tool, kind).map_err(|e| bad(CMD, e.to_string()))?;
        if a.alike || a.linking.is_some() {
            let change = |op: &mut Operation| {
                op.alike = a.alike;
                a.linking.unwrap_or_default().apply(&mut op.linking);
            };
            project.edit_operation(id, change).map_err(|e| bad(CMD, e.to_string()))?;
        }
        Ok(id)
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
        finishing: e.finishing,
        leads: e.leads,
    };
    // Try the changes on a copy first, so a value its kind doesn't have changes nothing.
    let (mut kind, own_tool, alike, body, flip) = store::with(s, CMD, |entry| {
        entry
            .project
            .operation(e.operation)
            .map(|(x, o)| (o.kind.clone(), o.tool.clone(), o.alike, x.body.clone(), x.origin.flip))
            .ok_or_else(|| bad(CMD, format!("no operation {}", e.operation)))
    })?;
    let tool = match &e.tool_changes {
        Some(changes) => {
            let changed = tools::merged(&tool.unwrap_or(own_tool), changes).map_err(|err| bad(CMD, err))?;
            changed.validate().map_err(|err| bad(CMD, err.to_string()))?;
            Some(changed)
        }
        None => tool,
    };
    let alike = e.alike.unwrap_or(alike);
    if e.edges.is_some() && !kind.picks().edges() {
        return Err(bad(CMD, format!("a {} operation doesn't follow edges", kind.id())));
    }
    let repicked = e.face.is_some() || e.faces.is_some() || e.edges.is_some();
    if repicked {
        let faces = e.faces.or_else(|| e.face.map(|f| vec![f])).unwrap_or_else(|| kind.faces());
        let edges = e.edges.unwrap_or_else(|| kind.edges().to_vec());
        point_at(CMD, &mut kind, faces, edges)?;
    }
    if repicked || e.alike == Some(true) {
        shapes(s, CMD, &kind, alike, Cut { body: body.as_deref(), flip })?;
    }
    apply(&mut kind, &changes).map_err(|err| bad(CMD, err))?;
    set_options(&mut kind, &e.options.unwrap_or_default()).map_err(|err| bad(CMD, err))?;
    count_placed(&mut kind);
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
                op.alike = alike;
                e.linking.unwrap_or_default().apply(&mut op.linking);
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
    let stock = surfacing::stock_for(&layout, &op, &layout.stock);
    let path = compute(s, CMD, &op, &stock, Cut::of(&setup))?;
    let flip = setup.origin.flip;
    let in_design = |points: Vec<[f64; 3]>| points.into_iter().map(|p| turned_over(p, flip)).collect();
    let preview = toolpath::preview(&path, 0.05).into_iter().map(|(rapid, points)| Stroke { rapid, points: in_design(points) }).collect();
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
            moves: t.moves.then(|| path.moves.into_iter().map(|m| m.turned_over(flip)).collect()),
        },
    )
}
