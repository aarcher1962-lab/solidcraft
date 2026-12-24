//! The outline of a picked model face, read from the exact B-rep: each edge of the face's outer
//! loop is a line, a circular arc about Z, or (for any other curve) points along it.
//!
//! A flipped setup reads its body turned over ([`read_body`]), so that up is always up at the
//! machine and everything found is in the setup's own coordinates.

use std::sync::{Arc, OnceLock};

use cad_geom::det::{atan2, tan};
use serde_json::{Value, json};
use solidcraft_engine::params::bad;
use solidcraft_engine::{Result, Sel, Session};
use solidcraft_feature_machining::toolpath::{Carving, is_slot};
use solidcraft_feature_machining::{EdgeRef, FaceRef, Hole, Kind, Picks, Profile, Run, RunPoint, Vertex, turned_over};
use solidcraft_kernel::Body;
use solidcraft_kernel::api::Vec3;
use solidcraft_kernel::api::topology::TopoLoop;
use solidcraft_kernel::query::Query;

use crate::surfacing::Kept;

/// How far a sampled curve may stray from its chords (mm), for edges that are neither lines nor
/// circles; finer than any router cuts.
const SAG: f64 = 0.005;

/// How far apart two points may be and still be the same point (mm).
const SAME: f64 = 1e-4;

/// How far up something over a face is looked for (mm); far taller than any router.
const REACH: f64 = 10_000.0;

const TAU: f64 = std::f64::consts::TAU;

/// Turned bodies kept: a setup reads the same one for every face of every operation.
const KEPT_TURNED: usize = 4;

/// The body called `name` as a setup sees it: turned half round the design's X axis when `flip`ped.
/// Its faces and edges keep their numbers.
fn read_body(s: &mut Session, cmd: &str, name: &str, flip: bool) -> Result<Arc<Body>> {
    static TURNED: OnceLock<Kept<Arc<Body>>> = OnceLock::new();
    let turned = TURNED.get_or_init(|| Kept::new(KEPT_TURNED));
    let key = (s.uid, s.revision, name.to_string());
    if flip && let Some(body) = turned.get(&key) {
        return Ok(body);
    }
    let state = s.world_state()?;
    let body = &state.body(name).ok_or_else(|| bad(cmd, format!("no body \"{name}\"")))?.body;
    if !flip {
        return Ok(Arc::new(body.clone()));
    }
    let zero = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
    let over = solidcraft_kernel::ops::transform(body, zero, zero, Vec3 { x: 1.0, ..zero }, std::f64::consts::PI)
        .map_err(|e| bad(cmd, format!("\"{name}\" could not be turned over: {e}")))?;
    if over.face_count() != body.face_count() || over.edge_count() != body.edge_count() {
        return Err(bad(cmd, format!("\"{name}\" could not be turned over")));
    }
    let over = Arc::new(over);
    turned.put(key, over.clone());
    Ok(over)
}

/// Every edge picked in the design, named, in the order picked.
pub fn selected_edges(s: &mut Session) -> Vec<EdgeRef> {
    let picked: Vec<EdgeRef> = s
        .selection
        .iter()
        .filter_map(|sel| match sel {
            Sel::Edge { body, index, .. } => Some(EdgeRef { body: body.clone(), index: *index, name: None }),
            _ => None,
        })
        .take(solidcraft_feature_machining::operation::MAX_PICKS + 1)
        .collect();
    picked
        .into_iter()
        .map(|e| {
            let name = edge_row(s, "machining.operation.add", &e).ok().and_then(|row| row.get("name").and_then(Value::as_str).map(str::to_string));
            EdgeRef { name, ..e }
        })
        .collect()
}

/// Every face picked in the design, named, in the order picked.
pub fn selected_faces(s: &mut Session) -> Vec<FaceRef> {
    let picked: Vec<(String, usize)> = s
        .selection
        .iter()
        .filter_map(|sel| match sel {
            Sel::Face { body, index, .. } => Some((body.clone(), *index)),
            _ => None,
        })
        .take(solidcraft_feature_machining::operation::MAX_HOLES + 1)
        .collect();
    picked
        .into_iter()
        .map(|(body, index)| {
            let name = face_row(s, "machining.operation.add", &FaceRef { body: body.clone(), index, name: None })
                .ok()
                .and_then(|row| row.get("name").and_then(Value::as_str).map(str::to_string));
            FaceRef { body, index, name }
        })
        .collect()
}

