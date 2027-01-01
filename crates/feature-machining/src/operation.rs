//! Machining operations. Each one carries a copy of its tool, so editing the tool library later
//! never changes a saved toolpath.

use serde::{Deserialize, Serialize};

use crate::tools::{Shape, Tool};
use crate::{MachiningError, Result};

mod linking;
mod more;
mod surfacing;
pub use linking::{Entry, Finishing, Leads, LiftTo, Linking};
pub use more::{Bore, Chamfer, Circular, EdgeRef, Engrave, FaceArea, Facing, MAX_PICKS, MAX_THREAD_PASSES, Slot, Thread, Trace};
pub use surfacing::{MAX_SIDE_PASSES, STRATEGIES, Strategy, Surfacing};

/// Longest operation name, in characters.
pub const MAX_NAME_CHARS: usize = 120;

/// Most operations one setup holds.
pub const MAX_OPERATIONS: usize = 512;

/// The model face an operation follows: by body and face, with the face's name when it has one
/// (names survive a rebuild that renumbers faces).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceRef {
    pub body: String,
    pub index: usize,
    pub name: Option<String>,
}

/// Reads a list of faces, or the single face kept by projects older than format 11.
fn one_or_more<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<FaceRef>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Faces {
        More(Vec<FaceRef>),
        One(FaceRef),
    }
    let mut faces = match Faces::deserialize(d)? {
        Faces::More(all) => all,
        Faces::One(face) => vec![face],
    };
    faces.retain(|f| !f.body.is_empty());
    Ok(faces)
}

/// Refuses more flat faces than one operation takes.
fn flats(faces: &[FaceRef]) -> Result<()> {
    if faces.len() > MAX_PICKS { Err(MachiningError::Invalid(format!("one operation cuts at most {MAX_PICKS} faces"))) } else { Ok(()) }
}

/// Which side of the outline the cutter runs on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Around the outside: the part is kept (cutting a part out).
    #[default]
    Outside,
    /// Inside the outline: the inside is cut away to the outline.
    Inside,
    /// The cutter's centre on the outline (engraving a line).
    On,
}

/// Which way the cutter travels round, for a spindle turning clockwise (M3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The usual choice for a router: a cleaner edge.
    #[default]
    Climb,
    /// Gentler on a flexible machine or a loose tool.
    Conventional,
}

/// Most holding tabs on one contour.
pub const MAX_TABS: u32 = 64;

/// How the cutter goes over a holding tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabShape {
    /// Straight up, across and straight down: a block. The cutter stands still sideways while it
    /// goes up and down.
    #[default]
    Rectangular,
    /// Up and down on a slope while it keeps moving along the outline, so it never rubs in one
    /// place: a ridge as long as the tab at its foot, coming to an edge at its top.
    Triangular,
}

/// Holding tabs: short bridges of material left on the deepest passes so a part cut right
/// through stays held to the stock. Spread evenly round the outline.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tabs {
    /// How many; 0 leaves none.
    pub count: u32,
    /// Each tab's length along the outline (mm).
    pub width: f64,
    /// Each tab's height above the cut's bottom (mm).
    pub height: f64,
    pub shape: TabShape,
}

impl Default for Tabs {
    fn default() -> Self {
        Self { count: 0, width: 6.0, height: 1.5, shape: TabShape::default() }
    }
}

impl Tabs {
    /// Refuses tabs that can't be cut.
    pub fn validate(&self) -> Result<()> {
        if self.count > MAX_TABS {
            return Err(MachiningError::Invalid(format!("a contour can have at most {MAX_TABS} tabs")));
        }
        if !(self.width >= 0.5 && self.width <= 100.0) {
            return Err(MachiningError::Invalid("the tab width must be between 0.5 and 100 mm".into()));
        }
        if !(self.height >= 0.1 && self.height <= 100.0) {
            return Err(MachiningError::Invalid("the tab height must be between 0.1 and 100 mm".into()));
        }
        Ok(())
    }
}

/// How an operation's depth is split into passes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepMode {
    /// The operation's own choice: the tool's stepdown (adaptive clearing: levels twice the
    /// tool deep, within its flutes; drilling: pecks as set, boring the tool's stepdown a turn).
    #[default]
    Auto,
    /// This many equal passes.
    Passes,
    /// Equal passes no deeper than this.
    Depth,
}

