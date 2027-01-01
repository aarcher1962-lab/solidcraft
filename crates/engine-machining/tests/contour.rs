//! A 2D contour read from real model faces: the toolpath runs one tool radius outside the exact
//! outline, at the right depths.

use serde_json::{Value, json};
use solidcraft_engine::{Sel, Session};

/// A starter tool library of this test run's own, so no test reads or changes the user's.
fn own_library() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("solidcraft-contour-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        solidcraft_engine_machining::tools::use_library_dir(Some(dir));
    });
}

fn session() -> Session {
    solidcraft_engine_app::install();
    own_library();
    Session::default()
}

/// The index of `body`'s flat face whose normal points along `nz` (±1).
fn flat_face(s: &mut Session, body: &str, nz: f64) -> u64 {
    let faces = s.execute("model.faces", &json!({ "body": body })).expect("faces");
    faces["faces"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|f| f["plane_normal"][2].as_f64().is_some_and(|z| (z - nz).abs() < 1e-6))
        .and_then(|f| f["index"].as_u64())
        .expect("a flat face that way")
}

/// The XY box and lowest Z of the toolpath's cutting strokes at its deepest pass.
fn deepest(path: &Value) -> ([f64; 4], f64) {
    let points: Vec<[f64; 3]> = path["preview"]
        .as_array()
        .expect("strokes")
        .iter()
        .filter(|s| s["rapid"] == false)
        .flat_map(|s| s["points"].as_array().cloned().unwrap_or_default())
        .map(|p| serde_json::from_value(p).expect("point"))
        .collect();
    let low = points.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for p in points.iter().filter(|p| (p[2] - low).abs() < 1e-9) {
        b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
    }
    (b, low)
}

#[test]
fn a_box_is_cut_out_one_tool_radius_outside() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 100, "width": 60, "height": 8, "body_name": "Plate"})).expect("box");
    let measured = s.execute("machining.setup.add", &json!({})).expect("setup");
    let model: Vec<f64> = serde_json::from_value(measured["project"]["model_box"]["min"].clone()).expect("min");
    let max: Vec<f64> = serde_json::from_value(measured["project"]["model_box"]["max"].clone()).expect("max");
    let bottom = flat_face(&mut s, "Plate", -1.0);
    let added = s
        .execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "face": {"body": "Plate", "index": bottom}, "bottom_offset": -0.3}))
        .expect("contour");
    let op = added["operation"].as_u64().expect("id");
    assert_eq!(added["project"]["setups"][0]["operations"][0]["name"], "Contour 1");
    assert_eq!(added["project"]["setups"][0]["operations"][0]["tool"]["diameter"], 3.175, "the tool is copied in");

    let path = s.execute("machining.toolpath", &json!({"operation": op})).expect("toolpath");
    // Stock top is 1 mm above the plate; cut 0.3 mm into the spoilboard: 9.3 mm in 1 mm steps.
    assert_eq!(path["passes"], 10);
    let ([x0, y0, x1, y1], low) = deepest(&path);
    let r = 3.175 / 2.0;
    assert!((low - (model[2] - 0.3)).abs() < 1e-6, "{low}");
    assert!((x0 - (model[0] - r)).abs() < 1e-6 && (y0 - (model[1] - r)).abs() < 1e-6, "{x0} {y0} {model:?}");
    assert!((x1 - (max[0] + r)).abs() < 1e-6 && (y1 - (max[1] + r)).abs() < 1e-6, "{x1} {y1} {max:?}");
    assert!(path["minutes"].as_f64().is_some_and(|m| m > 0.0));
}

#[test]
fn a_round_part_is_cut_with_arcs_and_the_picked_face_is_used() {
    let mut s = session();
    s.execute("solid.cylinder", &json!({"diameter": 40, "height": 5, "body_name": "Disc"})).expect("cylinder");
    s.execute("machining.setup.add", &json!({})).expect("setup");
    let bottom = flat_face(&mut s, "Disc", -1.0);
    // No face given: the one picked in the design.
    s.selection = vec![Sel::Face { body: "Disc".into(), index: usize::try_from(bottom).expect("index"), point: Default::default() }];
    let added = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1})).expect("contour");
    let op = added["operation"].as_u64().expect("id");
    let path = s.execute("machining.toolpath", &json!({"operation": op, "moves": true})).expect("toolpath");
    let r = 20.0 + 3.175 / 2.0;
    let arcs: Vec<&Value> = path["moves"].as_array().expect("moves").iter().filter(|m| m["kind"] == "arc").collect();
    assert!(!arcs.is_empty(), "the circle is cut as arcs, not chords");
    for a in arcs {
        let (x, y) = (
            a["to"][0].as_f64().expect("x") - a["centre"][0].as_f64().expect("cx"),
            a["to"][1].as_f64().expect("y") - a["centre"][1].as_f64().expect("cy"),
        );
        assert!(((x * x + y * y).sqrt() - r).abs() < 1e-6);
    }
}

#[test]
fn faces_that_cannot_be_contoured_are_refused() {
    let mut s = session();
    s.execute("solid.cylinder", &json!({"diameter": 40, "height": 5, "body_name": "Disc"})).expect("cylinder");
    s.execute("machining.setup.add", &json!({})).expect("setup");
    let faces = s.execute("model.faces", &json!({"body": "Disc"})).expect("faces");
    let side =
        faces["faces"].as_array().expect("rows").iter().find(|f| f["surface_type"] == "cylinder").and_then(|f| f["index"].as_u64()).expect("side");
    let e = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "face": {"body": "Disc", "index": side}})).expect_err("curved");
    assert!(e.to_string().contains("flat face"), "{e}");
    let e = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1})).expect_err("nothing picked");
    assert!(e.to_string().contains("select"), "{e}");
    let top = flat_face(&mut s, "Disc", 1.0);
    let e = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 999, "face": {"body": "Disc", "index": top}})).expect_err("no tool");
    assert!(e.to_string().contains("999"), "{e}");
}

