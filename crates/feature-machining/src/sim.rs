//! Stock simulation: the posted program replayed against a height map of the stock.
//!
//! The stock is a grid of columns over its XY box, each holding the height of the material left
//! at its centre. Every motion is swept with the cutter's real end shape (flat, ball, V-bit or
//! drill point) and lowers the columns it passes over. That is exact for 2.5D work: a column is
//! only ever cut from above.
//!
//! While cutting, it watches for two mistakes a toolpath bug would make on the machine:
//! - a rapid move that takes material (the cutter crashes in at the rapid rate), and
//! - material standing higher than the flutes where the cutter is (the shank or collet rubs).
//!
//! The program can be replayed up to any moment, so a slider can show the job part done;
//! [`Simulation::seek`] also goes back, from the nearest state kept on the way.
//! [`Simulation::problems`] lists the moments things go wrong over the whole program, gouges
//! (cuts into the part) included, so they can be marked on that slider.

use std::collections::HashMap;
use std::sync::Arc;

use cad_geom::det::{acos, atan2, cos, hypot, sin, sqrt, tan};
use serde::Serialize;

use crate::setup::Bounds;
use crate::toolpath::{Move, RAPID_RATE};
use crate::tools::{Shape, Tool};
use crate::{MachiningError, Result};

/// The most columns a simulation keeps (memory: 4 bytes each).
pub const MAX_CELLS: usize = 4_000_000;

/// Columns used when the caller asks for none in particular.
pub const DEFAULT_CELLS: usize = 1_000_000;

/// The most straight pieces the program becomes once its arcs are cut into chords.
pub const MAX_SEGMENTS: usize = 20_000_000;

/// Warnings kept; more are only counted.
pub const MAX_WARNINGS: usize = 100;

/// Material thinner than this (mm) is not reported as a crash or rub.
const REPORT_DEPTH: f64 = 0.05;

/// A ramp is cut as level steps this far apart in height (mm), each at its lower end.
const RAMP_STEP: f64 = 0.02;

/// What went wrong at a moment of the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    /// A rapid move went through material.
    RapidIntoStock,
    /// Material stood higher than the flutes reach where the cutter was cutting.
    AboveFlutes,
    /// The cutter went into the part ([`Simulation::problems`] only).
    Gouge,
}

/// Problems of one kind in one operation less than this apart (minutes) are reported as one.
const SAME_PROBLEM: f64 = 0.05;

/// The most states kept for going back, and the most memory they take (bytes).
const MAX_SNAPSHOTS: usize = 24;
const SNAPSHOT_BYTES: usize = 100_000_000;

/// One warning: what, in which operation, where the tip was and how much material was in the way.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Warning {
    pub kind: WarningKind,
    /// Index of the operation in the setup.
    pub operation: usize,
    /// The tip where it starts, in design coordinates.
    pub at: [f64; 3],
    /// The thickest material in the way, or how deep a gouge ends up (mm).
    pub depth: f64,
    /// Minutes into the program where it starts: replayed to here, the problem shows.
    pub minutes: f64,
}

/// The cutter's end, as the height above its tip at a distance from its axis.
#[derive(Debug, Clone, Copy)]
enum End {
    Flat,
    Ball,
    /// A cone rising `rise` mm per mm of radius beyond a flat of radius `flat`.
    Cone {
        flat: f64,
        rise: f64,
    },
}

#[derive(Debug, Clone, Copy)]
struct Cutter {
    radius: f64,
    flutes: f64,
    end: End,
}

impl Cutter {
    fn new(tool: &Tool) -> Result<Self> {
        // A thread mill's teeth cut under the surface, which a height map can't show: only its neck
        // is followed, so a hole it threads keeps its size.
        let radius = match tool.shape {
            Shape::ThreadMill { neck_diameter, .. } => neck_diameter / 2.0,
            _ => tool.diameter / 2.0,
        };
        if !(radius.is_finite() && radius > 0.0 && radius <= 500.0) {
            return Err(MachiningError::Invalid(format!("{} has no usable diameter", tool.name)));
        }
        let flutes = if tool.flute_length.is_finite() && tool.flute_length > 0.0 { tool.flute_length } else { f64::INFINITY };
        // A cone's rise per mm of radius: 1 / tan(half the included angle).
        let cone = |angle: f64, flat: f64| {
            let half = (angle.clamp(1.0, 179.0) / 2.0).to_radians();
            let rise = 1.0 / tan(half);
            End::Cone { flat: if flat.is_finite() { flat.clamp(0.0, radius) } else { 0.0 }, rise: if rise.is_finite() { rise.max(0.0) } else { 0.0 } }
        };
        let end = match tool.shape {
            Shape::FlatEndMill | Shape::ThreadMill { .. } => End::Flat,
            Shape::BallEndMill => End::Ball,
            Shape::VBit { tip_angle, tip_diameter } => cone(tip_angle, tip_diameter / 2.0),
            Shape::Drill { point_angle } => cone(point_angle, 0.0),
        };
        Ok(Self { radius, flutes, end })
    }

    /// Height of the cutter's surface above its tip at a distance from the axis, given squared
    /// (at most the radius squared).
    fn height(&self, d2: f64) -> f64 {
        match self.end {
            End::Flat => 0.0,
            End::Ball => self.radius - sqrt((self.radius * self.radius - d2).max(0.0)),
            End::Cone { flat, rise } => (sqrt(d2) - flat).max(0.0) * rise,
        }
    }
}

/// One straight piece of the program: the cutter tip from `a` to `b`.
#[derive(Debug, Clone, Copy)]
struct Segment {
    a: [f64; 3],
    b: [f64; 3],
    rapid: bool,
    operation: usize,
    minutes: f64,
}

/// A height map for drawing: `z` row by row (`ny` rows of `nx`), cell centres at
/// `x0 + (i + 0.5) * cell`, `y0 + (j + 0.5) * cell`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HeightMap {
    pub x0: f64,
    pub y0: f64,
    pub cell: f64,
    pub nx: usize,
    pub ny: usize,
    pub z: Vec<f32>,
}

/// How far (mm) the stock may lie off the design before the design check reports it.
pub const CHECK_TOLERANCE: f64 = 0.05;

/// What the design check found at one shown column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    /// No part here: nothing to compare.
    Outside,
    /// The stock matches the design.
    Ok,
    /// Cut below the design: the cutter went into the part.
    Gouge,
    /// Stock stands above the design: still to cut (or left on purpose, like a tab).
    Left,
}

/// The stock compared with the design, on the grid of [`Simulation::heights`].
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DesignCheck {
    pub nx: usize,
    pub ny: usize,
    /// Row by row, one per shown column.
    pub class: Vec<Check>,
    /// The part's area seen from above, and how much of it is gouged or has stock left (mm²).
    pub part_area: f64,
    pub gouge_area: f64,
    pub left_area: f64,
    /// The deepest gouge, and the thickest stock left (mm).
    pub gouge_depth: f64,
    pub left_depth: f64,
    /// Differences up to this (mm) are not reported.
    pub tolerance: f64,
}

/// One level sweep of the cutter, and the moments (minutes) it starts and ends.
#[derive(Debug, Clone, Copy)]
struct Piece {
    a: [f64; 3],
    b: [f64; 3],
    from: f64,
    to: f64,
    /// It moves at one height, so it reaches a column part way; a plunge or a ramp's step only
    /// counts once it is done.
    level: bool,
}

/// Material found in the cutter's way: the thickest, and the first the sweep meets, as a share
/// of the way along it.
#[derive(Debug, Clone, Copy)]
struct Contact {
    depth: f64,
    along: f64,
}

