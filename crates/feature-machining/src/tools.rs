//! The tool library: the cutters on the shelf, with starting feeds and speeds.
//!
//! The library is one JSON file per user (the engine decides where). Operations copy the tool
//! they use into the project, so editing the library never changes a saved toolpath.

use serde::{Deserialize, Serialize};

use crate::{MachiningError, Result};

/// The library format this build writes. 2: tools say their units and shank; thread mills. 3: a
/// tool's units are what its sizes are shown in, and agree with a size in its name.
pub const LIBRARY_FORMAT: u32 = 3;
/// Most tools one library holds.
pub const MAX_TOOLS: usize = 500;
/// Largest library file read (bytes).
pub const MAX_LIBRARY_BYTES: usize = 4 * 1024 * 1024;
/// Longest tool name, in characters.
pub const MAX_TOOL_NAME: usize = 120;

/// The cutting end of a tool.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Shape {
    /// Square end: contours, pockets, adaptive clearing.
    FlatEndMill,
    /// Round end: 3D finishing and fillets.
    BallEndMill,
    /// Pointed: engraving and chamfers. `tip_angle` is the included angle (degrees), and
    /// `tip_diameter` the flat at its point (mm, 0 for a sharp point).
    VBit { tip_angle: f64, tip_diameter: f64 },
    /// A twist drill; `point_angle` is its included angle (degrees, 118 or 135 usually).
    Drill { point_angle: f64 },
    /// Threads: teeth of included angle `tooth_angle` (degrees) standing out round a neck of
    /// `neck_diameter` (mm). `flute_length` is how far down it reaches.
    ThreadMill { tooth_angle: f64, neck_diameter: f64 },
}

impl Shape {
    /// Where tools of this shape come in a list.
    fn order(&self) -> u8 {
        match self {
            Shape::FlatEndMill => 0,
            Shape::BallEndMill => 1,
            Shape::VBit { .. } => 2,
            Shape::Drill { .. } => 3,
            Shape::ThreadMill { .. } => 4,
        }
    }
}

/// The system a tool's size is given in. Sizes are kept in millimetres either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    Metric,
    Imperial,
}

impl Units {
    /// The system a diameter (mm) looks to be from: imperial when it is a whole number of 64ths of
    /// an inch and not of half millimetres.
    pub fn of_diameter(diameter: f64) -> Units {
        let whole = |v: f64, slack: f64| (v - v.round()).abs() <= slack;
        let sixty_fourths = diameter / 25.4 * 64.0;
        if whole(sixty_fourths, 0.02) && !whole(diameter * 2.0, 0.002) { Units::Imperial } else { Units::Metric }
    }
}

/// Starting feeds and speeds for a tool. Operations copy them and can change them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cutting {
    /// Spindle speed (rev/min).
    pub spindle_rpm: f64,
    /// Cutting feed (mm/min).
    pub feed: f64,
    /// Plunge and ramp feed (mm/min).
    pub plunge_feed: f64,
    /// Depth taken in one pass (mm).
    pub stepdown: f64,
    /// Sideways step between passes, as a share of the diameter (0.01 to 1).
    pub stepover: f64,
}

/// One tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub id: u32,
    pub name: String,
    pub shape: Shape,
    /// Cutting diameter (mm).
    pub diameter: f64,
    /// Number of flutes.
    pub flutes: u32,
    /// Length of the cutting part (mm): the deepest it can cut.
    pub flute_length: f64,
    /// Length out of the collet (mm).
    pub stickout: f64,
    pub cutting: Cutting,
    /// The system its size is given in; missing in older files, which go by the diameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Units>,
    /// The plain part held in the collet (mm); 0 when not known, taken as the cutting diameter.
    #[serde(default)]
    pub shank_diameter: f64,
}

/// A number in a range, or a refusal naming it.
fn within(what: &str, v: f64, lo: f64, hi: f64) -> Result<()> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(MachiningError::Invalid(format!("{what} must be between {lo} and {hi} (got {v})")))
    }
}

