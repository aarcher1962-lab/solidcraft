//! The CAM project and its sidecar file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::array::Array;
use crate::operation::{Kind, Linking, MAX_OPERATIONS, Operation};
#[cfg(test)]
use crate::setup::StockPlace;
use crate::setup::{Stock, WorkOrigin};
use crate::tools::Tool;
use crate::{MachiningError, Result};

/// The sidecar format this build writes. A file with a higher number is refused rather than
/// read half-way, so an older build never drops what a newer one saved.
/// 1: setups with names. 2: setups gain stock and a work origin. 3: setups gain operations.
/// 4: pockets, drilling and holding tabs. 5: adaptive clearing. 6: every operation's stepdown
/// (automatic, a number of passes or a pass depth); adaptive clearing's level depth moves into it.
/// 7: stock as the model's box, the box plus six offsets, or a fixed size centred or at the
/// model's lower-left corner. 8: setups name the body they cut, and lay out copies of it. 9: stock
/// placed from its sides, rounded up or taken from a body; work zero anywhere, X along any side;
/// program name, comment and work offset. 10: facing, slots, traces, threads, bores, circular
/// milling, engraving and chamfers; tools say their units and shank, and can be thread mills.
/// 11: every operation takes several faces, and can take all that are like them.
/// 12: 3D operations. 13: setups flipped over, to cut the part's underside. 14: arrays leave stock
/// round their outside. 15: holding tabs can be triangular. 16: they can be placed by hand.
/// 17: a finishing pass, and how an operation moves between its cuts.
pub const FORMAT: u32 = 17;

/// The largest sidecar read (bytes). Projects are small; anything bigger is not ours.
pub const MAX_SIDECAR_BYTES: usize = 8 * 1024 * 1024;

/// Most setups one project holds.
pub const MAX_SETUPS: usize = 256;

/// Longest setup name, in characters.
pub const MAX_NAME_CHARS: usize = 120;

/// Longest program comment, in characters.
pub const MAX_COMMENT_CHARS: usize = 500;

/// What the posted program says of itself, and the work offset it runs in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProgramOptions {
    /// The program's name, and its file's; blank for the setup's.
    pub name: String,
    /// A note for the operator, written at the top.
    pub comment: String,
    /// 54 to 59, for G54 to G59.
    pub work_offset: u8,
}

impl Default for ProgramOptions {
    fn default() -> Self {
        Self { name: String::new(), comment: String::new(), work_offset: 54 }
    }
}

impl ProgramOptions {
    /// Refuses a work offset GRBL doesn't have.
    pub fn validate(&self) -> Result<()> {
        if (54..=59).contains(&self.work_offset) {
            Ok(())
        } else {
            Err(MachiningError::Invalid(format!("GRBL's work offsets are G54 to G59 (got G{})", self.work_offset)))
        }
    }

    /// The texts without control characters, trimmed and within their limits.
    fn clean(mut self) -> Self {
        self.name = clean_name(&self.name);
        let kept = |c: &char| !c.is_control() || *c == '\n';
        self.comment = self.comment.chars().filter(kept).take(MAX_COMMENT_CHARS).collect::<String>().trim().to_string();
        self
    }
}

/// One machining project: everything machined from one design.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    /// The sidecar format ([`FORMAT`]).
    pub format: u32,
    /// The setups, in the order the browser lists them.
    pub setups: Vec<Setup>,
    /// The next id handed out, so ids are never reused after a delete.
    pub next_id: u32,
}

impl Default for Project {
    fn default() -> Self {
        Self { format: FORMAT, setups: Vec::new(), next_id: 1 }
    }
}

/// A setup: one way the stock is held on the machine, with its work origin. Its operations
/// are cut in that holding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub id: u32,
    pub name: String,
    /// The body it cuts, by name. `None` in projects older than format 8: every body together.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The material it is cut from.
    pub stock: Stock,
    /// The body whose box is the stock, by name, instead of `stock`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock_body: Option<String>,
    /// How many copies of the part are cut from the stock.
    pub array: Array,
    /// Where the machine is zeroed.
    pub origin: WorkOrigin,
    /// What the posted program is called and where it runs.
    pub program: ProgramOptions,
    /// The view leaves out its stock and toolpaths. It still cuts, posts and simulates.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Its operations, in cutting order.
    pub operations: Vec<Operation>,
}

