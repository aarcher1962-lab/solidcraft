//! The settings of facing, slots, traces, threads, bores, circular milling, engraving and
//! chamfers. The first four kinds are in the parent module.

use serde::{Deserialize, Serialize};

use super::{Contour, Direction, FaceRef, Finishing, MAX_HOLES, Side, Stepdown, flats, one_or_more};
use crate::{MachiningError, Result};

/// Most faces or edges one operation follows.
pub const MAX_PICKS: usize = 2000;

/// An edge of a body: like a face, by its place in the body's list and its name when it has one.
pub type EdgeRef = FaceRef;

pub(super) fn within(what: &str, v: f64, lo: f64, hi: f64) -> Result<()> {
    if v.is_finite() && (lo..=hi).contains(&v) { Ok(()) } else { Err(MachiningError::Invalid(format!("{what} must be between {lo} and {hi}"))) }
}

/// The checks every kind shares: its heights, stock to leave and stepdown.
pub(super) fn shared(bottom_offset: f64, stock_to_leave: f64, clearance: f64, stepdown: Stepdown) -> Result<()> {
    Contour { bottom_offset, stock_to_leave, clearance, stepdown, ..Contour::default() }.validate()
}

fn walls(faces: &[FaceRef], what: &str) -> Result<()> {
    if faces.is_empty() {
        return Err(MachiningError::Invalid(format!("{what} needs at least one round wall")));
    }
    if faces.len() > MAX_HOLES {
        return Err(MachiningError::Invalid(format!("one operation cuts at most {MAX_HOLES} round walls")));
    }
    Ok(())
}

fn picks(faces: &[FaceRef], edges: &[EdgeRef], what: &str) -> Result<()> {
    match faces.len().saturating_add(edges.len()) {
        0 => Err(MachiningError::Invalid(format!("{what} needs at least one edge or flat face"))),
        n if n > MAX_PICKS => Err(MachiningError::Invalid(format!("one operation follows at most {MAX_PICKS} edges and faces"))),
        _ => Ok(()),
    }
}

/// What facing sweeps over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceArea {
    /// The whole top of the stock.
    #[default]
    Stock,
    /// The box round the picked face.
    Face,
}

/// Facing: straight passes across the top of the stock, down to a flat face.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facing {
    /// The faces it cuts down to.
    #[serde(alias = "face", deserialize_with = "one_or_more")]
    pub faces: Vec<FaceRef>,
    pub area: FaceArea,
    /// Which way the passes run: degrees anticlockwise from X.
    pub angle: f64,
    /// Sideways step between passes (mm); 0 takes the tool's stepover.
    pub stepover: f64,
    /// How far each pass runs on past the edge, beyond the cutter's radius (mm).
    pub extension: f64,
    /// Every pass goes the same way, lifting to come back, instead of back and forth.
    pub one_way: bool,
    /// Which way, when they all go the same way.
    pub direction: Direction,
    pub bottom_offset: f64,
    pub clearance: f64,
    pub stepdown: Stepdown,
    /// A last pass at the finished size.
    pub finishing: Finishing,
}

fn clearance() -> f64 {
    5.0
}

impl Default for Facing {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            area: FaceArea::Stock,
            angle: 0.0,
            stepover: 0.0,
            extension: 1.0,
            one_way: false,
            direction: Direction::Climb,
            bottom_offset: 0.0,
            clearance: clearance(),
            stepdown: Stepdown::default(),
            finishing: Finishing::default(),
        }
    }
}

impl Facing {
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        flats(&self.faces)?;
        within("the pass angle (degrees)", self.angle, 0.0, 180.0)?;
        within("the stepover (mm; 0 for the tool's)", self.stepover, 0.0, 100.0)?;
        within("the pass extension (mm)", self.extension, 0.0, 500.0)?;
        shared(self.bottom_offset, 0.0, self.clearance, self.stepdown)
    }
}

