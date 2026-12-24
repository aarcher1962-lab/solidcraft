//! What a 3D operation cuts, read from the setup's body: its surface as fine triangles, the curves
//! picked, and the picked faces' own lines.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::array::Layout;
use solidcraft_feature_machining::surface::{Body, MAX_TRIANGLES};
use solidcraft_feature_machining::toolpath::{self, Flow, Toolpath};
use solidcraft_feature_machining::{Bounds, FaceRef, Operation, Picks, Run, Strategy, Surfacing, turned_over};
use solidcraft_kernel::api::{MeshTolerance, Vec3};
use solidcraft_kernel::query::{FaceSurface, Query};

use crate::geometry;
use crate::ops::Cut;

/// How far the triangles may stand off the exact surface (mm); finer than a router cuts.
const CHORD: f64 = 0.005;

/// Lines read along each way of a face whose shape passes follow.
const FLOW_LINES: usize = 160;

/// Toolpaths and surfaces kept, as drawing, posting and simulating all ask for the same ones.
const KEPT_PATHS: usize = 64;
const KEPT_BODIES: usize = 4;

/// What a 3D operation cuts.
pub struct Read {
    pub body: Arc<Body>,
    pub runs: Vec<Run>,
    pub flow: Vec<Flow>,
}

type Key = (u64, u64, String);

/// The last few answers worked out, each for one state of the design.
pub(crate) struct Kept<T> {
    list: Mutex<VecDeque<(Key, T)>>,
    most: usize,
}

impl<T: Clone> Kept<T> {
    pub(crate) fn new(most: usize) -> Self {
        Self { list: Mutex::default(), most }
    }

    pub(crate) fn get(&self, key: &Key) -> Option<T> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    pub(crate) fn put(&self, key: Key, value: T) {
        let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        // An older design's are no use to anyone.
        list.retain(|(k, _)| *k != key && (k.0 != key.0 || k.1 == key.1));
        list.push_back((key, value));
        while list.len() > self.most {
            list.pop_front();
        }
    }
}

fn paths() -> &'static Kept<Toolpath> {
    static KEPT: OnceLock<Kept<Toolpath>> = OnceLock::new();
    KEPT.get_or_init(|| Kept::new(KEPT_PATHS))
}

fn bodies() -> &'static Kept<Arc<Body>> {
    static KEPT: OnceLock<Kept<Arc<Body>>> = OnceLock::new();
    KEPT.get_or_init(|| Kept::new(KEPT_BODIES))
}

/// The bodies a setup cuts: the one it names, or every one there is.
fn names(s: &mut Session, cmd: &str, body: Option<&str>) -> Result<Vec<String>> {
    let names: Vec<String> = match body {
        Some(b) => vec![b.to_string()],
        None => crate::parts(s).by_name.into_keys().collect(),
    };
    if names.is_empty() {
        return Err(bad(cmd, "there is no body to cut"));
    }
    Ok(names)
}

/// The indices of `faces` in body `name`, which must be there still.
fn indices(s: &mut Session, cmd: &str, name: &str, faces: &[FaceRef]) -> Result<Vec<usize>> {
    if !faces.iter().any(|f| f.body == name) {
        return Ok(Vec::new());
    }
    let listed = geometry::face_list(s, cmd, name)?;
    let find = |f: &FaceRef| {
        let row = geometry::find_row(&listed, "faces", f)
            .ok_or_else(|| bad(cmd, format!("a face this operation uses is gone from \"{name}\": pick it again")))?;
        geometry::index_of(&row, cmd)
    };
    faces.iter().filter(|f| f.body == name).map(find).collect()
}

/// Reads what `op` cuts of the setup's body, as the setup sees it.
pub fn read(s: &mut Session, cmd: &str, op: &Surfacing, Cut { body, flip }: Cut) -> Result<Read> {
    let names = names(s, cmd, body)?;
    if let Some(f) = op.faces.iter().map(|f| &f.body).chain(op.edges.iter().map(|e| &e.body)).find(|b| !names.contains(b)) {
        return Err(bad(cmd, format!("\"{f}\" isn't the body this setup cuts: pick on that one")));
    }
    let project = op.strategy == Strategy::Project;
    let confine: &[FaceRef] = if project { &[] } else { &op.faces };
    let mut picked = Vec::with_capacity(names.len());
    for name in &names {
        picked.push(indices(s, cmd, name, confine)?);
    }
    let key = (s.uid, s.revision, format!("{names:?} {picked:?} {flip}"));
    let surface = match bodies().get(&key) {
        Some(b) => b,
        None => {
            let read = Arc::new(triangles(s, cmd, &names, &picked, flip)?);
            bodies().put(key, read.clone());
            read
        }
    };
    let runs = if op.edges.is_empty() && !project {
        Vec::new()
    } else {
        geometry::runs(s, cmd, &op.edges, if project { &op.faces } else { &[] }, false, flip)?
    };
    let mut flow = Vec::new();
    if op.strategy == Strategy::Flow {
        for (name, faces) in names.iter().zip(&picked) {
            for f in faces {
                flow.push(flow_of(s, cmd, name, *f, flip)?);
            }
        }
    }
    Ok(Read { body: surface, runs, flow })
}

