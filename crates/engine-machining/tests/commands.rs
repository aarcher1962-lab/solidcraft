use serde_json::json;
use solidcraft_engine::Session;
use solidcraft_engine_machining::store;

/// A starter tool library of this test run's own, so no test reads or changes the user's.
fn own_library() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("solidcraft-commands-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        solidcraft_engine_machining::tools::use_library_dir(Some(dir));
    });
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("machining-tests-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[test]
fn unsaved_design_keeps_its_project_in_memory() {
    let mut s = session();
    let added = s.execute("machining.setup.add", &json!({})).expect("adds");
    assert_eq!(added["setup"], 1);
    assert_eq!(added["project"]["setups"][0]["name"], "Setup 1");
    assert_eq!(added["project"]["saved"], false);
    assert!(added["project"].get("sidecar").is_none());
    let save = s.execute("machining.save", &json!({}));
    assert!(save.is_err(), "nowhere to save yet");
}

#[test]
fn saved_design_writes_and_reads_its_sidecar() {
    let dir = scratch("sidecar");
    let design = dir.join("bracket.solidcraft");
    let mut s = session();
    s.path = Some(design.display().to_string());
    s.execute("machining.setup.add", &json!({"name": "Top"})).expect("adds");
    let sidecar = dir.join("bracket.machining.json");
    let text = std::fs::read_to_string(&sidecar).expect("written");
    assert!(text.contains("\"Top\""), "{text}");

    // A fresh session on the same design reads it back.
    let mut again = session();
    again.path = s.path.clone();
    let p = again.execute("machining.project", &json!({})).expect("reads");
    assert_eq!(p["setups"][0]["name"], "Top");
    assert_eq!(p["saved"], true);
    store::forget(s.uid);
    store::forget(again.uid);
}

#[test]
fn a_project_under_the_old_camcraft_name_is_read_and_renamed_on_save() {
    let dir = scratch("legacy");
    let design = dir.join("bracket.solidcraft");
    // Written the way a CamCraft build kept it: same contents, old file name.
    let mut old = session();
    old.path = Some(design.display().to_string());
    old.execute("machining.setup.add", &json!({"name": "Back side"})).expect("adds");
    store::forget(old.uid);
    std::fs::rename(dir.join("bracket.machining.json"), dir.join("bracket.camcraft.json")).expect("renames");

    let mut s = session();
    s.path = Some(design.display().to_string());
    let p = s.execute("machining.project", &json!({})).expect("reads the old file");
    assert_eq!(p["setups"][0]["name"], "Back side");
    assert_eq!(p["saved"], false, "not yet under the new name");
    let saved = s.execute("machining.save", &json!({})).expect("saves");
    assert_eq!(saved["saved"], true);
    let text = std::fs::read_to_string(dir.join("bracket.machining.json")).expect("written under the new name");
    assert!(text.contains("Back side"), "{text}");
    assert!(dir.join("bracket.camcraft.json").exists(), "the old file is left alone");
    store::forget(s.uid);
}

#[test]
fn setups_are_renamed_and_a_blank_name_is_refused() {
    let mut s = session();
    s.execute("machining.setup.add", &json!({})).expect("adds");
    let renamed = s.execute("machining.setup.edit", &json!({"setup": 1, "name": "  Flip side  "})).expect("renames");
    assert_eq!(renamed["project"]["setups"][0]["name"], "Flip side");
    assert!(s.execute("machining.setup.edit", &json!({"setup": 1, "name": "   "})).is_err());
    let p = s.execute("machining.project", &json!({})).expect("reads");
    assert_eq!(p["setups"][0]["name"], "Flip side", "a refused rename changes nothing");
    store::forget(s.uid);
}

#[test]
fn first_save_takes_the_project_along() {
    let dir = scratch("first-save");
    let mut s = session();
    s.execute("machining.setup.add", &json!({})).expect("adds");
    s.path = Some(dir.join("plate.solidcraft").display().to_string());
    let saved = s.execute("machining.save", &json!({})).expect("saves");
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["setups"][0]["name"], "Setup 1");
    assert!(dir.join("plate.machining.json").exists());
    store::forget(s.uid);
}

#[test]
fn unreadable_sidecar_is_never_overwritten() {
    let dir = scratch("broken");
    let sidecar = dir.join("part.machining.json");
    std::fs::write(&sidecar, "not json").expect("writes");
    let mut s = session();
    s.path = Some(dir.join("part.solidcraft").display().to_string());
    assert!(s.execute("machining.setup.add", &json!({})).is_err());
    assert_eq!(std::fs::read_to_string(&sidecar).expect("still there"), "not json");
    store::forget(s.uid);
}