/// Most passes an operation may be asked for.
pub const MAX_STEP_PASSES: u32 = 10_000;

/// An operation's stepdown: automatic, a number of passes or a pass depth. Both numbers are
/// kept whichever is chosen, so switching back and forth keeps what was typed (0: not set yet).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stepdown {
    pub mode: StepMode,
    pub passes: u32,
    /// mm.
    pub depth: f64,
}

impl Stepdown {
    /// Refuses a pass count or depth that can't be cut with.
    pub fn validate(&self) -> Result<()> {
        if self.passes > MAX_STEP_PASSES || (self.mode == StepMode::Passes && self.passes == 0) {
            return Err(MachiningError::Invalid(format!("the number of passes must be between 1 and {MAX_STEP_PASSES}")));
        }
        if !(self.depth == 0.0 || (self.depth >= 0.01 && self.depth <= 500.0)) || (self.mode == StepMode::Depth && self.depth == 0.0) {
            return Err(MachiningError::Invalid("the pass depth must be between 0.01 and 500 mm".into()));
        }
        Ok(())
    }

    /// The deepest step for a cut `total` mm deep: `auto` unless a count or depth is chosen.
    pub fn step(&self, total: f64, auto: f64) -> f64 {
        match self.mode {
            StepMode::Auto => auto,
            StepMode::Passes => total / f64::from(self.passes.max(1)),
            StepMode::Depth => self.depth,
        }
    }
}

/// A 2D contour: follow a face's outer outline down to its height, in depth passes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Contour {
    /// The flat faces whose outer outlines are cut, each down to its own height.
    #[serde(alias = "face", deserialize_with = "one_or_more")]
    pub faces: Vec<FaceRef>,
    pub side: Side,
    pub direction: Direction,
    /// The cut's bottom below (negative) or above the face (mm): -0.3 cuts through into the spoilboard.
    pub bottom_offset: f64,
    /// Material left on the wall for a finishing pass (mm). Not used for `On`.
    pub stock_to_leave: f64,
    /// Rapid moves run this far above the stock top (mm).
    pub clearance: f64,
    /// Holding tabs left on the deepest passes.
    pub tabs: Tabs,
    /// Where each tab was placed by hand: points on the faces' outlines, in design coordinates.
    /// `None` spreads `tabs.count` of them evenly round each outline.
    pub tab_spots: Option<Vec<[f64; 3]>>,
    /// How the depth is split into passes.
    pub stepdown: Stepdown,
    /// A last pass at the finished size.
    pub finishing: Finishing,
    /// Curves onto the wall and off it.
    pub leads: Leads,
}

impl Default for Contour {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            side: Side::Outside,
            direction: Direction::Climb,
            bottom_offset: 0.0,
            stock_to_leave: 0.0,
            clearance: 5.0,
            tabs: Tabs::default(),
            tab_spots: None,
            stepdown: Stepdown::default(),
            finishing: Finishing::default(),
            leads: Leads::default(),
        }
    }
}

impl Contour {
    /// Refuses values a contour can't cut with.
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        self.leads.validate()?;
        linking::has_wall(self.side, &self.finishing)?;
        flats(&self.faces)?;
        if !self.bottom_offset.is_finite() || self.bottom_offset.abs() > 1000.0 {
            return Err(MachiningError::Invalid("the bottom offset must be between -1000 and 1000 mm".into()));
        }
        if !(self.stock_to_leave >= 0.0 && self.stock_to_leave <= 100.0) {
            return Err(MachiningError::Invalid("stock to leave must be between 0 and 100 mm".into()));
        }
        if !(self.clearance >= 0.5 && self.clearance <= 500.0) {
            return Err(MachiningError::Invalid("the clearance must be between 0.5 and 500 mm".into()));
        }
        self.tabs.validate()?;
        let spots = self.tab_spots.as_deref().unwrap_or_default();
        if spots.len() > MAX_TABS as usize {
            return Err(MachiningError::Invalid(format!("a contour can have at most {MAX_TABS} tabs")));
        }
        if !spots.iter().flatten().all(|v| v.is_finite() && v.abs() <= crate::profile::MAX_COORD) {
            return Err(MachiningError::Invalid("a holding tab's place is out of range".into()));
        }
        self.stepdown.validate()
    }
}

