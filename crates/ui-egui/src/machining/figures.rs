//! Machining's drawn pictures: a small view of what each operation cuts, for its tooltip, and the
//! side view of a tool with its parts marked. All drawn here from simple shapes, in the theme's
//! figure colours.

use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, Vec2, pos2, vec2};
use solidcraft_feature_machining::Kind;
use solidcraft_feature_machining::tools::{Shape as End, Tool, Units};
use solidcraft_theme::Tokens;

/// The size of an operation's picture (points).
const PICTURE: Vec2 = vec2(260.0, 150.0);
/// The height of a tool's side view (points).
const TOOL_HEIGHT: f32 = 190.0;

/// The picture of the command `machining.<kind>`, in a tooltip. Returns whether it has one.
pub(crate) fn illustration(ui: &mut egui::Ui, command: &str) -> bool {
    let Some(kind) = command.strip_prefix("machining.").and_then(Kind::new) else { return false };
    operation(ui, &kind);
    true
}

/// The same picture for the command's row in a ribbon drop-down.
pub(crate) fn tip_picture(command: &str) -> Option<crate::ui_kit::TipPicture> {
    command.strip_prefix("machining.").and_then(Kind::new)?;
    Some(crate::ui_kit::TipPicture(|ui, command| {
        illustration(ui, command);
    }))
}

/// What the operation `kind` cuts: a block, the cut in it, the cutter and its path.
pub(super) fn operation(ui: &mut egui::Ui, kind: &Kind) {
    let t = Tokens::get();
    ui.add_space(t.space_4);
    let width = PICTURE.x.min(ui.available_width().max(120.0));
    let (rect, _) = ui.allocate_exact_size(vec2(width, PICTURE.y), Sense::hover());
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect(rect, t.control_radius, t.figure_ground, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    if matches!(kind, Kind::Thread(_)) {
        thread(&p, rect, &t);
        return;
    }
    let s = Scene { p: &p, t: &t, at: pos2(rect.center().x - 11.0, rect.top() + 34.0), k: 0.86 * width / 260.0 };
    match kind {
        Kind::Face(_) => face(&s),
        Kind::Contour(_) => contour(&s),
        Kind::Pocket(_) => pocket(&s),
        Kind::Adaptive(_) => adaptive(&s),
        Kind::Slot(_) => slot(&s),
        Kind::Trace(_) => trace(&s),
        Kind::Bore(_) => bore(&s),
        Kind::Circular(_) => circular(&s),
        Kind::Engrave(_) => engrave(&s),
        Kind::Chamfer(_) => chamfer(&s),
        Kind::Surface(x) => super::solid_figures::draw(&s, x.strategy),
        Kind::Drill(_) | Kind::Thread(_) => drill(&s),
    }
}

/// A block seen from above one corner: X runs down to the right, Y down to the left, Z up.
pub(super) struct Scene<'a> {
    p: &'a egui::Painter,
    pub(super) t: &'a Tokens,
    /// Where the block's far top corner (0, 0, 0) is.
    at: Pos2,
    k: f32,
}

/// The block's size.
pub(super) const BLOCK: [f32; 3] = [118.0, 88.0, 26.0];

pub(super) type P3 = [f32; 3];

