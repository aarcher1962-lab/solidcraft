//! 3D operations: the cutter runs over the body's own surface, whatever its shape. They share one
//! set of settings; [`Strategy`] says which pattern the passes make.

use serde::{Deserialize, Serialize};

use super::{Direction, EdgeRef, FaceRef, Finishing, MAX_PICKS, Stepdown, more};
use crate::tools::{Shape, Tool};
use crate::{MachiningError, Result};

/// The pattern a 3D operation's passes make.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    /// Roughing in level layers, each sideways bite kept narrow.
    Adaptive3d,
    /// Roughing in level layers, in rings.
    Pocket3d,
    /// Level passes where it is steep, passes over the surface where it is shallow.
    SteepShallow,
    /// The level areas, each at its own height.
    Flat,
    /// Straight lines side by side.
    #[default]
    Parallel,
    /// Rings in from the boundary, evenly spaced along the surface.
    Scallop,
    /// Level passes down the walls.
    Contour3d,
    /// Down the walls in one winding cut.
    Ramp,
    /// Along inside corners.
    Pencil,
    /// A spiral out from a centre.
    Spiral,
    /// Lines out from a centre, like spokes.
    Radial,
    /// A spiral that takes the shape of the boundary.
    MorphedSpiral,
    /// Picked curves, dropped onto the surface.
    Project,
    /// Between two curves, evenly spaced along the surface, or across from one to the other.
    Blend,
    /// Between two curves, changing gradually from one into the other.
    Morph,
    /// Along the picked faces' own lines.
    Flow,
    /// Away from picked curves, or in from the boundary, evenly spaced along the surface.
    Geodesic,
    /// Only what a larger tool left behind.
    Corner,
}

/// Every 3D strategy, in the order lists offer them.
pub const STRATEGIES: &[Strategy] = &[
    Strategy::Adaptive3d,
    Strategy::Pocket3d,
    Strategy::SteepShallow,
    Strategy::Flat,
    Strategy::Parallel,
    Strategy::Scallop,
    Strategy::Contour3d,
    Strategy::Ramp,
    Strategy::Pencil,
    Strategy::Spiral,
    Strategy::Radial,
    Strategy::MorphedSpiral,
    Strategy::Project,
    Strategy::Blend,
    Strategy::Morph,
    Strategy::Flow,
    Strategy::Geodesic,
    Strategy::Corner,
];

impl Strategy {
    /// Its id, as commands name the operation kind.
    pub fn id(self) -> &'static str {
        match self {
            Strategy::Adaptive3d => "adaptive3d",
            Strategy::Pocket3d => "pocket3d",
            Strategy::SteepShallow => "steep_shallow",
            Strategy::Flat => "flat",
            Strategy::Parallel => "parallel",
            Strategy::Scallop => "scallop",
            Strategy::Contour3d => "contour3d",
            Strategy::Ramp => "ramp",
            Strategy::Pencil => "pencil",
            Strategy::Spiral => "spiral",
            Strategy::Radial => "radial",
            Strategy::MorphedSpiral => "morphed_spiral",
            Strategy::Project => "project_curves",
            Strategy::Blend => "blend",
            Strategy::Morph => "morph",
            Strategy::Flow => "flow",
            Strategy::Geodesic => "geodesic",
            Strategy::Corner => "corner",
        }
    }

    /// Its name for new operations ("Parallel 2").
    pub fn label(self) -> &'static str {
        match self {
            Strategy::Adaptive3d => "3D Adaptive",
            Strategy::Pocket3d => "3D Pocket",
            Strategy::SteepShallow => "Steep and Shallow",
            Strategy::Flat => "Flat",
            Strategy::Parallel => "Parallel",
            Strategy::Scallop => "Scallop",
            Strategy::Contour3d => "3D Contour",
            Strategy::Ramp => "Ramp",
            Strategy::Pencil => "Pencil",
            Strategy::Spiral => "Spiral",
            Strategy::Radial => "Radial",
            Strategy::MorphedSpiral => "Morphed Spiral",
            Strategy::Project => "Project",
            Strategy::Blend => "Blend",
            Strategy::Morph => "Morph",
            Strategy::Flow => "Flow",
            Strategy::Geodesic => "Geodesic",
            Strategy::Corner => "Corner",
        }
    }

    /// It takes the bulk of the stock away, in layers.
    pub fn clears(self) -> bool {
        matches!(self, Strategy::Adaptive3d | Strategy::Pocket3d)
    }

    /// It cuts level layers, so it has a stepdown.
    pub fn layered(self) -> bool {
        matches!(self, Strategy::Adaptive3d | Strategy::Pocket3d | Strategy::SteepShallow | Strategy::Contour3d | Strategy::Ramp | Strategy::Project)
    }

    /// Its passes lie side by side over the surface, a stepover apart.
    pub fn steps_over(self) -> bool {
        !matches!(self, Strategy::Adaptive3d | Strategy::Contour3d | Strategy::Ramp | Strategy::Project)
    }

    /// It can be kept to slopes between two angles.
    pub fn slopes(self) -> bool {
        !(self.clears() || matches!(self, Strategy::Flat | Strategy::SteepShallow | Strategy::Project))
    }

    /// It has a centre it runs round.
    pub fn centred(self) -> bool {
        matches!(self, Strategy::Spiral | Strategy::Radial | Strategy::MorphedSpiral)
    }

    /// It follows picked edges.
    pub fn takes_edges(self) -> bool {
        matches!(self, Strategy::Project | Strategy::Blend | Strategy::Morph | Strategy::Geodesic)
    }

    /// It can't be worked out until something is picked.
    pub fn needs_picks(self) -> bool {
        matches!(self, Strategy::Project | Strategy::Blend | Strategy::Morph | Strategy::Flow)
    }
}