/// A pocket: clear everything inside a floor face's outline down to the floor, in depth passes and
/// rings that step out from the middle to the wall, leaving islands (bosses standing on the floor).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pocket {
    /// The pockets' floors: flat faces whose outer outlines are the pockets' walls.
    #[serde(alias = "face", deserialize_with = "one_or_more")]
    pub faces: Vec<FaceRef>,
    pub direction: Direction,
    /// The floor's height below (negative) or above the face (mm).
    pub bottom_offset: f64,
    /// Material left on the walls and islands (mm).
    pub stock_to_leave: f64,
    /// Rapid moves run this far above the stock top (mm).
    pub clearance: f64,
    /// How the depth is split into passes.
    pub stepdown: Stepdown,
    /// A last pass at the finished size.
    pub finishing: Finishing,
    /// Curves onto the wall and off it, on the finishing pass.
    pub leads: Leads,
}

impl Default for Pocket {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            direction: Direction::Climb,
            bottom_offset: 0.0,
            stock_to_leave: 0.0,
            clearance: 5.0,
            stepdown: Stepdown::default(),
            finishing: Finishing::default(),
            leads: Leads::default(),
        }
    }
}

impl Pocket {
    /// Refuses values a pocket can't cut with (the same ranges as a contour's).
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        self.leads.validate()?;
        flats(&self.faces)?;
        Contour {
            bottom_offset: self.bottom_offset,
            stock_to_leave: self.stock_to_leave,
            clearance: self.clearance,
            stepdown: self.stepdown,
            ..Contour::default()
        }
        .validate()
    }
}

/// Adaptive clearing: clears a floor face's area like a pocket, but the cutter only ever takes a
/// narrow sideways bite (the load width), so it can cut deep levels without slotting. It enters each
/// region in a helix, then follows the edge of the material, a little at a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Adaptive {
    /// The floors: flat faces whose outer outlines are the walls; bosses standing on them are left.
    #[serde(alias = "face", deserialize_with = "one_or_more")]
    pub faces: Vec<FaceRef>,
    pub direction: Direction,
    /// The floor's height below (negative) or above the face (mm).
    pub bottom_offset: f64,
    /// Material left on the walls and islands (mm).
    pub stock_to_leave: f64,
    /// Rapid moves run this far above the stock top (mm).
    pub clearance: f64,
    /// The widest sideways bite (mm); 0 takes a tenth of the tool's diameter.
    pub load: f64,
    /// Read from older projects only: the deepest level (mm), now kept as the stepdown's depth
    /// (see [`Adaptive::upgrade`]); 0 once read.
    #[serde(skip_serializing_if = "is_zero")]
    pub level_depth: f64,
    /// How the depth is split into levels; automatic: twice the tool, within its flutes.
    pub stepdown: Stepdown,
    /// A last pass at the finished size.
    pub finishing: Finishing,
    /// Curves onto the wall and off it, on the finishing pass.
    pub leads: Leads,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

impl Default for Adaptive {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            direction: Direction::Climb,
            bottom_offset: 0.0,
            stock_to_leave: 0.0,
            clearance: 5.0,
            load: 0.0,
            level_depth: 0.0,
            stepdown: Stepdown::default(),
            finishing: Finishing::default(),
            leads: Leads::default(),
        }
    }
}

impl Adaptive {
    /// Refuses values adaptive clearing can't cut with.
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        self.leads.validate()?;
        flats(&self.faces)?;
        if !(self.load == 0.0 || (self.load >= 0.01 && self.load <= 100.0)) {
            return Err(MachiningError::Invalid("the load width must be 0 (automatic) or between 0.01 and 100 mm".into()));
        }
        if !(self.level_depth == 0.0 || (self.level_depth >= 0.05 && self.level_depth <= 500.0)) {
            return Err(MachiningError::Invalid("the level depth must be 0 (automatic) or between 0.05 and 500 mm".into()));
        }
        Contour {
            bottom_offset: self.bottom_offset,
            stock_to_leave: self.stock_to_leave,
            clearance: self.clearance,
            stepdown: self.stepdown,
            ..Contour::default()
        }
        .validate()
    }

    /// Moves an older project's level depth into the stepdown: a level depth was a pass depth.
    pub fn upgrade(&mut self) {
        if self.level_depth > 0.0 {
            if self.stepdown.mode == StepMode::Auto {
                self.stepdown.mode = StepMode::Depth;
            }
            self.stepdown.depth = self.level_depth;
            self.level_depth = 0.0;
        }
    }
}