#[test]
fn a_setup_posts_grbl_code_in_work_coordinates() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 100, "width": 60, "height": 8, "body_name": "Plate"})).expect("box");
    s.execute("machining.setup.add", &json!({})).expect("setup");
    let unsaved = s.execute("machining.post", &json!({"setup": 1})).expect_err("nothing to post yet");
    assert!(unsaved.to_string().contains("no operations"), "{unsaved}");
    let bottom = flat_face(&mut s, "Plate", -1.0);
    s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "face": {"body": "Plate", "index": bottom}, "bottom_offset": -0.3}))
        .expect("contour");
    let refused = s.execute("machining.post", &json!({"setup": 1})).expect_err("an unsaved design has no folder");
    assert!(refused.to_string().contains("save the design first"), "{refused}");

    let dir = std::env::temp_dir().join(format!("machining-post-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("plate.nc");
    let posted = s.execute("machining.post", &json!({"setup": 1, "path": file.to_string_lossy(), "text": true})).expect("posted");
    let text = std::fs::read_to_string(&file).expect("written");
    assert_eq!(posted["text"].as_str(), Some(text.as_str()));
    assert_eq!(posted["operations"], 1);
    assert_eq!(posted["tool_changes"], 0);
    assert!(text.contains("G21 G90 G17 G94\nG54\n"), "{text}");
    assert!(text.trim_end().ends_with("M5\nG53 G0 Z0\nG53 G0 X0 Y0\nM30"));
    assert!(!text.lines().any(|l| l.starts_with("M6") || l.starts_with("G8")), "GRBL has no tool changer or canned cycles");
    // Zero is on the stock top (1 mm above the plate); the deepest cut is 0.3 mm under the plate.
    let lowest = text
        .lines()
        .filter(|l| l.starts_with("G1"))
        .filter_map(|l| l.split_whitespace().find_map(|w| w.strip_prefix('Z')).and_then(|v| v.parse::<f64>().ok()))
        .fold(f64::INFINITY, f64::min);
    assert!((lowest - -9.3).abs() < 1e-9, "lowest Z {lowest}");
    // Front-left zero: every cut is at X, Y > 0 (the stock's 2 mm side margin is wider than the cutter's radius).
    for l in text.lines().filter(|l| l.starts_with("G1") || l.starts_with("G2 ") || l.starts_with("G3 ")) {
        for w in l.split_whitespace().filter(|w| w.starts_with('X') || w.starts_with('Y')) {
            let v: f64 = w[1..].parse().expect("number");
            assert!(v > 0.0, "{l}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn holding_tabs_are_set_through_the_commands() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 100, "width": 60, "height": 8, "body_name": "Plate"})).expect("box");
    s.execute("machining.setup.add", &json!({})).expect("setup");
    let bottom = flat_face(&mut s, "Plate", -1.0);
    let model_low = flat_low(&mut s);
    let added = s
        .execute(
            "machining.operation.add",
            &json!({"setup": 1, "tool": 1, "face": {"body": "Plate", "index": bottom}, "bottom_offset": -0.3, "tabs": {"count": 4}}),
        )
        .expect("contour");
    let op = added["operation"].as_u64().expect("id");
    assert_eq!(added["project"]["setups"][0]["operations"][0]["tabs"], json!({"count": 4, "width": 6.0, "height": 1.5, "shape": "rectangular"}));
    let tab_top = model_low - 0.3 + 1.5;
    let at_tab_top = |path: &Value| {
        path["preview"]
            .as_array()
            .expect("strokes")
            .iter()
            .filter(|s| s["rapid"] == false)
            .flat_map(|s| s["points"].as_array().cloned().unwrap_or_default())
            .any(|p| p[2].as_f64().is_some_and(|z| (z - tab_top).abs() < 1e-9))
    };
    let path = s.execute("machining.toolpath", &json!({"operation": op})).expect("toolpath");
    assert!(at_tab_top(&path), "the deep passes go over the tabs");

    // Taller than the cut: refused when the toolpath is made, with the reason.
    // Triangular ones keep the rest, and still reach the tab's top.
    let sloped = s.execute("machining.operation.edit", &json!({"operation": op, "tabs": {"shape": "triangular"}})).expect("sloped");
    assert_eq!(sloped["project"]["setups"][0]["operations"][0]["tabs"], json!({"count": 4, "width": 6.0, "height": 1.5, "shape": "triangular"}));
    s.execute("machining.operation.edit", &json!({"operation": op, "tabs": {"height": 20}})).expect("stored");
    let refused = s.execute("machining.toolpath", &json!({"operation": op})).expect_err("too tall");
    assert!(refused.to_string().contains("tabs"), "{refused}");
    // Placed by hand: the count follows, and the tab is where it was put.
    let outline = s.execute("machining.outlines", &json!({"setup": 1, "faces": [{"body": "Plate", "index": bottom}]})).expect("outline");
    let corner = &outline["outlines"][0]["vertices"][0];
    let spot = [corner["x"].as_f64().expect("x").signum() * 20.0, corner["y"].as_f64().expect("y"), model_low];
    let placed = s
        .execute("machining.operation.edit", &json!({"operation": op, "tabs": {"height": 1.5, "count": 9}, "options": {"tab_spots": [spot]}}))
        .expect("placed");
    assert_eq!(placed["project"]["setups"][0]["operations"][0]["tabs"]["count"], 1);
    let path = s.execute("machining.toolpath", &json!({"operation": op})).expect("toolpath");
    assert!(at_tab_top(&path));
    s.execute("machining.operation.edit", &json!({"operation": op, "options": {"tab_spots": null}})).expect("spread again");
    // Out of range: refused, changing nothing.
    assert!(s.execute("machining.operation.edit", &json!({"operation": op, "tabs": {"count": 1000}})).is_err());
    s.execute("machining.operation.edit", &json!({"operation": op, "tabs": {"count": 0, "height": 1.5}})).expect("no tabs");
    let path = s.execute("machining.toolpath", &json!({"operation": op})).expect("toolpath");
    assert!(!at_tab_top(&path), "no tabs, no bridges");
}

/// The model's lowest Z.
fn flat_low(s: &mut Session) -> f64 {
    let p = s.execute("machining.project", &json!({})).expect("project");
    p["model_box"]["min"][2].as_f64().expect("min z")
}

#[test]
fn a_pocket_clears_round_a_boss_and_over_a_hole() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 60, "width": 40, "height": 10, "body_name": "Block"})).expect("box");
    let measured = s.execute("machining.setup.add", &json!({})).expect("setup");
    let min: Vec<f64> = serde_json::from_value(measured["project"]["model_box"]["min"].clone()).expect("min");
    let max: Vec<f64> = serde_json::from_value(measured["project"]["model_box"]["max"].clone()).expect("max");
    let (cx, cy, top) = ((min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, max[2]);
    // A boss standing on the top face (an island), and a hole through it (not one).
    s.execute("solid.cylinder", &json!({"diameter": 10, "height": 5, "base": [cx - 10.0, cy, top], "operation": "join", "targets": ["Block"]}))
        .expect("boss");
    s.execute("solid.cylinder", &json!({"diameter": 6, "height": 10, "base": [cx + 15.0, cy, min[2]], "operation": "cut", "targets": ["Block"]}))
        .expect("hole");
    let faces = s.execute("model.faces", &json!({"body": "Block"})).expect("faces");
    let floor = faces["faces"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|f| {
            f["plane_normal"][2].as_f64().is_some_and(|z| (z - 1.0).abs() < 1e-6) && f["centroid"][2].as_f64().is_some_and(|z| (z - top).abs() < 1e-6)
        })
        .find_map(|f| f["index"].as_u64())
        .expect("the block's top");
    let added = s
        .execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "pocket", "face": {"body": "Block", "index": floor}}))
        .expect("pocket");
    assert_eq!(added["project"]["setups"][0]["operations"][0]["name"], "Pocket 1");
    assert_eq!(added["project"]["setups"][0]["operations"][0]["kind"], "pocket");
    let op = added["operation"].as_u64().expect("id");
    let refused = s.execute("machining.operation.edit", &json!({"operation": op, "tabs": {"count": 2}})).expect_err("no tabs on a pocket");
    assert!(refused.to_string().contains("no holding tabs"), "{refused}");

    let path = s.execute("machining.toolpath", &json!({"operation": op})).expect("toolpath");
    // Stock top: 1 mm over the boss; the floor is the block's top: 6 mm in 1 mm passes.
    assert_eq!(path["passes"], 6);
    // The stepdown chosen per operation: a number of passes, a pass depth, or back to automatic.
    let passes = |s: &mut solidcraft_engine::Session| s.execute("machining.toolpath", &json!({"operation": op})).expect("toolpath")["passes"].clone();
    let two = s.execute("machining.operation.edit", &json!({"operation": op, "stepdown": {"mode": "passes", "passes": 2}})).expect("two passes");
    assert_eq!(two["project"]["setups"][0]["operations"][0]["stepdown"], json!({"mode": "passes", "passes": 2, "depth": 0.0}));
    assert_eq!(passes(&mut s), 2);
    s.execute("machining.operation.edit", &json!({"operation": op, "stepdown": {"mode": "depth", "depth": 4.0}})).expect("4 mm");
    assert_eq!(passes(&mut s), 2, "6 mm in passes of at most 4");
    let auto = s.execute("machining.operation.edit", &json!({"operation": op, "stepdown": {"mode": "auto"}})).expect("auto");
    assert_eq!(auto["project"]["setups"][0]["operations"][0]["stepdown"], json!({"mode": "auto", "passes": 2, "depth": 4.0}), "typed values kept");
    assert_eq!(passes(&mut s), 6);
    for bad in [json!({"mode": "passes", "passes": 0}), json!({"mode": "depth", "depth": -1.0}), json!({"mode": "sideways"}), json!({"passes": 1e12})]
    {
        assert!(s.execute("machining.operation.edit", &json!({"operation": op, "stepdown": bad})).is_err(), "{bad}");
    }
    s.execute("machining.operation.edit", &json!({"operation": op, "stepdown": {"passes": 0, "depth": 0.0}})).expect("cleared");
    let r = 3.175 / 2.0;
    let floor_points: Vec<[f64; 3]> = path["preview"]
        .as_array()
        .expect("strokes")
        .iter()
        .filter(|s| s["rapid"] == false)
        .flat_map(|s| s["points"].as_array().cloned().unwrap_or_default())
        .filter_map(|p| serde_json::from_value::<[f64; 3]>(p).ok())
        .filter(|p| (p[2] - top).abs() < 1e-9)
        .collect();
    assert!(!floor_points.is_empty());
    let off_boss = floor_points.iter().map(|p| cad_geom::det::hypot(p[0] - (cx - 10.0), p[1] - cy)).fold(f64::INFINITY, f64::min);
    assert!(off_boss >= 5.0 + r - 0.06, "the cutter stays a radius off the boss: {off_boss}");
    let to_hole = floor_points.iter().map(|p| cad_geom::det::hypot(p[0] - (cx + 15.0), p[1] - cy)).fold(f64::INFINITY, f64::min);
    // Round an island the cutter's centre stays 3 + r away; over a hole it comes closer.
    assert!(to_hole < 3.0 + r - 0.5, "the hole is no island: the floor is cleared over it; closest {to_hole}");

    // Adaptive clearing of the same floor: one 6 mm level (within twice the tool), the same islands.
    let refused = s.execute("machining.operation.edit", &json!({"operation": op, "load": 1.0})).expect_err("a pocket has no load width");
    assert!(refused.to_string().contains("only adaptive clearing"), "{refused}");
    let added = s
        .execute(
            "machining.operation.add",
            &json!({"setup": 1, "tool": 1, "kind": "adaptive", "face": {"body": "Block", "index": floor}, "load": 1.5}),
        )
        .expect("adaptive");
    let ops = &added["project"]["setups"][0]["operations"];
    assert_eq!(ops[1]["name"], "Adaptive 2", "numbered among the setup's operations");
    assert_eq!(ops[1]["kind"], "adaptive");
    let adaptive = added["operation"].as_u64().expect("id");
    let refused = s.execute("machining.operation.edit", &json!({"operation": adaptive, "peck": 1.0})).expect_err("no pecks");
    assert!(refused.to_string().contains("only drilling"), "{refused}");
    let path = s.execute("machining.toolpath", &json!({"operation": adaptive})).expect("adaptive toolpath");
    assert_eq!(path["passes"], 1, "6 mm in one level");
    let floor_points: Vec<[f64; 3]> = path["preview"]
        .as_array()
        .expect("strokes")
        .iter()
        .filter(|s| s["rapid"] == false)
        .flat_map(|s| s["points"].as_array().cloned().unwrap_or_default())
        .filter_map(|p| serde_json::from_value::<[f64; 3]>(p).ok())
        .filter(|p| (p[2] - top).abs() < 1e-9)
        .collect();
    assert!(floor_points.len() > 50);
    let off_boss = floor_points.iter().map(|p| cad_geom::det::hypot(p[0] - (cx - 10.0), p[1] - cy)).fold(f64::INFINITY, f64::min);
    assert!(off_boss >= 5.0 + r - 0.06, "the cutter stays a radius off the boss: {off_boss}");
    let inside =
        floor_points.iter().all(|p| p[0] >= min[0] + r - 1e-6 && p[0] <= max[0] - r + 1e-6 && p[1] >= min[1] + r - 1e-6 && p[1] <= max[1] - r + 1e-6);
    assert!(inside, "the cutter's centre stays a radius inside the walls");

    // The posted program, pocket then adaptive, replayed against the stock: no crash, no rub,
    // and the floor cut down to its height round the boss.
    let whole = s.execute("machining.simulate", &json!({"setup": 1, "cells": 200000})).expect("simulates");
    assert_eq!(whole["warning_count"], 0, "{}", whole["warnings"]);
    let total = whole["total_minutes"].as_f64().expect("total");
    assert!((whole["minutes"].as_f64().expect("minutes") - total).abs() < 1e-9);
    assert!(whole["removed"].as_f64().expect("removed") > 0.0);
    let map = &whole["heights"];
    let (nx, ny) = (map["nx"].as_u64().expect("nx"), map["ny"].as_u64().expect("ny"));
    assert!(nx.max(ny) <= 160 && map["z"].as_array().map(Vec::len) == Some((nx * ny) as usize));
    let lowest = map["z"].as_array().expect("z").iter().filter_map(Value::as_f64).fold(f64::INFINITY, f64::min);
    assert!((lowest - top).abs() < 1e-3, "the floor is cut to {top}, lowest {lowest}");
    // Halfway, then on to the end: the kept replay carries on and ends the same.
    let half = s.execute("machining.simulate", &json!({"setup": 1, "cells": 200000, "minutes": total / 2.0})).expect("halfway");
    assert!(half["removed"].as_f64().expect("removed") < whole["removed"].as_f64().expect("removed"));
    let again = s.execute("machining.simulate", &json!({"setup": 1, "cells": 200000})).expect("to the end");
    assert!((again["removed"].as_f64().expect("removed") - whole["removed"].as_f64().expect("removed")).abs() < 1e-6 * total.max(1.0) * 1e3);
    for bad in [json!({"setup": 99}), json!({"setup": 1, "minutes": "soon"}), json!({"setup": 1, "side": -1}), json!({})] {
        assert!(s.execute("machining.simulate", &bad).is_err(), "{bad}");
    }
    let tiny = s.execute("machining.simulate", &json!({"setup": 1, "side": 0, "cells": 1, "minutes": -5})).expect("clamped, not refused");
    assert_eq!(tiny["minutes"], 0.0);

    // Checked against the design: the floor round the boss is cut to it, nowhere into it.
    let checked = s.execute("machining.simulate", &json!({"setup": 1, "cells": 200000, "check": true})).expect("checks");
    let check = &checked["check"];
    let classes = check["class"].as_array().expect("classes");
    assert_eq!(classes.len() as u64, checked["heights"]["nx"].as_u64().expect("nx") * checked["heights"]["ny"].as_u64().expect("ny"));
    assert_eq!(check["gouge_area"], 0.0, "{check}");
    assert!(check["part_area"].as_f64().expect("area") > 0.0);
    assert!(classes.iter().any(|c| c == 1), "some of the part is as designed");
    assert!(whole.get("check").is_none(), "only checked when asked");
    // The pocket taken half a millimetre below its floor gouges the part.
    s.execute("machining.operation.edit", &json!({"operation": op, "bottom_offset": -0.5})).expect("deeper");
    let gouged = s.execute("machining.simulate", &json!({"setup": 1, "cells": 200000, "check": true})).expect("checks");
    let depth = gouged["check"]["gouge_depth"].as_f64().expect("depth");
    assert!((depth - 0.5).abs() < 1e-3, "{}", gouged["check"]);
    assert!(gouged["check"]["gouge_area"].as_f64().expect("area") > 100.0);
    assert!(gouged["check"]["class"].as_array().expect("classes").iter().any(|c| c == 2));
    // Its moment is listed whatever moment is shown, and going back to there shows it.
    let start = s.execute("machining.simulate", &json!({"setup": 1, "cells": 200000, "minutes": 0, "check": true, "problems": true})).expect("start");
    assert_eq!(start["check"]["gouge_area"], 0.0);
    let first = &start["problems"][0];
    assert_eq!(first["kind"], "gouge", "{first}");
    let at = first["minutes"].as_f64().expect("minutes");
    assert!(at > 0.0 && at < start["total_minutes"].as_f64().expect("total"));
    for minutes in [1e9, at] {
        let shown = s.execute("machining.simulate", &json!({"setup": 1, "cells": 200000, "minutes": minutes, "check": true})).expect("there");
        assert!(shown["check"]["gouge_area"].as_f64().expect("area") > 0.0, "at {minutes}");
        assert!(shown.get("problems").is_none(), "only listed when asked");
    }
    s.execute("machining.operation.edit", &json!({"operation": op, "bottom_offset": 0.0})).expect("back");

    let too_wide = s.execute("machining.operation.edit", &json!({"operation": adaptive, "load": 3.0})).expect("edits");
    assert_eq!(too_wide["project"]["setups"][0]["operations"][1]["load"], 3.0);
    let refused = s.execute("machining.toolpath", &json!({"operation": adaptive})).expect_err("over half the tool");
    assert!(refused.to_string().contains("load width"), "{refused}");
}

