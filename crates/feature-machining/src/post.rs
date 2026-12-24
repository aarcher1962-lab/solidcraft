//! The GRBL 1.1f post: a setup's toolpaths as G-code, in the setup's work coordinates.
//!
//! GRBL 1.1f facts this respects:
//! - No tool changer and no `M6`: a change of tool stops the spindle, lifts, and pauses (`M0`)
//!   with a comment saying which tool to fit; the operator fits it, zeroes Z again and resumes.
//! - No canned cycles (`G81`–`G89`): every move is spelled out.
//! - `G2`/`G3` arcs with `I`/`J` offsets from the arc's start (GRBL's default `G91.1`). GRBL
//!   refuses an arc whose two radii differ by more than 0.005 mm, and reads an arc that ends where
//!   it starts as a whole circle, so a short or doubtful arc is written as a straight cut instead.
//! - Lines are kept short (GRBL's line buffer is 80 characters); comments are plain ASCII without
//!   brackets.
//!
//! The program ends parked: the spindle off, Z up to machine zero, then X and Y to machine zero
//! (`G53`, so it doesn't depend on the work zero). It parks there for a change of cutter too.
//! Machine zero is only where it should be on a homed machine, which the program's heading says.
//!
//! Rapid moves never cross the stock low: a rapid that climbs moves Z first, one that descends
//! moves Z last, and the program lifts to the safe height before its first sideways move.

use cad_geom::det::hypot;

use crate::setup::{Turn, to_design, to_work};
use crate::toolpath::{Move, Toolpath};
use crate::tools::Tool;
use crate::{MachiningError, Result};

/// Longest comment text written (characters), so every line fits GRBL's 80-character buffer.
const COMMENT_CHARS: usize = 70;

/// Arcs whose start and end radii differ by more than this (mm) are written as lines.
const ARC_RADIUS_SLACK: f64 = 0.002;

/// Arcs shorter than this chord (mm) are written as lines: GRBL would read one that ends where it
/// starts (after rounding) as a whole circle.
const MIN_ARC_CHORD: f64 = 0.01;

/// Seconds the spindle is given to reach speed before the first cut.
const SPIN_UP_SECONDS: f64 = 3.0;

/// One operation for the post.
#[derive(Debug, Clone, Copy)]
pub struct PostOperation<'a> {
    pub name: &'a str,
    pub tool: &'a Tool,
    pub path: &'a Toolpath,
}

/// What the post writes for one setup.
#[derive(Debug, Clone)]
pub struct PostInput<'a> {
    /// The program's title, as a comment (for example the design and setup names).
    pub title: &'a str,
    /// Lines describing the work zero, written as comments for the operator.
    pub zero_notes: &'a [String],
    /// The work zero in the setup's own coordinates.
    pub origin: [f64; 3],
    /// The way the machine's X axis runs.
    pub turn: Turn,
    /// The work offset the zero is kept in: 54 to 59, for G54 to G59.
    pub work_offset: u8,
    /// The height every rapid sideways move between operations is made at (design Z).
    pub safe_z: f64,
    pub operations: &'a [PostOperation<'a>],
}

/// The posted program.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub text: String,
    /// G-code lines, comments included.
    pub lines: usize,
    /// Tool changes the operator makes (pauses), not counting the first tool.
    pub tool_changes: usize,
    /// Every motion the program makes, in the setup's own coordinates, with the index of the operation
    /// it belongs to: what the simulation replays, so it shows the program as written.
    pub moves: Vec<(usize, Move)>,
}

/// A number as G-code writes it: three decimals, trailing zeros dropped, never `-0`.
pub fn number(v: f64) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".to_string() } else { s.to_string() }
}

/// A comment GRBL reads safely: plain ASCII, no brackets, at most [`COMMENT_CHARS`] characters.
pub fn comment(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { ' ' })
        .filter(|c| !matches!(c, '(' | ')' | ';' | '%'))
        .take(COMMENT_CHARS)
        .collect();
    format!("({})", clean.trim())
}

/// The same cutter: a change of feeds alone needs no pause.
fn same_cutter(a: &Tool, b: &Tool) -> bool {
    a.id == b.id && a.diameter == b.diameter && a.shape == b.shape
}