impl Tool {
    /// Refuses a tool that could not cut: sizes, flutes, angles and feeds out of range or not
    /// consistent with each other.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(MachiningError::Invalid("a tool needs a name".into()));
        }
        within("the diameter (mm)", self.diameter, 0.1, 50.0)?;
        if !(1..=12).contains(&self.flutes) {
            return Err(MachiningError::Invalid(format!("flutes must be between 1 and 12 (got {})", self.flutes)));
        }
        within("the flute length (mm)", self.flute_length, 0.1, 200.0)?;
        within("the stickout (mm)", self.stickout, 0.1, 300.0)?;
        if self.stickout < self.flute_length {
            return Err(MachiningError::Invalid("the stickout can't be shorter than the flute length".into()));
        }
        match self.shape {
            Shape::VBit { tip_angle, tip_diameter } => {
                within("the V-bit angle (degrees)", tip_angle, 10.0, 170.0)?;
                within("the tip diameter (mm)", tip_diameter, 0.0, self.diameter)?;
                if tip_diameter >= self.diameter {
                    return Err(MachiningError::Invalid("the tip diameter must be smaller than the diameter".into()));
                }
            }
            Shape::Drill { point_angle } => within("the drill point angle (degrees)", point_angle, 60.0, 180.0)?,
            Shape::ThreadMill { tooth_angle, neck_diameter } => {
                within("the tooth angle (degrees)", tooth_angle, 20.0, 120.0)?;
                within("the neck diameter (mm)", neck_diameter, 0.05, self.diameter)?;
                if neck_diameter >= self.diameter {
                    return Err(MachiningError::Invalid("the neck must be narrower than the teeth".into()));
                }
            }
            Shape::FlatEndMill | Shape::BallEndMill => {}
        }
        within("the shank diameter (mm; 0 when not known)", self.shank_diameter, 0.0, 50.0)?;
        let c = &self.cutting;
        within("the spindle speed (rpm)", c.spindle_rpm, 1.0, 60_000.0)?;
        within("the feed (mm/min)", c.feed, 1.0, 20_000.0)?;
        within("the plunge feed (mm/min)", c.plunge_feed, 1.0, 20_000.0)?;
        within("the stepdown (mm)", c.stepdown, 0.01, self.flute_length)?;
        within("the stepover (share of the diameter)", c.stepover, 0.01, 1.0)?;
        Ok(())
    }

    /// The chip load (mm per tooth) its feeds give: feed ÷ (rpm × flutes).
    pub fn chip_load(&self) -> f64 {
        let c = &self.cutting;
        let per_rev = c.spindle_rpm * f64::from(self.flutes.max(1));
        if per_rev > 0.0 { c.feed / per_rev } else { 0.0 }
    }

    /// The sideways step (mm).
    pub fn stepover_mm(&self) -> f64 {
        self.cutting.stepover * self.diameter
    }

    /// For libraries older than format 3, whose units were worked out from the diameter alone: a tool
    /// whose name gives its diameter is in the system the name uses. The first starter kit called its
    /// 1/8 in cutters "3.175 mm"; those get their usual name.
    fn agree_with_name(&mut self) {
        if (self.diameter - 3.175).abs() < 1e-9
            && let Some(rest) = self.name.strip_prefix("3.175 mm ")
            && ["flat end mill", "ball end mill", "single-flute end mill (plastic, aluminium)"].contains(&rest)
        {
            self.name = format!("1/8 in {rest}");
        }
        if let Some(units) = size_in_name(&self.name, self.diameter) {
            self.units = Some(units);
        }
    }

    /// The system its size is given in.
    pub fn units(&self) -> Units {
        self.units.unwrap_or_else(|| Units::of_diameter(self.diameter))
    }

    /// The plain part's diameter (mm).
    pub fn shank(&self) -> f64 {
        if self.shank_diameter > 0.0 { self.shank_diameter } else { self.diameter }
    }

    /// The order tools are listed in: by shape, then size, then name.
    pub fn list_order(&self, other: &Tool) -> std::cmp::Ordering {
        let angle = |t: &Tool| match t.shape {
            Shape::VBit { tip_angle, .. } => tip_angle,
            _ => 0.0,
        };
        (self.shape.order().cmp(&other.shape.order()))
            .then(self.diameter.total_cmp(&other.diameter))
            .then(angle(self).total_cmp(&angle(other)))
            .then_with(|| self.name.cmp(&other.name))
            .then(self.id.cmp(&other.id))
    }

    /// The tool of `tools` most like this one: the same shape when there is one, the nearest size.
    pub fn nearest<'a>(&self, tools: impl IntoIterator<Item = &'a Tool>) -> Option<&'a Tool> {
        let unlike = |t: &Tool| (t.shape.order() != self.shape.order(), (t.diameter - self.diameter).abs());
        tools.into_iter().min_by(|a, b| {
            let (a, b) = (unlike(a), unlike(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        })
    }

    /// A new tool of `shape` and `units`, its lengths round numbers of that system.
    pub fn new(shape: Shape, units: Units) -> Tool {
        let mut t = Tool::sized(shape, units);
        if units == Units::Imperial {
            let sixteenths = |mm: f64| (mm / 25.4 * 16.0).ceil() / 16.0 * 25.4;
            t.flute_length = sixteenths(t.flute_length);
            t.stickout = sixteenths(t.stickout);
        }
        t
    }

    /// [`Tool::template`] in the usual size of `units`.
    fn sized(shape: Shape, units: Units) -> Tool {
        let t = Tool::template(shape);
        if t.units() == units {
            return t;
        }
        // The other system's nearest usual size.
        let (diameter, size) = match (shape, units) {
            (Shape::FlatEndMill | Shape::BallEndMill, Units::Metric) => (3.0, "3 mm"),
            (Shape::VBit { .. }, Units::Metric) => (6.0, "6 mm"),
            (Shape::ThreadMill { .. }, _) => (6.35, "1/4 in"),
            (_, Units::Imperial) => (3.175, "1/8 in"),
            (_, Units::Metric) => (3.0, "3 mm"),
        };
        let what = match shape {
            Shape::FlatEndMill => "flat end mill".to_string(),
            Shape::BallEndMill => "ball end mill".to_string(),
            Shape::VBit { tip_angle, .. } => format!("{tip_angle:.0}° V-bit"),
            Shape::Drill { .. } => "drill".to_string(),
            Shape::ThreadMill { .. } => "thread mill".to_string(),
        };
        Tool { name: format!("{size} {what}"), diameter, units: Some(units), ..t }
    }

    /// A new tool of `shape` with sensible sizes and feeds for a hobby router in wood.
    pub fn template(shape: Shape) -> Tool {
        let base = |name: &str, diameter: f64, flutes: u32, flute_length: f64, cutting: Cutting| Tool {
            id: 0,
            name: name.to_string(),
            shape,
            diameter,
            flutes,
            flute_length,
            stickout: flute_length + 10.0,
            cutting,
            units: Some(Units::of_diameter(diameter)),
            shank_diameter: 0.0,
        };
        match shape {
            Shape::FlatEndMill => base(
                "1/8 in flat end mill",
                3.175,
                2,
                12.0,
                Cutting { spindle_rpm: 18_000.0, feed: 800.0, plunge_feed: 300.0, stepdown: 1.0, stepover: 0.4 },
            ),
            Shape::BallEndMill => base(
                "1/8 in ball end mill",
                3.175,
                2,
                12.0,
                Cutting { spindle_rpm: 18_000.0, feed: 800.0, plunge_feed: 300.0, stepdown: 0.5, stepover: 0.15 },
            ),
            Shape::VBit { .. } => base(
                "1/4 in 90° V-bit",
                6.35,
                2,
                6.0,
                Cutting { spindle_rpm: 18_000.0, feed: 600.0, plunge_feed: 200.0, stepdown: 0.5, stepover: 0.2 },
            ),
            Shape::Drill { .. } => {
                base("3 mm drill", 3.0, 2, 20.0, Cutting { spindle_rpm: 10_000.0, feed: 300.0, plunge_feed: 200.0, stepdown: 1.0, stepover: 1.0 })
            }
            Shape::ThreadMill { .. } => base(
                "6 mm thread mill",
                6.0,
                3,
                18.0,
                Cutting { spindle_rpm: 10_000.0, feed: 300.0, plunge_feed: 200.0, stepdown: 1.0, stepover: 0.1 },
            ),
        }
    }
}

