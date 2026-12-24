//! A flipped setup cuts the part's underside: the machine's Z+ is the design's Z-.

use serde_json::{Value, json};
use solidcraft_engine::Session;

/// A starter tool library of this test run's own, so no test reads or changes the user's.
fn own_library() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("solidcraft-flip-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        solidcraft_engine_machining::tools::use_library_dir(Some(dir));
    });
}

/// A block X 0..100, Y 0..60, Z 0..20 with a pocket X 10..50, Y 10..30, 6 deep, in its underside
/// and a 10 mm hole at (80, 40), 8 deep, beside it. Neither is in the middle, so a mirrored or
/// misplaced cut shows.
fn session() -> Session {
    solidcraft_engine_app::install();
    own_library();
    let mut s = Session::default();
    let mut run = |id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
    run("solid.box", json!({"length": 100, "width": 60, "height": 20, "center": [50, 30, 10], "body_name": "P"}));
    run("solid.box", json!({"length": 40, "width": 20, "height": 6, "center": [30, 20, 3], "body_name": "T"}));
    run("solid.combine", json!({"target": "P", "tools": ["T"], "operation": "cut"}));
    run("solid.cylinder", json!({"diameter": 10, "height": 8, "base": [80, 40, 0], "body_name": "H"}));
    run("solid.combine", json!({"target": "P", "tools": ["H"], "operation": "cut"}));
    s
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

/// The face of P that `wanted` accepts.
fn face(s: &mut Session, wanted: impl Fn(&Value) -> bool) -> Value {
    let faces = s.execute("model.faces", &json!({"body": "P"})).expect("faces");
    let row = faces["faces"].as_array().expect("rows").iter().find(|f| wanted(f)).unwrap_or_else(|| panic!("{faces}"));
    json!({"body": "P", "index": row["index"]})
}

fn pocket_floor(s: &mut Session) -> Value {
    face(s, |f| f["plane_normal"][2].as_f64().is_some_and(|z| z < -0.99) && f["point"][2].as_f64().is_some_and(|z| close(z, 6.0)))
}

/// The least and most of the cutting strokes along each axis (design coordinates).
fn reach(path: &Value) -> [[f64; 2]; 3] {
    let mut out = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
    for stroke in path["preview"].as_array().expect("strokes").iter().filter(|s| s["rapid"] == false) {
        for p in stroke["points"].as_array().expect("points") {
            for (range, v) in out.iter_mut().zip(p.as_array().expect("point")) {
                let v = v.as_f64().expect("number");
                *range = [range[0].min(v), range[1].max(v)];
            }
        }
    }
    out
}

/// The least and most of a word in a program's cutting lines.
fn words(text: &str, axis: char) -> (f64, f64) {
    text.lines()
        .filter(|l| !l.starts_with('(') && !l.starts_with("G53"))
        .flat_map(str::split_whitespace)
        .filter_map(|w| w.strip_prefix(axis)?.parse::<f64>().ok())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)))
}

fn flipped(s: &mut Session, turn: &str) -> Value {
    s.execute("machining.setup.add", &json!({"body": "P"})).expect("setup");
    s.execute("machining.setup.edit", &json!({"setup": 1, "stock": {"mode": "model_box"}, "origin": {"flip": true, "turn": turn}})).expect("flipped")
}