/// Writes the program, tracking where the tip is so only changed words are written.
struct Writer {
    out: Vec<String>,
    origin: [f64; 3],
    turn: Turn,
    /// The height sideways rapids are made at (work coordinates).
    safe: f64,
    /// The tip's position in work coordinates, once known; NaN on an axis that isn't (parked at
    /// machine zero, which the work zero says nothing about).
    at: Option<[f64; 3]>,
    feed: Option<f64>,
    /// The operation being written, and every motion so far (the setup's own coordinates).
    operation: usize,
    moves: Vec<(usize, Move)>,
}

impl Writer {
    fn line(&mut self, text: String) {
        self.out.push(text);
    }

    /// `G0`/`G1` to `to` (work coordinates), writing only the axes that change.
    fn straight(&mut self, g: &str, to: [f64; 3], feed: Option<f64>) {
        let mut words = vec![g.to_string()];
        for (axis, (i, v)) in ['X', 'Y', 'Z'].iter().zip(to.iter().enumerate()) {
            let changed = self.at.is_none_or(|at| number(at[i]) != number(*v));
            if changed {
                words.push(format!("{axis}{}", number(*v)));
            }
        }
        if words.len() == 1 {
            return;
        }
        self.add_feed(&mut words, feed);
        self.line(words.join(" "));
        self.at = Some(to);
        let design = self.to_design(to);
        let motion = match (g, self.feed) {
            ("G1", Some(feed)) => Move::Line { to: design, feed },
            _ => Move::Rapid { to: design },
        };
        self.moves.push((self.operation, motion));
    }

    /// A work-coordinate point back in the setup's own coordinates.
    fn to_design(&self, p: [f64; 3]) -> [f64; 3] {
        to_design(p, self.origin, self.turn)
    }

    fn add_feed(&mut self, words: &mut Vec<String>, feed: Option<f64>) {
        if let Some(f) = feed
            && self.feed.is_none_or(|old| number(old) != number(f))
        {
            words.push(format!("F{}", number(f)));
            self.feed = Some(f);
        }
    }

    /// A rapid that never drags the cutter low across the work: climb first, descend last.
    fn rapid(&mut self, to: [f64; 3]) {
        match self.at {
            None => {
                self.straight("G0", [to[0], to[1], to[2]], None);
            }
            // Parked above everything: across first, then down.
            Some(at) if at[2].is_nan() => {
                self.line(format!("G0 X{} Y{}", number(to[0]), number(to[1])));
                let over = self.to_design([to[0], to[1], self.safe.max(to[2])]);
                self.moves.push((self.operation, Move::Rapid { to: over }));
                self.at = Some([to[0], to[1], f64::NAN]);
                self.straight("G0", to, None);
            }
            Some(at) if to[2] > at[2] => {
                self.straight("G0", [at[0], at[1], to[2]], None);
                self.straight("G0", to, None);
            }
            Some(at) => {
                self.straight("G0", [to[0], to[1], at[2]], None);
                self.straight("G0", to, None);
            }
        }
    }

    /// `G2`/`G3` about `centre` (the setup's own XY), or a straight cut when the arc is doubtful.
    fn arc(&mut self, to: [f64; 3], centre: [f64; 2], anticlockwise: bool, feed: f64) {
        let design_centre = centre;
        // A quarter turn keeps the arc's sense.
        let [x, y, _] = to_work([centre[0], centre[1], 0.0], self.origin, self.turn);
        let centre = [x, y];
        let Some(from) = self.at else {
            self.straight("G1", to, Some(feed));
            return;
        };
        let r0 = hypot(from[0] - centre[0], from[1] - centre[1]);
        let r1 = hypot(to[0] - centre[0], to[1] - centre[1]);
        let chord = hypot(to[0] - from[0], to[1] - from[1]);
        let same_end = number(from[0]) == number(to[0]) && number(from[1]) == number(to[1]);
        if !(r0.is_finite() && r1.is_finite()) || (r0 - r1).abs() > ARC_RADIUS_SLACK || chord < MIN_ARC_CHORD || same_end {
            self.straight("G1", to, Some(feed));
            return;
        }
        let mut words = vec![if anticlockwise { "G3" } else { "G2" }.to_string()];
        words.push(format!("X{}", number(to[0])));
        words.push(format!("Y{}", number(to[1])));
        if number(from[2]) != number(to[2]) {
            words.push(format!("Z{}", number(to[2])));
        }
        words.push(format!("I{}", number(centre[0] - from[0])));
        words.push(format!("J{}", number(centre[1] - from[1])));
        self.add_feed(&mut words, Some(feed));
        self.line(words.join(" "));
        self.at = Some(to);
        let design = self.to_design(to);
        self.moves.push((self.operation, Move::Arc { to: design, centre: design_centre, anticlockwise, feed }));
    }
}