/// The round walls `faces`, each a cylinder square to Z, and whether it is a hole's (or a boss's).
/// With `holes_only` a boss is refused. A hole the design holds as several walls (two halves, as many
/// STEP files do) counts once.
pub fn rounds(s: &mut Session, cmd: &str, faces: &[FaceRef], holes_only: bool, flip: bool) -> Result<Vec<(Hole, bool)>> {
    let mut out: Vec<(Hole, bool)> = Vec::with_capacity(faces.len());
    let mut listed: Option<(&str, Value)> = None;
    for face in faces {
        if listed.as_ref().is_none_or(|(body, _)| *body != face.body) {
            listed = Some((&face.body, face_list(s, cmd, &face.body)?));
        }
        let row = listed.as_ref().and_then(|(_, l)| find_row(l, "faces", face)).ok_or_else(|| gone(cmd, &face.body))?;
        if row.get("surface_type").and_then(Value::as_str) != Some("cylinder") {
            return Err(bad(cmd, "pick a round wall: this operation follows round holes and bosses"));
        }
        let index = index_of(&row, cmd)?;
        let body = read_body(s, cmd, &face.body, flip)?;
        let wall = wall_of(&body, &Query::of(&body), cmd, index)?;
        if holes_only && !wall.1 {
            return Err(bad(cmd, "that round face is the outside of a boss, not a hole: pick a hole's wall"));
        }
        if !out.iter().any(|had| same_wall(had, &wall)) {
            out.push(wall);
        }
    }
    Ok(out)
}

/// Whether two walls are pieces of one hole or boss.
fn same_wall(a: &(Hole, bool), b: &(Hole, bool)) -> bool {
    let near = |p: f64, q: f64| (p - q).abs() <= SAME;
    let (h, k) = (a.0, b.0);
    a.1 == b.1 && near(h.x, k.x) && near(h.y, k.y) && near(h.radius, k.radius) && near(h.top, k.top) && near(h.bottom, k.bottom)
}

/// The cylinder `index` as a hole or boss square to Z, and whether it is a hole.
fn wall_of(body: &solidcraft_kernel::Body, query: &Query<'_>, cmd: &str, index: usize) -> Result<(Hole, bool)> {
    let loops = query.face_loops(index).ok_or_else(|| bad(cmd, "the hole's edges could not be read"))?;
    let (mut top, mut bottom) = (f64::NEG_INFINITY, f64::INFINITY);
    let mut circle: Option<(Vec3, f64)> = None;
    let mut on_wall: Option<Vec3> = None;
    for l in loops {
        let TopoLoop::Edges(edges) = l else { continue };
        for (edge, _) in edges.iter().take(10_000) {
            let e = usize::try_from(*edge).map_err(|_| bad(cmd, "an edge number is out of range"))?;
            for (_, p) in query.edge_points(e, SAG).unwrap_or_default() {
                top = top.max(p.z);
                bottom = bottom.min(p.z);
                on_wall.get_or_insert(p);
            }
            if let Ok((centre, axis, radius)) = solidcraft_kernel::datum::edge_circle(body, e) {
                if axis.z.abs() < 1.0 - 1e-9 {
                    return Err(bad(cmd, "pick a round wall square to Z: the router cuts straight down"));
                }
                if let Some((c, r)) = circle
                    && (distance(Vec3 { z: c.z, ..centre }, c) > SAME || (r - radius).abs() > SAME)
                {
                    return Err(bad(cmd, "the wall isn't one straight cylinder"));
                }
                circle.get_or_insert((centre, radius));
            }
        }
    }
    let (centre, radius) = circle.ok_or_else(|| bad(cmd, "the hole's round edges could not be read"))?;
    // The wall faces out of the material: towards the axis for a hole, away for a boss.
    let p = on_wall.ok_or_else(|| bad(cmd, "the hole's wall has no points"))?;
    let facing = query.face_uv(index, p, 1e-3).and_then(|uv| query.face_normal(index, uv)).map(|n| n.x * (p.x - centre.x) + n.y * (p.y - centre.y));
    Ok((Hole { x: centre.x, y: centre.y, radius, top, bottom }, !facing.is_some_and(|f| f > 0.0)))
}

/// What is like `faces` in the design, after `faces` themselves: for a kind that cuts flat faces,
/// every face of the same body on the same plane, looking the same way; for one that cuts round
/// walls, every hole (or boss) of the same body with the same diameter. What the cutter can't come
/// down to, as something is over it, is left out, and so is a corner's rounding.
pub fn alike(s: &mut Session, cmd: &str, kind: &Kind, faces: &[FaceRef], flip: bool) -> Result<Vec<FaceRef>> {
    let mut out = faces.to_vec();
    let mut bodies: Vec<&str> = Vec::new();
    for f in faces {
        if !bodies.contains(&f.body.as_str()) {
            bodies.push(&f.body);
        }
    }
    let round = matches!(kind.picks(), Picks::Holes | Picks::Rounds);
    for name in bodies {
        let listed = face_list(s, cmd, name)?;
        let mut picked: Vec<usize> = Vec::new();
        for f in faces.iter().filter(|f| f.body == name) {
            picked.push(index_of(&find_row(&listed, "faces", f).ok_or_else(|| gone(cmd, name))?, cmd)?);
        }
        let rows: Vec<(usize, &Value)> =
            (listed.get("faces").and_then(Value::as_array).into_iter().flatten()).filter_map(|r| Some((index_of(r, cmd).ok()?, r))).collect();
        let body = read_body(s, cmd, name, flip)?;
        let query = Query::of(&body);
        let of_type =
            |what: &'static str| rows.iter().filter(move |(_, r)| r.get("surface_type").and_then(Value::as_str) == Some(what)).map(|(i, r)| (*i, *r));
        let found =
            if round { like_walls(&body, &query, cmd, &picked, of_type("cylinder")) } else { like_flats(&query, &picked, flip, of_type("plane")) };
        for index in found {
            if picked.contains(&index) {
                continue;
            }
            // A slot's plane holds faces that are no slots.
            if matches!(kind, Kind::Slot(_)) && !outer_loop(&body, &query, cmd, index).is_ok_and(|p| is_slot(&p)) {
                continue;
            }
            let row = rows.iter().find(|(i, _)| *i == index).map(|(_, r)| *r);
            let named = row.and_then(|r| r.get("name")).and_then(Value::as_str).map(str::to_string);
            out.push(FaceRef { body: name.to_string(), index, name: named });
        }
    }
    Ok(out)
}