impl Contact {
    fn add(found: &mut Option<Self>, depth: f64, along: f64) {
        *found = Some(found.map_or(Self { depth, along }, |c| Self { depth: c.depth.max(depth), along: c.along.min(along) }));
    }
}

/// A state kept for going back to.
#[derive(Debug, Clone)]
struct Snapshot {
    minutes: f64,
    top: Vec<f32>,
    next: usize,
    warnings: Vec<Warning>,
    warning_count: usize,
    warned: Option<(usize, WarningKind)>,
    removed: f64,
}

/// Shown columns that end up gouged, watched during a replay for the moment each becomes so:
/// when the last of the stock columns it is judged by goes below its limit.
#[derive(Debug, Clone, Default)]
struct Watch {
    /// For a stock column: the gouges it belongs to and the height it must go below for each.
    columns: HashMap<usize, Vec<(usize, f64)>>,
    /// Per gouge: columns still to go below, and the latest moment, operation and tip so far.
    waiting: Vec<(usize, f64, usize, [f64; 3])>,
}

/// A program being replayed against its stock.
#[derive(Debug, Clone)]
pub struct Simulation {
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    top: Vec<f32>,
    bottom: f64,
    /// The stock's top before any cut.
    ceiling: f64,
    cutters: Vec<Cutter>,
    segments: Arc<Vec<Segment>>,
    /// Minutes into the program at the start of each segment.
    starts: Arc<Vec<f64>>,
    total: f64,
    /// The next segment to cut, and the share of it already cut.
    next: usize,
    done: f64,
    minutes: f64,
    warnings: Vec<Warning>,
    warning_count: usize,
    /// The segment last warned about and why, so replaying it in steps warns once.
    warned: Option<(usize, WarningKind)>,
    removed: f64,
    /// States to go back to, earliest first; at most `keep`.
    snapshots: Vec<Snapshot>,
    keep: usize,
    watch: Option<Watch>,
}

impl Simulation {
    /// Sets the program `moves` (operation index and motion, design coordinates, as
    /// [`crate::post::Program::moves`]) up against `stock`, each operation cut with its tool in
    /// `tools`. `cells` is how many columns to use (0 for the default); fewer is coarser and faster.
    pub fn new(stock: &Bounds, tools: &[&Tool], moves: &[(usize, Move)], cells: usize) -> Result<Self> {
        let [w, h, _] = stock.size();
        let usable = |v: f64| v.is_finite() && v.abs() <= 100_000.0;
        if !(stock.min.iter().chain(&stock.max).all(|v| usable(*v)) && w > 0.0 && h > 0.0 && stock.max[2] > stock.min[2]) {
            return Err(MachiningError::Invalid("the stock has no size to simulate".into()));
        }
        if moves.is_empty() {
            return Err(MachiningError::Invalid("there is nothing to simulate".into()));
        }
        let cells = if cells == 0 { DEFAULT_CELLS } else { cells.min(MAX_CELLS) }.max(100);
        let cell = sqrt(w * h / cells as f64).max(0.01);
        let nx = ((w / cell).ceil() as usize).clamp(1, MAX_CELLS);
        let ny = ((h / cell).ceil() as usize).clamp(1, MAX_CELLS);
        if nx.saturating_mul(ny) > MAX_CELLS.saturating_mul(2) {
            return Err(MachiningError::Invalid("the stock is too large to simulate at this detail".into()));
        }
        let cutters = tools.iter().map(|t| Cutter::new(t)).collect::<Result<Vec<_>>>()?;
        let sag = (cell / 4.0).max(0.002);
        let mut segments: Vec<Segment> = Vec::new();
        let mut at: Option<[f64; 3]> = None;
        for (operation, m) in moves {
            let to = m.to();
            if !to.iter().all(|v| usable(*v)) {
                return Err(MachiningError::Invalid("the program has a move that is not a usable number".into()));
            }
            if cutters.get(*operation).is_none() {
                return Err(MachiningError::Invalid(format!("move for operation {} has no tool", operation + 1)));
            }
            let Some(from) = at else {
                // The program starts wherever the operator left the machine: its first move
                // only says where the tip is.
                at = Some(to);
                continue;
            };
            let (rapid, feed) = match *m {
                Move::Rapid { .. } => (true, RAPID_RATE),
                Move::Line { feed, .. } | Move::Arc { feed, .. } => (false, feed),
            };
            if !(feed.is_finite() && feed > 0.0) {
                return Err(MachiningError::Invalid("the program has a move with no usable feed".into()));
            }
            let mut push = |a: [f64; 3], b: [f64; 3]| -> Result<()> {
                if segments.len() >= MAX_SEGMENTS {
                    return Err(MachiningError::Invalid("the program is too long to simulate".into()));
                }
                let length = hypot(hypot(b[0] - a[0], b[1] - a[1]), b[2] - a[2]);
                segments.push(Segment { a, b, rapid, operation: *operation, minutes: length / feed });
                Ok(())
            };
            match *m {
                Move::Arc { to, centre, anticlockwise, .. } => {
                    let mut last = from;
                    for p in arc_points(from, to, centre, anticlockwise, sag) {
                        push(last, p)?;
                        last = p;
                    }
                }
                _ => push(from, to)?,
            }
            at = Some(to);
        }
        let mut starts = Vec::with_capacity(segments.len());
        let mut total = 0.0;
        for s in &segments {
            starts.push(total);
            total += s.minutes;
        }
        Ok(Self {
            x0: stock.min[0],
            y0: stock.min[1],
            cell,
            nx,
            ny,
            top: vec![stock.max[2] as f32; nx * ny],
            bottom: stock.min[2],
            ceiling: stock.max[2],
            cutters,
            segments: Arc::new(segments),
            starts: Arc::new(starts),
            total,
            next: 0,
            done: 0.0,
            minutes: 0.0,
            warnings: Vec::new(),
            warning_count: 0,
            warned: None,
            removed: 0.0,
            snapshots: Vec::new(),
            keep: (SNAPSHOT_BYTES / (4 * nx * ny).max(1)).clamp(2, MAX_SNAPSHOTS),
            watch: None,
        })
    }

    /// The same program at its start, keeping no states to go back to.
    fn fresh(&self) -> Self {
        Self {
            top: vec![self.ceiling as f32; self.nx * self.ny],
            cutters: self.cutters.clone(),
            segments: Arc::clone(&self.segments),
            starts: Arc::clone(&self.starts),
            next: 0,
            done: 0.0,
            minutes: 0.0,
            warnings: Vec::new(),
            warning_count: 0,
            warned: None,
            removed: 0.0,
            snapshots: Vec::new(),
            keep: 0,
            watch: None,
            ..*self
        }
    }

    /// Shows the program at `minutes`, forwards or back: going back starts from the latest state
    /// kept before it.
    pub fn seek(&mut self, minutes: f64) {
        if minutes < self.minutes {
            let minutes = minutes.max(0.0);
            if let Some(s) = self.snapshots.iter().rfind(|s| s.minutes <= minutes) {
                self.top.clone_from(&s.top);
                self.next = s.next;
                self.minutes = s.minutes;
                self.warnings.clone_from(&s.warnings);
                self.warning_count = s.warning_count;
                self.warned = s.warned;
                self.removed = s.removed;
            } else {
                self.top.fill(self.ceiling as f32);
                self.next = 0;
                self.minutes = 0.0;
                self.warnings.clear();
                self.warning_count = 0;
                self.warned = None;
                self.removed = 0.0;
            }
            self.done = 0.0;
        }
        self.run_to(minutes);
    }