#[test]
fn hostile_params_never_panic() {
    let mut s = session();
    for p in [json!({"name": 3}), json!({"name": "\u{0}\u{7}"}), json!({"name": "x".repeat(100_000)}), json!({"extra": true}), json!([])] {
        let _ = s.execute("machining.setup.add", &p);
        let _ = s.execute("machining.project", &p);
    }
    store::forget(s.uid);
}

/// A session with every command family installed (this binary links engine-app once).
fn session() -> Session {
    solidcraft_engine_app::install();
    own_library();
    Session::default()
}

#[test]
fn stock_follows_the_model_and_the_origin_sits_on_it() {
    let mut s = session();
    s.execute("solid.box", &json!({"length": 100, "width": 60, "height": 18})).expect("box");
    let added = s.execute("machining.setup.add", &json!({})).expect("adds");
    let setup = &added["project"]["setups"][0];
    let model = added["project"]["model_box"]["size"].clone();
    let stock = setup["stock_box"]["size"].clone();
    // Default stock: 2 mm on each side, 1 mm on top, flat on the bottom.
    let (m, st): (Vec<f64>, Vec<f64>) = (serde_json::from_value(model).expect("model size"), serde_json::from_value(stock).expect("stock size"));
    let mut sorted_m = m.clone();
    sorted_m.sort_by(f64::total_cmp);
    assert_eq!(sorted_m.iter().map(|v| v.round() as i64).collect::<Vec<_>>(), vec![18, 60, 100], "{m:?}");
    for i in 0..2 {
        assert!((st[i] - m[i] - 4.0).abs() < 1e-6, "{st:?} {m:?}");
    }
    assert!((st[2] - m[2] - 1.0).abs() < 1e-6, "{st:?} {m:?}");
    // Work zero: front-left corner of the stock top.
    let b = &setup["stock_box"];
    assert_eq!(setup["origin_point"], json!([b["min"][0], b["min"][1], b["max"][2]]));

    let id = added["setup"].as_u64().expect("id");
    let edited = s
        .execute(
            "machining.setup.edit",
            &json!({"setup": id, "stock": {"mode": "fixed", "x": 200, "y": 200, "z": 30}, "origin": {"corner": "centre", "height": "stock_bottom"}}),
        )
        .expect("edits");
    let setup = &edited["project"]["setups"][0];
    assert_eq!(setup["stock_box"]["size"], json!([200.0, 200.0, 30.0]));
    assert_eq!(setup["origin_point"][2], setup["stock_box"]["min"][2]);

    // Too small for the model: refused, nothing changed.
    assert!(s.execute("machining.setup.edit", &json!({"setup": id, "stock": {"mode": "fixed", "x": 5, "y": 5, "z": 5}})).is_err());
    let p = s.execute("machining.project", &json!({})).expect("reads");
    assert_eq!(p["setups"][0]["stock_box"]["size"], json!([200.0, 200.0, 30.0]));

    s.execute("machining.setup.remove", &json!({"setup": id})).expect("removes");
    assert!(s.execute("machining.setup.remove", &json!({"setup": id})).is_err());
    store::forget(s.uid);
}

#[test]
fn an_empty_design_reports_why_the_stock_is_missing() {
    let mut s = session();
    let added = s.execute("machining.setup.add", &json!({})).expect("adds");
    let setup = &added["project"]["setups"][0];
    assert!(setup.get("stock_box").is_none());
    assert!(setup["problem"].as_str().is_some_and(|p| p.contains("no bodies")), "{setup}");
    store::forget(s.uid);
}

#[test]
fn hostile_setup_edits_never_panic() {
    let mut s = session();
    s.execute("machining.setup.add", &json!({})).expect("adds");
    for p in [
        json!({}),
        json!({"setup": -1}),
        json!({"setup": 1e300}),
        json!({"setup": 1, "stock": {"mode": "fixed", "x": 1e308, "y": 1, "z": 1}}),
        json!({"setup": 1, "stock": {"mode": "from_model", "side": -3, "top": 0, "bottom": 0}}),
        json!({"setup": 1, "stock": "big"}),
        json!({"setup": 1, "origin": {"corner": "middle"}}),
        json!({"setup": 1, "name": ""}),
        json!({"setup": 4294967296u64}),
    ] {
        assert!(s.execute("machining.setup.edit", &p).is_err(), "{p}");
        let _ = s.execute("machining.setup.remove", &p);
    }
    store::forget(s.uid);
}