/// Most holes one drilling operation cuts.
pub const MAX_HOLES: usize = 1000;

/// Drilling or boring: holes picked by their round walls. A tool as wide as the hole (or a drill)
/// plunges, pecking when asked; a smaller end mill bores the hole in a helix, with more rings for a
/// hole wider than twice the tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Drill {
    /// The holes' round walls.
    pub faces: Vec<FaceRef>,
    /// Boring's turning: climb (anticlockwise, the default) or conventional.
    pub direction: Direction,
    /// The bottom below (negative) or above the hole's bottom (mm): -0.5 breaks through a through hole.
    pub bottom_offset: f64,
    /// Plunging only: the depth drilled between lifts to clear chips (mm); 0 drills in one go.
    pub peck: f64,
    /// Rapid moves run this far above the stock top (mm).
    pub clearance: f64,
    /// How each hole's depth is split: pecks for a plunge, turns for a helix. Automatic: the
    /// peck depth above, and the tool's stepdown a turn.
    pub stepdown: Stepdown,
}

impl Default for Drill {
    fn default() -> Self {
        Self { faces: Vec::new(), direction: Direction::Climb, bottom_offset: 0.0, peck: 0.0, clearance: 5.0, stepdown: Stepdown::default() }
    }
}

impl Drill {
    /// Refuses values the holes can't be cut with.
    pub fn validate(&self) -> Result<()> {
        if self.faces.is_empty() {
            return Err(MachiningError::Invalid("drilling needs at least one hole".into()));
        }
        if self.faces.len() > MAX_HOLES {
            return Err(MachiningError::Invalid(format!("one drilling operation cuts at most {MAX_HOLES} holes")));
        }
        if !(self.peck >= 0.0 && self.peck <= 100.0) {
            return Err(MachiningError::Invalid("the peck depth must be between 0 and 100 mm".into()));
        }
        Contour { bottom_offset: self.bottom_offset, clearance: self.clearance, stepdown: self.stepdown, ..Contour::default() }.validate()
    }
}

/// What an operation does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    Contour(Contour),
    Pocket(Pocket),
    Drill(Drill),
    Adaptive(Adaptive),
    Face(Facing),
    Slot(Slot),
    Trace(Trace),
    Thread(Thread),
    Bore(Bore),
    Circular(Circular),
    Engrave(Engrave),
    Chamfer(Chamfer),
    /// Any 3D operation; its strategy says which.
    Surface(Surfacing),
}

/// What an operation is pointed at in the design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picks {
    /// Any number of flat faces (for slots, walls too).
    Faces,
    /// The round walls of holes.
    Holes,
    /// The round walls of holes or bosses.
    Rounds,
    /// Edges, flat faces (for all their edges), or both.
    Edges,
    /// Faces of any shape; none for the whole body.
    Surfaces,
    /// Edges, and faces of any shape to keep to.
    Curves,
}

impl Picks {
    /// Whether edges can be picked.
    pub fn edges(self) -> bool {
        matches!(self, Picks::Edges | Picks::Curves)
    }
}

/// Every kind's id, as commands name it, in the order lists offer them.
pub const KIND_IDS: &[&str] = &[
    "face",
    "adaptive",
    "pocket",
    "contour",
    "slot",
    "trace",
    "thread",
    "bore",
    "circular",
    "engrave",
    "chamfer",
    "drill",
    "adaptive3d",
    "pocket3d",
    "steep_shallow",
    "flat",
    "parallel",
    "scallop",
    "contour3d",
    "ramp",
    "pencil",
    "spiral",
    "radial",
    "morphed_spiral",
    "project_curves",
    "blend",
    "morph",
    "flow",
    "geodesic",
    "corner",
];

impl Kind {
    /// A new operation of the kind `id`, with its starting settings and nothing picked.
    pub fn new(id: &str) -> Option<Kind> {
        Some(match id {
            "contour" => Kind::Contour(Default::default()),
            "pocket" => Kind::Pocket(Default::default()),
            "drill" => Kind::Drill(Default::default()),
            "adaptive" => Kind::Adaptive(Default::default()),
            "face" => Kind::Face(Default::default()),
            "slot" => Kind::Slot(Default::default()),
            "trace" => Kind::Trace(Default::default()),
            "thread" => Kind::Thread(Default::default()),
            "bore" => Kind::Bore(Default::default()),
            "circular" => Kind::Circular(Default::default()),
            "engrave" => Kind::Engrave(Default::default()),
            "chamfer" => Kind::Chamfer(Default::default()),
            _ => Kind::Surface(Surfacing::new(STRATEGIES.iter().copied().find(|s| s.id() == id)?)),
        })
    }