impl Scene<'_> {
    fn on(&self, [x, y, z]: P3) -> Pos2 {
        self.at + vec2((x - y) * 0.87, (x + y) * 0.44 - z) * self.k
    }

    pub(super) fn fill(&self, points: &[P3], colour: Color32) {
        self.p.add(Shape::convex_polygon(points.iter().map(|q| self.on(*q)).collect(), colour, Stroke::new(1.0, self.t.figure_line)));
    }

    /// A patch of a curved surface. A mesh, as the outline of a patch seen edge on would streak.
    pub(super) fn plain(&self, points: &[P3], colour: Color32) {
        let mut mesh = egui::Mesh::default();
        for q in points {
            mesh.colored_vertex(self.on(*q), colour);
        }
        for i in 2..points.len() as u32 {
            mesh.add_triangle(0, i - 1, i);
        }
        self.p.add(Shape::mesh(mesh));
    }

    pub(super) fn line(&self, points: &[P3], stroke: Stroke) {
        self.p.add(Shape::line(points.iter().map(|q| self.on(*q)).collect(), stroke));
    }

    /// The cutter's path.
    pub(super) fn path(&self, points: &[P3]) {
        self.line(points, Stroke::new(2.0, self.t.figure_accent));
    }

    /// A box from `min` to `max`: its top and the two sides that show.
    pub(super) fn block(&self, min: P3, max: P3) {
        let ([x0, y0, z0], [x1, y1, z1]) = (min, max);
        self.fill(&[[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]], self.t.figure_face_left);
        self.fill(&[[x1, y0, z1], [x1, y1, z1], [x1, y1, z0], [x1, y0, z0]], self.t.figure_face_right);
        self.fill(&[[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]], self.t.figure_face_top);
    }

    fn stock(&self) {
        self.block([0.0, 0.0, -BLOCK[2]], [BLOCK[0], BLOCK[1], 0.0]);
    }

    /// A cut floor's colour.
    pub(super) fn floor(&self) -> Color32 {
        blend(self.t.figure_face_top, self.t.figure_accent, 0.3)
    }

    /// A rectangular recess `d` deep in the top. What the near edges hide of it is left out: a
    /// point `d` down shows through the top `d` further along both X and Y.
    fn recess(&self, [x0, y0]: [f32; 2], [x1, y1]: [f32; 2], d: f32) {
        let e = d / 0.88;
        self.fill(&[[x0, y0, 0.0], [x0, y1, 0.0], [x0, y1 - e, -d], [x0, y0, -d]], self.t.figure_face_right);
        self.fill(&[[x0, y0, 0.0], [x1, y0, 0.0], [x1 - e, y0, -d], [x0, y0, -d]], self.t.figure_face_left);
        self.fill(&[[x0, y0, -d], [x1 - e, y0, -d], [x1 - e, y1 - e, -d], [x0, y1 - e, -d]], self.floor());
        self.line(&[[x0, y1, 0.0], [x1, y1, 0.0], [x1, y0, 0.0]], Stroke::new(1.0, self.t.figure_line));
    }

    /// Points round a level circle.
    fn ring([x, y, z]: P3, r: f32) -> Vec<P3> {
        (0..=40).map(|i| turn(i as f32 / 40.0)).map(|(c, s)| [x + r * c, y + r * s, z]).collect()
    }

    /// A round recess `d` deep in the top.
    fn hole(&self, x: f32, y: f32, r: f32, d: f32) {
        self.fill(&Self::ring([x, y, 0.0], r), self.t.figure_face_right);
        // The floor, kept inside the opening it is seen through.
        let e = d / 0.88;
        let seen: Vec<P3> = Self::ring([x, y, -d], r)
            .into_iter()
            .map(|[px, py, z]| {
                let (dx, dy) = (px + e - x, py + e - y);
                let out = (dx * dx + dy * dy).sqrt() / r;
                if out > 1.0 { [x + dx / out - e, y + dy / out - e, z] } else { [px, py, z] }
            })
            .collect();
        if e < r * 1.3 {
            self.fill(&seen, self.floor());
        } else {
            self.fill(&Self::ring([x, y, 0.0], r), blend(self.t.figure_face_right, self.t.figure_shadow, 0.55));
        }
    }

    /// The cutter, its tip at `tip`.
    pub(super) fn cutter(&self, tip: P3, r: f32, end: Tip) {
        let steel = blend(self.t.figure_warn, self.t.figure_highlight, 0.25);
        let dark = blend(self.t.figure_warn, self.t.figure_shadow, 0.35);
        let at = self.on(tip);
        let (w, flat, tall) = (r * 1.23 * self.k, r * 0.62 * self.k, 50.0 * self.k);
        let nose = match end {
            Tip::Flat => 0.0,
            Tip::Ball => w,
            Tip::Cone(angle) => w * angle,
        };
        let shoulder = at.y - nose;
        let top = shoulder - tall;
        let mut outline: Vec<Pos2> = vec![pos2(at.x - w, top), pos2(at.x + w, top), pos2(at.x + w, shoulder)];
        match end {
            Tip::Cone(_) => outline.push(at),
            Tip::Flat | Tip::Ball => {
                let deep = if matches!(end, Tip::Ball) { w } else { flat };
                outline.extend((1..12).map(|i| i as f32 / 24.0).map(turn).map(|(c, s)| pos2(at.x + w * c, shoulder + deep * s)));
            }
        }
        outline.push(pos2(at.x - w, shoulder));
        let edge = Stroke::new(1.0, dark);
        self.p.add(Shape::convex_polygon(outline, steel, edge));
        self.p.add(Shape::ellipse_filled(pos2(at.x, top), vec2(w, flat), blend(steel, self.t.figure_highlight, 0.4)));
        self.p.add(Shape::ellipse_stroke(pos2(at.x, top), vec2(w, flat), edge));
        for i in 0..3 {
            let y = shoulder - (i as f32) * 13.0 * self.k;
            self.p.line_segment([pos2(at.x - w, y), pos2(at.x + w, y - 11.0 * self.k)], edge);
        }
    }
}