/// Posts `input` for GRBL 1.1f. Refuses a program with nothing to cut or with unusable numbers.
pub fn grbl(input: &PostInput) -> Result<Program> {
    if input.operations.is_empty() {
        return Err(MachiningError::Invalid("the setup has no operations to post".into()));
    }
    let finite = |p: [f64; 3]| p.iter().all(|v| v.is_finite() && v.abs() <= 100_000.0);
    if !finite(input.origin) || !(input.safe_z.is_finite() && input.safe_z.abs() <= 100_000.0) {
        return Err(MachiningError::Invalid("the work zero or safe height is not a usable number".into()));
    }
    if !(54..=59).contains(&input.work_offset) {
        return Err(MachiningError::Invalid("GRBL's work offsets are G54 to G59".into()));
    }
    for op in input.operations {
        if op.path.moves.is_empty() {
            return Err(MachiningError::Invalid(format!("{} has no moves", op.name)));
        }
        if !op.path.moves.iter().all(|m| finite(m.to())) {
            return Err(MachiningError::Invalid(format!("{} has a move that is not a usable number", op.name)));
        }
        let rpm = op.tool.cutting.spindle_rpm;
        if !(rpm.is_finite() && rpm > 0.0 && rpm <= 100_000.0) {
            return Err(MachiningError::Invalid(format!("{}'s tool has no usable spindle speed", op.name)));
        }
    }

    let (origin, turn) = (input.origin, input.turn);
    let safe = input.safe_z - origin[2];
    let mut w = Writer { out: Vec::new(), origin, turn, safe, at: None, feed: None, operation: 0, moves: Vec::new() };
    w.line(comment(&format!("SolidCraft for GRBL 1.1f: {}", input.title)));
    for note in input.zero_notes {
        w.line(comment(note));
    }
    w.line(comment("Units mm. Check the work zero and the clamps before running."));
    w.line(comment("Home the machine first: it parks at machine zero, X0 Y0 Z0"));
    w.line("G21 G90 G17 G94".into());
    w.line(format!("G{}", input.work_offset));
    w.line(format!("G0 Z{}", number(safe)));
    // Z is known from here; X and Y are wherever the operator left them (NaN never equals a
    // written value, so the first sideways move writes both, at the safe height).
    w.at = Some([f64::NAN, f64::NAN, safe]);

    let mut previous: Option<&Tool> = None;
    let mut speed: Option<f64> = None;
    let mut tool_changes = 0;
    for (index, op) in input.operations.iter().enumerate() {
        w.operation = index;
        let tool = op.tool;
        w.line(comment(&format!("{}: {}", op.name, tool.name)));
        if let Some(before) = previous
            && !same_cutter(before, tool)
        {
            tool_changes += 1;
            w.park();
            w.line(comment(&format!("Change tool: fit {}", tool.name)));
            w.line(comment("then zero Z on the stock again and resume"));
            w.line("M0".into());
            // Zeroing Z left the new cutter on the stock: up again before anything moves.
            w.line("G53 G0 Z0".into());
            speed = None;
        }
        let rpm = tool.cutting.spindle_rpm.round();
        if speed != Some(rpm) {
            w.line(format!("M3 S{}", number(rpm)));
            w.line(format!("G4 P{}", number(SPIN_UP_SECONDS)));
            speed = Some(rpm);
        }
        for m in &op.path.moves {
            match *m {
                Move::Rapid { to } => w.rapid(to_work(to, origin, turn)),
                Move::Line { to, feed } => w.straight("G1", to_work(to, origin, turn), Some(feed)),
                Move::Arc { to, centre, anticlockwise, feed } => w.arc(to_work(to, origin, turn), centre, anticlockwise, feed),
            }
        }
        w.rapid_up_to(safe);
        previous = Some(tool);
    }
    w.park();
    w.line("M30".into());
    let lines = w.out.len();
    let mut text = w.out.join("\n");
    text.push('\n');
    Ok(Program { text, lines, tool_changes, moves: w.moves })
}