/// The flat faces of `rows` at the height of one of `picked`, looking the same way.
fn like_flats<'v>(query: &Query<'_>, picked: &[usize], flip: bool, rows: impl Iterator<Item = (usize, &'v Value)>) -> Vec<usize> {
    let level = |f: usize| Some((flat_height(query, f)?, normal_near(query, f, any_point(query, f)?)?.z > 0.0));
    let wanted: Vec<(f64, bool)> = picked.iter().filter_map(|f| level(*f)).collect();
    rows.filter(|(f, row)| {
        let Some((z, up)) = level(*f) else { return false };
        wanted.iter().any(|(at, way)| (z - at).abs() <= SAME && up == *way) && !(up && row_point(row, flip).is_some_and(|p| covered(query, p)))
    })
    .map(|(f, _)| f)
    .collect()
}

/// The round walls of `rows` with the diameter of one of `picked`, on the same side of the material.
fn like_walls<'v>(
    body: &solidcraft_kernel::Body,
    query: &Query<'_>,
    cmd: &str,
    picked: &[usize],
    rows: impl Iterator<Item = (usize, &'v Value)>,
) -> Vec<usize> {
    let wanted: Vec<(Hole, bool)> = picked.iter().filter_map(|f| wall_of(body, query, cmd, *f).ok()).collect();
    let alike = |w: &(Hole, bool)| wanted.iter().any(|(h, hole)| *hole == w.1 && (h.radius - w.0.radius).abs() <= SAME);
    let walls: Vec<(usize, (Hole, bool))> =
        rows.filter_map(|(f, _)| Some((f, wall_of(body, query, cmd, f).ok()?))).filter(|(_, w)| alike(w)).collect();
    let whole = |w: &(Hole, bool)| {
        // How far round the walls of this hole go, at each height they have an arc at.
        let mut levels: Vec<(f64, f64)> = Vec::new();
        for (z, sweep) in walls.iter().filter(|(_, v)| same_wall(v, w)).flat_map(|(f, _)| wall_arcs(body, query, *f)) {
            match levels.iter_mut().find(|(at, _)| (*at - z).abs() <= SAME) {
                Some((_, sum)) => *sum += sweep,
                None => levels.push((z, sweep)),
            }
        }
        levels.iter().any(|(_, sum)| *sum >= TAU - 1e-3)
    };
    let open = |f: usize, w: &(Hole, bool)| {
        let ceiling = wall_edges(query, f).any(|e| {
            let Some(p) = query.edge_points(e, SAG).unwrap_or_default().first().map(|(_, p)| *p) else { return false };
            let above = query.edge_faces(e).into_iter().filter(|g| *g != f);
            (p.z - w.0.top).abs() <= SAME && above.filter_map(|g| normal_near(query, g, p)).any(|n| n.z < -1e-3)
        });
        // Down the middle of a hole is open air; a boss has its own top there.
        !ceiling && !(w.1 && covered(query, Vec3 { x: w.0.x, y: w.0.y, z: w.0.top }))
    };
    walls.iter().filter(|(f, w)| whole(w) && open(*f, w)).map(|(f, _)| *f).collect()
}

/// Whether the body has something straight above `p`.
fn covered(query: &Query<'_>, p: Vec3) -> bool {
    let from = Vec3 { z: p.z + 0.01, ..p };
    !query.ray_known(from, Vec3 { x: 0.0, y: 0.0, z: 1.0 }, SAME, REACH).0.is_empty()
}

/// The point on a face that its row gives, as the setup sees it.
fn row_point(row: &Value, flip: bool) -> Option<Vec3> {
    let p = turned_over(serde_json::from_value(row.get("point")?.clone()).ok()?, flip);
    Some(Vec3 { x: p[0], y: p[1], z: p[2] })
}

/// The edges round a face.
fn wall_edges(query: &Query<'_>, face: usize) -> impl Iterator<Item = usize> {
    let loops = query.face_loops(face).unwrap_or_default();
    let edges = loops.into_iter().flat_map(|l| match l {
        TopoLoop::Edges(edges) => edges,
        _ => Vec::new(),
    });
    edges.filter_map(|(e, _)| usize::try_from(e).ok()).take(10_000)
}