/// How a pictured cutter ends; a cone by its height over its radius.
#[derive(Clone, Copy)]
pub(super) enum Tip {
    Flat,
    Ball,
    Cone(f32),
}

/// The cosine and sine of `f` of a turn.
pub(super) fn turn(f: f32) -> (f32, f32) {
    let (s, c) = cad_geom::det::sin_cos(std::f64::consts::TAU * f64::from(f));
    (c as f32, s as f32)
}

pub(super) fn blend(a: Color32, b: Color32, k: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) * (1.0 - k) + f32::from(y) * k) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

fn face(s: &Scene) {
    let [x, y, z] = BLOCK;
    s.block([0.0, 0.0, -z], [x, y, -8.0]);
    s.fill(&[[0.0, 0.0, -8.0], [x, 0.0, -8.0], [x, y, -8.0], [0.0, y, -8.0]], s.floor());
    // The skin still to come off, on the far side.
    s.block([0.0, 0.0, -8.0], [x, 40.0, 0.0]);
    let mut path = Vec::new();
    for (i, across) in [84.0, 67.0, 50.0].into_iter().enumerate() {
        let (a, b) = (-10.0, x + 10.0);
        path.extend(if i % 2 == 0 { [[b, across, -8.0], [a, across, -8.0]] } else { [[a, across, -8.0], [b, across, -8.0]] });
    }
    path.truncate(5);
    path.push([44.0, 50.0, -8.0]);
    s.path(&path);
    s.cutter([44.0, 50.0, -8.0], 14.0, Tip::Flat);
}

fn contour(s: &Scene) {
    let [x, y, z] = BLOCK;
    s.block([0.0, 0.0, -z], [x, y, -z + 6.0]);
    s.block([22.0, 20.0, -z + 6.0], [x - 22.0, y - 20.0, 0.0]);
    let low = -z + 6.0;
    s.path(&[[12.0, y - 10.0, low], [x - 12.0, y - 10.0, low], [x - 12.0, 10.0, low]]);
    s.line(&[[12.0, y - 10.0, low], [12.0, 10.0, low], [40.0, 10.0, low]], Stroke::new(2.0, s.t.figure_accent.gamma_multiply(0.45)));
    s.cutter([x - 12.0, y - 10.0, low], 8.0, Tip::Flat);
}

fn pocket(s: &Scene) {
    let [x, y, _] = BLOCK;
    s.stock();
    let d = 12.0;
    s.recess([14.0, 12.0], [x - 14.0, y - 12.0], d);
    for i in 0..3 {
        let e = 8.0 + 9.0 * i as f32;
        let (x0, y0, x1, y1) = (14.0 + e, 12.0 + e, x - 28.0 - e, y - 26.0 - e);
        if y1 > y0 {
            s.path(&[[x0, y0, -d], [x1, y0, -d], [x1, y1, -d], [x0, y1, -d], [x0, y0, -d]]);
        }
    }
    s.cutter([x - 36.0, 20.0, -d], 7.5, Tip::Flat);
}

fn adaptive(s: &Scene) {
    let [x, y, _] = BLOCK;
    s.stock();
    let d = 14.0;
    s.recess([12.0, 12.0], [x - 12.0, y - 12.0], d);
    // Overlapping loops that creep along, each taking a thin bite.
    let path: Vec<P3> = (0..=260)
        .map(|i| i as f32 / 260.0)
        .map(|f| {
            let (c, si) = turn(f * 9.0);
            [32.0 + 42.0 * f - 11.0 * si, 40.0 + 17.0 * c, -d]
        })
        .collect();
    s.path(&path);
    let end = path.last().copied().unwrap_or([70.0, 50.0, -d]);
    s.cutter(end, 7.5, Tip::Flat);
}

