//! A setup cuts one body, alone or as an array of copies laid out in its stock.

use serde_json::{Value, json};
use solidcraft_engine::Session;

/// A starter tool library of this test run's own, so no test reads or changes the user's.
fn own_library() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("solidcraft-array-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        solidcraft_engine_machining::tools::use_library_dir(Some(dir));
    });
}

/// Two plates side by side: A is 40 × 30 × 6 at the origin, B is bigger and taller.
fn session() -> Session {
    solidcraft_engine_app::install();
    own_library();
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 6, "body_name": "A"})).expect("box");
    s.execute("solid.box", &json!({"length": 90, "width": 80, "height": 20, "center": [200, 0, 0], "body_name": "B"})).expect("box");
    s
}

fn bottom_of(s: &mut Session, body: &str) -> u64 {
    let faces = s.execute("model.faces", &json!({ "body": body })).expect("faces");
    let rows = faces["faces"].as_array().expect("rows");
    rows.iter().find(|f| f["plane_normal"][2].as_f64().is_some_and(|z| z < -0.99)).and_then(|f| f["index"].as_u64()).expect("a bottom")
}

fn setup(reply: &Value) -> &Value {
    &reply["project"]["setups"][0]
}

/// The X and Y words of a program's cutting lines: least and most.
fn reach(text: &str, axis: char) -> (f64, f64) {
    text.lines()
        .filter(|l| l.starts_with(['X', 'Y']) || l.starts_with("G1") || l.starts_with("G2") || l.starts_with("G3"))
        .flat_map(str::split_whitespace)
        .filter_map(|w| w.strip_prefix(axis)?.parse::<f64>().ok())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)))
}

#[test]
fn a_setup_takes_its_stock_from_its_own_body() {
    let mut s = session();
    let added = s.execute("machining.setup.add", &json!({"body": "A"})).expect("setup");
    assert_eq!((setup(&added)["name"].as_str(), setup(&added)["body"].as_str()), (Some("A_Setup 1"), Some("A")));
    let edited = s.execute("machining.setup.edit", &json!({"setup": 1, "stock": {"mode": "model_box"}})).expect("edited");
    assert_eq!(setup(&edited)["stock_box"]["size"], json!([40.0, 30.0, 6.0]), "B does not count");
    assert!(s.execute("machining.setup.add", &json!({"body": "C"})).is_err());
    // Its body deleted: the setup says so, and stays.
    s.execute("selection.delete", &json!({"items": [{"type": "body", "name": "A"}]})).expect("deleted");
    let after = s.execute("machining.project", &json!({})).expect("project");
    assert!(after["setups"][0]["problem"].as_str().is_some_and(|p| p.contains('A')), "{after}");
}

