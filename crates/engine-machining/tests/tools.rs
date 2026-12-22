use serde_json::json;
use solidcraft_engine::Session;
use solidcraft_engine_machining::tools::use_library_dir;

/// One test: the library is per process, so its steps run in order here.
#[test]
fn the_tool_library_starts_with_a_kit_saves_edits_and_refuses_bad_tools() {
    solidcraft_engine_app::install();
    let dir = std::env::temp_dir().join(format!("machining-tools-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    use_library_dir(Some(dir.clone()));
    let mut s = Session::default();

    // The starter kit, not yet written.
    let list = s.execute("machining.tools.list", &json!({})).expect("lists");
    assert_eq!(list["tools"].as_array().map(Vec::len), Some(7));
    assert_eq!(list["saved"], true);
    assert!(!dir.join("tools.json").exists());
    assert!(list["tools"][0]["chip_load"].as_f64().is_some_and(|c| c > 0.0));

    // A new V-bit, written to the file.
    let added = s.execute("machining.tools.add", &json!({"kind": "v_bit", "name": "60° V-bit"})).expect("adds");
    let id = added["tool"].as_u64().expect("id");
    assert!(dir.join("tools.json").exists());

    // The list is by type, then by size; each tool says which system it is sold in.
    let rows = added["library"]["tools"].as_array().expect("tools").clone();
    let order: Vec<(String, f64)> =
        rows.iter().map(|t| (t["shape"]["kind"].as_str().unwrap_or_default().to_string(), t["diameter"].as_f64().unwrap_or(0.0))).collect();
    for pair in order.windows(2) {
        assert!(pair[0].0 != pair[1].0 || pair[0].1 <= pair[1].1, "{order:?}");
    }
    let mut kinds: Vec<&str> = order.iter().map(|(k, _)| k.as_str()).collect();
    kinds.dedup();
    assert_eq!(kinds.len(), 5, "each type together: {order:?}");
    assert!(rows.iter().all(|t| t["units"] == "metric" || t["units"] == "imperial"));
    let inch = s.execute("machining.tools.add", &json!({"units": "imperial"})).expect("an inch tool");
    s.execute("machining.tools.remove", &json!({"tool": inch["tool"]})).expect("removed");
    assert!(s.execute("machining.tools.add", &json!({"units": "cubits"})).is_err());

    // Change only the feed: everything else stays.
    let edited = s
        .execute(
            "machining.tools.edit",
            &json!({"tool": id, "changes": {"cutting": {"feed": 900}, "shape": {"kind": "v_bit", "tip_angle": 60, "tip_diameter": 0}}}),
        )
        .expect("edits");
    let tool = edited["library"]["tools"].as_array().and_then(|t| t.iter().find(|t| t["id"] == id)).cloned().expect("there");
    assert_eq!(tool["cutting"]["feed"], 900.0);
    assert_eq!(tool["cutting"]["spindle_rpm"], 18000.0);
    assert_eq!(tool["shape"]["tip_angle"], 60.0);

    // Refused edits change nothing.
    for changes in [
        json!({"diameter": -1}),
        json!({"flutes": 0}),
        json!({"id": 99}),
        json!({"cutting": {"stepdown": 500}}),
        json!({"colour": "red"}),
        json!({"shape": {"kind": "saw"}}),
    ] {
        assert!(s.execute("machining.tools.edit", &json!({"tool": id, "changes": changes})).is_err(), "{changes}");
    }
    let text = std::fs::read_to_string(dir.join("tools.json")).expect("written");
    assert!(text.contains("\"feed\": 900.0"), "{text}");

    // A fresh read of the file sees the same library.
    use_library_dir(Some(dir.clone()));
    let again = s.execute("machining.tools.list", &json!({})).expect("lists");
    assert_eq!(again["tools"].as_array().map(Vec::len), Some(8));

    s.execute("machining.tools.remove", &json!({"tool": id})).expect("removes");
    assert!(s.execute("machining.tools.remove", &json!({"tool": id})).is_err());

    // Hostile parameters are refused without panicking.
    for p in [json!({"kind": 3}), json!({"kind": "laser"}), json!({"name": ""}), json!({"name": 7})] {
        assert!(s.execute("machining.tools.add", &p).is_err(), "{p}");
    }
    for p in [json!({}), json!({"tool": -1}), json!({"tool": 1}), json!({"tool": 1, "changes": []}), json!({"tool": 1e300, "changes": {}})] {
        assert!(s.execute("machining.tools.edit", &p).is_err(), "{p}");
    }

    // An unreadable library is never overwritten.
    std::fs::write(dir.join("tools.json"), "not json").expect("writes");
    use_library_dir(Some(dir.clone()));
    assert!(s.execute("machining.tools.add", &json!({})).is_err());
    assert_eq!(std::fs::read_to_string(dir.join("tools.json")).expect("still there"), "not json");
    use_library_dir(None);
}