/// The tool library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub format: u32,
    pub tools: Vec<Tool>,
    pub next_id: u32,
}

impl Default for Library {
    fn default() -> Self {
        Library { format: LIBRARY_FORMAT, tools: Vec::new(), next_id: 1 }
    }
}

impl Library {
    /// The tools a new library starts with: a small kit for a 6040 router cutting wood, plastic
    /// and soft aluminium. Feeds and speeds are conservative starting points, not a promise.
    pub fn starter() -> Library {
        let mut lib = Library::default();
        let six_mm = Tool {
            name: "6 mm flat end mill".into(),
            diameter: 6.0,
            flute_length: 17.0,
            stickout: 30.0,
            units: Some(Units::Metric),
            cutting: Cutting { spindle_rpm: 16_000.0, feed: 1200.0, plunge_feed: 400.0, stepdown: 1.5, stepover: 0.4 },
            ..Tool::template(Shape::FlatEndMill)
        };
        let one_flute = Tool {
            name: "1/8 in single-flute end mill (plastic, aluminium)".into(),
            flutes: 1,
            cutting: Cutting { spindle_rpm: 18_000.0, feed: 600.0, plunge_feed: 150.0, stepdown: 0.5, stepover: 0.3 },
            ..Tool::template(Shape::FlatEndMill)
        };
        for tool in [
            Tool::template(Shape::FlatEndMill),
            six_mm,
            one_flute,
            Tool::template(Shape::BallEndMill),
            Tool::template(Shape::VBit { tip_angle: 90.0, tip_diameter: 0.2 }),
            Tool::template(Shape::Drill { point_angle: 118.0 }),
            Tool::template(Shape::ThreadMill { tooth_angle: 60.0, neck_diameter: 4.2 }),
        ] {
            // The starter tools are valid by construction; a refusal would only skip one.
            let _ = lib.add(tool);
        }
        lib
    }