    /// The kind's id, as commands name it.
    pub fn id(&self) -> &'static str {
        match self {
            Kind::Contour(_) => "contour",
            Kind::Pocket(_) => "pocket",
            Kind::Drill(_) => "drill",
            Kind::Adaptive(_) => "adaptive",
            Kind::Face(_) => "face",
            Kind::Slot(_) => "slot",
            Kind::Trace(_) => "trace",
            Kind::Thread(_) => "thread",
            Kind::Bore(_) => "bore",
            Kind::Circular(_) => "circular",
            Kind::Engrave(_) => "engrave",
            Kind::Chamfer(_) => "chamfer",
            Kind::Surface(x) => x.strategy.id(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            Kind::Contour(x) => x.validate(),
            Kind::Pocket(x) => x.validate(),
            Kind::Drill(x) => x.validate(),
            Kind::Adaptive(x) => x.validate(),
            Kind::Face(x) => x.validate(),
            Kind::Slot(x) => x.validate(),
            Kind::Trace(x) => x.validate(),
            Kind::Thread(x) => x.validate(),
            Kind::Bore(x) => x.validate(),
            Kind::Circular(x) => x.validate(),
            Kind::Engrave(x) => x.validate(),
            Kind::Chamfer(x) => x.validate(),
            Kind::Surface(x) => x.validate(),
        }
    }

    /// How far above the stock top its rapids run (mm).
    pub fn clearance(&self) -> f64 {
        match self {
            Kind::Contour(x) => x.clearance,
            Kind::Pocket(x) => x.clearance,
            Kind::Drill(x) => x.clearance,
            Kind::Adaptive(x) => x.clearance,
            Kind::Face(x) => x.clearance,
            Kind::Slot(x) => x.clearance,
            Kind::Trace(x) => x.clearance,
            Kind::Thread(x) => x.clearance,
            Kind::Bore(x) => x.clearance,
            Kind::Circular(x) => x.clearance,
            Kind::Engrave(x) => x.clearance,
            Kind::Chamfer(x) => x.clearance,
            Kind::Surface(x) => x.clearance,
        }
    }

    /// How its depth is split into passes; a thread's, or passes over a surface, are not.
    pub fn stepdown(&self) -> Option<Stepdown> {
        self.clone().stepdown_mut().map(|s| *s)
    }

    /// Where its stepdown is kept, to change it.
    pub fn stepdown_mut(&mut self) -> Option<&mut Stepdown> {
        Some(match self {
            Kind::Adaptive(a) => {
                a.upgrade();
                &mut a.stepdown
            }
            Kind::Thread(_) => return None,
            Kind::Surface(x) if !x.strategy.layered() => return None,
            Kind::Surface(x) => &mut x.stepdown,
            Kind::Contour(x) => &mut x.stepdown,
            Kind::Pocket(x) => &mut x.stepdown,
            Kind::Drill(x) => &mut x.stepdown,
            Kind::Face(x) => &mut x.stepdown,
            Kind::Slot(x) => &mut x.stepdown,
            Kind::Trace(x) => &mut x.stepdown,
            Kind::Bore(x) => &mut x.stepdown,
            Kind::Circular(x) => &mut x.stepdown,
            Kind::Engrave(x) => &mut x.stepdown,
            Kind::Chamfer(x) => &mut x.stepdown,
        })
    }