/// A slot: the cutter follows the slot's centre line, then its wall when it is narrower.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slot {
    /// Each slot's floor, or a wall of a slot that goes right through.
    #[serde(alias = "face", deserialize_with = "one_or_more")]
    pub faces: Vec<FaceRef>,
    /// Goes down in a ramp along the slot rather than straight down at its end.
    pub ramp: bool,
    pub direction: Direction,
    pub bottom_offset: f64,
    pub clearance: f64,
    pub stepdown: Stepdown,
    /// A last pass at the finished size.
    pub finishing: Finishing,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            ramp: true,
            direction: Direction::Climb,
            bottom_offset: 0.0,
            clearance: clearance(),
            stepdown: Stepdown::default(),
            finishing: Finishing::default(),
        }
    }
}

impl Slot {
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        flats(&self.faces)?;
        shared(self.bottom_offset, 0.0, self.clearance, self.stepdown)
    }
}

/// A trace: the tip follows edges (or every edge of a flat face) a set depth below them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trace {
    pub edges: Vec<EdgeRef>,
    /// Flat faces whose outlines are followed, holes included.
    pub faces: Vec<FaceRef>,
    /// On the edge, or a cutter's radius to one side of it: outside or inside the material.
    pub side: Side,
    pub direction: Direction,
    /// How far below the edge the tip runs (mm).
    pub depth: f64,
    pub clearance: f64,
    pub stepdown: Stepdown,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            edges: Vec::new(),
            faces: Vec::new(),
            side: Side::On,
            direction: Direction::Climb,
            depth: 0.5,
            clearance: clearance(),
            stepdown: Stepdown::default(),
        }
    }
}

impl Trace {
    pub fn validate(&self) -> Result<()> {
        picks(&self.faces, &self.edges, "a trace")?;
        within("the depth below the edge (mm)", self.depth, 0.0, 200.0)?;
        shared(0.0, 0.0, self.clearance, self.stepdown)
    }
}

/// Thread milling: a helix, one pitch a turn, round a hole's wall or a boss.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thread {
    /// The round walls to thread: holes at the thread's inner size, bosses at its outer size.
    pub faces: Vec<FaceRef>,
    /// mm a turn.
    pub pitch: f64,
    /// How deep into the wall the thread is cut (mm); 0 for the usual depth of a 60° thread.
    pub depth: f64,
    pub left_hand: bool,
    /// How many times it goes round, each a little deeper into the wall.
    pub passes: u32,
    pub direction: Direction,
    pub bottom_offset: f64,
    pub clearance: f64,
}

impl Default for Thread {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            pitch: 1.0,
            depth: 0.0,
            left_hand: false,
            passes: 2,
            direction: Direction::Climb,
            bottom_offset: 0.0,
            clearance: clearance(),
        }
    }
}

/// Most times a thread is gone round.
pub const MAX_THREAD_PASSES: u32 = 50;

impl Thread {
    pub fn validate(&self) -> Result<()> {
        walls(&self.faces, "a thread")?;
        within("the pitch (mm)", self.pitch, 0.1, 20.0)?;
        within("the thread depth (mm; 0 for automatic)", self.depth, 0.0, 20.0)?;
        if !(1..=MAX_THREAD_PASSES).contains(&self.passes) {
            return Err(MachiningError::Invalid(format!("a thread takes between 1 and {MAX_THREAD_PASSES} passes")));
        }
        shared(self.bottom_offset, 0.0, self.clearance, Stepdown::default())
    }

    /// The depth cut into the wall: as set, else the usual one of a 60° thread.
    pub fn cut_depth(&self, inside: bool) -> f64 {
        if self.depth > 0.0 { self.depth } else { self.pitch * if inside { 0.5413 } else { 0.6134 } }
    }
}

/// Boring: holes cut to size in a helix by an end mill smaller than they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bore {
    pub faces: Vec<FaceRef>,
    pub direction: Direction,
    /// Clears the middle of a wide hole too; off when it is already drilled.
    pub clear_middle: bool,
    /// Goes down the wall a second time, to take what the cutter flexed away from.
    pub repeat: bool,
    pub stock_to_leave: f64,
    pub bottom_offset: f64,
    pub clearance: f64,
    /// How far down each turn goes.
    pub stepdown: Stepdown,
    /// A last pass at the finished size.
    pub finishing: Finishing,
}