    /// Reads a library file; refuses files that are too large, newer or invalid, and gives
    /// duplicate ids new ones.
    pub fn from_json(text: &str) -> Result<Self> {
        if text.len() > MAX_LIBRARY_BYTES {
            return Err(MachiningError::TooLarge { bytes: text.len() });
        }
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| MachiningError::BadProject(e.to_string()))?;
        let found = value.get("format").and_then(serde_json::Value::as_u64).unwrap_or(u64::from(LIBRARY_FORMAT));
        if found > u64::from(LIBRARY_FORMAT) {
            return Err(MachiningError::NewerFormat { found: u32::try_from(found).unwrap_or(u32::MAX) });
        }
        let mut lib: Library = serde_json::from_value(value).map_err(|e| MachiningError::BadProject(e.to_string()))?;
        if lib.tools.len() > MAX_TOOLS {
            return Err(MachiningError::BadProject(format!("{} tools, over the limit of {MAX_TOOLS}", lib.tools.len())));
        }
        for tool in &mut lib.tools {
            tool.name = clean(&tool.name);
            if found < 3 {
                tool.agree_with_name();
            }
            // From here on its system is what it says, not what its diameter looks like.
            tool.units = Some(tool.units());
            tool.validate().map_err(|e| MachiningError::BadProject(format!("tool \"{}\": {e}", tool.name)))?;
        }
        lib.format = LIBRARY_FORMAT;
        let mut seen = std::collections::BTreeSet::new();
        let mut next = lib.tools.iter().map(|t| t.id).max().unwrap_or(0).saturating_add(1).max(lib.next_id).max(1);
        for tool in &mut lib.tools {
            if tool.id == 0 || !seen.insert(tool.id) {
                tool.id = next;
                seen.insert(next);
                next = next.saturating_add(1);
            }
        }
        // A library from before there were thread mills gets the starter kit's, once: without one the
        // Thread operation has nothing to cut with.
        if found < 2 && lib.tools.len() < MAX_TOOLS && !lib.tools.iter().any(|t| matches!(t.shape, Shape::ThreadMill { .. })) {
            lib.tools.push(Tool { id: next, ..Tool::template(Shape::ThreadMill { tooth_angle: 60.0, neck_diameter: 4.2 }) });
            next = next.saturating_add(1);
        }
        lib.next_id = next;
        Ok(lib)
    }

    /// The library's text: pretty JSON.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self)
            .map(|mut s| {
                s.push('\n');
                s
            })
            .map_err(|e| MachiningError::Invalid(e.to_string()))
    }

    /// Adds `tool` (its id is ignored) and returns its new id.
    pub fn add(&mut self, mut tool: Tool) -> Result<u32> {
        if self.tools.len() >= MAX_TOOLS {
            return Err(MachiningError::Invalid(format!("a library holds at most {MAX_TOOLS} tools")));
        }
        tool.name = clean(&tool.name);
        tool.validate()?;
        let id = self.next_id.max(1);
        self.next_id = id.checked_add(1).ok_or_else(|| MachiningError::Invalid("no tool ids left".into()))?;
        tool.id = id;
        self.tools.push(tool);
        Ok(id)
    }

    /// Replaces the tool with `tool.id`; nothing changes unless the new tool is valid.
    pub fn replace(&mut self, mut tool: Tool) -> Result<()> {
        tool.name = clean(&tool.name);
        tool.validate()?;
        let slot = self.tools.iter_mut().find(|t| t.id == tool.id).ok_or_else(|| MachiningError::Invalid(format!("no tool {}", tool.id)))?;
        *slot = tool;
        Ok(())
    }

    /// Removes a tool.
    pub fn remove(&mut self, id: u32) -> Result<()> {
        let before = self.tools.len();
        self.tools.retain(|t| t.id != id);
        if self.tools.len() == before {
            return Err(MachiningError::Invalid(format!("no tool {id}")));
        }
        Ok(())
    }

    /// The tool with `id`.
    pub fn tool(&self, id: u32) -> Option<&Tool> {
        self.tools.iter().find(|t| t.id == id)
    }
}

