//! The tool library commands (`machining.tools.*`) and the library file.
//!
//! The library is per user, not per design: `Machining/tools.json` in SolidCraft's data folder.
//! Until the first change it is the starter kit and nothing is written. A library file that
//! exists but can't be read is never overwritten.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::tools::{Library, MAX_LIBRARY_BYTES, Shape, Tool, Units};

/// The library as loaded, and where it lives.
struct Loaded {
    library: Library,
    path: Option<PathBuf>,
    dirty: bool,
}

fn state() -> &'static Mutex<Option<Loaded>> {
    static STATE: OnceLock<Mutex<Option<Loaded>>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

fn dir_override() -> &'static Mutex<Option<PathBuf>> {
    static DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    DIR.get_or_init(Default::default)
}

/// Keeps the library in `dir` instead of the data folder (tests), and reads it afresh.
pub fn use_library_dir(dir: Option<PathBuf>) {
    *dir_override().lock().unwrap_or_else(|p| p.into_inner()) = dir;
    *state().lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Where the library file goes.
fn library_path() -> Option<PathBuf> {
    let dir = dir_override().lock().unwrap_or_else(|p| p.into_inner()).clone();
    dir.or_else(|| solidcraft_engine::recovery::data_dir().map(|d| d.join("Machining"))).map(|d| d.join("tools.json"))
}

/// Where the library was kept before the workspace was called Machining; never written. Not
/// used when tests keep the library elsewhere.
fn legacy_library_path() -> Option<PathBuf> {
    if dir_override().lock().unwrap_or_else(|p| p.into_inner()).is_some() {
        return None;
    }
    solidcraft_engine::recovery::data_dir().map(|d| d.join("CamCraft").join("tools.json"))
}

/// Runs `f` on the library, loading it first.
fn with<R>(cmd: &str, f: impl FnOnce(&mut Loaded) -> Result<R>) -> Result<R> {
    let mut guard = state().lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_none() {
        let path = library_path();
        // A library kept in the old folder (`CamCraft/tools.json`) is read, and written to the
        // new one at the next change; the old file is left where it is.
        let legacy = legacy_library_path().filter(|p| p.exists());
        let (library, dirty) = match (&path, legacy) {
            (Some(p), _) if p.exists() => (read(p, cmd)?, false),
            (Some(_), Some(old)) => (read(&old, cmd)?, true),
            _ => (Library::starter(), false),
        };
        *guard = Some(Loaded { library, path, dirty });
    }
    match guard.as_mut() {
        Some(loaded) => f(loaded),
        None => Err(bad(cmd, "the tool library could not be loaded")),
    }
}

fn read(path: &std::path::Path, cmd: &str) -> Result<Library> {
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if len > MAX_LIBRARY_BYTES as u64 {
        return Err(bad(cmd, format!("{} is too large to be a tool library", path.display())));
    }
    let text = std::fs::read_to_string(path).map_err(|e| bad(cmd, format!("could not read {}: {e}", path.display())))?;
    Library::from_json(&text).map_err(|e| bad(cmd, format!("{}: {e}", path.display())))
}

/// Changes the library with `f`, then writes it (atomically) when it has a home.
fn edit<R>(cmd: &str, f: impl FnOnce(&mut Library) -> Result<R>) -> Result<(R, LibraryReport)> {
    with(cmd, |loaded| {
        let mut changed = loaded.library.clone();
        let out = f(&mut changed)?;
        loaded.library = changed;
        loaded.dirty = true;
        if let Some(path) = loaded.path.clone() {
            let text = loaded.library.to_json().map_err(|e| bad(cmd, e.to_string()))?;
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| bad(cmd, format!("could not create {}: {e}", dir.display())))?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, text).map_err(|e| bad(cmd, format!("could not write {}: {e}", tmp.display())))?;
            std::fs::rename(&tmp, &path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                bad(cmd, format!("could not write {}: {e}", path.display()))
            })?;
            loaded.dirty = false;
        }
        Ok((out, report(loaded)))
    })
}

/// A copy of the tool with `id`, for an operation to keep (bite 4 on).
pub fn tool(cmd: &str, id: u32) -> Result<Tool> {
    with(cmd, |loaded| loaded.library.tool(id).cloned().ok_or_else(|| bad(cmd, format!("no tool {id} in the tool library"))))
}

/// The library's first tool that `suits`, the one a new operation cuts with when none is named.
pub fn first_tool(cmd: &str, suits: impl Fn(&Tool) -> bool) -> Result<Option<u32>> {
    with(cmd, |loaded| Ok(loaded.library.tools.iter().find(|t| suits(t)).map(|t| t.id)))
}

/// The library as commands report it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LibraryReport {
    /// The tools by shape, then diameter. Each: id, name, shape {kind, ...}, units (metric or
    /// imperial; sizes are in mm either way), diameter, shank_diameter (0 for the same), flutes,
    /// flute_length, stickout,
    /// cutting {spindle_rpm, feed, plunge_feed, stepdown, stepover}, and chip_load (mm/tooth).
    #[schemars(with = "Vec<Value>")]
    pub tools: Vec<Value>,
    /// The library file; missing when there is nowhere to keep it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The file holds every change (the untouched starter kit counts as saved).
    pub saved: bool,
}