#[test]
fn holes_are_drilled_or_bored_by_their_walls() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 60, "width": 40, "height": 10, "body_name": "Block"})).expect("box");
    let measured = s.execute("machining.setup.add", &json!({})).expect("setup");
    let min: Vec<f64> = serde_json::from_value(measured["project"]["model_box"]["min"].clone()).expect("min");
    let max: Vec<f64> = serde_json::from_value(measured["project"]["model_box"]["max"].clone()).expect("max");
    let (x0, y0) = (min[0], min[1]);
    for (x, d) in [(10.0, 3.0), (20.0, 3.0), (40.0, 12.0)] {
        s.execute(
            "solid.cylinder",
            &json!({"diameter": d, "height": 10, "base": [x0 + x, y0 + 20.0, min[2]], "operation": "cut", "targets": ["Block"]}),
        )
        .expect("hole");
    }
    s.execute(
        "solid.cylinder",
        &json!({"diameter": 6, "height": 3, "base": [x0 + 52.0, y0 + 8.0, max[2]], "operation": "join", "targets": ["Block"]}),
    )
    .expect("boss");
    let faces = s.execute("model.faces", &json!({"body": "Block"})).expect("faces");
    let walls: Vec<(f64, f64, u64)> = faces["faces"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|f| f["surface_type"] == "cylinder")
        .filter_map(|f| Some((f["centroid"][0].as_f64()? - x0, f["area"].as_f64()?, f["index"].as_u64()?)))
        .collect();
    let wall = |x: f64| walls.iter().find(|w| (w.0 - x).abs() < 0.5).map(|w| json!({"body": "Block", "index": w.2})).expect("wall");

    // The 3 mm drill (tool 6) drills the two small holes through, pecking.
    let added = s
        .execute(
            "machining.operation.add",
            &json!({"setup": 1, "tool": 6, "kind": "drill", "faces": [wall(10.0), wall(20.0)], "bottom_offset": -0.5, "peck": 3}),
        )
        .expect("drill");
    assert_eq!(added["project"]["setups"][0]["operations"][0]["name"], "Drill 1");
    let op = added["operation"].as_u64().expect("id");
    let path = s.execute("machining.toolpath", &json!({"operation": op, "moves": true})).expect("toolpath");
    let cuts: Vec<[f64; 3]> = path["moves"]
        .as_array()
        .expect("moves")
        .iter()
        .filter(|m| m["kind"] != "rapid")
        .filter_map(|m| serde_json::from_value(m["to"].clone()).ok())
        .collect();
    assert!(
        cuts.iter().all(|p| ((p[0] - x0 - 10.0).abs() < 1e-6 || (p[0] - x0 - 20.0).abs() < 1e-6) && (p[1] - y0 - 20.0).abs() < 1e-6),
        "straight down the centres"
    );
    let lowest = cuts.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
    assert!((lowest - (min[2] - 0.5)).abs() < 1e-6, "through by 0.5 mm: {lowest}");
    assert!(s.execute("machining.operation.edit", &json!({"operation": op, "stock_to_leave": 1})).is_err(), "no stock to leave in a hole");

    // The 6 mm end mill (tool 2; the boss makes the stock 14 mm deep) bores the 12 mm hole in a
    // helix; the drill can't.
    let bored = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 2, "kind": "drill", "faces": [wall(40.0)]})).expect("bore");
    let op = bored["operation"].as_u64().expect("id");
    let path = s.execute("machining.toolpath", &json!({"operation": op, "moves": true})).expect("toolpath");
    let widest = path["moves"]
        .as_array()
        .expect("moves")
        .iter()
        .filter(|m| m["kind"] == "arc")
        .filter_map(|m| Some(cad_geom::det::hypot(m["to"][0].as_f64()? - m["centre"][0].as_f64()?, m["to"][1].as_f64()? - m["centre"][1].as_f64()?)))
        .fold(0.0_f64, f64::max);
    assert!((widest - (6.0 - 3.0)).abs() < 1e-6, "the wall ring: {widest}");
    let e = s
        .execute("machining.operation.edit", &json!({"operation": op, "tool": 6}))
        .and_then(|_| s.execute("machining.toolpath", &json!({"operation": op})));
    assert!(e.is_err_and(|e| e.to_string().contains("can't bore")));

    // A boss's round side is no hole.
    let boss = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "drill", "faces": [wall(52.0)]})).expect_err("a boss");
    assert!(boss.to_string().contains("boss"), "{boss}");
}