/// The level arcs round a wall: the height of each and how far it turns.
fn wall_arcs(body: &solidcraft_kernel::Body, query: &Query<'_>, face: usize) -> Vec<(f64, f64)> {
    let arc = |e: usize| {
        let pts: Vec<Vec3> = query.edge_points(e, SAG)?.into_iter().map(|(_, p)| p).collect();
        let arcs = circle_arcs(body, e, &pts)?;
        Some((pts.first()?.z, arcs.iter().map(|v| 4.0 * atan2(v.bulge.abs(), 1.0)).sum()))
    };
    wall_edges(query, face).filter_map(arc).collect()
}

/// A row's index in its list.
pub fn index_of(row: &Value, cmd: &str) -> Result<usize> {
    row.get("index").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(cmd, "the picked item has no index"))
}

/// `model.edges`'s row for `edge`, found as [`face_row`] finds a face.
fn edge_row(s: &mut Session, cmd: &str, edge: &EdgeRef) -> Result<Value> {
    let listed = s.execute("model.edges", &json!({ "body": edge.body })).map_err(|e| bad(cmd, format!("the body \"{}\" is gone: {e}", edge.body)))?;
    find_row(&listed, "edges", edge).ok_or_else(|| bad(cmd, format!("an edge this operation follows is gone from \"{}\": pick it again", edge.body)))
}

/// The row of `listed[key]` with the item's name, else its index.
pub fn find_row(listed: &Value, key: &str, item: &FaceRef) -> Option<Value> {
    let rows = listed.get(key).and_then(Value::as_array)?;
    let by_name = item.name.as_deref().filter(|n| !n.is_empty()).and_then(|n| rows.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(n)));
    let by_index = || rows.iter().find(|r| r.get("index").and_then(Value::as_u64) == u64::try_from(item.index).ok());
    by_name.or_else(by_index).cloned()
}

/// `model.faces`'s row for `face`: by its name when it has one (names survive a rebuild that
/// renumbers faces), else by its index.
fn face_row(s: &mut Session, cmd: &str, face: &FaceRef) -> Result<Value> {
    let listed = face_list(s, cmd, &face.body)?;
    find_row(&listed, "faces", face).ok_or_else(|| gone(cmd, &face.body))
}

/// `model.faces` for a body.
pub fn face_list(s: &mut Session, cmd: &str, body: &str) -> Result<Value> {
    s.execute("model.faces", &json!({ "body": body })).map_err(|e| bad(cmd, format!("the body \"{body}\" is gone: {e}")))
}

fn gone(cmd: &str, body: &str) -> solidcraft_engine::EngineError {
    bad(cmd, format!("the face this operation follows is gone from \"{body}\": pick it again"))
}

/// The outline of a face's largest loop.
fn outer_loop(body: &solidcraft_kernel::Body, query: &Query<'_>, cmd: &str, face: usize) -> Result<Profile> {
    let mut largest: Option<Profile> = None;
    for l in query.face_loops(face).unwrap_or_default() {
        let TopoLoop::Edges(edges) = l else { continue };
        let outline = loop_profile(body, query, cmd, &edges)?;
        if largest.as_ref().is_none_or(|p| outline.area().abs() > p.area().abs()) {
            largest = Some(outline);
        }
    }
    largest.ok_or_else(|| bad(cmd, "the face has no outline"))
}

/// The outer outline of `face`, which must be flat and square to Z (the router's axis).
pub fn face_profile(s: &mut Session, cmd: &str, face: &FaceRef, flip: bool) -> Result<Profile> {
    face_region(s, cmd, face, false, flip).map(|(outer, _)| outer)
}

/// The outer outline of a flat floor `face`, and its islands: the inner loops whose wall rises
/// above the floor (a boss standing on it). Inner loops whose wall goes down (a hole in the floor)
/// are left out: over a hole there is nothing to cut at the floor's height. A loop whose wall
/// can't be read counts as an island, which leaves material rather than cutting into it.
pub fn face_region(s: &mut Session, cmd: &str, face: &FaceRef, islands: bool, flip: bool) -> Result<(Profile, Vec<Profile>)> {
    let row = face_row(s, cmd, face)?;
    if row.get("surface_type").and_then(Value::as_str) != Some("plane") {
        return Err(bad(cmd, "pick a flat face: an operation follows the outline of a flat face"));
    }
    let index = row.get("index").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(cmd, "the face has no index"))?;
    let body = read_body(s, cmd, &face.body, flip)?;
    let query = Query::of(&body);
    let loops = query.face_loops(index).ok_or_else(|| bad(cmd, "the face's edges could not be read"))?;
    let mut found: Vec<(Profile, Option<u32>)> = Vec::new();
    for l in loops {
        let TopoLoop::Edges(edges) = l else { continue };
        let profile = loop_profile(&body, &query, cmd, &edges)?;
        found.push((profile, edges.first().map(|(e, _)| *e)));
    }
    let outer = found
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.0.area().abs().total_cmp(&b.1.0.area().abs()))
        .map(|(i, _)| i)
        .ok_or_else(|| bad(cmd, "the face has no outline"))?;
    let (profile, _) = found.swap_remove(outer);
    profile.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let mut kept = Vec::new();
    if islands {
        for (inner, edge) in found {
            let rises = edge.and_then(|e| usize::try_from(e).ok()).and_then(|e| wall_rises(&query, e, index, profile.z));
            if rises != Some(false) {
                inner.validate().map_err(|e| bad(cmd, e.to_string()))?;
                kept.push(inner);
            }
        }
    }
    Ok((profile, kept))
}