impl Default for Bore {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            direction: Direction::Climb,
            clear_middle: true,
            repeat: false,
            stock_to_leave: 0.0,
            bottom_offset: 0.0,
            clearance: clearance(),
            stepdown: Stepdown::default(),
            finishing: Finishing::default(),
        }
    }
}

impl Bore {
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        walls(&self.faces, "boring")?;
        shared(self.bottom_offset, self.stock_to_leave, self.clearance, self.stepdown)
    }
}

/// Circular milling: round pockets and bosses, in full circles at each depth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Circular {
    pub faces: Vec<FaceRef>,
    pub direction: Direction,
    /// Sideways step between circles (mm); 0 takes the tool's stepover.
    pub stepover: f64,
    /// How much material round a boss is cleared (mm).
    pub around: f64,
    pub stock_to_leave: f64,
    pub bottom_offset: f64,
    pub clearance: f64,
    pub stepdown: Stepdown,
    /// A last pass at the finished size.
    pub finishing: Finishing,
}

impl Default for Circular {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            direction: Direction::Climb,
            stepover: 0.0,
            around: 5.0,
            stock_to_leave: 0.0,
            bottom_offset: 0.0,
            clearance: clearance(),
            stepdown: Stepdown::default(),
            finishing: Finishing::default(),
        }
    }
}

impl Circular {
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        walls(&self.faces, "circular milling")?;
        within("the stepover (mm; 0 for the tool's)", self.stepover, 0.0, 100.0)?;
        within("the material round a boss (mm)", self.around, 0.0, 500.0)?;
        shared(self.bottom_offset, self.stock_to_leave, self.clearance, self.stepdown)
    }
}

/// Engraving with a V-bit: it goes as deep as the outline is wide, so both sides of a letter are
/// cut at once and corners come out sharp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Engrave {
    /// Flat faces: the floors of modelled letters, or raised shapes to carve.
    pub faces: Vec<FaceRef>,
    /// The deepest it goes below the outline's top (mm); 0 for the modelled floor, or as deep as
    /// the V-bit reaches where there is none.
    pub max_depth: f64,
    /// Clears what is wider than the V-bit cuts at the deepest.
    pub clear_middle: bool,
    pub clearance: f64,
    pub stepdown: Stepdown,
}

impl Default for Engrave {
    fn default() -> Self {
        Self { faces: Vec::new(), max_depth: 0.0, clear_middle: true, clearance: clearance(), stepdown: Stepdown::default() }
    }
}

impl Engrave {
    pub fn validate(&self) -> Result<()> {
        picks(&self.faces, &[], "engraving")?;
        within("the deepest cut (mm; 0 for automatic)", self.max_depth, 0.0, 200.0)?;
        shared(0.0, 0.0, self.clearance, self.stepdown)
    }
}

/// A chamfer cut along top edges with the side of a V-bit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chamfer {
    pub edges: Vec<EdgeRef>,
    /// Flat faces whose outer and hole edges are all chamfered.
    pub faces: Vec<FaceRef>,
    /// How far in from a sharp edge the chamfer starts (mm). An edge that already has a chamfer
    /// in the design is cut to that chamfer.
    pub width: f64,
    /// How far below the chamfer the tip runs, so its weak point doesn't cut (mm).
    pub tip_offset: f64,
    pub direction: Direction,
    pub clearance: f64,
    pub stepdown: Stepdown,
}

impl Default for Chamfer {
    fn default() -> Self {
        Self {
            edges: Vec::new(),
            faces: Vec::new(),
            width: 1.0,
            tip_offset: 0.2,
            direction: Direction::Climb,
            clearance: clearance(),
            stepdown: Stepdown::default(),
        }
    }
}

impl Chamfer {
    pub fn validate(&self) -> Result<()> {
        picks(&self.faces, &self.edges, "a chamfer")?;
        within("the chamfer width (mm)", self.width, 0.05, 50.0)?;
        within("the tip offset (mm)", self.tip_offset, 0.0, 50.0)?;
        shared(0.0, 0.0, self.clearance, self.stepdown)
    }
}