fn triangles(s: &mut Session, cmd: &str, names: &[String], picked: &[Vec<usize>], flip: bool) -> Result<Body> {
    let state = s.world_state()?;
    let mut out = Body::default();
    for (name, faces) in names.iter().zip(picked) {
        let body = state.body(name).ok_or_else(|| bad(cmd, format!("no body \"{name}\"")))?;
        let mesh = body.body.mesh(&MeshTolerance::chord(CHORD)).map_err(|e| bad(cmd, format!("the surface of \"{name}\" could not be read: {e}")))?;
        if mesh.triangles.len().saturating_add(out.triangles.len()) > MAX_TRIANGLES {
            return Err(bad(cmd, format!("\"{name}\" is too detailed to plan 3D cuts over")));
        }
        let mut wanted = vec![false; mesh.tri_face.iter().copied().max().map_or(0, |m| m as usize + 1)];
        for f in faces {
            if let Some(w) = wanted.get_mut(*f) {
                *w = true;
            }
        }
        for (t, face) in mesh.triangles.iter().zip(&mesh.tri_face) {
            let at = |i: u32| mesh.positions.get(i as usize).map(|p| turned_over([p.x, p.y, p.z], flip));
            let (Some(a), Some(b), Some(c)) = (at(t[0]), at(t[1]), at(t[2])) else {
                return Err(bad(cmd, format!("the surface of \"{name}\" could not be read")));
            };
            out.triangles.push([a, b, c]);
            out.picked.push(wanted.get(*face as usize).copied().unwrap_or(false));
        }
        if !faces.is_empty() && !out.picked.iter().any(|p| *p) {
            return Err(bad(cmd, "the picked faces' surface could not be read"));
        }
    }
    out.validate().map_err(|e| bad(cmd, e.to_string()))?;
    Ok(out)
}

/// A face's own lines, over the part of its parameters its edges span.
fn flow_of(s: &mut Session, cmd: &str, name: &str, face: usize, flip: bool) -> Result<Flow> {
    let state = s.world_state()?;
    let body = state.body(name).ok_or_else(|| bad(cmd, format!("no body \"{name}\"")))?;
    let refuse = || bad(cmd, "a picked face has no lines of its own to follow: use Morph or Parallel there");
    let surface = FaceSurface::of(body.body.record(), face).map_err(|_| refuse())?;
    let [[u0, u1], [v0, v1]] = surface.domain();
    if ![u0, u1, v0, v1].iter().all(|v| v.is_finite()) || u1 <= u0 || v1 <= v0 {
        return Err(refuse());
    }
    let query = Query::of(&body.body);
    let line = |i: usize| -> Option<Vec<[f64; 3]>> {
        // A hair inside the ends, where a pointed face has no way along it.
        let share = |k: usize| 1e-4 + (1.0 - 2e-4) * k as f64 / FLOW_LINES as f64;
        let u = u0 + (u1 - u0) * share(i);
        (0..=FLOW_LINES).map(|j| query.face_point(face, [u, v0 + (v1 - v0) * share(j)]).map(|p: Vec3| turned_over([p.x, p.y, p.z], flip))).collect()
    };
    let rows = (0..=FLOW_LINES).map(line).collect::<Option<Vec<_>>>().ok_or_else(refuse)?;
    Ok(Flow { rows })
}

/// The stock `op` may use: with copies beside the part, no nearer theirs than its cutter's edge.
pub fn stock_for(layout: &Layout, op: &Operation, whole: &Bounds) -> Bounds {
    if op.kind.picks() != Picks::Surfaces && op.kind.picks() != Picks::Curves {
        return *whole;
    }
    let mut b = layout.first_block();
    if let Some(part) = layout.part {
        let r = op.tool.diameter / 2.0;
        for (axis, n) in [layout.columns, layout.rows].into_iter().enumerate() {
            if n > 1 {
                b.min[axis] = b.min[axis].max(part.min[axis] - layout.spacing[axis] + r).min(part.min[axis]);
                b.max[axis] = b.max[axis].min(part.max[axis] + layout.spacing[axis] - r).max(part.max[axis]);
            }
        }
    }
    b
}

/// A 3D operation's toolpath, worked out once for each design, operation and stock.
pub fn compute(s: &mut Session, cmd: &str, op: &Operation, x: &Surfacing, cut: Cut, stock: &Bounds) -> Result<Toolpath> {
    let what = serde_json::to_string(&(&op.kind, &op.tool, cut.body, cut.flip, stock.min, stock.max)).map_err(|e| bad(cmd, e.to_string()))?;
    let key = (s.uid, s.revision, what);
    if let Some(path) = paths().get(&key) {
        return Ok(path);
    }
    let read = read(s, cmd, x, cut)?;
    let path = toolpath::surfacing(&read.body, &read.runs, &read.flow, x, &op.tool, stock).map_err(|e| bad(cmd, format!("{}: {e}", op.name)))?;
    paths().put(key, path.clone());
    Ok(path)
}