#[test]
fn the_ribbons_new_operation_commands_fill_in_the_setup_and_tool() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 80, "width": 50, "height": 6, "body_name": "Plate"})).expect("box");
    let bottom = flat_face(&mut s, "Plate", -1.0);
    let top = flat_face(&mut s, "Plate", 1.0);
    let face = |index: u64| json!({"body": "Plate", "index": index});
    let refused = s.execute("machining.contour", &json!({"face": face(bottom)})).expect_err("no setup yet");
    assert!(refused.to_string().contains("setup"), "{refused}");
    s.execute("machining.setup.add", &json!({})).expect("setup");
    s.execute("machining.setup.add", &json!({})).expect("second setup");
    let added = s.execute("machining.contour", &json!({"face": face(bottom)})).expect("contour");
    // The last setup, and the library's first tool.
    let ops = &added["project"]["setups"][1]["operations"];
    assert_eq!(ops[0]["kind"], "contour", "{ops}");
    assert_eq!(ops[0]["tool"]["id"], 1);
    let pocket = s.execute("machining.pocket", &json!({"setup": 2, "face": face(top), "name": "Face off"})).expect("pocket");
    assert_eq!(pocket["project"]["setups"][1]["operations"][1]["name"], "Face off");
    assert_eq!(pocket["project"]["setups"][1]["operations"][1]["kind"], "pocket");
    let adaptive = s.execute("machining.adaptive", &json!({"face": face(top)})).expect("adaptive");
    assert_eq!(adaptive["project"]["setups"][1]["operations"][2]["kind"], "adaptive");
    let none = s.execute("machining.drill", &json!({})).expect_err("no holes picked");
    assert!(none.to_string().contains("holes"), "{none}");
    s.execute("machining.contour", &json!({"kind": "pocket"})).expect_err("the kind is fixed");
}