    /// The kind's name for new operations ("Contour 2").
    pub fn label(&self) -> &'static str {
        match self {
            Kind::Contour(_) => "Contour",
            Kind::Pocket(_) => "Pocket",
            Kind::Drill(_) => "Drill",
            Kind::Adaptive(_) => "Adaptive",
            Kind::Face(_) => "Face",
            Kind::Slot(_) => "Slot",
            Kind::Trace(_) => "Trace",
            Kind::Thread(_) => "Thread",
            Kind::Bore(_) => "Bore",
            Kind::Circular(_) => "Circular",
            Kind::Engrave(_) => "Engrave",
            Kind::Chamfer(_) => "Chamfer",
            Kind::Surface(x) => x.strategy.label(),
        }
    }

    /// What it is pointed at in the design.
    pub fn picks(&self) -> Picks {
        match self {
            Kind::Drill(_) | Kind::Bore(_) => Picks::Holes,
            Kind::Thread(_) | Kind::Circular(_) => Picks::Rounds,
            Kind::Trace(_) | Kind::Chamfer(_) => Picks::Edges,
            Kind::Surface(x) if x.strategy == Strategy::Project => Picks::Edges,
            Kind::Surface(x) if x.strategy.takes_edges() => Picks::Curves,
            Kind::Surface(_) => Picks::Surfaces,
            _ => Picks::Faces,
        }
    }

    /// It covers the whole stock, so an array's parts share one go.
    pub fn whole_stock(&self) -> bool {
        matches!(self, Kind::Face(f) if f.area == FaceArea::Stock)
    }

    /// The faces it is pointed at.
    pub fn faces(&self) -> Vec<FaceRef> {
        match self {
            Kind::Contour(x) => x.faces.clone(),
            Kind::Pocket(x) => x.faces.clone(),
            Kind::Adaptive(x) => x.faces.clone(),
            Kind::Face(x) => x.faces.clone(),
            Kind::Slot(x) => x.faces.clone(),
            Kind::Drill(x) => x.faces.clone(),
            Kind::Bore(x) => x.faces.clone(),
            Kind::Thread(x) => x.faces.clone(),
            Kind::Circular(x) => x.faces.clone(),
            Kind::Engrave(x) => x.faces.clone(),
            Kind::Trace(x) => x.faces.clone(),
            Kind::Chamfer(x) => x.faces.clone(),
            Kind::Surface(x) => x.faces.clone(),
        }
    }

    /// The edges it is pointed at.
    pub fn edges(&self) -> &[EdgeRef] {
        match self {
            Kind::Trace(x) => &x.edges,
            Kind::Chamfer(x) => &x.edges,
            Kind::Surface(x) => &x.edges,
            _ => &[],
        }
    }

    /// Points it at `faces` and `edges`; a kind that takes no edges leaves them out.
    pub fn point_at(&mut self, faces: Vec<FaceRef>, edges: Vec<EdgeRef>) {
        match self {
            Kind::Contour(x) => x.faces = faces,
            Kind::Pocket(x) => x.faces = faces,
            Kind::Adaptive(x) => x.faces = faces,
            Kind::Face(x) => x.faces = faces,
            Kind::Slot(x) => x.faces = faces,
            Kind::Drill(x) => x.faces = faces,
            Kind::Bore(x) => x.faces = faces,
            Kind::Thread(x) => x.faces = faces,
            Kind::Circular(x) => x.faces = faces,
            Kind::Engrave(x) => x.faces = faces,
            Kind::Trace(x) => (x.faces, x.edges) = (faces, edges),
            Kind::Chamfer(x) => (x.faces, x.edges) = (faces, edges),
            Kind::Surface(x) => {
                x.faces = faces;
                x.edges = if x.strategy.takes_edges() { edges } else { Vec::new() };
            }
        }
    }

    /// Whether `tool` can cut it: a V-bit for engraving and chamfers, a thread mill for threads,
    /// a drill or end mill for holes, and an end mill for the rest (a trace takes any of them).
    pub fn suits(&self, tool: &Tool) -> bool {
        let (thread, drill, v) = match tool.shape {
            Shape::ThreadMill { .. } => (true, false, false),
            Shape::Drill { .. } => (false, true, false),
            Shape::VBit { .. } => (false, false, true),
            Shape::FlatEndMill | Shape::BallEndMill => (false, false, false),
        };
        match self {
            Kind::Surface(x) => x.suits(tool),
            Kind::Thread(_) => thread,
            Kind::Engrave(_) | Kind::Chamfer(_) => v,
            Kind::Trace(_) | Kind::Contour(_) => !thread && !drill,
            Kind::Drill(_) => !thread && !v,
            _ => !thread && !drill && !v,
        }
    }

    /// Whether `tool` is the first choice for it, of those that suit.
    pub fn prefers(&self, tool: &Tool) -> bool {
        match self {
            Kind::Surface(x) => x.prefers(tool),
            Kind::Drill(_) => matches!(tool.shape, Shape::Drill { .. }),
            _ => true,
        }
    }

    /// Whether it has what it needs picked: a 3D operation that needs nothing cuts the whole body.
    pub fn has_picks(&self) -> bool {
        match self {
            Kind::Surface(x) if !x.strategy.needs_picks() => true,
            Kind::Surface(x) if matches!(x.strategy, Strategy::Blend | Strategy::Morph) => x.edges.len() >= 2,
            _ => !self.faces().is_empty() || !self.edges().is_empty(),
        }
    }

    /// How far below the design's surface it cuts on purpose (mm), where the design doesn't show
    /// the cut: a trace's groove, an engraving or a sharp edge's chamfer.
    pub fn marks(&self, tool: &Tool) -> Option<f64> {
        let cone = |width: f64| match tool.shape {
            Shape::VBit { tip_angle, .. } => width / cad_geom::det::tan((tip_angle.clamp(1.0, 179.0) / 2.0).to_radians()),
            _ => 0.0,
        };
        match self {
            Kind::Trace(x) => Some(x.depth),
            Kind::Engrave(x) => Some(if x.max_depth > 0.0 { x.max_depth } else { cone(tool.diameter / 2.0) }),
            Kind::Chamfer(x) => Some(cone(x.width)),
            Kind::Surface(x) if x.strategy == Strategy::Project => Some(x.depth),
            _ => None,
        }
    }
}