/// A 3D operation over the setup's body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Surfacing {
    pub strategy: Strategy,
    /// Only where the cutter touches these faces; none for the whole body. Flow follows them.
    pub faces: Vec<FaceRef>,
    /// The curves projected, blended or morphed between, or spread out from.
    pub edges: Vec<EdgeRef>,
    pub direction: Direction,
    /// Material left on the surface, measured sideways (mm).
    pub stock_to_leave: f64,
    /// Material left on level areas, measured down (mm).
    pub floor_to_leave: f64,
    /// The lowest the cutter goes, below (negative) or above the body's bottom (mm).
    pub bottom_offset: f64,
    /// Rapid moves run this far above the stock top (mm).
    pub clearance: f64,
    /// Sideways step between passes (mm); 0 for automatic.
    pub stepover: f64,
    pub stepdown: Stepdown,
    /// The widest sideways bite when clearing (mm); 0 for a tenth of the tool.
    pub load: f64,
    /// The way parallel passes run (degrees from X).
    pub angle: f64,
    /// Parallel: every pass the same way.
    pub one_way: bool,
    /// Parallel: a second set of passes across the first.
    pub cross: bool,
    /// The shallowest and steepest slope cut (degrees; 0 is level).
    pub slope_from: f64,
    pub slope_to: f64,
    /// Steep and shallow: the slope that divides them, and how far they overlap (degrees).
    pub threshold: f64,
    pub overlap: f64,
    /// Steep and shallow: straight lines on the shallow part instead of rings.
    pub shallow_lines: bool,
    /// Turn round the point (`centre_x`, `centre_y`) instead of the body's middle.
    pub own_centre: bool,
    pub centre_x: f64,
    pub centre_y: f64,
    /// Radial and spiral: nothing is cut nearer the centre than this (mm).
    pub inner_radius: f64,
    /// Project: how far below the surface it cuts (mm).
    pub depth: f64,
    /// Blend and flow: passes run across, from one curve or side to the other.
    pub across: bool,
    /// Pencil: extra passes to each side of the corner.
    pub side_passes: u32,
    /// Corner: the diameter of the tool used before (mm); 0 for twice this one's.
    pub previous_diameter: f64,
    /// How closely passes follow the surface (mm).
    pub tolerance: f64,
    /// Once more over the surface at the finished size.
    pub finishing: Finishing,
}

/// Most passes to each side of a pencil cut.
pub const MAX_SIDE_PASSES: u32 = 100;

impl Default for Surfacing {
    fn default() -> Self {
        Self {
            strategy: Strategy::default(),
            faces: Vec::new(),
            edges: Vec::new(),
            direction: Direction::Climb,
            stock_to_leave: 0.0,
            floor_to_leave: 0.0,
            bottom_offset: 0.0,
            clearance: 5.0,
            stepover: 0.0,
            stepdown: Stepdown::default(),
            load: 0.0,
            angle: 0.0,
            one_way: false,
            cross: false,
            slope_from: 0.0,
            slope_to: 90.0,
            threshold: 40.0,
            overlap: 5.0,
            shallow_lines: false,
            own_centre: false,
            centre_x: 0.0,
            centre_y: 0.0,
            inner_radius: 0.0,
            depth: 0.0,
            across: false,
            side_passes: 0,
            previous_diameter: 0.0,
            tolerance: 0.01,
            finishing: Finishing::default(),
        }
    }
}