#[test]
fn moving_an_operation_changes_the_run_order_and_new_stock_modes_place() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 80, "width": 50, "height": 6, "body_name": "Plate"})).expect("box");
    let top = flat_face(&mut s, "Plate", 1.0);
    let bottom = flat_face(&mut s, "Plate", -1.0);
    let face = |index: u64| json!({"body": "Plate", "index": index});
    s.execute("machining.setup.add", &json!({})).expect("setup");
    let a = s.execute("machining.pocket", &json!({"face": face(top), "name": "First"})).expect("pocket")["operation"].clone();
    let b = s.execute("machining.contour", &json!({"face": face(bottom), "name": "Second"})).expect("contour")["operation"].clone();
    let moved = s.execute("machining.operation.move", &json!({"operation": b, "index": 0})).expect("moves");
    let ops = &moved["project"]["setups"][0]["operations"];
    assert_eq!((ops[0]["id"].clone(), ops[1]["id"].clone()), (b.clone(), a), "{ops}");
    s.execute("machining.operation.move", &json!({"operation": 999, "index": 0})).expect_err("no such operation");
    // Hiding a toolpath is kept with the operation, survives another edit, and changes no G-code.
    let before = s.execute("machining.toolpath", &json!({"operation": b, "moves": true})).expect("path");
    let edit = |s: &mut Session, p: Value| s.execute("machining.operation.edit", &p).expect("edit")["project"]["setups"][0]["operations"][0].clone();
    assert_eq!(edit(&mut s, json!({"operation": b, "visible": false}))["hidden"], json!(true));
    assert_eq!(edit(&mut s, json!({"operation": b, "name": "Renamed"}))["hidden"], json!(true));
    assert_eq!(s.execute("machining.toolpath", &json!({"operation": b, "moves": true})).expect("path"), before);
    assert_eq!(edit(&mut s, json!({"operation": b, "visible": true})).get("hidden"), None);
    s.execute("machining.operation.move", &json!({"operation": b, "index": -1})).expect_err("a negative place");
    // Six offsets and a lower-left fixed block place as asked.
    let offset = json!({"mode": "offset", "x_minus": 1, "x_plus": 2, "y_minus": 3, "y_plus": 4, "z_minus": 0, "z_plus": 1});
    let edited = s.execute("machining.setup.edit", &json!({"setup": 1, "stock": offset})).expect("offsets");
    let size = &edited["project"]["setups"][0]["stock_box"]["size"];
    assert_eq!((size[0].as_f64(), size[1].as_f64(), size[2].as_f64()), (Some(83.0), Some(57.0), Some(7.0)), "{size}");
    let fixed = json!({"mode": "fixed", "x": 100, "y": 60, "z": 10, "place": "lower_left"});
    let edited = s.execute("machining.setup.edit", &json!({"setup": 1, "stock": fixed})).expect("fixed");
    let b = &edited["project"]["setups"][0]["stock_box"];
    let model_min = s.execute("machining.setup.edit", &json!({"setup": 1, "stock": {"mode": "model_box"}})).expect("model box")["project"]["setups"]
        [0]["stock_box"]["min"]
        .clone();
    assert_eq!(b["min"][0], model_min[0], "{b}");
    assert_eq!(b["min"][1], model_min[1], "{b}");
}