    /// Keeps the state between two segments when enough of the program has passed since the last.
    fn keep_state(&mut self) {
        let Some(&now) = self.starts.get(self.next) else { return };
        let last = self.snapshots.last().map_or(0.0, |s| s.minutes);
        if self.snapshots.len() < self.keep && now > last && now - last >= self.total / (self.keep + 1) as f64 {
            self.snapshots.push(Snapshot {
                minutes: now,
                top: self.top.clone(),
                next: self.next,
                warnings: self.warnings.clone(),
                warning_count: self.warning_count,
                warned: self.warned,
                removed: self.removed,
            });
        }
    }

    /// The whole program's running time (minutes), rapids at [`RAPID_RATE`].
    pub fn total_minutes(&self) -> f64 {
        self.total
    }

    /// How far the replay has got (minutes).
    pub fn minutes(&self) -> f64 {
        self.minutes
    }

    /// The column size (mm).
    pub fn cell(&self) -> f64 {
        self.cell
    }

    /// Material removed so far (mm³).
    pub fn removed(&self) -> f64 {
        self.removed
    }

    /// The warnings kept (at most [`MAX_WARNINGS`]), and how many there were in all.
    pub fn warnings(&self) -> (&[Warning], usize) {
        (&self.warnings, self.warning_count)
    }

    /// Where the tip is now (design coordinates), and the operation it is in.
    pub fn position(&self) -> ([f64; 3], usize) {
        match self.segments.get(self.next) {
            Some(s) => (lerp(s.a, s.b, self.done), s.operation),
            None => self.segments.last().map_or(([0.0; 3], 0), |s| (s.b, s.operation)),
        }
    }

    /// The tool radius of `operation` (mm), for drawing the cutter.
    pub fn radius(&self, operation: usize) -> Option<f64> {
        self.cutters.get(operation).map(|c| c.radius)
    }

    /// Replays the program up to `minutes` in (clamped to its length). Going backwards does
    /// nothing: start a new simulation for an earlier moment. Replaying in many small steps
    /// leaves the same stock as replaying at once.
    pub fn run_to(&mut self, minutes: f64) {
        let minutes = if minutes.is_finite() { minutes.clamp(0.0, self.total) } else { self.total };
        while let Some(s) = self.segments.get(self.next).copied() {
            let start = self.starts.get(self.next).copied().unwrap_or(self.total);
            let upto = if start + s.minutes <= minutes || s.minutes <= 0.0 { 1.0 } else { ((minutes - start) / s.minutes).clamp(0.0, 1.0) };
            if upto > self.done {
                let piece = |f: f64, g: f64, level: bool| Piece {
                    a: lerp(s.a, s.b, f),
                    b: lerp(s.a, s.b, g),
                    from: start + s.minutes * f,
                    to: start + s.minutes * g,
                    level,
                };
                let pieces: Vec<Piece> = match self.ramp_steps(&s) {
                    // Level or straight down: any part is a capsule at its lower end, and the
                    // parts together cut what the whole would.
                    None => vec![piece(self.done, upto, (s.a[2] - s.b[2]).abs() < 1e-9)],
                    // A ramp: whole steps only, the same ones however the replay is divided.
                    Some(n) => {
                        let first = (self.done * n as f64).floor() as usize;
                        let last = if upto >= 1.0 { n } else { (upto * n as f64).floor() as usize };
                        (first..last).map(|k| piece(k as f64 / n as f64, (k + 1) as f64 / n as f64, false)).collect()
                    }
                };
                self.cut(&pieces, s);
            }
            if upto < 1.0 {
                self.done = self.done.max(upto);
                break;
            }
            self.next += 1;
            self.done = 0.0;
            self.keep_state();
        }
        self.minutes = self.minutes.max(minutes);
    }

    /// How many level steps a ramp is cut in; `None` for a level move or a straight plunge.
    fn ramp_steps(&self, s: &Segment) -> Option<usize> {
        let flat = hypot(s.b[0] - s.a[0], s.b[1] - s.a[1]);
        let rise = (s.b[2] - s.a[2]).abs();
        if rise < 1e-9 || flat < 1e-9 {
            return None;
        }
        let by_travel = (flat / self.cell).ceil();
        let by_height = (rise / RAMP_STEP).ceil();
        Some(by_travel.min(by_height).clamp(1.0, 1_000_000.0) as usize)
    }

    /// Cuts `pieces` of segment `s`, each as one level sweep at its lower end's height. The
    /// stock is checked for crashes and rubs across all of them first: once the first step of a
    /// ramp has cut, each later step only shaves what the one before left.
    fn cut(&mut self, pieces: &[Piece], s: Segment) {
        let Some(cutter) = self.cutters.get(s.operation).copied() else {
            return;
        };
        // The thickest over all of them, and where and when the first met any.
        let mut worst: Option<(f64, [f64; 3], f64)> = None;
        // A step on its own is checked as it cuts. Nothing is there to find where a cut's flutes
        // reach past the stock's own top, and a move over that top touches nothing.
        let alone = pieces.len() == 1;
        let finds = |p: &Piece| {
            let z = p.a[2].min(p.b[2]);
            self.ceiling > if s.rapid { z } else { z + cutter.flutes }
        };
        let looks: Vec<bool> = pieces.iter().map(finds).collect();
        for (p, _) in pieces.iter().zip(&looks).filter(|(_, l)| **l) {
            let (taken, above) = self.sweep(p, s.operation, &cutter, alone);
            if let Some(c) = if s.rapid { taken } else { above } {
                let (_, at, minutes) = worst.unwrap_or_else(|| (0.0, p.tip(c.along), self.just_after(p.moment(c.along))));
                worst = Some((worst.map_or(c.depth, |(d, ..)| d.max(c.depth)), at, minutes));
            }
        }
        for (p, looked) in pieces.iter().zip(&looks) {
            if !(alone && *looked) && p.a[2].min(p.b[2]) < self.ceiling {
                self.sweep(p, s.operation, &cutter, true);
            }
        }
        if let Some((depth, at, minutes)) = worst {
            let kind = if s.rapid { WarningKind::RapidIntoStock } else { WarningKind::AboveFlutes };
            self.warn(Warning { kind, operation: s.operation, at, depth, minutes });
        }
    }

    /// `minutes` nudged past rounding, so replaying to it includes what happens then.
    fn just_after(&self, minutes: f64) -> f64 {
        (minutes + 1e-7).min(self.total)
    }