/// One operation of a setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub id: u32,
    pub name: String,
    /// A copy of the tool it cuts with, taken from the library when chosen.
    pub tool: Tool,
    /// Its toolpath isn't drawn in the view (the Browser's eye). It still cuts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Also cuts what is like the faces it is pointed at, found in the design each time: every flat
    /// face on the same plane of the same body, or every hole (or boss) of the same diameter.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alike: bool,
    /// How it moves between its cuts.
    #[serde(default, skip_serializing_if = "Linking::is_default")]
    pub linking: Linking,
    #[serde(flatten)]
    pub kind: Kind,
}

impl Operation {
    /// Refuses an operation whose tool or values are out of range.
    pub fn validate(&self) -> Result<()> {
        self.tool.validate()?;
        self.linking.validate()?;
        self.kind.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Library;

    #[test]
    fn a_contour_round_trips_with_its_tool() {
        let tool = Library::starter().tools.first().cloned().expect("starter tool");
        let op = Operation {
            id: 3,
            name: "Contour 1".into(),
            tool,
            hidden: false,
            alike: false,
            linking: Linking::default(),
            kind: Kind::Contour(Contour { bottom_offset: -0.3, ..Contour::default() }),
        };
        let text = serde_json::to_string(&op).expect("json");
        assert!(text.contains("\"kind\":\"contour\""), "{text}");
        let back: Operation = serde_json::from_str(&text).expect("read back");
        assert_eq!(back, op);
        assert!(back.validate().is_ok());
    }

    #[test]
    fn a_kept_single_face_reads_as_a_list_of_one() {
        let old = r#"{"kind":"pocket","face":{"body":"Plate","index":4,"name":"F1"},"clearance":6.0}"#;
        let Kind::Pocket(p) = serde_json::from_str(old).expect("format 10") else { panic!("a pocket") };
        assert_eq!(p.faces, [FaceRef { body: "Plate".into(), index: 4, name: Some("F1".into()) }]);
        assert_eq!(p.clearance, 6.0);
        // One never pointed at anything has none.
        let blank: Kind = serde_json::from_str(r#"{"kind":"slot","face":{"body":"","index":0,"name":null}}"#).expect("blank");
        assert!(blank.faces().is_empty());
        let many: Kind = serde_json::from_str(r#"{"kind":"face","faces":[{"body":"A","index":1},{"body":"A","index":2}]}"#).expect("many");
        assert_eq!(many.faces().len(), 2);
        let back: Kind = serde_json::from_str(&serde_json::to_string(&many).expect("json")).expect("read back");
        assert_eq!(back, many);
        assert!(serde_json::from_str::<Kind>(r#"{"kind":"contour","face":7}"#).is_err());
    }

    #[test]
    fn contour_values_out_of_range_are_refused() {
        for bad in [
            Contour { bottom_offset: f64::NAN, ..Contour::default() },
            Contour { stock_to_leave: -1.0, ..Contour::default() },
            Contour { clearance: 0.0, ..Contour::default() },
            Contour { clearance: f64::INFINITY, ..Contour::default() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }
}