/// The first of `list` of `reply` that `want` accepts.
fn index_where(reply: &Value, list: &str, want: impl Fn(&Value) -> bool) -> u64 {
    reply[list]
        .as_array()
        .expect("rows")
        .iter()
        .find(|r| want(r))
        .and_then(|r| r["index"].as_u64())
        .unwrap_or_else(|| panic!("none of {}", reply[list]))
}

#[test]
fn every_2d_operation_cuts_a_real_part_without_harming_it() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 100, "width": 60, "height": 12, "body_name": "Block"})).expect("box");
    let measured = s.execute("machining.setup.add", &json!({})).expect("setup");
    let min: [f64; 3] = serde_json::from_value(measured["project"]["model_box"]["min"].clone()).expect("min");
    let top = min[2] + 12.0;
    let mut round = |x: f64, y: f64, diameter: f64, deep: f64| {
        let p = json!({"diameter": diameter, "height": deep, "base": [min[0] + x, min[1] + y, top - deep], "operation": "cut", "targets": ["Block"]});
        s.execute("solid.cylinder", &p).expect("hole");
    };
    // A through hole, a wide shallow one and a slot.
    round(20.0, 20.0, 16.0, 12.0);
    round(75.0, 38.0, 30.0, 5.0);
    let slot =
        json!({"length": 30, "width": 5, "height": 3, "corner": [min[0] + 10.0, min[1] + 46.0, top - 3.0], "operation": "cut", "targets": ["Block"]});
    s.execute("solid.box", &slot).expect("slot");
    let faces = s.execute("model.faces", &json!({"body": "Block"})).expect("faces");
    let flat_at = |z: f64| {
        index_where(&faces, "faces", |f| {
            f["plane_normal"][2].as_f64().is_some_and(|n| n > 0.999) && f["centroid"][2].as_f64().is_some_and(|c| (c - z).abs() < 1e-6)
        })
    };
    let wall = |x: f64| {
        index_where(&faces, "faces", |f| {
            f["surface_type"] == "cylinder"
                && f["centroid"][0].as_f64().is_some_and(|c| (c - min[0] - x).abs() < 6.0)
                && f["centroid"][1].as_f64().is_some_and(|c| c < min[1] + 40.0)
        })
    };
    let face = |index: u64| json!({"body": "Block", "index": index});
    let edges = s.execute("model.edges", &json!({"body": "Block"})).expect("edges");
    let front = index_where(&edges, "edges", |e| {
        let near = |p: &Value| p[1].as_f64().is_some_and(|y| (y - min[1]).abs() < 1e-6) && p[2].as_f64().is_some_and(|z| (z - top).abs() < 1e-6);
        near(&e["start"]) && near(&e["end"])
    });

    let tools = s.execute("machining.tools.list", &json!({})).expect("tools");
    let tool = |kind: &str, wide: f64| {
        let all = tools["tools"].as_array().expect("tools");
        let fits = |t: &&Value| t["shape"]["kind"] == kind && t["diameter"].as_f64().is_some_and(|d| d > wide);
        all.iter().find(fits).and_then(|t| t["id"].as_u64()).expect(kind)
    };
    let (mill, bit, threads) = (tool("flat_end_mill", 5.0), tool("v_bit", 0.0), tool("thread_mill", 0.0));
    let mut ids = Vec::new();
    for (kind, tool, more) in [
        ("face", mill, json!({"face": face(flat_at(top)), "options": {"area": "stock", "angle": 90.0, "one_way": true}})),
        ("circular", mill, json!({"faces": [face(wall(75.0))]})),
        ("bore", mill, json!({"faces": [face(wall(20.0))], "bottom_offset": -0.2, "options": {"repeat": true, "clear_middle": true}})),
        ("slot", 1, json!({"face": face(flat_at(top - 3.0))})),
        ("thread", threads, json!({"faces": [face(wall(20.0))], "options": {"pitch": 1.5, "passes": 2}})),
        ("trace", bit, json!({"edges": [face(front)], "options": {"depth": 0.5}})),
        ("engrave", bit, json!({"faces": [face(flat_at(top - 5.0))], "options": {"max_depth": 1.0}})),
        ("chamfer", bit, json!({"faces": [face(flat_at(top))], "options": {"width": 0.6, "tip_offset": 0.2}})),
    ] {
        let mut p = json!({"setup": 1, "tool": tool, "kind": kind});
        for (k, v) in more.as_object().expect("object") {
            p[k] = v.clone();
        }
        let added = s.execute("machining.operation.add", &p).unwrap_or_else(|e| panic!("{kind}: {e}"));
        let op = added["operation"].as_u64().expect("id");
        match s.execute("machining.toolpath", &json!({"operation": op})) {
            Ok(path) => assert!(path["minutes"].as_f64().is_some_and(|m| m > 0.0), "{kind}: {path}"),
            Err(e) => panic!("{kind}: {e}"),
        }
        ids.push((kind, op));
    }
    let sim = s.execute("machining.simulate", &json!({"setup": 1, "check": true, "problems": true, "side": 120})).expect("simulates");
    assert_eq!(sim["problems"], json!([]), "nothing is hit or gouged");
    let check = &sim["check"];
    assert_eq!(check["class"].as_array().map(Vec::len), check["design"].as_array().map(Vec::len));
    let posted = s.execute("machining.post", &json!({"setup": 1, "preview": true}));
    println!("{}", posted.map_or_else(|e| e.to_string(), |p| p.to_string().chars().take(300).collect()));

    // Settings of another kind, or hostile ones, are refused and change nothing.
    for (kind, op) in &ids {
        for bad in [json!({"nonsense": 1}), json!({"clearance": -5}), json!({"faces": 3}), json!([])] {
            assert!(s.execute("machining.operation.edit", &json!({"operation": op, "options": bad})).is_err(), "{kind} {bad}");
        }
    }
    let op = ids[0].1;
    assert!(s.execute("machining.operation.edit", &json!({"operation": op, "edges": [face(front)]})).is_err(), "facing follows no edges");
}