fn drill(s: &Scene) {
    s.stock();
    for (x, y) in [(26.0, 24.0), (92.0, 24.0), (26.0, 64.0)] {
        s.hole(x, y, 9.0, 30.0);
    }
    s.hole(92.0, 64.0, 9.0, 30.0);
    let dash = Stroke::new(1.5, s.t.figure_accent);
    s.line(&[[26.0, 64.0, 0.0], [26.0, 64.0, 22.0], [92.0, 64.0, 22.0]], dash);
    s.cutter([92.0, 64.0, 8.0], 7.5, Tip::Cone(0.6));
    s.line(&[[92.0, 64.0, 8.0], [92.0, 64.0, 0.0]], Stroke::new(2.0, s.t.figure_accent));
}

/// Points round a slot from (`x0`, `y`) to (`x1`, `y`), `r` to each side.
fn round_ended(x0: f32, x1: f32, y: f32, r: f32, z: f32) -> Vec<P3> {
    let arc = |x: f32, from: f32| (0..=14).map(move |i| turn(from + 0.5 * i as f32 / 14.0)).map(move |(c, s)| [x + r * c, y + r * s, z]);
    arc(x1, -0.25).chain(arc(x0, 0.25)).collect()
}

fn slot(s: &Scene) {
    s.stock();
    let (x0, x1, y, r, d) = (24.0, 94.0, 44.0, 11.0, 9.0);
    s.fill(&round_ended(x0, x1, y, r, 0.0), s.t.figure_face_right);
    // The floor as far as the near side lets it be seen.
    let e = d / 0.88;
    s.fill(&round_ended(x0 - 2.0, x1 - e, y - e * 0.5, r - e * 0.5, -d), s.floor());
    s.path(&[[x0, y, 0.0], [x1 - 6.0, y, -d], [x0 + 4.0, y, -d]]);
    s.cutter([x1 - 6.0, y, -d], 8.5, Tip::Flat);
}

fn trace(s: &Scene) {
    s.stock();
    let wave = |f: f32| [12.0 + 92.0 * f, 46.0 + 22.0 * turn(f * 0.9).1, 0.0];
    let line: Vec<P3> = (0..=50).map(|i| wave(i as f32 / 50.0)).collect();
    s.line(&line, Stroke::new(1.5, s.t.figure_line));
    let done: Vec<P3> = line.iter().take(34).copied().collect();
    s.line(&done, Stroke::new(6.0, blend(s.t.figure_face_right, s.t.figure_shadow, 0.25)));
    s.path(&done);
    s.cutter(done.last().copied().unwrap_or(wave(0.7)), 5.5, Tip::Ball);
}

fn bore(s: &Scene) {
    s.stock();
    let (x, y, r) = (58.0, 44.0, 25.0);
    s.hole(x, y, r, 20.0);
    let path: Vec<P3> = (0..=120)
        .map(|i| i as f32 / 120.0)
        .map(|f| {
            let (c, si) = turn(f * 3.12);
            [x + 14.0 * c, y + 14.0 * si, 4.0 - 20.0 * f]
        })
        .collect();
    s.path(&path);
    s.cutter(path.last().copied().unwrap_or([x, y, -16.0]), 8.0, Tip::Flat);
}

fn circular(s: &Scene) {
    s.stock();
    let (x, y, d) = (58.0, 44.0, 9.0);
    s.hole(x, y, 38.0, d);
    let e = d * 0.5;
    for r in [8.0, 17.0, 26.0] {
        s.path(&Scene::ring([x - e, y - e, -d], r));
    }
    s.cutter([x - e + 18.4, y - e + 18.4, -d], 7.5, Tip::Flat);
}

fn engrave(s: &Scene) {
    s.stock();
    let groove = |points: &[P3]| {
        s.line(points, Stroke::new(8.0, blend(s.t.figure_face_right, s.t.figure_shadow, 0.15)));
        s.line(points, Stroke::new(3.0, blend(s.t.figure_face_right, s.t.figure_shadow, 0.45)));
        s.path(points);
    };
    // A V and a bar, each groove deepest along its middle.
    groove(&[[22.0, 22.0, 0.0], [44.0, 68.0, 0.0], [66.0, 22.0, 0.0]]);
    groove(&[[84.0, 22.0, 0.0], [84.0, 66.0, 0.0]]);
    s.cutter([84.0, 66.0, -2.0], 9.0, Tip::Cone(1.6));
}