impl Project {
    /// Reads a sidecar's text. Refuses files that are too large, from a newer format, or not a
    /// project, and repairs what a hand edit could break (duplicate ids, a stale `next_id`).
    pub fn from_json(text: &str) -> Result<Self> {
        if text.len() > MAX_SIDECAR_BYTES {
            return Err(MachiningError::TooLarge { bytes: text.len() });
        }
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| MachiningError::BadProject(e.to_string()))?;
        let found = value.get("format").and_then(serde_json::Value::as_u64).unwrap_or(u64::from(FORMAT));
        if found > u64::from(FORMAT) {
            return Err(MachiningError::NewerFormat { found: u32::try_from(found).unwrap_or(u32::MAX) });
        }
        let mut project: Project = serde_json::from_value(value).map_err(|e| MachiningError::BadProject(e.to_string()))?;
        if project.setups.len() > MAX_SETUPS {
            return Err(MachiningError::BadProject(format!("{} setups, over the limit of {MAX_SETUPS}", project.setups.len())));
        }
        for setup in &project.setups {
            let valid = setup
                .stock
                .validate()
                .and_then(|()| setup.array.validate())
                .and_then(|()| setup.origin.validate())
                .and_then(|()| setup.program.validate());
            valid.map_err(|e| MachiningError::BadProject(format!("setup \"{}\": {e}", setup.name)))?;
            if setup.operations.len() > MAX_OPERATIONS {
                return Err(MachiningError::BadProject(format!("setup \"{}\" has over {MAX_OPERATIONS} operations", setup.name)));
            }
            for op in &setup.operations {
                op.validate().map_err(|e| MachiningError::BadProject(format!("operation \"{}\": {e}", op.name)))?;
            }
        }
        for op in project.setups.iter_mut().flat_map(|s| s.operations.iter_mut()) {
            if let crate::Kind::Adaptive(a) = &mut op.kind {
                a.upgrade();
            }
        }
        project.format = FORMAT;
        project.repair();
        Ok(project)
    }

    /// The sidecar's text: pretty JSON, so it diffs well in git.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self)
            .map(|mut s| {
                s.push('\n');
                s
            })
            .map_err(|e| MachiningError::Invalid(e.to_string()))
    }

    /// Gives every setup and operation a unique non-zero id (one numbering for both) and keeps
    /// `next_id` above them all.
    fn repair(&mut self) {
        let mut seen = std::collections::BTreeSet::new();
        let highest = self.setups.iter().flat_map(|s| std::iter::once(s.id).chain(s.operations.iter().map(|o| o.id))).max().unwrap_or(0);
        let mut next = highest.saturating_add(1).max(self.next_id).max(1);
        let mut fresh = |id: &mut u32| {
            if *id == 0 || !seen.insert(*id) {
                *id = next;
                seen.insert(next);
                next = next.saturating_add(1);
            }
        };
        for setup in &mut self.setups {
            fresh(&mut setup.id);
            setup.name = clean_name(&setup.name);
            setup.program = std::mem::take(&mut setup.program).clean();
            for op in &mut setup.operations {
                fresh(&mut op.id);
                op.name = clean_name(&op.name);
            }
        }
        self.next_id = next;
    }

    /// The next free id.
    fn take_id(&mut self) -> Result<u32> {
        let id = self.next_id.max(1);
        self.next_id = id.checked_add(1).ok_or_else(|| MachiningError::Invalid("no ids left".into()))?;
        Ok(id)
    }

    /// Adds a setup that cuts `body`, named `name`, or "<body>_Setup N" when the name is blank,
    /// and returns its id.
    pub fn add_setup(&mut self, name: Option<&str>, body: Option<&str>) -> Result<u32> {
        if self.setups.len() >= MAX_SETUPS {
            return Err(MachiningError::Invalid(format!("a project holds at most {MAX_SETUPS} setups")));
        }
        let id = self.take_id()?;
        let name = name.map(clean_name).filter(|n| !n.is_empty()).unwrap_or_else(|| self.default_name(body));
        self.setups.push(Setup { id, name, body: body.map(str::to_string), ..Setup::default() });
        Ok(id)
    }

    /// The name a new setup of `body` gets: "<body>_Setup N".
    pub fn default_name(&self, body: Option<&str>) -> String {
        default_setup_name(self.setups.len() + 1, body)
    }

    /// Renames a setup, or changes its stock, its array or its work origin. Nothing changes unless all of it
    /// is valid.
    pub fn edit_setup(&mut self, id: u32, name: Option<&str>, stock: Option<Stock>, array: Option<Array>, origin: Option<WorkOrigin>) -> Result<()> {
        if let Some(stock) = &stock {
            stock.validate()?;
        }
        if let Some(array) = &array {
            array.validate()?;
        }
        if let Some(origin) = &origin {
            origin.validate()?;
        }
        let name = match name.map(clean_name) {
            Some(n) if n.is_empty() => return Err(MachiningError::Invalid("a setup needs a name".into())),
            other => other,
        };
        let setup = self.setups.iter_mut().find(|s| s.id == id).ok_or_else(|| MachiningError::Invalid(format!("no setup {id}")))?;
        if let Some(name) = name {
            setup.name = name;
        }
        if let Some(stock) = stock {
            setup.stock = stock;
            setup.stock_body = None;
        }
        if let Some(array) = array {
            setup.array = array;
        }
        if let Some(origin) = origin {
            setup.origin = origin;
        }
        Ok(())
    }

    /// Takes a setup's stock from the box of body `body`, or from its own stock again (`None`).
    pub fn set_stock_body(&mut self, id: u32, body: Option<String>) -> Result<()> {
        self.setup_mut(id)?.stock_body = body;
        Ok(())
    }

    /// Changes what a setup's program is called, says and runs in.
    pub fn set_program(&mut self, id: u32, program: ProgramOptions) -> Result<()> {
        program.validate()?;
        self.setup_mut(id)?.program = program.clean();
        Ok(())
    }

    /// Shows or hides a setup in the view.
    pub fn show_setup(&mut self, id: u32, visible: bool) -> Result<()> {
        self.setup_mut(id)?.hidden = !visible;
        Ok(())
    }

    fn setup_mut(&mut self, id: u32) -> Result<&mut Setup> {
        self.setups.iter_mut().find(|s| s.id == id).ok_or_else(|| MachiningError::Invalid(format!("no setup {id}")))
    }

    /// Removes a setup.
    pub fn remove_setup(&mut self, id: u32) -> Result<()> {
        let before = self.setups.len();
        self.setups.retain(|s| s.id != id);
        if self.setups.len() == before {
            return Err(MachiningError::Invalid(format!("no setup {id}")));
        }
        Ok(())
    }

    /// The setup with `id`.
    pub fn setup(&self, id: u32) -> Option<&Setup> {
        self.setups.iter().find(|s| s.id == id)
    }

    /// Adds an operation to setup `setup`, cutting with a copy of `tool`, and returns its id.
    /// It is named after its kind ("Contour 2") unless `name` is given.
    pub fn add_operation(&mut self, setup: u32, name: Option<&str>, tool: Tool, kind: Kind) -> Result<u32> {
        let count = self.setup(setup).ok_or_else(|| MachiningError::Invalid(format!("no setup {setup}")))?.operations.len();
        if count >= MAX_OPERATIONS {
            return Err(MachiningError::Invalid(format!("a setup holds at most {MAX_OPERATIONS} operations")));
        }
        let mut op = Operation { id: 0, name: String::new(), tool, hidden: false, alike: false, linking: Linking::default(), kind };
        op.validate()?;
        op.id = self.take_id()?;
        op.name = name.map(clean_name).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{} {}", op.kind.label(), count + 1));
        // `setup` was found above, and nothing between removed it.
        if let Some(s) = self.setups.iter_mut().find(|s| s.id == setup) {
            s.operations.push(op);
        }
        Ok(op_id_of(self, setup, count))
    }

    /// Replaces operation `id` with `change(op)`. Nothing changes unless the result is valid.
    pub fn edit_operation(&mut self, id: u32, change: impl FnOnce(&mut Operation)) -> Result<()> {
        let op = self
            .setups
            .iter_mut()
            .flat_map(|s| s.operations.iter_mut())
            .find(|o| o.id == id)
            .ok_or_else(|| MachiningError::Invalid(format!("no operation {id}")))?;
        let mut edited = op.clone();
        change(&mut edited);
        edited.id = id;
        edited.name = clean_name(&edited.name);
        if edited.name.is_empty() {
            return Err(MachiningError::Invalid("an operation needs a name".into()));
        }
        edited.validate()?;
        *op = edited;
        Ok(())
    }

    /// Removes operation `id`.
    pub fn remove_operation(&mut self, id: u32) -> Result<()> {
        for s in &mut self.setups {
            let before = s.operations.len();
            s.operations.retain(|o| o.id != id);
            if s.operations.len() != before {
                return Ok(());
            }
        }
        Err(MachiningError::Invalid(format!("no operation {id}")))
    }

    /// Operation `id` and the setup it belongs to.
    /// Moves an operation to `index` within its setup's run order (clamped to the last place).
    /// Operations run, post and simulate in that order.
    pub fn move_operation(&mut self, id: u32, index: usize) -> Result<()> {
        for setup in &mut self.setups {
            if let Some(from) = setup.operations.iter().position(|o| o.id == id) {
                let op = setup.operations.remove(from);
                let to = index.min(setup.operations.len());
                setup.operations.insert(to, op);
                return Ok(());
            }
        }
        Err(MachiningError::Invalid(format!("no operation {id}")))
    }

    pub fn operation(&self, id: u32) -> Option<(&Setup, &Operation)> {
        self.setups.iter().find_map(|s| s.operations.iter().find(|o| o.id == id).map(|o| (s, o)))
    }
}