    fn warn(&mut self, w: Warning) {
        // One report for a run of the same mistake in the same operation.
        let here = Some((self.next, w.kind));
        let repeat = self.warned == here
            || self
                .warnings
                .last()
                .is_some_and(|last| last.kind == w.kind && last.operation == w.operation && (w.minutes - last.minutes) < SAME_PROBLEM);
        self.warned = here;
        if repeat {
            return;
        }
        self.warning_count += 1;
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(w);
        }
    }

    /// Everything that goes wrong over the whole program, in the order it happens (at most
    /// [`MAX_WARNINGS`]): crashes and rubs, and each cut into the part, found as
    /// [`Self::check`]`(max_side, design)` finds it at the end and timed by replaying the program.
    /// Where this simulation stands is not changed.
    pub fn problems(&self, max_side: usize, design: &[Option<f64>]) -> Result<Vec<Warning>> {
        let mut whole = self.fresh();
        whole.run_to(self.total);
        let mut found = std::mem::take(&mut whole.warnings);
        let check = whole.check(max_side, design)?;
        if check.gouge_area > 0.0 {
            let mut watch = Watch::default();
            let mut depths = Vec::new();
            let columns = self.check_columns(max_side);
            for ((&(i, j), wanted), _) in columns.iter().zip(design).zip(&check.class).filter(|(_, class)| **class == Check::Gouge) {
                let Some(wanted) = wanted.map(|z| self.in_stock(z)) else { continue };
                let gouge = depths.len();
                let mut high = f64::NEG_INFINITY;
                let mut count = 0;
                for c in self.around(i, j) {
                    let Some(z) = whole.top.get(c) else { continue };
                    high = high.max(f64::from(*z));
                    count += 1;
                    watch.columns.entry(c).or_default().push((gouge, wanted));
                }
                watch.waiting.push((count, 0.0, 0, [0.0; 3]));
                depths.push(wanted - high);
            }
            let mut again = self.fresh();
            again.watch = Some(watch);
            again.run_to(self.total);
            let mut gouges: Vec<(f64, Warning)> = Vec::new();
            let mut timed: Vec<_> = again.watch.unwrap_or_default().waiting.into_iter().zip(depths).filter(|((left, ..), _)| *left == 0).collect();
            timed.sort_by(|a, b| a.0.1.total_cmp(&b.0.1));
            for ((_, minutes, operation, at), depth) in timed {
                // A gouge grows column by column: each soon after the last is the same one.
                match gouges.last_mut() {
                    Some((last, w)) if w.operation == operation && minutes - *last < SAME_PROBLEM => {
                        *last = minutes;
                        w.depth = w.depth.max(depth);
                    }
                    _ => gouges.push((minutes, Warning { kind: WarningKind::Gouge, operation, at, depth, minutes: self.just_after(minutes) })),
                }
            }
            found.extend(gouges.into_iter().map(|(_, w)| w));
            found.sort_by(|a, b| a.minutes.total_cmp(&b.minutes));
            found.truncate(MAX_WARNINGS);
        }
        Ok(found)
    }

    /// Lowers every column within the cutter's reach of `piece`, swept at its lower end's height.
    /// Returns the material taken well inside the cutter (for rapids), and what stands above the
    /// flutes there. With `cut` false it only looks.
    fn sweep(&mut self, piece: &Piece, operation: usize, cutter: &Cutter, cut: bool) -> (Option<Contact>, Option<Contact>) {
        let (p, q, z) = ([piece.a[0], piece.a[1]], [piece.b[0], piece.b[1]], piece.a[2].min(piece.b[2]));
        let r = cutter.radius;
        // Columns at the cutter's very edge can hold slivers the grid can't resolve; reports
        // look only well inside it.
        let inner = (r - 1.5 * self.cell).max(r * 0.5);
        let area = self.cell * self.cell;
        let reach_top = z + cutter.flutes;
        let (mut taken, mut above): (Option<Contact>, Option<Contact>) = (None, None);
        let lo_row = ((p[1].min(q[1]) - r - self.y0) / self.cell - 0.5).ceil().max(0.0) as usize;
        let hi_row = ((p[1].max(q[1]) + r - self.y0) / self.cell - 0.5).floor();
        if hi_row < 0.0 {
            return (None, None);
        }
        let hi_row = (hi_row as usize).min(self.ny.saturating_sub(1));
        for j in lo_row..=hi_row {
            let y = self.y0 + (j as f64 + 0.5) * self.cell;
            let Some((xa, xb)) = capsule_span(p, q, r, y) else {
                continue;
            };
            let lo = ((xa - self.x0) / self.cell - 0.5).ceil().max(0.0) as usize;
            let hi = ((xb - self.x0) / self.cell - 0.5).floor();
            if hi < 0.0 {
                continue;
            }
            let hi = (hi as usize).min(self.nx.saturating_sub(1));
            for i in lo..=hi {
                let x = self.x0 + (i as f64 + 0.5) * self.cell;
                let Some(column) = self.top.get_mut(j * self.nx + i) else {
                    continue;
                };
                let was = f64::from(*column);
                // Already below the tip: nothing there to cut or to meet.
                if was <= z {
                    continue;
                }
                let d2 = distance_squared([x, y], p, q);
                if d2 > r * r {
                    continue;
                }
                let surface = (z + cutter.height(d2)).max(self.bottom);
                let well_in = d2 <= inner * inner;
                if well_in && was > reach_top + REPORT_DEPTH {
                    Contact::add(&mut above, was - reach_top, along([x, y], p, q));
                }
                if was > surface {
                    let depth = was - surface;
                    if well_in && depth > REPORT_DEPTH {
                        Contact::add(&mut taken, depth, along([x, y], p, q));
                    }
                    if cut {
                        self.removed += depth * area;
                        *column = surface as f32;
                        if let Some(watch) = &mut self.watch
                            && let Some(gouges) = watch.columns.get(&(j * self.nx + i))
                        {
                            for &(gouge, wanted) in gouges {
                                let gone = |z: f32| wanted - f64::from(z) > CHECK_TOLERANCE;
                                if gone(surface as f32)
                                    && !gone(was as f32)
                                    && let Some((left, last, by, tip)) = watch.waiting.get_mut(gouge)
                                {
                                    *left = left.saturating_sub(1);
                                    let t = along([x, y], p, q);
                                    if piece.moment(t) >= *last {
                                        (*last, *by, *tip) = (piece.moment(t), operation, piece.tip(t));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        (taken, above)
    }

    /// The stock as it stands, at most `max_side` columns along its longer side: each shown
    /// column is the lowest of those it covers, so no cut is hidden.
    pub fn heights(&self, max_side: usize) -> HeightMap {
        let (step, nx, ny) = self.blocks(max_side);
        let mut z = vec![f32::INFINITY; nx * ny];
        for j in 0..self.ny {
            for i in 0..self.nx {
                if let (Some(v), Some(out)) = (self.top.get(j * self.nx + i), z.get_mut((j / step) * nx + i / step)) {
                    *out = out.min(*v);
                }
            }
        }
        HeightMap { x0: self.x0, y0: self.y0, cell: self.cell * step as f64, nx, ny, z }
    }

    /// Stock columns per shown column, and the shown grid's size, for a drawing at most
    /// `max_side` columns along its longer side.
    fn blocks(&self, max_side: usize) -> (usize, usize, usize) {
        let step = self.nx.max(self.ny).div_ceil(max_side.max(2)).max(1);
        (step, self.nx.div_ceil(step), self.ny.div_ceil(step))
    }

    /// The stock column each shown column of [`Self::heights`]`(max_side)` is checked at: the
    /// middle one of those it covers, as (column, row).
    fn check_columns(&self, max_side: usize) -> Vec<(usize, usize)> {
        let (step, nx, ny) = self.blocks(max_side);
        let middle = |b: usize, n: usize| {
            let start = b * step;
            start + (n.min(start + step) - start) / 2
        };
        (0..ny).flat_map(|bj| (0..nx).map(move |bi| (middle(bi, self.nx), middle(bj, self.ny)))).collect()
    }

    /// Where to read the design's top for a check drawn like [`Self::heights`]`(max_side)`: one
    /// point (design X, Y) per shown column, row by row, at the centre of a stock column.
    pub fn check_points(&self, max_side: usize) -> Vec<[f64; 2]> {
        self.check_columns(max_side)
            .into_iter()
            .map(|(i, j)| [self.x0 + (i as f64 + 0.5) * self.cell, self.y0 + (j as f64 + 0.5) * self.cell])
            .collect()
    }

    /// Compares the stock as it stands with the design: `design` holds the design's top at each
    /// of [`Self::check_points`]`(max_side)`, `None` where there is no part. Stock cut more than
    /// [`CHECK_TOLERANCE`] below the design is a gouge; stock standing more than that above it
    /// is left. A column is judged with its neighbours (one column each way): it is a gouge
    /// only if they are all cut below the design there, and left only if they all stand above
    /// it, so a wall that falls between columns (or an arc cut as chords) is not reported.
    /// Left also needs the shown column (the lowest it covers) to stand above the design, so
    /// one that straddles a wall, drawn at the foot, is not coloured as stock left on top.
    pub fn check(&self, max_side: usize, design: &[Option<f64>]) -> Result<DesignCheck> {
        let columns = self.check_columns(max_side);
        if design.len() != columns.len() {
            return Err(MachiningError::Invalid(format!("the design check needs {} heights, not {}", columns.len(), design.len())));
        }
        let (step, nx, ny) = self.blocks(max_side);
        // The stock columns a shown column covers along one side (the last may cover fewer).
        let span = |i: usize, n: usize| {
            let start = (i / step) * step;
            (n.min(start + step) - start) as f64 * self.cell
        };
        let shown = self.heights(max_side).z;
        let mut out = DesignCheck { nx, ny, class: Vec::with_capacity(columns.len()), tolerance: CHECK_TOLERANCE, ..DesignCheck::default() };
        for ((&(i, j), wanted), drawn) in columns.iter().zip(design).zip(&shown) {
            let Some(wanted) = wanted.filter(|z| z.is_finite()) else {
                out.class.push(Check::Outside);
                continue;
            };
            // Stock can't be higher than it started, nor a part be cut below the stock.
            let wanted = self.in_stock(wanted);
            let (mut low, mut high) = (f64::from(*drawn), f64::NEG_INFINITY);
            for z in self.around(i, j).into_iter().filter_map(|c| self.top.get(c)) {
                low = low.min(f64::from(*z));
                high = high.max(f64::from(*z));
            }
            let area = span(i, self.nx) * span(j, self.ny);
            out.part_area += area;
            let class = if wanted - high > CHECK_TOLERANCE {
                out.gouge_area += area;
                out.gouge_depth = out.gouge_depth.max(wanted - high);
                Check::Gouge
            } else if low - wanted > CHECK_TOLERANCE {
                out.left_area += area;
                out.left_depth = out.left_depth.max(low - wanted);
                Check::Left
            } else {
                Check::Ok
            };
            out.class.push(class);
        }
        Ok(out)
    }

    /// A design height as the stock could hold it.
    fn in_stock(&self, z: f64) -> f64 {
        z.min(self.ceiling).max(self.bottom)
    }

    /// Column `(i, j)` and its neighbours, as places in the grid.
    fn around(&self, i: usize, j: usize) -> Vec<usize> {
        let mut out = Vec::with_capacity(9);
        for dj in [-1_isize, 0, 1] {
            for di in [-1_isize, 0, 1] {
                if let (Some(a), Some(b)) = (i.checked_add_signed(di), j.checked_add_signed(dj))
                    && a < self.nx
                    && b < self.ny
                {
                    out.push(b * self.nx + a);
                }
            }
        }
        out
    }

    /// The height of material left at `(x, y)` (design coordinates), if it is over the stock.
    pub fn height_at(&self, x: f64, y: f64) -> Option<f64> {
        let i = (x - self.x0) / self.cell;
        let j = (y - self.y0) / self.cell;
        if !(i >= 0.0 && j >= 0.0) {
            return None;
        }
        let (i, j) = (i as usize, j as usize);
        if i >= self.nx || j >= self.ny {
            return None;
        }
        self.top.get(j * self.nx + i).map(|v| f64::from(*v))
    }
}

impl Piece {
    /// The moment the sweep reaches `t` of the way along; its end, unless it is level.
    fn moment(&self, t: f64) -> f64 {
        if self.level { self.from + (self.to - self.from) * t } else { self.to }
    }

    /// The tip at that moment, at the height the sweep cuts.
    fn tip(&self, t: f64) -> [f64; 3] {
        let at = lerp(self.a, self.b, if self.level { t } else { 1.0 });
        [at[0], at[1], self.a[2].min(self.b[2])]
    }
}

/// `a` + (`b` − `a`)·`t`.
fn lerp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// How far along the segment `p`→`q` (0 to 1) its nearest point to `x` is.
fn along(x: [f64; 2], p: [f64; 2], q: [f64; 2]) -> f64 {
    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
    let len_sq = dx * dx + dy * dy;
    if len_sq > 0.0 { (((x[0] - p[0]) * dx + (x[1] - p[1]) * dy) / len_sq).clamp(0.0, 1.0) } else { 0.0 }
}

/// The square of the distance from `x` to the segment `p`→`q`.
fn distance_squared(x: [f64; 2], p: [f64; 2], q: [f64; 2]) -> f64 {
    let t = along(x, p, q);
    let (dx, dy) = (x[0] - (p[0] + (q[0] - p[0]) * t), x[1] - (p[1] + (q[1] - p[1]) * t));
    dx * dx + dy * dy
}

/// The X range of the row at `y` within `r` of the segment `p`→`q` (a capsule, so one range).
fn capsule_span(p: [f64; 2], q: [f64; 2], r: f64, y: f64) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut add = |range: Option<(f64, f64)>| {
        if let Some((a, b)) = range
            && a <= b
        {
            lo = lo.min(a);
            hi = hi.max(b);
        }
    };
    // The two end discs.
    for c in [p, q] {
        let dy = y - c[1];
        if dy.abs() <= r {
            let half = sqrt(r * r - dy * dy);
            add(Some((c[0] - half, c[0] + half)));
        }
    }
    // The band between them: along the segment within [0, len], across it within ±r.
    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
    let len = hypot(dx, dy);
    if len > 1e-12 {
        let (ux, uy) = (dx / len, dy / len);
        // Along: (x − px)·ux + (y − py)·uy; across: −(x − px)·uy + (y − py)·ux.
        let along = slab(ux, -p[0] * ux + (y - p[1]) * uy, 0.0, len);
        let across = slab(-uy, p[0] * uy + (y - p[1]) * ux, -r, r);
        add(match (along, across) {
            (Some((a0, a1)), Some((b0, b1))) => Some((a0.max(b0), a1.min(b1))),
            _ => None,
        });
    }
    (lo <= hi).then_some((lo, hi))
}

/// The X values where `k·x + c` lies in `[lo, hi]`: a range, everything, or nothing.
fn slab(k: f64, c: f64, lo: f64, hi: f64) -> Option<(f64, f64)> {
    if k.abs() < 1e-12 {
        return (lo..=hi).contains(&c).then_some((f64::NEG_INFINITY, f64::INFINITY));
    }
    let (a, b) = ((lo - c) / k, (hi - c) / k);
    Some((a.min(b), a.max(b)))
}

/// Points along an arc from `from` to `to` about `centre`, no more than `sag` mm off it, ending
/// at `to`; Z changes evenly with the angle (a helix).
pub fn arc_points(from: [f64; 3], to: [f64; 3], centre: [f64; 2], anticlockwise: bool, sag: f64) -> Vec<[f64; 3]> {
    let r = hypot(from[0] - centre[0], from[1] - centre[1]);
    let a0 = atan2(from[1] - centre[1], from[0] - centre[0]);
    let a1 = atan2(to[1] - centre[1], to[0] - centre[0]);
    let mut sweep = a1 - a0;
    if anticlockwise && sweep <= 0.0 {
        sweep += std::f64::consts::TAU;
    } else if !anticlockwise && sweep >= 0.0 {
        sweep -= std::f64::consts::TAU;
    }
    let step = if r > sag && sag > 0.0 { 2.0 * acos(1.0 - sag / r) } else { std::f64::consts::FRAC_PI_2 };
    let n = (sweep.abs() / step.max(1e-3)).ceil().clamp(1.0, 720.0) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 1..n {
        let t = i as f64 / n as f64;
        let a = a0 + sweep * t;
        out.push([centre[0] + r * cos(a), centre[1] + r * sin(a), from[2] + (to[2] - from[2]) * t]);
    }
    out.push(to);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Library;

    fn tool(shape: Shape, diameter: f64, flutes: f64) -> Tool {
        let mut t = Library::starter().tools.first().cloned().expect("starter tool");
        t.shape = shape;
        t.diameter = diameter;
        t.flute_length = flutes;
        t
    }

    fn stock() -> Bounds {
        Bounds { min: [0.0, 0.0, 0.0], max: [40.0, 20.0, 10.0] }
    }

    fn feed(to: [f64; 3]) -> (usize, Move) {
        (0, Move::Line { to, feed: 600.0 })
    }

    fn rapid(to: [f64; 3]) -> (usize, Move) {
        (0, Move::Rapid { to })
    }

    fn run(t: &Tool, moves: &[(usize, Move)]) -> Simulation {
        let mut sim = Simulation::new(&stock(), &[t], moves, 200_000).expect("simulates");
        sim.run_to(f64::INFINITY);
        sim
    }

    fn height(sim: &Simulation, x: f64, y: f64) -> f64 {
        sim.height_at(x, y).expect("over the stock")
    }

    /// A groove along X at y = 10, its floor at z.
    fn groove(z: f64) -> Vec<(usize, Move)> {
        vec![rapid([5.0, 10.0, 15.0]), feed([5.0, 10.0, z]), feed([35.0, 10.0, z]), feed([35.0, 10.0, 15.0])]
    }

    #[test]
    fn a_flat_end_mill_cuts_a_square_groove_and_counts_its_volume() {
        let t = tool(Shape::FlatEndMill, 6.0, 20.0);
        let sim = run(&t, &groove(7.0));
        let h = sim.cell();
        assert!((height(&sim, 20.0, 10.0) - 7.0).abs() < 1e-4);
        assert!((height(&sim, 20.0, 12.9 - h) - 7.0).abs() < 1e-4, "the full width is cut");
        assert!((height(&sim, 20.0, 13.0 + h) - 10.0).abs() < 1e-4, "nothing beyond it");
        assert!((height(&sim, 2.0 - h, 10.0) - 10.0).abs() < 1e-4);
        // 30 mm long, 6 wide, 3 deep, plus two half discs.
        let expect = 3.0 * (30.0 * 6.0 + std::f64::consts::PI * 9.0);
        assert!((sim.removed() - expect).abs() < expect * 0.03, "{} vs {expect}", sim.removed());
        assert_eq!(sim.warnings().1, 0);
    }

    #[test]
    fn a_ball_end_mill_leaves_a_round_groove() {
        let t = tool(Shape::BallEndMill, 6.0, 20.0);
        let sim = run(&t, &groove(7.0));
        for d in [0.0, 1.0, 2.0, 2.5] {
            let expect = 7.0 + 3.0 - sqrt(9.0 - d * d);
            let got = height(&sim, 20.0, 10.0 + d);
            // A column's centre is up to half a cell from where it is asked about.
            assert!((got - expect).abs() < 0.05 + sim.cell(), "at {d}: {got} vs {expect}");
        }
    }

    #[test]
    fn a_v_bit_plunge_leaves_a_cone() {
        let t = tool(Shape::VBit { tip_angle: 90.0, tip_diameter: 0.0 }, 10.0, 20.0);
        let sim = run(&t, &[rapid([20.0, 10.0, 15.0]), feed([20.0, 10.0, 7.0]), feed([20.0, 10.0, 15.0])]);
        // 90°: the cone rises one mm per mm out.
        for d in [0.0, 1.0, 2.0] {
            let got = height(&sim, 20.0 + d, 10.0);
            assert!((got - (7.0 + d)).abs() < 2.0 * sim.cell(), "at {d}: {got}");
        }
        assert!((height(&sim, 24.0, 10.0) - 10.0).abs() < 1e-4, "the cone meets the top 3 mm out");
    }

    #[test]
    fn a_rapid_through_the_stock_is_reported() {
        let t = tool(Shape::FlatEndMill, 6.0, 20.0);
        let mut moves = groove(7.0);
        moves.push(rapid([20.0, 3.0, 8.0]));
        let sim = run(&t, &moves);
        let (warnings, count) = sim.warnings();
        assert_eq!(count, 1, "{warnings:?}");
        assert_eq!(warnings.first().map(|w| w.kind), Some(WarningKind::RapidIntoStock));
        assert!(warnings.first().is_some_and(|w| (w.depth - 2.0).abs() < 1e-3));
        // Rapids over the stock, or down into the cut groove, are fine.
        let sim = run(
            &t,
            &[
                rapid([5.0, 10.0, 15.0]),
                feed([5.0, 10.0, 7.0]),
                feed([35.0, 10.0, 7.0]),
                rapid([35.0, 10.0, 15.0]),
                rapid([20.0, 10.0, 15.0]),
                rapid([20.0, 10.0, 7.5]),
            ],
        );
        assert_eq!(sim.warnings().1, 0, "{:?}", sim.warnings().0);
    }

    #[test]
    fn material_above_the_flutes_is_reported() {
        let t = tool(Shape::FlatEndMill, 6.0, 2.0);
        let sim = run(&t, &groove(5.0));
        let (warnings, count) = sim.warnings();
        assert!(count >= 1);
        assert!(warnings.iter().all(|w| w.kind == WarningKind::AboveFlutes));
        assert!(warnings.first().is_some_and(|w| (w.depth - 3.0).abs() < 1e-3), "{warnings:?}");
        // In steps no deeper than the flutes, it's fine.
        let mut steps = vec![rapid([5.0, 10.0, 15.0])];
        for z in [8.5, 7.0, 5.5, 5.0] {
            steps.extend([feed([5.0, 10.0, z]), feed([35.0, 10.0, z]), feed([35.0, 10.0, 15.0]), rapid([5.0, 10.0, 15.0])]);
        }
        assert_eq!(run(&t, &steps).warnings().1, 0);
    }

    #[test]
    fn a_ramp_cuts_down_to_its_line() {
        let t = tool(Shape::FlatEndMill, 4.0, 20.0);
        let sim = run(&t, &[rapid([5.0, 10.0, 10.0]), feed([35.0, 10.0, 7.0])]);
        // Halfway along, the tip was 1.5 mm down.
        let got = height(&sim, 20.0, 10.0);
        assert!((got - 8.5).abs() < 0.1 + 2.0 * sim.cell(), "{got}");
    }

    #[test]
    fn a_helix_cuts_a_round_hole() {
        let t = tool(Shape::FlatEndMill, 4.0, 20.0);
        let mut moves = vec![rapid([24.0, 10.0, 11.0])];
        // Down a mm a turn to z 7, then a level turn there.
        for (half, end) in [(9.5, 9.0), (8.5, 8.0), (7.5, 7.0), (7.0, 7.0)] {
            moves.push((0, Move::Arc { to: [16.0, 10.0, half], centre: [20.0, 10.0], anticlockwise: true, feed: 400.0 }));
            moves.push((0, Move::Arc { to: [24.0, 10.0, end], centre: [20.0, 10.0], anticlockwise: true, feed: 400.0 }));
        }
        let sim = run(&t, &moves);
        // Radius 4 path, 2 mm cutter: a ring from 2 to 6 mm out is cut to z 7; the core stays.
        assert!((height(&sim, 20.0, 10.0 + 4.0) - 7.0).abs() < 1e-3);
        assert!((height(&sim, 20.0, 10.0) - 10.0).abs() < 1e-3);
        assert!((height(&sim, 20.0 + 6.5, 10.0) - 10.0).abs() < 1e-3);
    }

    #[test]
    fn replaying_in_steps_matches_replaying_at_once() {
        let t = tool(Shape::BallEndMill, 6.0, 20.0);
        let moves = [rapid([5.0, 5.0, 12.0]), feed([5.0, 5.0, 8.0]), feed([35.0, 15.0, 6.0]), feed([10.0, 15.0, 7.0]), feed([10.0, 15.0, 12.0])];
        let whole = run(&t, &moves);
        let mut stepped = Simulation::new(&stock(), &[&t], &moves, 200_000).expect("simulates");
        let total = stepped.total_minutes();
        assert!(total > 0.0);
        for k in 1..=37 {
            stepped.run_to(total * k as f64 / 37.0);
        }
        let (a, b) = (stepped.heights(1000), whole.heights(1000));
        assert_eq!((a.nx, a.ny), (b.nx, b.ny));
        assert!(a.z.iter().zip(&b.z).all(|(x, y)| (x - y).abs() < 1e-5));
        assert!((stepped.removed() - whole.removed()).abs() < 1e-6 * whole.removed());
        // Part way, the tip is part way.
        let mut half = Simulation::new(&stock(), &[&t], &moves, 200_000).expect("simulates");
        half.run_to(total / 2.0);
        assert!((half.minutes() - total / 2.0).abs() < 1e-12);
        assert!(half.removed() > 0.0 && half.removed() < whole.removed());
    }

    #[test]
    fn going_back_shows_what_replaying_to_there_shows() {
        let t = tool(Shape::BallEndMill, 6.0, 20.0);
        let mut moves = vec![rapid([5.0, 5.0, 12.0])];
        for k in 0..40 {
            let y = 3.0 + 0.35 * f64::from(k);
            moves.push(feed([5.0, y, 7.0]));
            moves.push(feed([35.0, y, 6.0]));
        }
        let mut sim = run(&t, &moves);
        let total = sim.total_minutes();
        assert!(sim.snapshots.len() > 10, "{}", sim.snapshots.len());
        for share in [0.9, 0.31, 0.6, 0.0, 1.0, 0.02] {
            sim.seek(total * share);
            let mut plain = Simulation::new(&stock(), &[&t], &moves, 200_000).expect("simulates");
            plain.run_to(total * share);
            assert!((sim.minutes() - plain.minutes()).abs() < 1e-12);
            assert!(sim.top.iter().zip(&plain.top).all(|(a, b)| (a - b).abs() < 1e-5), "at {share}");
            assert!((sim.removed() - plain.removed()).abs() < 1e-6 * plain.removed().max(1.0));
        }
        sim.seek(f64::NAN);
        assert_eq!(sim.minutes(), total, "not a number means the end");
    }

    #[test]
    fn problems_are_timed_where_they_start() {
        let t = tool(Shape::FlatEndMill, 2.0, 20.0);
        let mut moves = groove(5.0);
        // Back along y = 3 at the rapid rate, 1 mm into the stock.
        moves.extend([rapid([39.0, 3.0, 15.0]), rapid([39.0, 3.0, 9.0]), rapid([1.0, 3.0, 9.0])]);
        let sim = run(&t, &moves);
        // Designed: the groove only 4 deep from x = 25 on.
        let slot = |x: f64, y: f64| Some(if distance_squared([x, y], [5.0, 10.0], [35.0, 10.0]) > 1.0 || x > 25.0 { 6.0 } else { 5.0 });
        let tops = design(&sim, 200, slot);
        let found = sim.problems(200, &tops).expect("finds");
        assert_eq!(found.len(), 2, "{found:?}");
        let (gouge, crash) = (found[0], found[1]);
        assert_eq!((gouge.kind, crash.kind), (WarningKind::Gouge, WarningKind::RapidIntoStock));
        assert!((gouge.at[0] - 25.0).abs() < 0.5 && (gouge.depth - 1.0).abs() < 1e-3, "{gouge:?}");
        assert!((crash.depth - 1.0).abs() < 1e-3, "{crash:?}");
        // Replayed to the mark, the gouge is there; a little before it, it is not.
        for (minutes, there) in [(gouge.minutes, true), (gouge.minutes - 0.002, false)] {
            let mut at = sim.clone();
            at.seek(minutes);
            assert_eq!(at.check(200, &tops).expect("checks").gouge_area > 0.0, there);
        }
        let mut at = sim.clone();
        at.seek(crash.minutes);
        assert_eq!(at.warnings().1, 1, "replayed to the mark, the crash is reported");
        // A clean job has none, and a design of the wrong size is refused.
        let clean = run(&t, &groove(5.0));
        assert!(clean.problems(200, &vec![Some(5.0); tops.len()]).expect("finds").is_empty());
        assert!(clean.problems(200, &[]).is_err());
    }

    #[test]
    fn the_drawing_shows_the_lowest_column_it_covers() {
        let t = tool(Shape::FlatEndMill, 1.0, 20.0);
        let sim = run(&t, &[rapid([20.0, 10.0, 15.0]), feed([20.0, 10.0, 4.0])]);
        let map = sim.heights(20);
        assert!(map.nx <= 20 && map.ny <= 20);
        assert_eq!(map.z.len(), map.nx * map.ny);
        let low = map.z.iter().copied().fold(f32::INFINITY, f32::min);
        assert!((f64::from(low) - 4.0).abs() < 1e-4, "{low}");
    }

    /// The design's top at each check point, from `top(x, y)`.
    fn design(sim: &Simulation, side: usize, top: impl Fn(f64, f64) -> Option<f64>) -> Vec<Option<f64>> {
        sim.check_points(side).into_iter().map(|[x, y]| top(x, y)).collect()
    }

    #[test]
    fn a_groove_cut_just_as_designed_checks_clean() {
        let t = tool(Shape::FlatEndMill, 2.0, 20.0);
        let sim = run(&t, &groove(5.0));
        // The design is the groove itself: its walls fall between columns, which must not count.
        let slot = |x: f64, y: f64| Some(if distance_squared([x, y], [5.0, 10.0], [35.0, 10.0]) <= 1.0 { 5.0 } else { 10.0 });
        let check = sim.check(200, &design(&sim, 200, slot)).expect("checks");
        assert_eq!((check.nx, check.ny), (sim.heights(200).nx, sim.heights(200).ny));
        assert_eq!(check.gouge_area, 0.0);
        assert_eq!(check.left_area, 0.0);
        assert!((check.part_area - 800.0).abs() < 4.0, "{}", check.part_area);
        assert!(check.class.iter().all(|c| *c == Check::Ok));
    }

    #[test]
    fn the_check_finds_gouges_and_stock_left_above_the_design() {
        let t = tool(Shape::FlatEndMill, 2.0, 20.0);
        let sim = run(&t, &groove(5.0));
        // Designed: a slot 6 deep and 3 wide along the groove, and no part past x = 38.
        let top = |x: f64, y: f64| (x < 38.0).then(|| if (8.5..=11.5).contains(&y) && (5.0..=35.0).contains(&x) { 4.0 } else { 10.0 });
        let check = sim.check(200, &design(&sim, 200, top)).expect("checks");
        // The groove floor is 1 mm above the slot's: stock left all along it, nowhere gouged
        // except the cutter's round ends, which run past the slot's square ones.
        assert!((check.left_depth - 6.0).abs() < 1e-3, "{}", check.left_depth);
        assert!(check.left_area > 30.0 * 3.0 * 0.9, "{}", check.left_area);
        assert!((check.gouge_depth - 5.0).abs() < 1e-3, "{}", check.gouge_depth);
        assert!(check.gouge_area > 1.0 && check.gouge_area < 4.0, "{}", check.gouge_area);
        assert!((check.part_area - 38.0 * 20.0).abs() < 4.0, "{}", check.part_area);
        assert!(check.class.contains(&Check::Outside));
        // Every column coloured as stock left is drawn above the design (none at a wall's foot).
        let (shown, tops) = (sim.heights(200), design(&sim, 200, top));
        for ((class, z), want) in check.class.iter().zip(&shown.z).zip(&tops) {
            if *class == Check::Left {
                assert!(f64::from(*z) > want.unwrap_or(f64::INFINITY) + CHECK_TOLERANCE);
            }
        }
        // At the start, before any cut, all the slot is stock left.
        let fresh = Simulation::new(&stock(), &[&t], &groove(5.0), 200_000).expect("simulates");
        let check = fresh.check(200, &design(&fresh, 200, top)).expect("checks");
        assert_eq!(check.gouge_area, 0.0);
        assert!((check.left_depth - 6.0).abs() < 1e-3);
        // The wrong number of heights is refused.
        assert!(fresh.check(200, &[Some(1.0)]).is_err());
    }

    #[test]
    fn posted_contour_pocket_adaptive_and_drilling_cut_cleanly() {
        use crate::operation::{Adaptive, Contour, Drill, Pocket};
        use crate::post::{PostInput, PostOperation, grbl};
        use crate::profile::{Hole, Profile, Vertex};
        use crate::toolpath::{adaptive, contour, drill, pocket};
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64, z: f64| {
            let v = |x, y| Vertex { x, y, bulge: 0.0 };
            Profile { z, vertices: vec![v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1)] }
        };
        let kit = Library::starter().tools;
        let small = kit.first().cloned().expect("3.175 mm end mill");
        let six = kit.iter().find(|t| t.diameter == 6.0).cloned().expect("6 mm end mill");
        let twist = kit.iter().find(|t| matches!(t.shape, Shape::Drill { .. })).cloned().expect("drill");
        // Stock 70 × 50 × 10, top at z 10.
        let stock = Bounds { min: [0.0, 0.0, 0.0], max: [70.0, 50.0, 10.0] };
        let top = 10.0;
        let paths = [
            pocket(&rect(8.0, 8.0, 28.0, 28.0, 6.0), &[], &Pocket::default(), &small, top).expect("pocket"),
            adaptive(&rect(34.0, 6.0, 62.0, 30.0, 4.0), &[], &Adaptive::default(), &six, top).expect("adaptive"),
            drill(&[Hole { x: 18.0, y: 40.0, radius: 2.5, top, bottom: 3.0 }], &Drill::default(), &small, top).expect("bore"),
            drill(&[Hole { x: 45.0, y: 41.0, radius: twist.diameter / 2.0, top, bottom: 5.0 }], &Drill::default(), &twist, top).expect("drill"),
            contour(&rect(4.0, 4.0, 66.0, 46.0, 2.0), &Contour::default(), &six, top).expect("contour"),
        ];
        let tools = [&small, &six, &small, &twist, &six];
        let ops: Vec<PostOperation> =
            paths.iter().zip(tools).enumerate().map(|(i, (path, tool))| PostOperation { name: ["a", "b", "c", "d", "e"][i], tool, path }).collect();
        let program = grbl(&PostInput {
            title: "test",
            zero_notes: &[],
            origin: [0.0, 0.0, top],
            turn: crate::Turn::XPlus,
            work_offset: 54,
            safe_z: top + 5.0,
            operations: &ops,
        })
        .expect("posts");
        assert!(program.moves.iter().any(|(op, _)| *op == 4), "every operation's motions are recorded");
        let mut sim = Simulation::new(&stock, &tools, &program.moves, 0).expect("simulates");
        sim.run_to(f64::INFINITY);
        let (warnings, count) = sim.warnings();
        assert_eq!(count, 0, "{warnings:?}");
        let at = |x, y| height(&sim, x, y);
        assert!((at(18.0, 18.0) - 6.0).abs() < 1e-3, "pocket floor {}", at(18.0, 18.0));
        assert!((at(48.0, 18.0) - 4.0).abs() < 1e-3, "adaptive floor {}", at(48.0, 18.0));
        assert!((at(18.0 + 1.8, 40.0) - 3.0).abs() < 1e-3, "bored hole floor {}", at(19.8, 40.0));
        // The drill point is a cone: the nearest column centre is up to half a cell off its tip.
        assert!(at(45.0, 41.0) < 5.0 + sim.cell(), "drilled hole {}", at(45.0, 41.0));
        assert!((at(2.0, 25.0) - 2.0).abs() < 1e-3, "outside the contour {}", at(2.0, 25.0));
        assert!((at(31.0, 40.0) - top).abs() < 1e-3, "between the cuts, untouched");
        // The posted time and the simulated time agree with the toolpaths' own estimates,
        // give or take the moves the post adds between operations.
        let estimate: f64 = paths.iter().map(|p| p.minutes).sum();
        assert!((sim.total_minutes() - estimate).abs() < 0.1 * estimate, "{} vs {estimate}", sim.total_minutes());
    }

    #[test]
    fn hostile_input_is_refused_not_panicked_on() {
        let t = tool(Shape::FlatEndMill, 6.0, 20.0);
        let good = groove(7.0);
        assert!(Simulation::new(&Bounds { min: [0.0; 3], max: [0.0, 10.0, 5.0] }, &[&t], &good, 0).is_err());
        assert!(Simulation::new(&stock(), &[&t], &[], 0).is_err());
        assert!(Simulation::new(&stock(), &[], &good, 0).is_err(), "a move with no tool");
        assert!(Simulation::new(&stock(), &[&t], &[rapid([0.0; 3]), feed([f64::NAN, 0.0, 0.0])], 0).is_err());
        assert!(Simulation::new(&stock(), &[&t], &[rapid([0.0; 3]), (0, Move::Line { to: [1.0, 1.0, 1.0], feed: 0.0 })], 0).is_err());
        let mut bad = t.clone();
        bad.diameter = f64::NAN;
        assert!(Simulation::new(&stock(), &[&bad], &good, 0).is_err());
        // Far outside the stock, and silly times, are harmless.
        let mut sim = Simulation::new(&stock(), &[&t], &[rapid([-500.0, -500.0, 5.0]), feed([900.0, 900.0, -50.0])], usize::MAX).expect("simulates");
        for m in [f64::NAN, -1.0, f64::INFINITY, 1e300] {
            sim.run_to(m);
        }
        assert!(sim.heights(0).z.iter().all(|z| z.is_finite()));
    }
}