/// Whether the wall on the far side of edge `e` from face `floor` rises above `z` (an island) or
/// falls below it (a hole); `None` when it can't be told.
fn wall_rises(query: &Query<'_>, e: usize, floor: usize, z: f64) -> Option<bool> {
    let wall = query.edge_faces(e).into_iter().find(|f| *f != floor)?;
    let (low, high) = face_span(query, wall)?;
    if high > z + SAME {
        Some(true)
    } else if low < z - SAME {
        Some(false)
    } else {
        None
    }
}

/// The lowest and highest height of a face's edges.
fn face_span(query: &Query<'_>, face: usize) -> Option<(f64, f64)> {
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for l in query.face_loops(face)? {
        let TopoLoop::Edges(edges) = l else { continue };
        for (edge, _) in edges.iter().take(10_000) {
            for (_, p) in query.edge_points(usize::try_from(*edge).ok()?, 0.1).unwrap_or_default() {
                low = low.min(p.z);
                high = high.max(p.z);
            }
        }
    }
    (low <= high).then_some((low, high))
}

/// The outline of the slot `face` belongs to: its flat floor, or, from one of its walls, the lowest
/// flat outline the wall stands on (a slot that goes right through has no floor).
pub fn slot_profile(s: &mut Session, cmd: &str, face: &FaceRef, flip: bool) -> Result<Profile> {
    let row = face_row(s, cmd, face)?;
    let wall = index_of(&row, cmd)?;
    let body = read_body(s, cmd, &face.body, flip)?;
    let query = Query::of(&body);
    if flat_height(&query, wall).is_some() {
        return face_profile(s, cmd, face, flip);
    }
    let mut lowest: Option<Profile> = None;
    for l in query.face_loops(wall).unwrap_or_default() {
        let TopoLoop::Edges(edges) = l else { continue };
        for (edge, _) in edges.iter().take(10_000) {
            let Ok(e) = usize::try_from(*edge) else { continue };
            for flat in query.edge_faces(e).into_iter().filter(|f| *f != wall && flat_height(&query, *f).is_some()) {
                for l in query.face_loops(flat).unwrap_or_default() {
                    let TopoLoop::Edges(around) = l else { continue };
                    if !around.iter().any(|(x, _)| x == edge) {
                        continue;
                    }
                    let outline = loop_profile(&body, &query, cmd, &around)?;
                    if lowest.as_ref().is_none_or(|p| outline.z < p.z - SAME) {
                        lowest = Some(outline);
                    }
                }
            }
        }
    }
    lowest.ok_or_else(|| bad(cmd, "pick the slot's flat floor, or a wall of a slot that goes right through"))
}

/// The height of a flat face square to Z, or `None` for any other face.
fn flat_height(query: &Query<'_>, face: usize) -> Option<f64> {
    let (low, high) = face_span(query, face)?;
    (high - low <= SAME && normal_near(query, face, any_point(query, face)?)?.z.abs() > 1.0 - 1e-6).then_some(low)
}

/// A point on one of a face's edges.
fn any_point(query: &Query<'_>, face: usize) -> Option<Vec3> {
    query.face_loops(face)?.iter().find_map(|l| match l {
        TopoLoop::Edges(edges) => {
            let (e, _) = edges.first()?;
            query.edge_points(usize::try_from(*e).ok()?, SAG)?.first().map(|(_, p)| *p)
        }
        _ => None,
    })
}

/// The way a face looks at a point on it or its edge.
fn normal_near(query: &Query<'_>, face: usize, p: Vec3) -> Option<Vec3> {
    query.face_uv(face, p, 1e-3).and_then(|uv| query.face_normal(face, uv))
}

