//! The finishing pass, and how the cutter gets to a cut, into it, and away again.

use serde::{Deserialize, Serialize};

use super::{Kind, Side, Strategy, more::within};
use crate::{MachiningError, Result};

/// A last pass at the finished size, after roughing passes that leave a little for it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Finishing {
    pub on: bool,
    /// How much the roughing passes leave and the last takes off (mm). Kept while it is off.
    pub amount: f64,
}

impl Default for Finishing {
    fn default() -> Self {
        Self { on: false, amount: 0.1 }
    }
}

impl Finishing {
    pub fn validate(&self) -> Result<()> {
        within("the finish amount (mm)", self.amount, 0.01, 5.0)
    }

    /// What the roughing passes leave (mm): nothing without a finishing pass.
    pub fn left(&self) -> f64 {
        if self.on { self.amount } else { 0.0 }
    }
}

/// Curving onto a wall and off it again, so the cutter leaves no mark where it starts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Leads {
    pub on: bool,
    /// The curve's radius (mm); made smaller where there isn't room for it.
    pub radius: f64,
}

impl Default for Leads {
    fn default() -> Self {
        Self { on: false, radius: 2.0 }
    }
}

impl Leads {
    pub fn validate(&self) -> Result<()> {
        within("the lead radius (mm)", self.radius, 0.1, 50.0)
    }

    /// The radius, when there are any.
    pub fn wanted(&self) -> Option<f64> {
        self.on.then_some(self.radius)
    }
}

/// How high the cutter lifts to move from one cut to the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiftTo {
    /// Just clear of the stock's top, where plunges start: the quickest.
    #[default]
    Stock,
    /// The clearance height, over clamps and anything else on the stock.
    Clearance,
}

/// How the cutter goes down to a cut's depth.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entry {
    #[default]
    Plunge,
    /// Sloping back and forth along the cut it is about to make.
    Ramp,
}

/// How the cutter moves between an operation's cuts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Linking {
    pub lift: LiftTo,
    /// How far above the stock's top the rapid down ends and the plunge feed starts (mm).
    pub plunge_from: f64,
    pub entry: Entry,
    /// The ramp's steepest slope (degrees from level).
    pub ramp_angle: f64,
}

impl Default for Linking {
    fn default() -> Self {
        Self { lift: LiftTo::Stock, plunge_from: crate::toolpath::FEED_HEIGHT, entry: Entry::Plunge, ramp_angle: 3.0 }
    }
}

impl Linking {
    pub fn validate(&self) -> Result<()> {
        within("the height plunges start at (mm above the stock)", self.plunge_from, 0.1, 100.0)?;
        within("the ramp angle (degrees)", self.ramp_angle, 0.5, 45.0)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Strategy {
    /// It can rough first and go over the surface once more at the finished size.
    pub fn finishes(self) -> bool {
        !matches!(self, Strategy::Project | Strategy::Pencil | Strategy::Corner)
    }
}

impl Kind {
    /// Its finishing pass; `None` for a kind that has no wall or floor to finish.
    pub fn finishing(&self) -> Option<Finishing> {
        self.clone().finishing_mut().map(|f| *f)
    }

    /// Where its finishing pass is kept, to change it.
    pub fn finishing_mut(&mut self) -> Option<&mut Finishing> {
        Some(match self {
            Kind::Contour(x) => &mut x.finishing,
            Kind::Pocket(x) => &mut x.finishing,
            Kind::Adaptive(x) => &mut x.finishing,
            Kind::Face(x) => &mut x.finishing,
            Kind::Slot(x) => &mut x.finishing,
            Kind::Bore(x) => &mut x.finishing,
            Kind::Circular(x) => &mut x.finishing,
            Kind::Surface(x) if x.strategy.finishes() => &mut x.finishing,
            Kind::Surface(_) | Kind::Drill(_) | Kind::Trace(_) | Kind::Thread(_) | Kind::Engrave(_) | Kind::Chamfer(_) => return None,
        })
    }

    /// Its curves onto a wall and off it: a contour's, and those of a pocket's finishing pass.
    pub fn leads(&self) -> Option<Leads> {
        self.clone().leads_mut().map(|l| *l)
    }

    /// Where its leads are kept, to change them.
    pub fn leads_mut(&mut self) -> Option<&mut Leads> {
        match self {
            Kind::Contour(x) => Some(&mut x.leads),
            Kind::Pocket(x) => Some(&mut x.leads),
            Kind::Adaptive(x) => Some(&mut x.leads),
            _ => None,
        }
    }

    /// Whether it plunges into the material at the start of level cuts, which a ramp can do instead.
    pub fn ramps(&self) -> bool {
        match self {
            Kind::Contour(_) | Kind::Pocket(_) | Kind::Trace(_) => true,
            Kind::Surface(x) => matches!(x.strategy, Strategy::Pocket3d | Strategy::Flat | Strategy::Contour3d),
            _ => false,
        }
    }
}

/// Refuses a finishing pass along a line, which has no wall to finish.
pub(super) fn has_wall(side: Side, finishing: &Finishing) -> Result<()> {
    if side == Side::On && finishing.on {
        return Err(MachiningError::Invalid(
            "a cut along the line has no wall to finish: cut outside or inside it, or turn the finishing pass off".into(),
        ));
    }
    Ok(())
}