fn report(loaded: &Loaded) -> LibraryReport {
    let mut listed: Vec<&Tool> = loaded.library.tools.iter().collect();
    listed.sort_by(|a, b| a.list_order(b));
    let tools = listed
        .into_iter()
        .map(|t| {
            let mut v = serde_json::to_value(t).unwrap_or(Value::Null);
            if let Value::Object(map) = &mut v {
                map.insert("chip_load".into(), Value::from(t.chip_load()));
                map.insert("units".into(), serde_json::to_value(t.units()).unwrap_or(Value::Null));
            }
            v
        })
        .collect();
    LibraryReport { tools, path: loaded.path.as_ref().map(|p| p.display().to_string()), saved: !loaded.dirty }
}

/// `machining.tools.list` takes nothing.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListParams {}

/// `machining.tools.add`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddParams {
    /// flat_end_mill (default), ball_end_mill, v_bit, drill or thread_mill.
    #[serde(default)]
    pub kind: Option<String>,
    /// metric or imperial: the system of its starting size. Missing: the shape's usual one.
    #[serde(default)]
    pub units: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

/// `machining.tools.edit`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditParams {
    pub tool: u32,
    /// The fields to change, as `machining.tools.list` names them; `cutting` may give only some
    /// of its fields, `shape` is replaced whole.
    pub changes: Map<String, Value>,
}

/// `machining.tools.remove`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveParams {
    pub tool: u32,
}

/// What `machining.tools.add` and `machining.tools.edit` return.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolChanged {
    pub tool: u32,
    pub library: LibraryReport,
}

fn reply<T: Serialize>(cmd: &str, value: T) -> Result<Value> {
    serde_json::to_value(value).map_err(|e| bad(cmd, e.to_string()))
}

fn tool_id(cmd: &str, p: &Value) -> Result<u32> {
    p.get("tool").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad(cmd, "`tool` must be a tool id"))
}

pub(crate) fn list(_s: &mut Session, _p: &Value) -> Result<Value> {
    const CMD: &str = "machining.tools.list";
    let r = with(CMD, |loaded| Ok(report(loaded)))?;
    reply(CMD, r)
}

pub(crate) fn add(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.tools.add";
    if p.get("kind").is_some_and(|k| !k.is_string() && !k.is_null()) {
        return Err(bad(CMD, "`kind` must be text"));
    }
    let shape = match p.get("kind").and_then(Value::as_str).unwrap_or("flat_end_mill") {
        "flat_end_mill" => Shape::FlatEndMill,
        "ball_end_mill" => Shape::BallEndMill,
        "v_bit" => Shape::VBit { tip_angle: 90.0, tip_diameter: 0.2 },
        "drill" => Shape::Drill { point_angle: 118.0 },
        "thread_mill" => Shape::ThreadMill { tooth_angle: 60.0, neck_diameter: 4.2 },
        other => return Err(bad(CMD, format!("unknown `kind` `{other}` (expected flat_end_mill, ball_end_mill, v_bit, drill or thread_mill)"))),
    };
    let mut tool = match p.get("units") {
        None | Some(Value::Null) => Tool::template(shape),
        Some(Value::String(u)) if u == "metric" => Tool::new(shape, Units::Metric),
        Some(Value::String(u)) if u == "imperial" => Tool::new(shape, Units::Imperial),
        Some(_) => return Err(bad(CMD, "`units` must be metric or imperial")),
    };
    match p.get("name") {
        None | Some(Value::Null) => {}
        Some(Value::String(n)) => tool.name = n.clone(),
        Some(_) => return Err(bad(CMD, "`name` must be text")),
    }
    let (id, library) = edit(CMD, |lib| lib.add(tool).map_err(|e| bad(CMD, e.to_string())))?;
    reply(CMD, ToolChanged { tool: id, library })
}

pub(crate) fn edit_tool(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.tools.edit";
    let id = tool_id(CMD, p)?;
    let Some(changes) = p.get("changes").and_then(Value::as_object).cloned() else {
        return Err(bad(CMD, "`changes` must be an object"));
    };
    let (_, library) = edit(CMD, |lib| {
        let current = lib.tool(id).ok_or_else(|| bad(CMD, format!("no tool {id}")))?;
        let changed = merged(current, &changes).map_err(|e| bad(CMD, e))?;
        lib.replace(changed).map_err(|e| bad(CMD, e.to_string()))
    })?;
    reply(CMD, ToolChanged { tool: id, library })
}

/// `current` with `changes` laid over it: `cutting` field by field, anything else whole. The id
/// can't change.
pub(crate) fn merged(current: &Tool, changes: &Map<String, Value>) -> std::result::Result<Tool, String> {
    let mut v = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let Value::Object(map) = &mut v else {
        return Err("the tool could not be read".into());
    };
    for (key, value) in changes {
        match (key.as_str(), value) {
            ("id", _) => return Err("a tool's id can't change".into()),
            ("cutting", Value::Object(part)) => {
                if let Some(Value::Object(cutting)) = map.get_mut("cutting") {
                    for (k, v) in part {
                        cutting.insert(k.clone(), v.clone());
                    }
                }
            }
            _ => {
                map.insert(key.clone(), value.clone());
            }
        }
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub(crate) fn remove(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.tools.remove";
    let id = tool_id(CMD, p)?;
    let (_, library) = edit(CMD, |lib| lib.remove(id).map_err(|e| bad(CMD, e.to_string())))?;
    reply(CMD, serde_json::json!({"removed": id, "library": library}))
}