fn chamfer(s: &Scene) {
    let [x, y, z] = BLOCK;
    let c = 9.0;
    s.fill(&[[0.0, y, -c], [x, y, -c], [x, y, -z], [0.0, y, -z]], s.t.figure_face_left);
    s.fill(&[[x, 0.0, -c], [x, y, -c], [x, y, -z], [x, 0.0, -z]], s.t.figure_face_right);
    s.fill(&[[0.0, 0.0, 0.0], [x - c, 0.0, 0.0], [x - c, y - c, 0.0], [0.0, y - c, 0.0]], s.t.figure_face_top);
    s.fill(&[[0.0, y - c, 0.0], [x - c, y - c, 0.0], [x, y, -c], [0.0, y, -c]], s.floor());
    s.fill(&[[x - c, 0.0, 0.0], [x - c, y - c, 0.0], [x, y, -c], [x, 0.0, -c]], s.floor());
    s.path(&[[x + 3.0, 0.0, -c - 3.0], [x + 3.0, y + 3.0, -c - 3.0], [30.0, y + 3.0, -c - 3.0]]);
    s.cutter([64.0, y + 3.0, -c - 3.0], 13.0, Tip::Cone(1.0));
}

/// A threaded hole cut open, the thread mill going round in it.
fn thread(p: &egui::Painter, rect: Rect, t: &Tokens) {
    let c = rect.center();
    let (top, bottom) = (rect.top() + 38.0, rect.bottom() - 14.0);
    let (half, deep, pitch) = (40.0, 7.0, 12.0);
    let line = Stroke::new(1.0, t.figure_line);
    for side in [-1.0, 1.0] {
        let far = c.x + side * 98.0;
        let mut y = top;
        while y < bottom - 1.0 {
            let next = (y + pitch).min(bottom);
            let (a, b) = (pos2(c.x + side * half, y), pos2(c.x + side * half, next));
            let root = pos2(c.x + side * (half + deep), (y + next) / 2.0);
            p.add(Shape::convex_polygon(vec![pos2(far, y), a, root, pos2(far, root.y)], t.figure_face_right, Stroke::NONE));
            p.add(Shape::convex_polygon(vec![pos2(far, root.y), root, b, pos2(far, next)], t.figure_face_right, Stroke::NONE));
            p.add(Shape::line(vec![a, root, b], line));
            y = next;
        }
        p.line_segment([pos2(far, top), pos2(c.x + side * half, top)], line);
    }
    // The path: once round for each pitch it climbs.
    let turns = ((bottom - top) / pitch).floor() - 1.0;
    let path: Vec<Pos2> = (0..=200)
        .map(|i| i as f32 / 200.0)
        .map(|f| (f * turns, turn(f * turns)))
        .map(|(climbed, (x, y))| pos2(c.x + 30.0 * x, bottom - 6.0 - climbed * pitch + 3.0 * y))
        .collect();
    p.add(Shape::line(path, Stroke::new(1.5, t.figure_accent)));
    let steel = blend(t.figure_warn, t.figure_highlight, 0.25);
    let edge = Stroke::new(1.0, blend(t.figure_warn, t.figure_shadow, 0.35));
    let x = c.x + 16.0;
    p.rect(Rect::from_min_max(pos2(x - 9.0, rect.top() + 6.0), pos2(x + 9.0, bottom - 30.0)), 0.0, steel, edge, egui::StrokeKind::Inside);
    for i in 0..3 {
        let y = bottom - 42.0 + pitch * i as f32;
        p.add(Shape::convex_polygon(
            vec![
                pos2(x - 9.0, y),
                pos2(x + 9.0, y),
                pos2(x + 24.0, y + 6.0),
                pos2(x + 9.0, y + 12.0),
                pos2(x - 9.0, y + 12.0),
                pos2(x - 24.0, y + 6.0),
            ],
            steel,
            edge,
        ));
    }
}

/// A part of a tool a field of the Tool Library sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Diameter,
    Shank,
    Flutes,
    FluteLength,
    Stickout,
    /// The angle of its tip, or of a thread mill's teeth.
    Angle,
    TipDiameter,
    Neck,
}