#[test]
fn a_pocket_in_the_underside_is_cut_from_below() {
    let mut s = session();
    let floor = pocket_floor(&mut s);
    // Upright, the floor is under 14 mm of the part: the cut goes right through it from above.
    let edited = flipped(&mut s, "x_plus");
    let setup = &edited["project"]["setups"][0];
    assert_eq!(setup["stock_box"]["min"], json!([0.0, 0.0, 0.0]), "the stock stays where the part is: {setup}");
    // Front left as it lies upside down, on the underside.
    assert_eq!(setup["origin_point"], json!([0.0, 60.0, 0.0]));
    let added = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "pocket", "face": floor})).expect("pocket");
    let path = s.execute("machining.toolpath", &json!({"operation": added["operation"], "moves": true})).expect("toolpath");
    let [x, y, z] = reach(&path);
    let r = 3.175 / 2.0;
    assert!(close(x[0], 10.0 + r) && close(x[1], 50.0 - r), "{x:?}");
    assert!(close(y[0], 10.0 + r) && close(y[1], 30.0 - r), "{y:?}");
    assert!(close(z[1], 6.0), "down to the floor and no further: {z:?}");

    let sim = s.execute("machining.simulate", &json!({"setup": 1, "check": true, "problems": true, "side": 200})).expect("simulated");
    assert_eq!(sim["flipped"], true);
    assert!(sim["check"]["gouge_area"].as_f64().is_some_and(|a| a == 0.0), "{}", sim["check"]["gouge_area"]);
    assert_eq!(sim["warning_count"], 0, "{}", sim["warnings"]);
    let removed = sim["removed"].as_f64().expect("removed");
    assert!((removed - 40.0 * 20.0 * 6.0).abs() < 100.0, "the pocket's own volume: {removed}");
    // Only the hole is left to cut.
    let left = sim["check"]["left_area"].as_f64().expect("left");
    assert!((60.0..100.0).contains(&left), "{left}");
}

#[test]
fn a_hole_from_below_is_drilled_and_posted_in_the_flipped_axes() {
    for (turn, at) in [("x_plus", [80.0, 20.0]), ("y_plus", [40.0, 80.0]), ("x_minus", [20.0, 40.0]), ("y_minus", [20.0, 20.0])] {
        let mut s = session();
        flipped(&mut s, turn);
        let wall = face(&mut s, |f| f["surface_type"] == "cylinder");
        s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "drill", "face": wall})).expect("drill");
        let file = std::env::temp_dir().join(format!("solidcraft-flip-{}-{turn}.nc", std::process::id()));
        let posted = s.execute("machining.post", &json!({"setup": 1, "path": file.to_string_lossy(), "text": true})).expect("posted");
        let _ = std::fs::remove_file(&file);
        let text = posted["text"].as_str().expect("text");
        assert!(text.contains("upside down"), "{text}");
        let (x, y, z) = (words(text, 'X'), words(text, 'Y'), words(text, 'Z'));
        // Zero is the front left corner of the top as it lies; the hole is 8 deep from there.
        let middle = |(low, high): (f64, f64)| (low + high) / 2.0;
        assert!(close(middle(x), at[0]) && close(middle(y), at[1]), "{turn}: {x:?} {y:?}\n{text}");
        assert!(z.0 <= -8.0 + 1e-3 && z.0 > -11.0, "{turn}: {z:?}");
    }
}

#[test]
fn a_3d_cut_follows_the_underside() {
    let mut s = session();
    flipped(&mut s, "x_plus");
    let added = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "parallel"})).expect("parallel");
    let path = s.execute("machining.toolpath", &json!({"operation": added["operation"]})).expect("toolpath");
    let [_, _, z] = reach(&path);
    assert!(z[0] < 0.01 && z[1] > 5.9 && z[1] < 20.0 + 1e-3, "over the underside and into the pocket: {z:?}");
    let sim = s.execute("machining.simulate", &json!({"setup": 1, "check": true})).expect("simulated");
    let deep = sim["check"]["gouge_depth"].as_f64().expect("depth");
    assert!(deep < 0.1, "the part is not cut into: {deep}");
}

#[test]
fn faces_alike_are_the_ones_open_from_the_setups_side() {
    let mut s = session();
    flipped(&mut s, "x_plus");
    let floor = pocket_floor(&mut s);
    let from_below = s.execute("machining.alike", &json!({"kind": "pocket", "faces": [floor], "setup": 1})).expect("alike");
    assert_eq!(from_below["faces"].as_array().map(Vec::len), Some(1), "{from_below}");
    // Stock over the part is on the side the cutter comes from.
    let edited =
        s.execute("machining.setup.edit", &json!({"setup": 1, "stock": {"mode": "from_model", "side": 0, "top": 3, "bottom": 1}})).expect("stock");
    let stock = &edited["project"]["setups"][0]["stock_box"];
    assert_eq!((stock["min"][2].as_f64(), stock["max"][2].as_f64()), (Some(-3.0), Some(21.0)));
}