/// A block with three pocket floors at one height and one lower, three 6 mm through holes, a 6 mm
/// hole that comes up from below without breaking through, and a 10 mm hole. Returns its lowest corner.
fn drilled_block(s: &mut Session) -> [f64; 3] {
    s.execute("solid.box", &json!({"length": 120, "width": 80, "height": 12, "body_name": "Block"})).expect("box");
    let measured = s.execute("machining.setup.add", &json!({})).expect("setup");
    let min: [f64; 3] = serde_json::from_value(measured["project"]["model_box"]["min"].clone()).expect("min");
    let mut cut = |command: &str, mut p: Value| {
        p["operation"] = "cut".into();
        p["targets"] = json!(["Block"]);
        s.execute(command, &p).expect("cut");
    };
    for (x, deep) in [(10.0, 4.0), (45.0, 4.0), (80.0, 4.0), (45.0, 7.0)] {
        let y = if deep > 5.0 { 45.0 } else { 10.0 };
        cut("solid.box", json!({"length": 20, "width": 20, "height": deep, "corner": [min[0] + x, min[1] + y, min[2] + 12.0 - deep]}));
    }
    for (x, diameter, tall) in [(10.0, 6.0, 12.0), (25.0, 6.0, 12.0), (85.0, 6.0, 12.0), (100.0, 6.0, 8.0), (112.0, 10.0, 12.0)] {
        cut("solid.cylinder", json!({"diameter": diameter, "height": tall, "base": [min[0] + x, min[1] + 60.0, min[2]]}));
    }
    min
}

/// The indices of the block's faces that `want` accepts.
fn all_where(s: &mut Session, want: impl Fn(&Value) -> bool) -> Vec<u64> {
    let faces = s.execute("model.faces", &json!({"body": "Block"})).expect("faces");
    faces["faces"].as_array().expect("rows").iter().filter(|f| want(f)).filter_map(|f| f["index"].as_u64()).collect()
}

fn refs(indices: &[u64]) -> Value {
    indices.iter().map(|i| json!({"body": "Block", "index": i})).collect()
}

fn sorted_indices(faces: &Value) -> Vec<u64> {
    let mut all: Vec<u64> = faces.as_array().expect("faces").iter().filter_map(|f| f["index"].as_u64()).collect();
    all.sort_unstable();
    all
}

#[test]
fn one_pocket_operation_clears_several_floors_at_several_heights() {
    let mut s = session();
    let min = drilled_block(&mut s);
    let flat = |z: f64| {
        move |f: &Value| f["plane_normal"][2].as_f64().is_some_and(|n| n > 0.999) && f["centroid"][2].as_f64().is_some_and(|c| (c - z).abs() < 1e-6)
    };
    let (high, low) = (all_where(&mut s, flat(min[2] + 8.0)), all_where(&mut s, flat(min[2] + 5.0)));
    assert_eq!((high.len(), low.len()), (3, 1));

    // Two floors at two heights, the lower one given first: the higher one is cut first all the same.
    let both = refs(&[low[0], high[0]]);
    let added = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "pocket", "faces": both})).expect("pockets");
    let op = added["operation"].clone();
    assert_eq!(added["project"]["setups"][0]["operations"][0]["faces"].as_array().map(Vec::len), Some(2));
    let path = s.execute("machining.toolpath", &json!({"operation": op})).expect("path");
    let alone = |s: &mut Session, face: u64| {
        let one = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "pocket", "faces": refs(&[face])})).expect("one");
        s.execute("machining.toolpath", &json!({"operation": one["operation"]})).expect("path")["cut_length"].as_f64().expect("length")
    };
    let sum = alone(&mut s, low[0]) + alone(&mut s, high[0]);
    assert!((path["cut_length"].as_f64().expect("length") - sum).abs() < 1e-6, "both are cut, each once");
    let deepest_of = |stroke: &Value| stroke["points"].as_array().into_iter().flatten().filter_map(|p| p[2].as_f64()).fold(f64::INFINITY, f64::min);
    let depths: Vec<f64> = path["preview"].as_array().expect("strokes").iter().filter(|s| s["rapid"] == false).map(deepest_of).collect();
    let first_low = depths.iter().position(|z| *z < min[2] + 7.9).expect("the low floor");
    assert!(depths[..first_low].iter().any(|z| (z - min[2] - 8.0).abs() < 1e-6), "the higher floor comes first: {depths:?}");

    // Alike: the other two floors at the height of the one picked, and not the lower one.
    let changed = s.execute("machining.operation.edit", &json!({"operation": op, "faces": refs(&[high[1]]), "alike": true})).expect("alike");
    let kept = &changed["project"]["setups"][0]["operations"][0];
    assert_eq!((kept["alike"].as_bool(), kept["faces"].as_array().map(Vec::len)), (Some(true), Some(1)), "the pick is kept, not what is like it");
    let found = s.execute("machining.alike", &json!({"kind": "pocket", "faces": refs(&[high[1]])})).expect("alike");
    assert_eq!(sorted_indices(&found["faces"]), high);
    let path = s.execute("machining.toolpath", &json!({"operation": op})).expect("path");
    let three: f64 = high.iter().map(|f| alone(&mut s, *f)).sum();
    assert!((path["cut_length"].as_f64().expect("length") - three).abs() < 1e-6);

    // Facing the whole stock goes to one height; over the picked faces, to each one's own.
    let mut face = json!({"setup": 1, "tool": 1, "kind": "face", "faces": both});
    let whole = s.execute("machining.operation.add", &face).expect("added");
    assert!(s.execute("machining.toolpath", &json!({"operation": whole["operation"]})).expect_err("two heights").to_string().contains("one height"));
    face["options"] = json!({"area": "face"});
    let each = s.execute("machining.operation.add", &face).expect("added");
    s.execute("machining.toolpath", &json!({"operation": each["operation"]})).expect("each to its own height");
}

#[test]
fn holes_of_one_diameter_are_found_and_drilled_together() {
    let mut s = session();
    let min = drilled_block(&mut s);
    let round = |radius: f64| move |f: &Value| f["cylinder"]["radius"].as_f64().is_some_and(|r| (r - radius).abs() < 1e-6);
    let six = all_where(&mut s, round(3.0));
    assert_eq!((six.len(), all_where(&mut s, round(5.0)).len()), (4, 1));
    let blind = all_where(&mut s, |f| round(3.0)(f) && f["centroid"][0].as_f64().is_some_and(|x| (x - min[0] - 100.0).abs() < 3.5));
    let through: Vec<u64> = six.iter().copied().filter(|i| !blind.contains(i)).collect();
    assert_eq!((through.len(), blind.len()), (3, 1));
    // The one that comes up from below has the part over it, so the cutter can't come down to it.
    let found = s.execute("machining.alike", &json!({"kind": "drill", "faces": refs(&through[1..2])})).expect("alike");
    assert_eq!(sorted_indices(&found["faces"]), through);

    let p = json!({"setup": 1, "tool": 1, "kind": "drill", "faces": refs(&through[..1]), "alike": true, "bottom_offset": 2.0});
    let added = s.execute("machining.operation.add", &p).expect("drill");
    let path = s.execute("machining.toolpath", &json!({"operation": added["operation"], "moves": true})).expect("path");
    let mut columns: Vec<i64> = (path["moves"].as_array().expect("moves").iter())
        .filter(|m| m["kind"] == "arc")
        .filter_map(|m| m["centre"][0].as_f64())
        .map(|x| (x - min[0]).round() as i64)
        .collect();
    columns.sort_unstable();
    columns.dedup();
    assert_eq!(columns, [10, 25, 85]);

    // A fourth hole made later is drilled too.
    let more = json!({"diameter": 6, "height": 12, "base": [min[0] + 70.0, min[1] + 70.0, min[2]], "operation": "cut", "targets": ["Block"]});
    s.execute("solid.cylinder", &more).expect("hole");
    let hole = refs(&all_where(&mut s, |f| round(3.0)(f) && f["centroid"][0].as_f64().is_some_and(|x| (x - min[0] - 70.0).abs() < 3.5)));
    let found = s.execute("machining.alike", &json!({"kind": "drill", "faces": hole})).expect("alike");
    assert_eq!(found["faces"].as_array().map(Vec::len), Some(4));

    // Hostile calls are refused.
    for p in [
        json!({}),
        json!({"kind": "saw", "faces": []}),
        json!({"kind": "drill", "faces": [{"body": "None", "index": 0}]}),
        json!({"kind": "drill", "faces": 4}),
    ] {
        assert!(s.execute("machining.alike", &p).is_err(), "{p}");
    }
}