impl Surfacing {
    /// `strategy` with its starting settings: roughing leaves a little for finishing.
    pub fn new(strategy: Strategy) -> Self {
        let leave = if strategy.clears() { 0.3 } else { 0.0 };
        Self { strategy, stock_to_leave: leave, floor_to_leave: leave, ..Self::default() }
    }

    /// Refuses values it can't cut with.
    pub fn validate(&self) -> Result<()> {
        self.finishing.validate()?;
        if self.faces.len().saturating_add(self.edges.len()) > MAX_PICKS {
            return Err(MachiningError::Invalid(format!("one operation takes at most {MAX_PICKS} edges and faces")));
        }
        more::within("the stock to leave on level areas (mm)", self.floor_to_leave, 0.0, 10.0)?;
        more::within("the stock to leave (mm)", self.stock_to_leave, 0.0, 10.0)?;
        more::within("the stepover (mm; 0 for automatic)", self.stepover, 0.0, 100.0)?;
        if self.stepover != 0.0 && self.stepover < 0.01 {
            return Err(MachiningError::Invalid("the stepover must be 0 (automatic) or at least 0.01 mm".into()));
        }
        more::within("the load width (mm; 0 for automatic)", self.load, 0.0, 100.0)?;
        more::within("the pass angle (degrees)", self.angle, -360.0, 360.0)?;
        more::within("the shallowest slope (degrees)", self.slope_from, 0.0, 90.0)?;
        more::within("the steepest slope (degrees)", self.slope_to, 0.0, 90.0)?;
        if self.slope_from >= self.slope_to {
            return Err(MachiningError::Invalid("the steepest slope must be more than the shallowest".into()));
        }
        more::within("the dividing slope (degrees)", self.threshold, 1.0, 89.0)?;
        more::within("the overlap (degrees)", self.overlap, 0.0, 45.0)?;
        more::within("the centre's X (mm)", self.centre_x, -1e5, 1e5)?;
        more::within("the centre's Y (mm)", self.centre_y, -1e5, 1e5)?;
        more::within("the inner radius (mm)", self.inner_radius, 0.0, 1e4)?;
        more::within("the depth below the surface (mm)", self.depth, 0.0, 200.0)?;
        more::within("the previous tool's diameter (mm; 0 for automatic)", self.previous_diameter, 0.0, 500.0)?;
        more::within("the tolerance (mm)", self.tolerance, 0.002, 0.5)?;
        if self.side_passes > MAX_SIDE_PASSES {
            return Err(MachiningError::Invalid(format!("a pencil cut has at most {MAX_SIDE_PASSES} passes to each side")));
        }
        more::shared(self.bottom_offset, self.stock_to_leave, self.clearance, self.stepdown)
    }

    /// The sideways step (mm): the one set, else the tool's own for clearing and flat areas, and a
    /// tenth of its diameter for passes over a surface, which leaves low ridges.
    pub fn step_over(&self, tool: &Tool) -> f64 {
        if self.stepover > 0.0 {
            self.stepover
        } else if self.strategy.clears() || self.strategy == Strategy::Flat {
            tool.stepover_mm().max(0.01)
        } else {
            (tool.diameter * 0.1).max(0.01)
        }
    }

    /// The deepest layer when the stepdown is automatic (mm).
    pub fn auto_layer(&self, tool: &Tool) -> f64 {
        match self.strategy {
            Strategy::Adaptive3d => tool.diameter.min(tool.flute_length),
            Strategy::Pocket3d | Strategy::Project => tool.cutting.stepdown,
            _ => (tool.diameter * 0.1).min(tool.cutting.stepdown).max(0.01),
        }
    }

    /// Whether `tool` can cut it.
    pub fn suits(&self, tool: &Tool) -> bool {
        match tool.shape {
            Shape::ThreadMill { .. } | Shape::Drill { .. } => false,
            Shape::FlatEndMill => true,
            Shape::BallEndMill => self.strategy != Strategy::Flat,
            Shape::VBit { .. } => !self.strategy.clears() && self.strategy != Strategy::Flat,
        }
    }

    /// Whether `tool` is the usual choice: square ended to clear and for level areas, round ended
    /// for the rest.
    pub fn prefers(&self, tool: &Tool) -> bool {
        let square = self.strategy.clears() || self.strategy == Strategy::Flat;
        matches!((tool.shape, square), (Shape::FlatEndMill, true) | (Shape::BallEndMill, false))
    }
}
