//! The machining model and maths, on plain values: no UI, no kernel, no engine.
//!
//! - [`project`]: the CAM project (setups now; operations and tools in later bites) and the
//!   sidecar file it is saved in, next to the design (`<design stem>.machining.json`). Keeping it
//!   out of the design file means SolidCraft's design format never changes for machining.
//! - [`setup`]: a setup's stock and work origin, placed around the model.
//! - [`tools`]: the tool library, with starting feeds and speeds.
//! - [`operation`]: what a setup cuts (a 2D contour so far), each with a copy of its tool.
//! - [`post`]: the GRBL 1.1f post, toolpaths to G-code in work coordinates.
//! - [`profile`] and [`toolpath`]: a face's outline and the moves that cut it, offset with
//!   `cavalier_contours` (already a SolidCraft dependency, used by import).
//!
//! Every function here takes hostile input: a refusal is a [`MachiningError`], never a panic.

pub mod array;
pub mod operation;
pub mod post;
pub mod profile;
pub mod project;
pub mod setup;
pub mod sim;
pub mod surface;
pub mod toolpath;
pub mod tools;

pub use array::{Array, Layout};
pub use operation::{
    Adaptive, Bore, Chamfer, Circular, Contour, Direction, Drill, EdgeRef, Engrave, Entry, FaceArea, FaceRef, Facing, Finishing, KIND_IDS, Kind,
    Leads, LiftTo, Linking, Operation, Picks, Pocket, Side, Slot, StepMode, Stepdown, Strategy, Surfacing, TabShape, Tabs, Thread, Trace,
};
pub use profile::{Hole, Profile, Run, RunPoint, Vertex};
pub use project::{FORMAT, MAX_SIDECAR_BYTES, ProgramOptions, Project, Setup, legacy_sidecar_path, sidecar_path};
pub use setup::{
    AxisPlace, Bounds, Offsets, OriginCorner, OriginFrom, OriginHeight, Position, Side3, Stock, StockPlace, Turn, WorkOrigin, to_work, turned_over,
};
pub use toolpath::{Move, Toolpath};
pub use tools::{Cutting, Library, Shape, Tool, Units};

/// Why a machining command refused something. The message is for people; programs match on the variant.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum MachiningError {
    /// The sidecar file could not be read as a machining project.
    #[error("not a machining project: {0}")]
    BadProject(String),
    /// The sidecar was written by a newer build.
    #[error("this machining project is format {found}; this build reads format {FORMAT} and older")]
    NewerFormat { found: u32 },
    /// The sidecar is larger than any project this build writes.
    #[error("the machining project file is {bytes} bytes, over the {MAX_SIDECAR_BYTES}-byte limit")]
    TooLarge { bytes: usize },
    /// A value was out of range or did not make sense.
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, MachiningError>;