/// The system in which `name` gives `diameter` (mm): "6 mm end mill", "1/8in drill". `None` when it
/// doesn't.
fn size_in_name(name: &str, diameter: f64) -> Option<Units> {
    let mut words = name.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let unit = word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '/');
        let number = word.strip_suffix(unit).unwrap_or_default();
        let value = match number.split_once('/') {
            Some((a, b)) => a.parse::<f64>().ok().zip(b.parse::<f64>().ok()).map(|(a, b)| a / b),
            None => number.parse::<f64>().ok(),
        };
        let Some(value) = value else { continue };
        let unit = if unit.is_empty() { words.peek().copied().unwrap_or_default() } else { unit };
        let (units, mm) = match unit.trim_matches([',', ';', '(', ')', '.']).to_lowercase().as_str() {
            "mm" => (Units::Metric, value),
            "in" | "inch" | "\"" | "\u{2033}" => (Units::Imperial, value * 25.4),
            _ => continue,
        };
        if (mm - diameter).abs() < 0.05 {
            return Some(units);
        }
    }
    None
}

/// A name without control characters, trimmed and cut to [`MAX_TOOL_NAME`].
fn clean(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(MAX_TOOL_NAME).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_library_gains_a_thread_mill_once() {
        let mut old = serde_json::to_value(Library::starter()).unwrap();
        old["format"] = 1.into();
        old["tools"].as_array_mut().unwrap().retain(|t| t["shape"]["kind"] != "thread_mill");
        let count = old["tools"].as_array().unwrap().len();
        let mills = |l: &Library| l.tools.iter().filter(|t| matches!(t.shape, Shape::ThreadMill { .. })).count();
        let mut lib = Library::from_json(&old.to_string()).unwrap();
        assert_eq!((lib.tools.len(), mills(&lib)), (count + 1, 1));
        // Taken out since, it stays out.
        lib.tools.retain(|t| !matches!(t.shape, Shape::ThreadMill { .. }));
        let again = Library::from_json(&serde_json::to_string(&lib).unwrap()).unwrap();
        assert_eq!(mills(&again), 0);
    }

    #[test]
    fn the_starter_kit_is_valid_and_round_trips() {
        let lib = Library::starter();
        assert_eq!(lib.tools.len(), 7);
        for tool in &lib.tools {
            tool.validate().expect("valid");
        }
        let ids: Vec<u32> = lib.tools.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(Library::from_json(&lib.to_json().expect("writes")).expect("reads"), lib);
    }

    #[test]
    fn chip_load_and_stepover() {
        let t = Tool::template(Shape::FlatEndMill);
        // 800 mm/min ÷ (18000 rpm × 2 flutes)
        assert!((t.chip_load() - 800.0 / 36_000.0).abs() < 1e-12);
        assert!((t.stepover_mm() - 0.4 * 3.175).abs() < 1e-12);
    }

    #[test]
    fn tools_that_could_not_cut_are_refused() {
        let ok = Tool::template(Shape::FlatEndMill);
        let bad: Vec<Tool> = vec![
            Tool { name: "  ".into(), ..ok.clone() },
            Tool { diameter: 0.0, ..ok.clone() },
            Tool { diameter: f64::NAN, ..ok.clone() },
            Tool { flutes: 0, ..ok.clone() },
            Tool { flutes: 40, ..ok.clone() },
            Tool { stickout: 5.0, ..ok.clone() },
            Tool { cutting: Cutting { stepdown: 13.0, ..ok.cutting }, ..ok.clone() },
            Tool { cutting: Cutting { stepover: 0.0, ..ok.cutting }, ..ok.clone() },
            Tool { cutting: Cutting { feed: f64::INFINITY, ..ok.cutting }, ..ok.clone() },
            Tool { cutting: Cutting { spindle_rpm: -1.0, ..ok.cutting }, ..ok.clone() },
            Tool { shape: Shape::VBit { tip_angle: 5.0, tip_diameter: 0.0 }, ..ok.clone() },
            Tool { shape: Shape::VBit { tip_angle: 60.0, tip_diameter: 3.175 }, ..ok.clone() },
            Tool { shape: Shape::Drill { point_angle: 200.0 }, ..ok.clone() },
        ];
        for t in bad {
            assert!(t.validate().is_err(), "{t:?}");
        }
    }

    #[test]
    fn add_replace_remove() {
        let mut lib = Library::default();
        let id = lib.add(Tool::template(Shape::BallEndMill)).expect("adds");
        let mut changed = lib.tool(id).cloned().expect("there");
        changed.name = "Ball 1/8\u{7}".into();
        changed.cutting.feed = 1000.0;
        lib.replace(changed).expect("replaces");
        assert_eq!(lib.tool(id).map(|t| (t.name.as_str(), t.cutting.feed)), Some(("Ball 1/8", 1000.0)));
        // An invalid replacement changes nothing.
        let mut broken = lib.tool(id).cloned().expect("there");
        broken.diameter = -1.0;
        assert!(lib.replace(broken).is_err());
        assert_eq!(lib.tool(id).map(|t| t.diameter), Some(3.175));
        lib.remove(id).expect("removes");
        assert!(lib.remove(id).is_err());
        // Ids are not reused.
        assert_eq!(lib.add(Tool::template(Shape::FlatEndMill)).expect("adds"), 2);
    }

    #[test]
    fn hostile_library_files_never_panic() {
        for text in ["", "{}", "[]", r#"{"tools": 4}"#, r#"{"format": 9}"#, r#"{"tools": [{"id": 1}]}"#, r#"{"next_id": 4294967295}"#] {
            let _ = Library::from_json(text);
        }
        assert!(matches!(Library::from_json(r#"{"format": 9}"#), Err(MachiningError::NewerFormat { found: 9 })));
        // A hand-edited impossible tool is refused, not loaded.
        let mut lib = Library::starter();
        if let Some(t) = lib.tools.first_mut() {
            t.flutes = 0;
        }
        let text = lib.to_json().expect("writes");
        assert!(Library::from_json(&text).is_err());
    }

    #[test]
    fn older_libraries_read_and_get_their_units_from_the_size() {
        let mut v = serde_json::to_value(Library::starter()).expect("json");
        v["format"] = 1.into();
        for t in v["tools"].as_array_mut().expect("tools") {
            let t = t.as_object_mut().expect("a tool");
            t.remove("units");
            t.remove("shank_diameter");
        }
        let lib = Library::from_json(&v.to_string()).expect("format 1 reads");
        let units: Vec<Units> = lib.tools.iter().map(Tool::units).collect();
        use Units::{Imperial as I, Metric as M};
        assert_eq!(units, [I, M, I, I, I, M, M]);
        // Read once, a tool keeps its system whatever its size becomes.
        assert!(lib.tools.iter().all(|t| t.units.is_some()));
        assert_eq!(Units::of_diameter(12.7), I, "half an inch");
        assert_eq!(Units::of_diameter(25.4 / 32.0), I);
        assert_eq!((Units::of_diameter(1.0), Units::of_diameter(12.0), Units::of_diameter(2.4)), (M, M, M));
    }

    #[test]
    fn an_older_librarys_units_agree_with_its_names() {
        let mut lib = Library::starter();
        let names = [
            ("3.175 mm flat end mill", 3.175, "1/8 in flat end mill", Units::Imperial),
            ("My 3.175 mm cutter", 3.175, "My 3.175 mm cutter", Units::Metric),
            ("6.35mm roughing", 6.35, "6.35mm roughing", Units::Metric),
            ("1/4\" shank, 3 mm end mill", 3.0, "1/4\" shank, 3 mm end mill", Units::Metric),
            ("0.5 inch, surfacing", 12.7, "0.5 inch, surfacing", Units::Imperial),
            ("1/0 in odd", 3.175, "1/0 in odd", Units::Imperial),
        ];
        lib.tools = (names.iter().zip(1..))
            .map(|((name, diameter, ..), id)| Tool {
                id,
                name: (*name).into(),
                diameter: *diameter,
                units: None,
                ..Tool::template(Shape::FlatEndMill)
            })
            .collect();
        for format in [1, 2] {
            lib.format = format;
            let read = Library::from_json(&lib.to_json().expect("writes")).expect("reads");
            for (tool, (_, _, name, units)) in read.tools.iter().zip(&names) {
                assert_eq!((tool.name.as_str(), tool.units), (*name, Some(*units)));
            }
        }
        // Read once, what a tool says stands, whatever it is called.
        let said = Tool { units: Some(Units::Imperial), name: "3 mm".into(), diameter: 3.0, ..Tool::template(Shape::FlatEndMill) };
        lib.tools = vec![Tool { id: 1, ..said }];
        lib.format = LIBRARY_FORMAT;
        let read = Library::from_json(&lib.to_json().expect("writes")).expect("reads");
        assert_eq!(read.tools.first().and_then(|t| t.units), Some(Units::Imperial));
    }

    #[test]
    fn tools_list_by_shape_then_size() {
        let t = |shape, diameter| Tool { diameter, ..Tool::template(shape) };
        let v = |a| Shape::VBit { tip_angle: a, tip_diameter: 0.0 };
        let mut tools = [
            t(Shape::Drill { point_angle: 118.0 }, 1.0),
            t(v(90.0), 6.0),
            t(Shape::FlatEndMill, 6.0),
            t(v(60.0), 6.0),
            t(Shape::BallEndMill, 2.0),
            t(Shape::FlatEndMill, 3.0),
        ];
        tools.sort_by(Tool::list_order);
        let order: Vec<(u8, f64)> = tools.iter().map(|t| (t.shape.order(), t.diameter)).collect();
        assert_eq!(order, [(0, 3.0), (0, 6.0), (1, 2.0), (2, 6.0), (2, 6.0), (3, 1.0)]);
        assert_eq!(tools[3].shape, v(60.0));
        assert_eq!(t(Shape::BallEndMill, 5.0).nearest(&tools).map(|t| t.shape), Some(Shape::BallEndMill));
        for shape in [Shape::FlatEndMill, v(90.0), Shape::Drill { point_angle: 118.0 }, Shape::ThreadMill { tooth_angle: 60.0, neck_diameter: 4.2 }] {
            for units in [Units::Metric, Units::Imperial] {
                let t = Tool::new(shape, units);
                assert_eq!(t.units(), units);
                t.validate().expect("a new tool is valid");
            }
        }
    }

    #[test]
    fn duplicate_ids_are_renumbered() {
        let mut lib = Library::starter();
        if let Some(t) = lib.tools.get_mut(1) {
            t.id = 1;
        }
        let back = Library::from_json(&lib.to_json().expect("writes")).expect("reads");
        let mut ids: Vec<u32> = back.tools.iter().map(|t| t.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 7);
    }
}