/// What a flat face shows as a shape to engrave: a floor is carved from its walls' top down to it,
/// a raised or level shape from its own height.
pub fn carving(s: &mut Session, cmd: &str, face: &FaceRef, flip: bool) -> Result<Carving> {
    let row = face_row(s, cmd, face)?;
    let index = index_of(&row, cmd)?;
    let body = read_body(s, cmd, &face.body, flip)?;
    let query = Query::of(&body);
    let z = flat_height(&query, index).ok_or_else(|| bad(cmd, "pick flat faces square to Z to engrave"))?;
    let mut found: Vec<(Profile, bool)> = Vec::new();
    let mut rim = f64::INFINITY;
    for l in query.face_loops(index).unwrap_or_default() {
        let TopoLoop::Edges(edges) = l else { continue };
        let mut rises = false;
        for (e, _) in edges.iter().take(10_000) {
            let Ok(e) = usize::try_from(*e) else { continue };
            for wall in query.edge_faces(e).into_iter().filter(|f| *f != index) {
                if let Some((_, high)) = face_span(&query, wall)
                    && high > z + SAME
                {
                    rises = true;
                    rim = rim.min(high);
                }
            }
        }
        found.push((loop_profile(&body, &query, cmd, &edges)?, rises));
    }
    let outer = found
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.0.area().abs().total_cmp(&b.1.0.area().abs()))
        .map(|(i, _)| i)
        .ok_or_else(|| bad(cmd, "the face has no outline"))?;
    let (outline, floor) = found.swap_remove(outer);
    // A hole in a floor is open air at the floor's height: the carving goes over it.
    let islands = found.into_iter().filter(|(_, rises)| *rises || !floor).map(|(p, _)| p).collect();
    let top = if floor && rim.is_finite() { rim } else { z };
    Ok(Carving { outer: outline, islands, top, floor: (top > z + SAME).then_some(z) })
}

/// The edges to follow: the picked `edges`, and every edge of the picked flat `faces`.
///
/// Edges round a flat face come with the face's material on their left, joined up where they
/// carry on from one another. With `top_only` (chamfers) an edge must be at the top of something:
/// one whose far side rises, as round a pocket's floor, is left out of a face and refused alone.
pub fn runs(s: &mut Session, cmd: &str, edges: &[EdgeRef], faces: &[FaceRef], top_only: bool, flip: bool) -> Result<Vec<Run>> {
    let mut bodies: Vec<&str> = Vec::new();
    for item in edges.iter().chain(faces) {
        if !bodies.contains(&item.body.as_str()) {
            bodies.push(&item.body);
        }
    }
    let mut out = Vec::new();
    for name in bodies {
        let gone = |e: solidcraft_engine::EngineError| bad(cmd, format!("the body \"{name}\" is gone: {e}"));
        let edge_list = s.execute("model.edges", &json!({ "body": name })).map_err(gone)?;
        let face_list = s.execute("model.faces", &json!({ "body": name })).map_err(gone)?;
        let mut picked: Vec<usize> = Vec::new();
        for e in edges.iter().filter(|e| e.body == name) {
            let row = find_row(&edge_list, "edges", e)
                .ok_or_else(|| bad(cmd, format!("an edge this operation follows is gone from \"{name}\": pick it again")))?;
            picked.push(index_of(&row, cmd)?);
        }
        let mut whole: Vec<usize> = Vec::new();
        for f in faces.iter().filter(|f| f.body == name) {
            let row = find_row(&face_list, "faces", f)
                .ok_or_else(|| bad(cmd, format!("a face this operation follows is gone from \"{name}\": pick it again")))?;
            whole.push(index_of(&row, cmd)?);
        }
        // The faces a V-bit's side can lie against.
        let straight: Vec<usize> = face_list
            .get("faces")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|r| matches!(r.get("surface_type").and_then(Value::as_str), Some("plane" | "cone")))
            .filter_map(|r| usize::try_from(r.get("index")?.as_u64()?).ok())
            .collect();
        let body = read_body(s, cmd, name, flip)?;
        let query = Query::of(&body);
        // Each flat face with the edges to follow round it; `None` for all of them.
        let mut round: Vec<(usize, Option<Vec<usize>>)> = Vec::new();
        for f in whole {
            if flat_height(&query, f).is_none() {
                return Err(bad(cmd, "pick flat faces square to Z, or edges"));
            }
            round.push((f, None));
        }
        for e in picked {
            let flats: Vec<(usize, f64)> = query.edge_faces(e).into_iter().filter_map(|f| Some((f, flat_height(&query, f)?))).collect();
            let flat = flats.iter().find(|(f, z)| !top_only || wall_rises(&query, e, *f, *z) != Some(true)).map(|(f, _)| *f);
            match flat {
                Some(f) if round.iter().any(|(g, all)| *g == f && all.is_none()) => {}
                Some(f) => match round.iter_mut().find(|(g, _)| *g == f) {
                    Some((_, Some(list))) => list.push(e),
                    _ => round.push((f, Some(vec![e]))),
                },
                None if top_only => {
                    return Err(bad(
                        cmd,
                        "a chamfer needs an edge round the top of a flat face: this one is at the foot of a wall, or between walls",
                    ));
                }
                None => {
                    let pts: Vec<Vec3> = query.edge_points(e, SAG).unwrap_or_default().into_iter().map(|(_, p)| p).collect();
                    let points = edge_vertices(&body, &query, e, &pts, true);
                    let end = pts.last().map(|p| RunPoint { at: [p.x, p.y, p.z], bulge: 0.0 });
                    let points: Vec<RunPoint> = points.into_iter().chain(end).collect();
                    out.push(Run { points, closed: false, chamfer: 0.0, chamfer_slope: 0.0, sided: false });
                }
            }
        }
        for (f, only) in round {
            let before = out.len();
            for run in loops_of(&body, &query, cmd, f, only.as_deref(), top_only, &straight)? {
                out.push(run);
            }
            if out.len() == before {
                return Err(bad(cmd, "every edge of this face is at the foot of a wall: pick the flat face the edges are at the top of"));
            }
        }
    }
    Ok(out)
}