#[test]
fn a_setup_hides_and_an_operations_own_tool_changes_alone() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 100, "width": 60, "height": 8, "body_name": "Plate"})).expect("box");
    s.execute("machining.setup.add", &json!({})).expect("setup");
    let hidden = s.execute("machining.setup.edit", &json!({"setup": 1, "visible": false})).expect("hidden");
    assert_eq!(hidden["project"]["setups"][0]["hidden"], true);
    let bottom = flat_face(&mut s, "Plate", -1.0);
    let added = s.execute("machining.operation.add", &json!({"setup": 1, "tool": 1, "face": {"body": "Plate", "index": bottom}})).expect("contour");
    let op = added["operation"].as_u64().expect("id");
    let tool = |v: &Value| v["project"]["setups"][0]["operations"][0]["tool"].clone();
    let library = s.execute("machining.tools.list", &json!({})).expect("library");
    let edited = s.execute("machining.operation.edit", &json!({"operation": op, "tool_changes": {"cutting": {"feed": 777}}})).expect("own tool");
    assert_eq!(tool(&edited)["cutting"]["feed"], 777.0);
    assert_eq!(tool(&edited)["diameter"], tool(&added)["diameter"]);
    assert_eq!(s.execute("machining.tools.list", &json!({})).expect("library"), library, "the library's stays");
    for bad in [json!({"diameter": -1}), json!({"id": 9}), json!({"nonsense": 1})] {
        assert!(s.execute("machining.operation.edit", &json!({"operation": op, "tool_changes": bad})).is_err());
    }
    assert_eq!(tool(&s.execute("machining.setup.edit", &json!({"setup": 1, "visible": true})).expect("shown")), tool(&edited));
}

#[test]
fn finishing_passes_leads_and_linking_are_set_posted_and_simulated_without_harm() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 80, "width": 60, "height": 10, "body_name": "Tray"})).expect("box");
    let measured = s.execute("machining.setup.add", &json!({})).expect("setup");
    let min: [f64; 3] = serde_json::from_value(measured["project"]["model_box"]["min"].clone()).expect("min");
    let hollow = json!({"length": 50, "width": 30, "height": 6, "corner": [min[0] + 15.0, min[1] + 15.0, min[2] + 4.0], "operation": "cut", "targets": ["Tray"]});
    s.execute("solid.box", &hollow).expect("hollow");
    let faces = s.execute("model.faces", &json!({"body": "Tray"})).expect("faces");
    let floor = index_where(&faces, "faces", |f| {
        f["plane_normal"][2].as_f64().is_some_and(|n| n > 0.999) && f["centroid"][2].as_f64().is_some_and(|c| (c - min[2] - 4.0).abs() < 1e-6)
    });
    let bottom = flat_face(&mut s, "Tray", -1.0);
    let finishing = json!({"on": true, "amount": 0.2});
    let linking = json!({"lift": "clearance", "plunge_from": 2.0, "entry": "ramp", "ramp_angle": 4.0});
    for (kind, face) in [("pocket", floor), ("adaptive", floor), ("pocket3d", floor), ("contour", bottom)] {
        let mut p = json!({"setup": 1, "tool": 2, "kind": kind, "linking": linking, "finishing": finishing});
        if kind != "pocket3d" {
            p["face"] = json!({"body": "Tray", "index": face});
            p["leads"] = json!({"on": true});
        } else {
            p["faces"] = json!([]);
        }
        let added = s.execute("machining.operation.add", &p).unwrap_or_else(|e| panic!("{kind}: {e}"));
        let ops = added["project"]["setups"][0]["operations"].as_array().expect("operations");
        let op = ops.last().expect("one");
        assert_eq!((&op["finishing"], &op["linking"]), (&finishing, &linking), "{kind}");
        let id = &op["id"];
        let passes =
            |s: &mut Session| s.execute("machining.toolpath", &json!({"operation": id})).unwrap_or_else(|e| panic!("{kind}: {e}"))["passes"].clone();
        let with = passes(&mut s).as_u64().expect("passes");
        // One value changes alone.
        s.execute("machining.operation.edit", &json!({"operation": id, "finishing": {"on": false}})).expect("off");
        assert_eq!(passes(&mut s).as_u64(), Some(with - 1), "{kind}");
        let back =
            s.execute("machining.operation.edit", &json!({"operation": id, "finishing": {"on": true}, "linking": {"ramp_angle": 3.0}})).expect("on");
        let ops = back["project"]["setups"][0]["operations"].as_array().expect("operations");
        let op = ops.last().expect("one");
        assert_eq!((op["finishing"]["amount"].as_f64(), &op["linking"]["entry"]), (Some(0.2), &json!("ramp")), "{kind}");
        for bad in [
            json!({"finishing": {"amount": -1}}),
            json!({"linking": {"ramp_angle": 90}}),
            json!({"linking": {"plunge_from": 0}}),
            json!({"linking": {"lift": "moon"}}),
        ] {
            let mut p = bad.clone();
            p["operation"] = id.clone();
            assert!(s.execute("machining.operation.edit", &p).is_err(), "{kind} {bad}");
        }
    }
    let sim = s.execute("machining.simulate", &json!({"setup": 1, "check": true, "problems": true, "side": 120})).expect("simulates");
    assert_eq!(sim["problems"], json!([]), "nothing is hit or gouged");
    // Refused where there is nothing to finish.
    let hole = json!({"setup": 1, "tool": 2, "kind": "trace", "face": {"body": "Tray", "index": bottom}, "finishing": finishing});
    assert!(s.execute("machining.operation.add", &hole).is_err());
}