/// A tool from the side, tip down, held in the collet. `lit` is drawn bright, with its size.
pub(super) fn tool(ui: &mut egui::Ui, tool: &Tool, lit: Option<Part>) {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(120.0), TOOL_HEIGHT), Sense::hover());
    crate::scenario::publish_rect("dialog:machining_tool_figure", rect);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect(rect, t.control_radius, t.figure_ground, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    let bright = t.hover_edge_lit;
    let line = Stroke::new(1.0, t.figure_line);
    let steel = blend(t.figure_face_left, t.figure_line, 0.25);
    let cutting = blend(t.figure_face_left, t.figure_accent, 0.35);
    let is = |part: Part| lit == Some(part);
    let shade = |part: Part, plain: Color32| if is(part) { bright } else { plain };

    // One scale for both ways, so a slim tool looks slim.
    let (collet, foot) = (22.0, 30.0);
    let length = tool.stickout.max(tool.flute_length).max(1.0) as f32;
    let widest = tool.diameter.max(tool.shank()).max(0.1) as f32;
    let k = ((TOOL_HEIGHT - collet - foot) / length).min(rect.width() * 0.34 / widest);
    let x = rect.center().x;
    let tip = rect.bottom() - foot;
    let r = (tool.diameter as f32 * k / 2.0).max(1.0);
    let shank = (tool.shank() as f32 * k / 2.0).max(1.0);
    let flutes_top = tip - (tool.flute_length as f32 * k).min(tip - rect.top() - collet);
    let held = tip - tool.stickout as f32 * k;

    // How high the end is, from the tip to where the full diameter starts.
    let half = |angle: f64| cad_geom::det::tan((angle.clamp(1.0, 179.0) / 2.0).to_radians()) as f32;
    let (nose, tip_r) = match tool.shape {
        End::FlatEndMill | End::ThreadMill { .. } => (0.0, r),
        End::BallEndMill => (r, 0.0),
        End::VBit { tip_angle, tip_diameter } => {
            let flat = (tip_diameter as f32 * k / 2.0).min(r);
            ((r - flat) / half(tip_angle), flat)
        }
        End::Drill { point_angle } => (r / half(point_angle), 0.0),
    };
    let nose = nose.min((tip - flutes_top).max(1.0));
    let shoulder = tip - nose;

    // The collet, the shank and what joins it to the cutting end.
    let hold = Rect::from_min_max(pos2(x - shank - 16.0, held - collet), pos2(x + shank + 16.0, held));
    p.rect(hold, 2.0, t.figure_line, Stroke::NONE, egui::StrokeKind::Inside);
    if held < flutes_top {
        let bar = Rect::from_min_max(pos2(x - shank, held), pos2(x + shank, flutes_top));
        p.rect(bar, 0.0, if is(Part::Stickout) { bright } else { shade(Part::Shank, steel) }, line, egui::StrokeKind::Inside);
    }
    let body = if is(Part::Stickout) || is(Part::FluteLength) || is(Part::Flutes) || is(Part::Diameter) { bright } else { cutting };
    let end = if is(Part::Angle) || is(Part::TipDiameter) { bright } else { body };
    if let End::ThreadMill { neck_diameter, .. } = tool.shape {
        let neck = (neck_diameter as f32 * k / 2.0).clamp(0.5, r);
        let bar = Rect::from_min_max(pos2(x - neck, flutes_top), pos2(x + neck, tip));
        p.rect(bar, 0.0, shade(Part::Neck, if is(Part::FluteLength) { bright } else { steel }), line, egui::StrokeKind::Inside);
        // Three rows of teeth at the end.
        let tall = ((r - neck) * 1.15).clamp(3.0, (tip - flutes_top) / 3.0);
        for i in 0..3 {
            let low = tip - tall * i as f32;
            let teeth = vec![
                pos2(x - neck, low),
                pos2(x - r, low - tall / 2.0),
                pos2(x - neck, low - tall),
                pos2(x + neck, low - tall),
                pos2(x + r, low - tall / 2.0),
                pos2(x + neck, low),
            ];
            p.add(Shape::convex_polygon(teeth, end, line));
        }
    } else {
        let bar = Rect::from_min_max(pos2(x - r, flutes_top), pos2(x + r, shoulder));
        if bar.height() > 0.0 {
            p.rect(bar, 0.0, body, line, egui::StrokeKind::Inside);
            // The flutes wind up it, as many edges showing as it has.
            let ink = Stroke::new(if is(Part::Flutes) { 2.5 } else { 1.0 }, if is(Part::Flutes) { t.figure_shadow } else { t.figure_line });
            let rise = (r * 4.0 / tool.flutes.clamp(1, 12) as f32).max(5.0);
            let inside = p.with_clip_rect(bar.intersect(p.clip_rect()));
            let mut y = shoulder + rise;
            while y > flutes_top - 2.0 * r {
                inside.line_segment([pos2(x - r, y), pos2(x + r, y - 1.6 * r)], ink);
                y -= rise;
            }
        }
        if nose > 0.0 {
            let mut points = vec![pos2(x - r, shoulder), pos2(x + r, shoulder)];
            if matches!(tool.shape, End::BallEndMill) {
                points.extend((1..16).map(|i| turn(i as f32 / 32.0)).map(|(c, s)| pos2(x + r * c, shoulder + nose * s)));
            } else {
                points.extend([pos2(x + tip_r, tip), pos2(x - tip_r, tip)]);
            }
            p.add(Shape::convex_polygon(points, end, line));
        }
    }

    // The size of what is lit, or of its diameter and reach.
    let font = egui::FontId::proportional(t.font_small);
    let across = |half: f32, y: f32, text: String, ink: Color32| {
        let s = Stroke::new(if ink == bright { 2.0 } else { 1.0 }, ink);
        p.line_segment([pos2(x - half, y), pos2(x + half, y)], s);
        for end in [-half, half] {
            p.line_segment([pos2(x + end, y - 4.0), pos2(x + end, y + 4.0)], s);
        }
        p.text(pos2(x, y + 4.0), egui::Align2::CENTER_TOP, text, font.clone(), t.figure_line);
    };
    let along = |side: f32, y0: f32, y1: f32, text: String, ink: Color32| {
        let at = x + side * (r.max(shank) + 26.0);
        let s = Stroke::new(if ink == bright { 2.0 } else { 1.0 }, ink);
        p.line_segment([pos2(at, y0), pos2(at, y1)], s);
        for y in [y0, y1] {
            p.line_segment([pos2(at - 4.0, y), pos2(at + 4.0, y)], s);
        }
        let align = if side > 0.0 { egui::Align2::LEFT_CENTER } else { egui::Align2::RIGHT_CENTER };
        p.text(pos2(at + side * 7.0, (y0 + y1) / 2.0), align, text, font.clone(), t.figure_line);
    };
    let plain = |s: String| s.trim_end_matches('0').trim_end_matches('.').to_string();
    // In the system the tool is given in; three decimals, as an odd size isn't whole hundredths.
    let size = |v: f64| match tool.units() {
        Units::Metric => plain(format!("{v:.3}")),
        Units::Imperial => format!("{}\u{2033}", plain(format!("{:.4}", v / 25.4))),
    };
    let ink = |part: Part| if is(part) { bright } else { t.figure_line };
    let below = tip + 7.0;
    match (lit, tool.shape) {
        (Some(Part::Shank), _) => across(shank, below, format!("Ø{}", size(tool.shank())), bright),
        (Some(Part::Neck), End::ThreadMill { neck_diameter, .. }) => {
            across(neck_diameter as f32 * k / 2.0, below, format!("Ø{}", size(neck_diameter)), bright)
        }
        (Some(Part::TipDiameter), End::VBit { tip_diameter, .. }) => across(tip_r.max(1.0), below, format!("Ø{}", size(tip_diameter)), bright),
        (Some(Part::Angle), End::VBit { tip_angle: a, .. } | End::Drill { point_angle: a } | End::ThreadMill { tooth_angle: a, .. }) => {
            p.text(pos2(x, below + 2.0), egui::Align2::CENTER_TOP, format!("{}°", plain(format!("{a:.3}"))), font.clone(), t.figure_line);
        }
        (Some(Part::Flutes), _) => {
            p.text(pos2(x, below + 2.0), egui::Align2::CENTER_TOP, format!("× {}", tool.flutes), font.clone(), t.figure_line);
        }
        _ => across(r, below, format!("Ø{}", size(tool.diameter)), ink(Part::Diameter)),
    }
    along(-1.0, flutes_top, tip, size(tool.flute_length), ink(Part::FluteLength));
    along(1.0, held, tip, size(tool.stickout), ink(Part::Stickout));
}