/// The id of the operation at `index` in setup `setup` (0 when there is none).
fn op_id_of(p: &Project, setup: u32, index: usize) -> u32 {
    p.setup(setup).and_then(|s| s.operations.get(index)).map_or(0, |o| o.id)
}

/// The name the `n`th setup gets, cutting `body`: "<body>_Setup N", or "Setup N" without one.
pub fn default_setup_name(n: usize, body: Option<&str>) -> String {
    let tail = format!("Setup {n}");
    match body.map(clean_name).filter(|b| !b.is_empty()) {
        Some(b) => format!("{}_{tail}", b.chars().take(MAX_NAME_CHARS - tail.len() - 1).collect::<String>()),
        None => tail,
    }
}

/// A name with control characters removed, trimmed and cut to [`MAX_NAME_CHARS`].
fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect::<String>().trim().to_string()
}

/// Where a design's machining project is kept: beside it, named after it.
/// `parts/bracket.solidcraft` → `parts/bracket.machining.json`.
pub fn sidecar_path(design: &Path) -> Option<PathBuf> {
    let stem = design.file_stem()?.to_str()?;
    if stem.is_empty() {
        return None;
    }
    Some(design.with_file_name(format!("{stem}.machining.json")))
}

/// The name a design's project was kept under before the workspace was called Machining
/// (`bracket.camcraft.json`). It is still read when the new file is missing, never written.
pub fn legacy_sidecar_path(design: &Path) -> Option<PathBuf> {
    let stem = design.file_stem()?.to_str()?;
    if stem.is_empty() {
        return None;
    }
    Some(design.with_file_name(format!("{stem}.camcraft.json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_setups() {
        let mut p = Project::default();
        let a = p.add_setup(None, None).expect("room");
        let b = p.add_setup(Some("  Back side "), None).expect("room");
        assert_eq!((a, b), (1, 2));
        let back = Project::from_json(&p.to_json().expect("writes")).expect("reads");
        assert_eq!(back, p);
        assert_eq!(back.setups[0].name, "Setup 1");
        assert_eq!(back.setups[1].name, "Back side");
    }

    #[test]
    fn an_older_adaptive_level_depth_becomes_its_pass_depth() {
        let mut p = Project::default();
        let setup = p.add_setup(None, None).expect("room");
        let tool = crate::Library::starter().tools.into_iter().next().expect("a starter tool");
        let kind = crate::Kind::Adaptive(crate::Adaptive { level_depth: 4.0, ..crate::Adaptive::default() });
        p.add_operation(setup, None, tool, kind).expect("added");
        let old = p.to_json().expect("writes").replace("\"format\": 8", "\"format\": 5");
        assert!(old.contains("level_depth"));
        let read = Project::from_json(&old).expect("reads");
        let crate::Kind::Adaptive(a) = &read.setups[0].operations[0].kind else { panic!("adaptive") };
        assert_eq!(a.level_depth, 0.0);
        assert_eq!(a.stepdown, crate::Stepdown { mode: crate::StepMode::Depth, passes: 0, depth: 4.0 });
        assert!(!read.to_json().expect("writes").contains("level_depth"), "written as the stepdown only");
    }

    #[test]
    fn a_setup_keeps_its_body_and_array_and_is_named_after_the_body() {
        let mut p = Project::default();
        let id = p.add_setup(None, Some("Plate")).expect("room");
        let array = Array::Count { columns: 3, rows: 2, spacing_x: 10.0, spacing_y: 5.0, border: 0.0 };
        p.edit_setup(id, None, None, Some(array), None).expect("edited");
        let back = Project::from_json(&p.to_json().expect("writes")).expect("reads");
        assert_eq!((back.setups[0].name.as_str(), back.setups[0].body.as_deref()), ("Plate_Setup 1", Some("Plate")));
        assert_eq!(back.setups[0].array, array);
        assert!(p.edit_setup(id, None, None, Some(Array::Fill { spacing_x: -1.0, spacing_y: 0.0, border: 0.0 }), None).is_err());
        assert!(
            Project::from_json(r#"{"setups": [{"array": {"mode": "count", "columns": 0, "rows": 1, "spacing_x": 0, "spacing_y": 0}}]}"#).is_err()
        );
        let old = Project::from_json(r#"{"format": 7, "setups": [{"id": 1, "name": "Setup 1"}]}"#).expect("an older project reads");
        assert_eq!((old.setups[0].body.clone(), old.setups[0].array), (None, Array::Single));
        assert!(default_setup_name(1, Some(&"é".repeat(500))).chars().count() <= MAX_NAME_CHARS);
    }

    #[test]
    fn empty_object_is_an_empty_project() {
        assert_eq!(Project::from_json("{}").expect("reads"), Project::default());
    }

    #[test]
    fn newer_format_is_refused() {
        assert_eq!(Project::from_json(r#"{"format": 99}"#), Err(MachiningError::NewerFormat { found: 99 }));
    }

    #[test]
    fn hostile_files_never_panic() {
        for text in
            ["", "null", "[]", "{\"setups\": 3}", "{\"format\": -1}", "{\"format\": 1e300}", "{\"next_id\": 4294967295, \"setups\": [{}]}", "\u{0}"]
        {
            let _ = Project::from_json(text);
        }
        let big = " ".repeat(MAX_SIDECAR_BYTES + 1);
        assert!(matches!(Project::from_json(&big), Err(MachiningError::TooLarge { .. })));
    }

    #[test]
    fn duplicate_and_zero_ids_are_repaired() {
        let p = Project::from_json(r#"{"setups": [{"id": 3, "name": "a"}, {"id": 3, "name": "b"}, {"id": 0, "name": "c\u0007"}], "next_id": 1}"#)
            .expect("reads");
        let ids: Vec<u32> = p.setups.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![3, 4, 5]);
        assert_eq!(p.next_id, 6);
        assert_eq!(p.setups[2].name, "c");
    }

    #[test]
    fn ids_run_out_without_panicking() {
        let mut p = Project { next_id: u32::MAX, ..Project::default() };
        assert!(p.add_setup(None, None).is_err());
    }

    #[test]
    fn format_1_files_get_the_default_stock_and_origin() {
        let p = Project::from_json(r#"{"format": 1, "setups": [{"id": 1, "name": "Top"}], "next_id": 2}"#).expect("reads");
        assert_eq!(p.setups[0].stock, Stock::default());
        assert_eq!(p.setups[0].origin, WorkOrigin::default());
        assert_eq!(p.format, FORMAT);
    }

    #[test]
    fn a_hand_edited_bad_stock_is_refused_on_load() {
        let text = r#"{"setups": [{"id": 1, "name": "Top", "stock": {"mode": "fixed", "x": -4, "y": 1, "z": 1}}]}"#;
        assert!(matches!(Project::from_json(text), Err(MachiningError::BadProject(_))));
    }

    #[test]
    fn edit_and_remove_setups() {
        use crate::setup::{OriginCorner, OriginHeight};
        let mut p = Project::default();
        let id = p.add_setup(None, None).expect("room");
        let origin = WorkOrigin { corner: OriginCorner::Centre, height: OriginHeight::StockBottom, ..WorkOrigin::default() };
        p.edit_setup(id, Some("Back"), Some(Stock::Fixed { x: 10.0, y: 10.0, z: 5.0, place: StockPlace::Centre }), None, Some(origin))
            .expect("edits");
        let s = p.setup(id).expect("there");
        assert_eq!((s.name.as_str(), s.stock, s.origin), ("Back", Stock::Fixed { x: 10.0, y: 10.0, z: 5.0, place: StockPlace::Centre }, origin));
        // A bad stock changes nothing, not even the name given with it.
        assert!(p.edit_setup(id, Some("Other"), Some(Stock::Fixed { x: f64::NAN, y: 1.0, z: 1.0, place: StockPlace::Centre }), None, None).is_err());
        assert_eq!(p.setup(id).map(|s| s.name.as_str()), Some("Back"));
        assert!(p.edit_setup(id, Some("   "), None, None, None).is_err());
        assert!(p.edit_setup(99, None, None, None, None).is_err());
        let back = Project::from_json(&p.to_json().expect("writes")).expect("reads");
        assert_eq!(back, p);
        p.remove_setup(id).expect("removes");
        assert!(p.setups.is_empty());
        assert!(p.remove_setup(id).is_err());
    }

    #[test]
    fn operations_belong_to_a_setup_and_share_the_id_numbering() {
        use crate::operation::{Contour, Side};
        let tool = crate::tools::Library::starter().tools.first().cloned().expect("starter tool");
        let mut p = Project::default();
        let s = p.add_setup(None, None).expect("room");
        let a = p.add_operation(s, None, tool.clone(), Kind::Contour(Contour::default())).expect("adds");
        let b = p.add_operation(s, Some("Cut out"), tool.clone(), Kind::Contour(Contour::default())).expect("adds");
        assert_eq!((s, a, b), (1, 2, 3));
        assert_eq!(
            p.setup(s).map(|s| s.operations.iter().map(|o| o.name.clone()).collect::<Vec<_>>()),
            Some(vec!["Contour 1".into(), "Cut out".into()])
        );
        assert!(p.add_operation(99, None, tool.clone(), Kind::Contour(Contour::default())).is_err());
        p.edit_operation(a, |o| {
            if let Kind::Contour(c) = &mut o.kind {
                c.side = Side::Inside;
            }
        })
        .expect("edits");
        assert!(p.edit_operation(a, |o| o.tool.diameter = -1.0).is_err(), "a bad tool changes nothing");
        assert_eq!(p.operation(a).map(|(_, o)| o.tool.diameter), Some(tool.diameter));
        let back = Project::from_json(&p.to_json().expect("writes")).expect("reads");
        assert_eq!(back, p);
        // Moving an operation changes the run order; a far index means last.
        let c = p.add_operation(s, Some("Last"), tool.clone(), Kind::Contour(Contour::default())).expect("adds");
        let order = |p: &Project| p.setup(s).map(|s| s.operations.iter().map(|o| o.id).collect::<Vec<_>>());
        p.move_operation(c, 0).expect("moves");
        assert_eq!(order(&p), Some(vec![c, a, b]));
        p.move_operation(c, usize::MAX).expect("moves");
        assert_eq!(order(&p), Some(vec![a, b, c]));
        assert!(p.move_operation(999, 0).is_err());
        p.remove_operation(c).expect("removes");
        p.remove_operation(a).expect("removes");
        assert!(p.operation(a).is_none());
        assert!(p.remove_operation(a).is_err());
    }

    #[test]
    fn a_format_2_file_loads_with_no_operations() {
        let p = Project::from_json(r#"{"format": 2, "setups": [{"id": 1, "name": "Top"}], "next_id": 2}"#).expect("reads");
        assert!(p.setups[0].operations.is_empty());
    }

    #[test]
    fn sidecar_sits_beside_the_design() {
        assert_eq!(sidecar_path(Path::new("/w/parts/bracket.solidcraft")), Some(PathBuf::from("/w/parts/bracket.machining.json")));
        assert_eq!(sidecar_path(Path::new("bracket")), Some(PathBuf::from("bracket.machining.json")));
        assert_eq!(legacy_sidecar_path(Path::new("/w/bracket.solidcraft")), Some(PathBuf::from("/w/bracket.camcraft.json")));
        assert_eq!(sidecar_path(Path::new("/")), None);
    }

    #[test]
    fn a_setup_keeps_its_program_options_and_stock_body() {
        let mut p = Project::default();
        let id = p.add_setup(None, None).expect("room");
        p.set_program(id, ProgramOptions { name: " Lid\u{7} ".into(), comment: "Clamp\nfirst\r".into(), work_offset: 55 }).expect("kept");
        p.set_stock_body(id, Some("Blank".into())).expect("kept");
        let back = Project::from_json(&p.to_json().expect("writes")).expect("reads");
        assert_eq!(back, p);
        let s = &back.setups[0];
        assert_eq!((s.program.name.as_str(), s.program.comment.as_str(), s.stock_body.as_deref()), ("Lid", "Clamp\nfirst", Some("Blank")));
        assert!(p.set_program(id, ProgramOptions { work_offset: 60, ..ProgramOptions::default() }).is_err());
        // A stock of its own takes the body's place.
        p.edit_setup(id, None, Some(Stock::ModelBox), None, None).expect("edits");
        assert_eq!(p.setups[0].stock_body, None);
    }
}