/// How far a design's chamfer beyond an edge goes down, and out for each mm down; zeros when the
/// wall there is upright.
type Bevel = (f64, f64);

/// The runs round flat face `face`, of all its edges or `only` some.
fn loops_of(
    body: &solidcraft_kernel::Body,
    query: &Query<'_>,
    cmd: &str,
    face: usize,
    only: Option<&[usize]>,
    top_only: bool,
    straight: &[usize],
) -> Result<Vec<Run>> {
    let mut loops: Vec<(Profile, Vec<(usize, Vec<Vertex>)>)> = Vec::new();
    for l in query.face_loops(face).unwrap_or_default() {
        let TopoLoop::Edges(edges) = l else { continue };
        loops.push(loop_pieces(body, query, cmd, &edges)?);
    }
    let largest = loops.iter().map(|(p, _)| p.area().abs()).fold(0.0, f64::max);
    let mut out = Vec::new();
    for (profile, pieces) in loops {
        // The face's material is inside its outer loop and outside the others.
        let anticlockwise = profile.area() > 0.0;
        let turn = anticlockwise != (profile.area().abs() >= largest);
        // Which pieces to follow, and the bevel beyond each.
        let mut kept: Vec<Option<Bevel>> = Vec::with_capacity(pieces.len());
        for (e, _) in &pieces {
            let wanted = only.is_none_or(|list| list.contains(e)) && !(top_only && wall_rises(query, *e, face, profile.z) == Some(true));
            kept.push(match (wanted, top_only) {
                (false, _) => None,
                (true, false) => Some((0.0, 0.0)),
                (true, true) => Some(bevel(query, cmd, *e, face, profile.z, straight)?),
            });
        }
        let n = pieces.len();
        let same = |a: Bevel, b: Bevel| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        let at = |i: usize| kept.get(i % n.max(1)).copied().flatten();
        // Whether piece i carries on from the one before it.
        let joins = |i: usize| matches!((at(i + n - 1), at(i)), (Some(a), Some(b)) if same(a, b));
        let point = |v: &Vertex| RunPoint { at: [v.x, v.y, profile.z], bulge: v.bulge };
        let mut add = |points: Vec<RunPoint>, closed: bool, (chamfer, chamfer_slope): Bevel| {
            let run = Run { points, closed, chamfer, chamfer_slope, sided: true };
            out.push(if turn { run.reversed() } else { run });
        };
        if let Some(first) = at(0)
            && (0..n).all(joins)
        {
            add(pieces.iter().flat_map(|(_, v)| v.iter().map(point)).collect(), true, first);
            continue;
        }
        for start in (0..n).filter(|i| at(*i).is_some() && !joins(*i)) {
            let Some(b) = at(start) else { continue };
            let mut points = Vec::new();
            let mut i = start;
            loop {
                if let Some((_, v)) = pieces.get(i % n) {
                    points.extend(v.iter().map(point));
                }
                i += 1;
                if i >= start + n || !joins(i) {
                    break;
                }
            }
            if let Some(end) = pieces.get(i % n).and_then(|(_, v)| v.first()) {
                points.push(RunPoint { bulge: 0.0, ..point(end) });
            }
            add(points, false, b);
        }
    }
    Ok(out)
}

/// The design's chamfer beyond edge `e` of the flat face `face` at height `z`.
fn bevel(query: &Query<'_>, cmd: &str, e: usize, face: usize, z: f64, straight: &[usize]) -> Result<Bevel> {
    let upright = (0.0, 0.0);
    let Some(wall) = query.edge_faces(e).into_iter().find(|f| *f != face) else { return Ok(upright) };
    let points = query.edge_points(e, SAG).unwrap_or_default();
    let normal = points.get(points.len() / 2).and_then(|(_, p)| normal_near(query, wall, *p));
    let Some(n) = normal.filter(|n| n.z.abs() > 1e-3) else { return Ok(upright) };
    let across = cad_geom::det::hypot(n.x, n.y);
    if !straight.contains(&wall) || across < 1e-3 {
        return Err(bad(cmd, "this edge is rounded in the design: a V-bit can't cut a round, only a chamfer"));
    }
    if n.z < 0.0 {
        return Err(bad(cmd, "the wall below this edge leans in under it: a V-bit can't reach it from above"));
    }
    let low = face_span(query, wall).map_or(z, |(low, _)| low);
    Ok(((z - low).max(0.0), n.z / across))
}

/// One loop of edges as an outline, checking that it lies flat at one height and joins up.
fn loop_profile(body: &solidcraft_kernel::Body, query: &Query<'_>, cmd: &str, edges: &[(u32, bool)]) -> Result<Profile> {
    loop_pieces(body, query, cmd, edges).map(|(profile, _)| profile)
}

