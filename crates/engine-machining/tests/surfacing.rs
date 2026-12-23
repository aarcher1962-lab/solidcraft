//! 3D operations on a real body: a dome standing on a block.

use serde_json::{Value, json};
use solidcraft_engine::Session;

/// A starter tool library of this test run's own, so no test reads or changes the user's.
fn own_library() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("solidcraft-surfacing-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        solidcraft_engine_machining::tools::use_library_dir(Some(dir));
    });
}

/// A 40 × 30 × 6 mm block with a dome of radius 9 on it, and a setup with 2 mm of stock on top.
fn domed() -> (Session, [f64; 3]) {
    solidcraft_engine_app::install();
    own_library();
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 6, "body_name": "Part"})).expect("block");
    let added = s.execute("machining.setup.add", &json!({"body": "Part"})).expect("setup");
    let min: [f64; 3] = serde_json::from_value(added["project"]["model_box"]["min"].clone()).expect("min");
    let middle = [min[0] + 20.0, min[1] + 15.0, min[2] + 6.0];
    s.execute("solid.sphere", &json!({"diameter": 18, "center": middle, "operation": "join", "targets": ["Part"]})).expect("dome");
    (s, middle)
}

fn faces(s: &mut Session, want: impl Fn(&Value) -> bool) -> Vec<Value> {
    let listed = s.execute("model.faces", &json!({"body": "Part"})).expect("faces");
    let all = listed["faces"].as_array().expect("rows");
    all.iter().filter(|f| want(f)).map(|f| json!({"body": "Part", "index": f["index"]})).collect()
}

/// The edges along X at the block's top, one at each side.
fn sides(s: &mut Session, top: f64) -> Vec<Value> {
    let listed = s.execute("model.edges", &json!({"body": "Part"})).expect("edges");
    let ends = |e: &Value| -> Option<[[f64; 3]; 2]> {
        Some([serde_json::from_value(e["start"].clone()).ok()?, serde_json::from_value(e["end"].clone()).ok()?])
    };
    let along = |e: &&Value| ends(e).is_some_and(|[a, b]| (a[2] - top).abs() < 1e-6 && (b[2] - top).abs() < 1e-6 && (a[0] - b[0]).abs() > 30.0);
    listed["edges"].as_array().expect("rows").iter().filter(along).map(|e| json!({"body": "Part", "index": e["index"]})).collect()
}

/// A tool of 4 mm of the shape asked for.
fn tool(s: &mut Session, kind: &str) -> u64 {
    let id = s.execute("machining.tools.add", &json!({"kind": kind})).expect("adds")["tool"].as_u64().expect("id");
    let changes = json!({"diameter": 4, "shank_diameter": 4, "flute_length": 20, "stickout": 30});
    s.execute("machining.tools.edit", &json!({"tool": id, "changes": changes})).expect("edits");
    id
}

const KINDS: [&str; 18] = [
    "adaptive3d",
    "pocket3d",
    "steep_shallow",
    "flat",
    "parallel",
    "scallop",
    "contour3d",
    "ramp",
    "pencil",
    "spiral",
    "radial",
    "morphed_spiral",
    "project_curves",
    "blend",
    "morph",
    "flow",
    "geodesic",
    "corner",
];

#[test]
fn every_3d_operation_cuts_a_real_part_without_harming_it() {
    let (mut s, middle) = domed();
    let (ball, mill) = (tool(&mut s, "ball_end_mill"), tool(&mut s, "flat_end_mill"));
    let edges = sides(&mut s, middle[2]);
    assert_eq!(edges.len(), 2);
    let dome = faces(&mut s, |f| f["surface_type"] == "sphere");
    assert!(!dome.is_empty());
    for kind in KINDS {
        let t = if ["adaptive3d", "pocket3d", "flat"].contains(&kind) { mill } else { ball };
        let picks_edges = ["project_curves", "blend", "morph"].contains(&kind);
        let p = json!({"setup": 1, "kind": kind, "tool": t, "edges": if picks_edges { json!(edges) } else { json!([]) },
            "faces": if kind == "flow" { json!(dome) } else { json!([]) }, "options": {"floor_to_leave": 0.0}, "stock_to_leave": 0.0});
        let id = s.execute("machining.operation.add", &p).unwrap_or_else(|e| panic!("{kind}: {e}"))["operation"].clone();
        let path = s.execute("machining.toolpath", &json!({"operation": id})).unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert!(path["cut_length"].as_f64().is_some_and(|l| l > 10.0), "{kind}");
        // On its own against the design: whatever it leaves, it must not cut into the part.
        let seen = s
            .execute("machining.simulate", &json!({"setup": 1, "check": true, "cells": 250_000, "side": 80}))
            .unwrap_or_else(|e| panic!("{kind}: {e}"));
        let deepest = seen["check"]["gouge_depth"].as_f64().unwrap_or(0.0).abs();
        assert!(deepest < 0.1, "{kind} cuts {deepest} mm into the part");
        s.execute("machining.post", &json!({"setup": 1, "path": std::env::temp_dir().join(format!("m3d-{}.nc", std::process::id()))}))
            .unwrap_or_else(|e| panic!("{kind}: {e}"));
        s.execute("machining.operation.remove", &json!({"operation": id})).expect("removes");
    }
}

#[test]
fn the_3d_ribbon_commands_choose_a_tool_and_need_no_pick() {
    let (mut s, middle) = domed();
    for kind in KINDS {
        let p = match kind {
            "flow" => json!({"faces": faces(&mut s, |f| f["surface_type"] == "sphere")}),
            "project_curves" | "blend" | "morph" => json!({"edges": sides(&mut s, middle[2])}),
            _ => json!({}),
        };
        let added = s.execute(&format!("machining.{kind}"), &p).unwrap_or_else(|e| panic!("{kind}: {e}"));
        let ops = added["project"]["setups"][0]["operations"].as_array().expect("operations");
        let shape = &ops.last().expect("added")["tool"]["shape"]["kind"];
        let square = ["adaptive3d", "pocket3d", "flat"].contains(&kind);
        assert_eq!(shape, if square { "flat_end_mill" } else { "ball_end_mill" }, "{kind}");
    }
    for kind in ["flow", "project_curves", "blend", "morph"] {
        assert!(s.execute(&format!("machining.{kind}"), &json!({})).is_err(), "{kind} has nothing to follow");
    }
}

#[test]
fn hostile_3d_settings_are_refused() {
    let (mut s, _) = domed();
    let t = tool(&mut s, "ball_end_mill");
    let mut add = |options: Value| s.execute("machining.operation.add", &json!({"setup": 1, "kind": "parallel", "tool": t, "options": options}));
    assert!(add(json!({"strategy": "ramp"})).is_err());
    assert!(add(json!({"tolerance": 0})).is_err());
    assert!(add(json!({"slope_from": 80, "slope_to": 10})).is_err());
    assert!(add(json!({"stepover": -1})).is_err());
    assert!(add(json!({"no_such": 1})).is_err());
    assert!(
        s.execute("machining.operation.add", &json!({"setup": 1, "kind": "parallel", "tool": t, "faces": [{"body": "Part", "index": 999}]})).is_err()
    );
    assert!(
        s.execute("machining.operation.add", &json!({"setup": 1, "kind": "parallel", "tool": t, "faces": [{"body": "Other", "index": 0}]})).is_err()
    );
}