impl Writer {
    /// Stops the spindle, lifts to the machine's own zero, then goes to its X and Y zero.
    fn park(&mut self) {
        self.line("M5".into());
        self.line("G53 G0 Z0".into());
        self.line("G53 G0 X0 Y0".into());
        self.at = Some([f64::NAN; 3]);
    }

    /// Straight up to `z` (work coordinates) when below it.
    fn rapid_up_to(&mut self, z: f64) {
        match self.at {
            Some(at) if at[2] < z => self.straight("G0", [at[0], at[1], z], None),
            Some(_) => {}
            None => {
                self.line(format!("G0 Z{}", number(z)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::Contour;
    use crate::profile::{Profile, Vertex};
    use crate::toolpath::contour;
    use crate::tools::Library;

    fn tool(index: usize) -> Tool {
        Library::starter().tools.get(index).cloned().expect("starter tool")
    }

    fn square() -> Profile {
        let v = |x: f64, y: f64| Vertex { x, y, bulge: 0.0 };
        Profile { z: 0.0, vertices: vec![v(10.0, 10.0), v(60.0, 10.0), v(60.0, 40.0), v(10.0, 40.0)] }
    }

    fn post(ops: &[PostOperation]) -> Program {
        let notes = vec!["Zero: front left corner, stock top".to_string()];
        let input = PostInput {
            title: "plate (Setup 1)",
            zero_notes: &notes,
            origin: [8.0, 8.0, 5.0],
            turn: Turn::XPlus,
            work_offset: 54,
            safe_z: 10.0,
            operations: ops,
        };
        grbl(&input).expect("posts")
    }

    /// Every line's words, split.
    fn words(line: &str) -> Vec<&str> {
        line.split_whitespace().collect()
    }

    /// The value of `axis` in a line, if written.
    fn value(line: &str, axis: char) -> Option<f64> {
        words(line).iter().find_map(|w| w.strip_prefix(axis).and_then(|v| v.parse().ok()))
    }

    #[test]
    fn numbers_and_comments_are_safe_for_grbl() {
        assert_eq!(number(1.0), "1");
        assert_eq!(number(-0.0001), "0");
        assert_eq!(number(12.34567), "12.346");
        assert_eq!(number(-3.5), "-3.5");
        assert_eq!(comment("Ø6 (long) cutter; 100%"), "(6 long cutter 100)");
        assert!(comment(&"x".repeat(500)).len() <= COMMENT_CHARS + 2);
    }

    #[test]
    fn a_contour_posts_in_work_coordinates_with_grbl_words_only() {
        let t = tool(0);
        let c = Contour::default();
        let path = contour(&square(), &c, &t, 5.0).expect("path");
        let program = post(&[PostOperation { name: "Contour 1", tool: &t, path: &path }]);
        let text = &program.text;
        assert!(text.starts_with("(SolidCraft for GRBL 1.1f: plate Setup 1)\n"), "{text}");
        for banned in ["M6", "G81", "G82", "G83", "G41", "G42", "G43", "T1"] {
            assert!(!words_in(text).contains(&banned), "{banned} in\n{text}");
        }
        assert!(text.contains("G21 G90 G17 G94\nG54\nG0 Z5\n"), "safe height first: {text}");
        assert!(text.contains(&format!("M3 S{}", number(t.cutting.spindle_rpm))));
        assert!(text.trim_end().ends_with("M5\nG53 G0 Z0\nG53 G0 X0 Y0\nM30"));
        assert!(text.lines().all(|l| l.len() <= 80), "a line too long for GRBL");

        // The deepest cut is the face's height in work coordinates (face 0, zero at 5).
        let lowest = text.lines().filter(|l| l.starts_with("G1")).filter_map(|l| value(l, 'Z')).fold(f64::INFINITY, f64::min);
        assert!((lowest - -5.0).abs() < 1e-9, "lowest Z {lowest}");
        // One radius outside the square, shifted by the work zero: X from 2 - r to 52 + r.
        let r = t.diameter / 2.0;
        let xs: Vec<f64> = text.lines().filter(|l| matches!(words(l).first(), Some(&"G1" | &"G2" | &"G3"))).filter_map(|l| value(l, 'X')).collect();
        let (lo, hi) = xs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(*x), b.max(*x)));
        assert!((lo - (2.0 - r)).abs() < 1e-3 && (hi - (52.0 + r)).abs() < 1e-3, "x {lo}..{hi}");
    }

    fn words_in(text: &str) -> Vec<&str> {
        text.lines().filter(|l| !l.starts_with('(')).flat_map(|l| l.split_whitespace()).collect()
    }

    #[test]
    fn arcs_have_offsets_from_their_start_and_matching_radii() {
        let t = tool(0);
        let path = contour(&square(), &Contour::default(), &t, 5.0).expect("path");
        let program = post(&[PostOperation { name: "Contour 1", tool: &t, path: &path }]);
        let r = t.diameter / 2.0;
        let mut at = [0.0_f64; 2];
        let mut arcs = 0;
        for line in program.text.lines().filter(|l| !l.starts_with('(')) {
            let next = [value(line, 'X').unwrap_or(at[0]), value(line, 'Y').unwrap_or(at[1])];
            let g = words(line).first().copied();
            if g == Some("G2") || g == Some("G3") {
                arcs += 1;
                let (i, j) = (value(line, 'I').expect("I"), value(line, 'J').expect("J"));
                let centre = [at[0] + i, at[1] + j];
                let r0 = hypot(i, j);
                let r1 = hypot(next[0] - centre[0], next[1] - centre[1]);
                assert!((r0 - r).abs() < 2e-3 && (r1 - r).abs() < 2e-3, "{line}: radii {r0} {r1}");
                assert_eq!(g, Some("G2"), "climb outside cuts clockwise: {line}");
            }
            at = next;
        }
        assert_eq!(arcs % 4, 0, "four rounded corners a pass");
        assert!(arcs >= 4);
    }

    #[test]
    fn rapids_climb_before_moving_and_descend_after() {
        let t = tool(0);
        let path = contour(&square(), &Contour::default(), &t, 5.0).expect("path");
        let program = post(&[PostOperation { name: "Contour 1", tool: &t, path: &path }]);
        let mut z = f64::NAN;
        for line in program.text.lines().filter(|l| l.starts_with("G0")) {
            let moves_xy = value(line, 'X').is_some() || value(line, 'Y').is_some();
            if let Some(next) = value(line, 'Z') {
                assert!(!moves_xy, "a rapid moving sideways and in Z together: {line}");
                z = next;
            }
            if moves_xy {
                assert!(z >= 0.0, "a sideways rapid at Z {z}, below the stock top: {line}");
            }
        }
    }

    #[test]
    fn a_new_cutter_pauses_for_the_operator_and_new_speeds_do_not() {
        let small = tool(0);
        let big = tool(1);
        let mut faster = small.clone();
        faster.cutting.spindle_rpm += 1000.0;
        let a = contour(&square(), &Contour::default(), &small, 5.0).expect("a");
        let b = contour(&square(), &Contour::default(), &faster, 5.0).expect("b");
        let c = contour(&square(), &Contour::default(), &big, 5.0).expect("c");
        let program = post(&[
            PostOperation { name: "Contour 1", tool: &small, path: &a },
            PostOperation { name: "Contour 2", tool: &faster, path: &b },
            PostOperation { name: "Contour 3", tool: &big, path: &c },
        ]);
        assert_eq!(program.tool_changes, 1);
        assert_eq!(program.text.matches("\nM0\n").count(), 1);
        assert_eq!(program.text.matches("M3 S").count(), 3, "each new speed is set");
        let pause = program.text.find("\nM0\n").expect("pause");
        let before = &program.text[..pause];
        assert!(before.contains("Change tool: fit 6 mm"), "{before}");
        assert!(before.rfind("M5").is_some_and(|m| m > before.rfind("G1").unwrap_or(0)), "spindle stops before the pause");
        // Parked for the change, and lifted again before the new cutter goes anywhere.
        assert!(before.contains("M5\nG53 G0 Z0\nG53 G0 X0 Y0\n(Change tool"), "{before}");
        let after: Vec<&str> = program.text[pause..].trim_start().lines().collect();
        assert_eq!(after[1], "G53 G0 Z0", "{after:?}");
        assert!(after[4].starts_with("G0 X") && after[4].contains(" Y") && !after[4].contains('Z'), "across while still up: {after:?}");
        assert!(after[5].starts_with("G0 Z"), "then down: {after:?}");
        assert!(program.moves.iter().all(|(_, m)| m.to().iter().all(|v| v.is_finite())));
        assert!(program.text.contains("(Home the machine first"));
    }

    #[test]
    fn nothing_to_post_or_bad_numbers_are_refused() {
        let notes: Vec<String> = Vec::new();
        let input = PostInput { title: "x", zero_notes: &notes, origin: [0.0; 3], turn: Turn::XPlus, work_offset: 54, safe_z: 5.0, operations: &[] };
        assert!(grbl(&input).is_err());
        let t = tool(0);
        let path = Toolpath { moves: vec![Move::Line { to: [f64::NAN, 0.0, 0.0], feed: 100.0 }], ..Toolpath::default() };
        let ops = [PostOperation { name: "Bad", tool: &t, path: &path }];
        assert!(grbl(&PostInput { operations: &ops, ..input.clone() }).is_err());
        let empty = Toolpath::default();
        let ops = [PostOperation { name: "Empty", tool: &t, path: &empty }];
        assert!(grbl(&PostInput { operations: &ops, ..input.clone() }).is_err());
        let ok = contour(&square(), &Contour::default(), &t, 5.0).expect("path");
        let ops = [PostOperation { name: "Fine", tool: &t, path: &ok }];
        assert!(grbl(&PostInput { origin: [f64::INFINITY, 0.0, 0.0], operations: &ops, ..input }).is_err());
    }

    #[test]
    fn a_doubtful_arc_is_written_as_a_line() {
        let t = tool(0);
        // An arc whose end is off its circle by 0.1 mm, and one that ends where it starts.
        let path = Toolpath {
            moves: vec![
                Move::Rapid { to: [10.0, 0.0, 1.0] },
                Move::Line { to: [10.0, 0.0, -1.0], feed: 100.0 },
                Move::Arc { to: [0.0, 10.1, -1.0], centre: [0.0, 0.0], anticlockwise: true, feed: 500.0 },
                Move::Arc { to: [0.0, 10.1, -1.0], centre: [0.0, 0.0], anticlockwise: true, feed: 500.0 },
            ],
            ..Toolpath::default()
        };
        let notes: Vec<String> = Vec::new();
        let ops = [PostOperation { name: "Odd", tool: &t, path: &path }];
        let program =
            grbl(&PostInput { title: "x", zero_notes: &notes, origin: [0.0; 3], turn: Turn::XPlus, work_offset: 54, safe_z: 5.0, operations: &ops })
                .expect("posts");
        assert!(!words_in(&program.text).iter().any(|w| *w == "G2" || *w == "G3"), "{}", program.text);
        assert!(program.text.contains("G1 X0 Y10.1 F500"), "{}", program.text);
    }

    #[test]
    fn a_turned_setup_posts_the_same_cut_along_the_machines_axes() {
        let t = tool(0);
        let path = Toolpath {
            moves: vec![
                Move::Rapid { to: [30.0, 0.0, 5.0] },
                Move::Line { to: [30.0, 0.0, -1.0], feed: 100.0 },
                Move::Line { to: [30.0, 10.0, -1.0], feed: 500.0 },
                Move::Arc { to: [20.0, 20.0, -1.0], centre: [20.0, 10.0], anticlockwise: true, feed: 500.0 },
            ],
            ..Toolpath::default()
        };
        let ops = [PostOperation { name: "cut", tool: &t, path: &path }];
        let input =
            PostInput { title: "x", zero_notes: &[], origin: [30.0, 0.0, 0.0], turn: Turn::YPlus, work_offset: 56, safe_z: 5.0, operations: &ops };
        let program = grbl(&input).expect("posts");
        assert!(program.text.contains("\nG56\n"), "{}", program.text);
        assert!(program.text.contains("G1 X10 F500\nG3 X20 Y10 I0 J10\n"), "{}", program.text);
        // What the simulation replays is still where the design is.
        assert!(
            matches!(program.moves.iter().rev().find(|(_, m)| matches!(m, Move::Arc { .. })), Some((_, Move::Arc { to, centre, .. })) if *to == [20.0, 20.0, -1.0] && *centre == [20.0, 10.0])
        );
        assert!(grbl(&PostInput { work_offset: 60, ..input }).is_err());
    }
}