/// [`loop_profile`], and the vertices each of its edges starts.
fn loop_pieces(body: &solidcraft_kernel::Body, query: &Query<'_>, cmd: &str, edges: &[(u32, bool)]) -> Result<(Profile, Vec<(usize, Vec<Vertex>)>)> {
    let mut pieces: Vec<(usize, Vec<Vertex>)> = Vec::with_capacity(edges.len());
    let mut z: Option<f64> = None;
    let mut first: Option<Vec3> = None;
    let mut last: Option<Vec3> = None;
    let flat = |p: Vec3, z: &mut Option<f64>| -> Result<()> {
        let at = *z.get_or_insert(p.z);
        if (p.z - at).abs() > SAME {
            return Err(bad(cmd, "pick a face square to Z: it is cut at one height"));
        }
        Ok(())
    };
    for &(edge, forward) in edges {
        let e = usize::try_from(edge).map_err(|_| bad(cmd, "an edge number is out of range"))?;
        let mut pts: Vec<Vec3> =
            query.edge_points(e, SAG).ok_or_else(|| bad(cmd, "an edge of the face could not be read"))?.into_iter().map(|(_, p)| p).collect();
        if !forward {
            pts.reverse();
        }
        let (Some(&start), Some(&end)) = (pts.first(), pts.last()) else {
            return Err(bad(cmd, "an edge of the face has no points"));
        };
        for &p in &pts {
            flat(p, &mut z)?;
        }
        if let Some(prev) = last
            && distance(prev, start) > SAME
        {
            return Err(bad(cmd, "the face's edges don't join up, so its outline can't be followed"));
        }
        first.get_or_insert(start);
        last = Some(end);
        let vertices = edge_vertices(body, query, e, &pts, false);
        pieces.push((e, vertices.into_iter().map(|p| Vertex { x: p.at[0], y: p.at[1], bulge: p.bulge }).collect()));
    }
    if let (Some(a), Some(b)) = (first, last)
        && distance(a, b) > SAME
    {
        return Err(bad(cmd, "the face's outline doesn't close"));
    }
    let vertices = pieces.iter().flat_map(|(_, v)| v.iter().copied()).collect();
    Ok((Profile { z: z.unwrap_or(0.0), vertices }, pieces))
}

/// An edge as lines and arcs, its last point left out. With `level` it may run at any height, and
/// is an arc only where it stays at one.
fn edge_vertices(body: &solidcraft_kernel::Body, query: &Query<'_>, e: usize, pts: &[Vec3], level: bool) -> Vec<RunPoint> {
    let Some(start) = pts.first() else { return Vec::new() };
    let flat = !level || pts.iter().all(|p| (p.z - start.z).abs() <= SAME);
    if query.edge_is_line(e) {
        return vec![RunPoint { at: [start.x, start.y, start.z], bulge: 0.0 }];
    }
    if flat && let Some(arcs) = circle_arcs(body, e, pts) {
        return arcs.into_iter().map(|v| RunPoint { at: [v.x, v.y, start.z], bulge: v.bulge }).collect();
    }
    // Neither line nor level circle: its points, each a short line.
    pts.iter().take(pts.len().saturating_sub(1)).map(|p| RunPoint { at: [p.x, p.y, p.z], bulge: 0.0 }).collect()
}

/// An edge on a circle about Z as one arc (or two halves for a whole circle), each vertex with
/// its bulge; `None` when the edge is not such a circle.
fn circle_arcs(body: &solidcraft_kernel::Body, edge: usize, pts: &[Vec3]) -> Option<Vec<Vertex>> {
    let (centre, axis, radius) = solidcraft_kernel::datum::edge_circle(body, edge).ok()?;
    if !(axis.z.abs() > 1.0 - 1e-9 && radius > SAME) {
        return None;
    }
    let (start, end) = (*pts.first()?, *pts.last()?);
    let angle = |p: Vec3| atan2(p.y - centre.y, p.x - centre.x);
    let ccw = |from: f64, to: f64| (to - from).rem_euclid(TAU);
    let a0 = angle(start);
    if distance(start, end) <= SAME {
        // A whole circle: which way it runs from a point a quarter round.
        let quarter = pts.get(pts.len() / 4)?;
        let anticlockwise = ccw(a0, angle(*quarter)) < std::f64::consts::PI;
        let b = if anticlockwise { 1.0 } else { -1.0 };
        let opposite = Vertex { x: 2.0 * centre.x - start.x, y: 2.0 * centre.y - start.y, bulge: b };
        return Some(vec![Vertex { x: start.x, y: start.y, bulge: b }, opposite]);
    }
    let mid = pts.get(pts.len() / 2)?;
    let span = ccw(a0, angle(end));
    let sweep = if ccw(a0, angle(*mid)) < span { span } else { span - TAU };
    Some(vec![Vertex { x: start.x, y: start.y, bulge: tan(sweep / 4.0) }])
}

fn distance(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    (dx * dx + dy * dy + dz * dz).sqrt()
}
