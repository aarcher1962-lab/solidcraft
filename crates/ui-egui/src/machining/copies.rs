//! The copies of an array, drawn in the view slightly see-through. The design never gains them:
//! they are only a scene for the renderer, in the slot a dialog's preview uses when one is open.

use std::hash::{Hash, Hasher};

use cad_values::Vec3;
use solidcraft_engine::geom::{Aabb3, Mesh};
use solidcraft_feature_machining::{Bounds, Layout, turned_over};

use crate::SolveApp;
use crate::gpu::{GpuScene, PaletteIndex, SceneSlot};

/// How opaque a copy is.
const ALPHA: u8 = 165;
/// Triangles drawn for all the copies together; past it the rest are drawn as boxes.
const MAX_TRIANGLES: usize = 1_000_000;

/// The scene of the copies and what it was made from.
#[derive(Default)]
pub(super) struct Copies {
    /// Changes whenever the scene does.
    key: u64,
    /// The layout and design the scene was made from; `None` while the renderer has no copies.
    made_for: Option<u64>,
    slot: SceneSlot,
    bounds: Option<Aabb3>,
}

impl Copies {
    /// Hands the renderer a new scene. It keeps the last one until it gets another, so taking the
    /// copies away hands it an empty one.
    fn put(&mut self, made_for: Option<u64>, scene: GpuScene, bounds: Option<Aabb3>) {
        // The high bit keeps the count apart from a preview's keys.
        self.key = self.key.wrapping_add(1) | 1 << 63;
        self.made_for = made_for;
        self.bounds = bounds;
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(scene);
        }
    }
}

/// The scene to draw where a dialog's preview would be, while there are copies or the empty scene
/// that takes them away is still to be drawn.
pub(crate) fn scene(app: &SolveApp) -> Option<(u64, SceneSlot)> {
    let c = &app.machining.copies;
    let waiting = || c.slot.lock().is_ok_and(|s| s.is_some());
    (!app.preview.active && (c.bounds.is_some() || waiting())).then(|| (c.key, c.slot.clone()))
}

/// The box of the copies, for the view's depth range.
pub(crate) fn bounds(app: &SolveApp) -> Option<Aabb3> {
    app.machining.copies.bounds
}

/// Makes the scene again when the layout, a body or its look changed. `layout` is the array
/// showing, its body (`None` for every body) and whether its setup is flipped over.
pub(super) fn update(app: &mut SolveApp, ctx: &egui::Context, layout: Option<(Option<&str>, Layout, bool)>) {
    if app.preview.active {
        // A dialog's preview takes the place: the copies are made again once it ends.
        app.machining.copies = Copies { key: app.machining.copies.key, ..Copies::default() };
        return;
    }
    let made = layout.filter(|(_, l, _)| l.parts() > 1).and_then(|(body, layout, flip)| {
        let world = app.session.world_state().ok()?;
        let bodies: Vec<_> = world.bodies.iter().filter(|b| body.map_or_else(|| app.body_visible(&b.name), |name| b.name == name)).collect();
        let looks: Vec<_> = bodies.iter().map(|b| crate::viewport::body_face_rgba(app, b)).collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (app.session.uid, app.session.revision, body, layout.columns, layout.rows, flip).hash(&mut h);
        layout.step().map(f64::to_bits).hash(&mut h);
        (&looks, solidcraft_theme::is_dark()).hash(&mut h);
        for b in &bodies {
            (&b.name, b.mesh().triangles.len()).hash(&mut h);
        }
        let made_for = h.finish();
        if app.machining.copies.made_for == Some(made_for) {
            return Some((made_for, None));
        }
        let meshes: Vec<_> = bodies.iter().zip(looks).map(|(b, look)| (b.mesh(), look)).collect();
        Some((made_for, Some(build(&layout, flip, &meshes, crate::preview::colors(app).edge))))
    });
    let copies = &mut app.machining.copies;
    match made {
        Some((_, None)) => return,
        Some((made_for, Some((scene, bounds)))) => copies.put(Some(made_for), scene, Some(bounds)),
        None if copies.made_for.is_none() => return,
        None => copies.put(None, GpuScene::default(), None),
    }
    ctx.request_repaint();
}

/// The copies of `meshes`, each with its body's and its faces' colours, and their box.
fn build<M: std::ops::Deref<Target = Mesh>>(
    layout: &Layout,
    flip: bool,
    meshes: &[(M, ([u8; 4], Vec<[u8; 4]>))],
    edge: [u8; 4],
) -> (GpuScene, Aabb3) {
    let mut scene = GpuScene::default();
    let edge = scene.color([edge[0], edge[1], edge[2], ALPHA]);
    let mut see_through = |c: &[u8; 4]| scene.color([c[0], c[1], c[2], ALPHA]);
    let inks: Vec<(PaletteIndex, Vec<PaletteIndex>)> =
        meshes.iter().map(|(_, (body, faces))| (see_through(body), faces.iter().map(&mut see_through).collect())).collect();
    let each: usize = meshes.iter().map(|(m, _)| m.triangles.len()).sum();
    let mut room = MAX_TRIANGLES;
    let mut all = Aabb3::EMPTY;
    let part = layout.part.map(|p| p.turned_over(flip));
    for by in layout.offsets().into_iter().skip(1) {
        let [x, y, _] = turned_over([by[0], by[1], 0.0], flip);
        let by = Vec3::new(x, y, 0.0);
        if let Some(p) = &part {
            all.add(Vec3::new(p.min[0], p.min[1], p.min[2]) + by);
            all.add(Vec3::new(p.max[0], p.max[1], p.max[2]) + by);
        }
        if let Some(left) = room.checked_sub(each) {
            room = left;
            for ((mesh, _), (ink, faces)) in meshes.iter().zip(&inks) {
                add_mesh(&mut scene, mesh, by, *ink, faces, edge);
            }
        } else if let Some(p) = &part {
            add_box(&mut scene, p, by, edge);
        }
    }
    (scene, all)
}

fn add_mesh(scene: &mut GpuScene, mesh: &Mesh, by: Vec3, ink: PaletteIndex, faces: &[PaletteIndex], edge: PaletteIndex) {
    for (n, t) in mesh.triangles.iter().enumerate() {
        let colour = mesh.tri_face.get(n).and_then(|f| faces.get(*f as usize)).copied().unwrap_or(ink);
        for k in t {
            let i = *k as usize;
            if let (Some(p), Some(n)) = (mesh.positions.get(i), mesh.normals.get(i)) {
                scene.glass_tri((*p + by).to_f32(), n.to_f32(), colour);
            }
        }
    }
    for (_, line) in mesh.edges.iter().enumerate().filter(|(n, _)| mesh.shaded_edge_visible(*n)) {
        for w in line.windows(2) {
            if let [a, b] = w {
                scene.line((*a + by).to_f32(), (*b + by).to_f32(), edge, 1.0, false);
            }
        }
    }
}

fn add_box(scene: &mut GpuScene, part: &Bounds, by: Vec3, edge: PaletteIndex) {
    for (a, b) in part.edges() {
        scene.line((Vec3::new(a[0], a[1], a[2]) + by).to_f32(), (Vec3::new(b[0], b[1], b[2]) + by).to_f32(), edge, 1.0, false);
    }
}