#[test]
fn an_array_is_posted_whole_and_simulated_once() {
    let mut s = session();
    s.execute("machining.setup.add", &json!({"body": "A"})).expect("setup");
    let bottom = bottom_of(&mut s, "A");
    let face = json!({"body": "A", "index": bottom});
    s.execute("machining.setup.edit", &json!({"setup": 1, "stock": {"mode": "model_box"}})).expect("edited");
    // Tool 1 is 3.175 mm.
    s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "face": face})).expect("contour");
    let dir = std::env::temp_dir().join(format!("solidcraft-machining-array-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("folder");
    let file = dir.join("array.nc");
    let post = |s: &mut Session| s.execute("machining.post", &json!({"setup": 1, "path": file.to_string_lossy(), "text": true})).expect("posted");
    let one = post(&mut s);

    let count = json!({"mode": "count", "columns": 3, "rows": 2, "spacing_x": 10, "spacing_y": 5});
    let edited = s.execute("machining.setup.edit", &json!({"setup": 1, "array": count})).expect("edited");
    assert_eq!(setup(&edited)["stock_box"]["size"], json!([140.0, 65.0, 6.0]), "the stock it needs");
    assert_eq!(setup(&edited)["layout"], json!({"columns": 3, "rows": 2, "parts": 6, "step": [50.0, 35.0]}));
    let all = post(&mut s);
    assert_eq!((all["parts"].as_u64(), all["too_close"].as_str()), (Some(6), None));
    let ratio = all["minutes"].as_f64().expect("minutes") / one["minutes"].as_f64().expect("minutes");
    assert!((ratio - 6.0).abs() < 1e-9, "{ratio}");
    // The same outline, reaching two steps further in X and one in Y.
    let text = |v: &Value| v["text"].as_str().expect("text").to_string();
    for (axis, further) in [('X', 100.0), ('Y', 35.0)] {
        let ((a, b), (c, d)) = (reach(&text(&one), axis), reach(&text(&all), axis));
        assert!((a - c).abs() < 1e-3 && (d - b - further).abs() < 1e-3, "{axis}: {a} {b} {c} {d}");
    }
    assert_eq!(all["tool_changes"], 0);
    assert!(text(&all).contains("Contour 1 part 6"));

    // The simulation: the first part alone, in the stock up to its neighbours, cut as designed.
    let sim = s.execute("machining.simulate", &json!({"setup": 1, "cells": 60000, "check": true, "problems": true})).expect("simulated");
    let first = s.execute("machining.project", &json!({})).expect("project");
    assert_eq!(sim["tool"], setup(&json!({ "project": first }))["operations"][0]["tool"], "the view draws the operation's own tool");
    let path = s.execute("machining.toolpath", &json!({"operation": 2})).expect("path");
    assert!(sim["total_minutes"].as_f64() < all["minutes"].as_f64().map(|m| m / 3.0), "{path}");
    assert_eq!(sim["stock_volume"].as_f64().map(f64::round), Some(50.0 * 35.0 * 6.0));
    assert_eq!(sim["check"]["gouge_area"], 0.0);
    assert!(sim["check"]["part_area"].as_f64().is_some_and(|a| (a - 1200.0).abs() < 60.0), "A alone: {}", sim["check"]["part_area"]);

    // Closer than the cutter is wide: both say so.
    let tight = json!({"mode": "count", "columns": 2, "rows": 1, "spacing_x": 2, "spacing_y": 0});
    s.execute("machining.setup.edit", &json!({"setup": 1, "array": tight})).expect("edited");
    assert!(post(&mut s)["too_close"].as_str().is_some_and(|w| w.contains("3.18 mm")));
    let sim = s.execute("machining.simulate", &json!({"setup": 1, "cells": 60000})).expect("simulated");
    assert!(sim["too_close"].is_string());

    // A fixed stock filled with as many as fit; one too small for any is refused.
    let fill = json!({"mode": "fill", "spacing_x": 10, "spacing_y": 10});
    let stock = |x: f64| json!({"mode": "fixed", "x": x, "y": 75, "z": 6, "place": "lower_left"});
    let filled = s.execute("machining.setup.edit", &json!({"setup": 1, "array": fill, "stock": stock(200.0)})).expect("filled");
    assert_eq!((setup(&filled)["layout"]["columns"].as_u64(), setup(&filled)["layout"]["rows"].as_u64()), (Some(4), Some(2)));
    assert!(s.execute("machining.setup.edit", &json!({"setup": 1, "stock": stock(39.0)})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setup_takes_a_bodys_box_as_stock_a_turned_zero_and_program_options() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 60, "width": 40, "height": 20, "center": [22, 16, 0], "operation": "new", "body_name": "Blank"}))
        .expect("box");
    s.execute("machining.setup.add", &json!({"body": "A"})).expect("setup");
    let edit = |s: &mut Session, p: Value| {
        let mut all = json!({"setup": 1});
        all.as_object_mut().expect("object").extend(p.as_object().expect("object").clone());
        s.execute("machining.setup.edit", &all)
    };
    let boxes = s.execute("inspect.measure", &json!({"bodies": ["Blank"]})).expect("measured")["bodies"][0]["bbox"].clone();
    let edited = edit(&mut s, json!({"stock_body": "Blank"})).expect("edited");
    assert_eq!((&setup(&edited)["stock_box"]["min"], &setup(&edited)["stock_box"]["max"]), (&boxes["min"], &boxes["max"]));
    assert_eq!(setup(&edited)["stock"]["mode"], "fixed");
    assert!(edit(&mut s, json!({"stock_body": "A"})).is_err());
    assert!(edit(&mut s, json!({"stock_body": "B"})).is_err(), "A is not inside B");
    let edited = edit(&mut s, json!({"stock": {"mode": "model_box"}})).expect("edited");
    assert!(setup(&edited)["stock_body"].is_null());

    let zero = json!({"from": "part", "corner": "front_left", "height": "stock_bottom", "turn": "y_plus"});
    let program = json!({"name": "Lid top", "comment": "Clamp at the corners", "work_offset": 55});
    edit(&mut s, json!({"origin": zero, "program": program})).expect("edited");
    let bottom = bottom_of(&mut s, "A");
    s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "face": {"body": "A", "index": bottom}})).expect("contour");
    let dir = std::env::temp_dir().join(format!("solidcraft-machining-turned-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("folder");
    s.execute("file.save_as", &json!({"path": dir.join("lid.solidcraft").to_string_lossy()})).expect("saved");
    let posted = s.execute("machining.post", &json!({"setup": 1, "text": true})).expect("posted");
    assert!(posted["file"].as_str().is_some_and(|f| f.ends_with("lid-Lid-top.nc")), "{}", posted["file"]);
    let text = posted["text"].as_str().expect("text");
    assert!(text.contains("\nG55\n") && text.contains("(Clamp at the corners)"), "{text}");
    // A is 40 along X and 30 along Y: turned, 30 along the machine's X. One tool radius outside.
    let (x, y) = (reach(text, 'X'), reach(text, 'Y'));
    assert!((x.0 + 1.5875).abs() < 2e-3 && (x.1 - 31.5875).abs() < 2e-3, "{x:?}");
    assert!((y.0 + 1.5875).abs() < 2e-3 && (y.1 - 41.5875).abs() < 2e-3, "{y:?}");
    // The simulation sees the same cut where the design is.
    let sim = s.execute("machining.simulate", &json!({"setup": 1, "cells": 60000, "check": true})).expect("simulated");
    assert_eq!(sim["check"]["gouge_area"], 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}
