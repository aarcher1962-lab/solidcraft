use super::paths::{read_path, wanted_paths};
use super::*;

#[test]
fn ribbon_setup_opens_the_card() {
    let mut h = crate::scenario::Harness::new();
    h.app.session.execute("solid.box", &json!({"length": 100, "width": 60, "height": 8, "body_name": "Plate"})).expect("box");
    h.app.start("machining.project");
    assert!(h.app.machining.is_open());
    let report = h.app.machining.report.clone().expect("reported");
    assert!(setup_names(&report).is_empty(), "opening the card adds nothing");
    assert!(h.app.machining.setup_dialog.is_some(), "the only body showing is taken, and its Setup dialog opens");
    run(&mut h.app, "machining.setup.add", &json!({"body": "Plate"}));
    let report = h.app.machining.report.clone().expect("reported");
    assert_eq!(setup_names(&report), vec!["Plate_Setup 1".to_string()]);
    h.frame();
}

#[test]
fn machining_tab_has_setup_the_library_the_operations_and_the_actions() {
    let ids: Vec<&str> = crate::workspace::SECTIONS.iter().filter(|s| s.tab == TAB).flat_map(|s| s.ids.iter().copied()).collect();
    assert_eq!(
        ids,
        [
            "machining.project",
            "machining.tools.list",
            "machining.contour",
            "machining.pocket",
            "machining.adaptive",
            "machining.drill",
            "machining.face",
            "machining.slot",
            "machining.trace",
            "machining.thread",
            "machining.bore",
            "machining.circular",
            "machining.engrave",
            "machining.chamfer",
            "machining.adaptive3d",
            "machining.pocket3d",
            "machining.steep_shallow",
            "machining.flat",
            "machining.parallel",
            "machining.scallop",
            "machining.contour3d",
            "machining.ramp",
            "machining.pencil",
            "machining.spiral",
            "machining.radial",
            "machining.morphed_spiral",
            "machining.project_curves",
            "machining.blend",
            "machining.morph",
            "machining.flow",
            "machining.geodesic",
            "machining.corner",
            "machining.simulate",
            "machining.post"
        ]
    );
    assert_eq!(crate::workspace::tab_name(TAB), TAB_LABEL);
}

#[test]
fn the_project_saves_with_the_design() {
    let mut h = crate::scenario::Harness::new();
    h.app.start("machining.project");
    run(&mut h.app, "machining.setup.add", &json!({}));
    h.frame();
    let design = h.dir.join("plate.solidcraft");
    h.app.run("file.save_as", json!({"path": design.to_string_lossy()})).unwrap();
    h.frame();
    assert!(h.dir.join("plate.machining.json").exists(), "the first save writes the machining project beside the design");
    assert!(h.app.machining.error.is_none(), "{:?}", h.app.machining.error);
}

#[test]
fn a_design_that_never_used_machining_gets_no_project_file() {
    let mut h = crate::scenario::Harness::new();
    h.frame();
    let design = h.dir.join("plain.solidcraft");
    h.app.run("file.save_as", json!({"path": design.to_string_lossy()})).unwrap();
    h.frame();
    assert!(!h.dir.join("plain.machining.json").exists());
}

#[test]
fn refusals_read_without_the_command_id() {
    let e = solidcraft_engine::EngineError::BadParams { cmd: "machining.save".into(), msg: "save the design first".into() };
    assert_eq!(plain_error(&e), "save the design first");
}

#[test]
fn setup_names_survive_odd_reports() {
    assert!(setup_names(&Value::Null).is_empty());
    assert!(setup_names(&json!({"setups": 3})).is_empty());
    let full = json!({"id": 1, "name": "A", "stock": {"mode": "from_model", "side": 2, "top": 1, "bottom": 0}, "origin": {"corner": "front_left", "height": "stock_top"}});
    assert_eq!(setup_names(&json!({"setups": [full, {"id": 2}]})), vec!["A".to_string()]);
}

#[test]
fn millimetres_drop_trailing_zeros() {
    assert_eq!(mm(104.0), "104");
    assert_eq!(mm(19.5), "19.5");
    assert_eq!(mm(0.125), "0.13");
    assert_eq!(mm(-2.0), "-2");
}

#[test]
fn tool_library_is_on_the_machining_tab() {
    let ids: Vec<&str> = crate::workspace::SECTIONS.iter().filter(|s| s.tab == TAB).flat_map(|s| s.ids.iter().copied()).collect();
    assert!(ids.contains(&"machining.tools.list"), "{ids:?}");
    assert!(OPENS_CARD.contains(&"machining.tools.list"));
}

#[test]
fn a_new_contour_shows_its_summary_and_draws_its_toolpath() {
    let mut h = crate::scenario::Harness::new();
    h.app.session.execute("solid.box", &json!({"length": 100, "width": 60, "height": 8, "body_name": "Plate"})).expect("box");
    h.app.start("machining.project");
    run(&mut h.app, "machining.setup.add", &json!({}));
    let faces = h.app.session.execute("model.faces", &json!({"body": "Plate"})).expect("faces");
    let bottom = faces["faces"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|f| f["plane_normal"][2].as_f64().is_some_and(|z| (z + 1.0).abs() < 1e-6))
        .and_then(|f| f["index"].as_u64())
        .expect("bottom face");
    run(&mut h.app, "machining.operation.add", &json!({"setup": 1, "tool": 1, "face": {"body": "Plate", "index": bottom}}));
    assert!(h.app.machining.error.is_none(), "{:?}", h.app.machining.error);
    assert!(h.app.machining.operation.is_some(), "the new operation is the chosen one");
    h.frame();
    let path = chosen_path(&h.app).expect("the toolpath is made while the card shows");
    assert!(path.strokes.iter().any(|(rapid, _)| !rapid), "cuts to draw");
    assert!(matches!(path.summary, Ok((passes, cut, _)) if passes > 0 && cut > 0.0));

    // Holding tabs: the deepest passes rise over them.
    let op = h.app.machining.operation;
    run(&mut h.app, "machining.operation.edit", &json!({"operation": op, "bottom_offset": -0.3, "tabs": {"count": 4}}));
    h.frame();
    let path = chosen_path(&h.app).expect("toolpath");
    assert!(path.summary.is_ok(), "{:?}", path.summary);
    let low = path.strokes.iter().filter(|(rapid, _)| !rapid).flat_map(|(_, p)| p.iter().map(|q| q[2])).fold(f64::INFINITY, f64::min);
    assert!(path.strokes.iter().filter(|(rapid, _)| !rapid).flat_map(|(_, p)| p.iter()).any(|q| (q[2] - (low + 1.5)).abs() < 1e-6), "over the tabs");

    // Posting needs a folder: an unsaved design is refused in plain words.
    post(&mut h.app, 1);
    assert!(h.app.machining.error.as_deref().is_some_and(|e| e.starts_with("save the design first")), "{:?}", h.app.machining.error);
    assert!(h.app.machining.posted.is_none());

    // A pocket on the plate's top: cleared down to it, with no side or tabs to set.
    let top = faces["faces"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|f| f["plane_normal"][2].as_f64().is_some_and(|z| (z - 1.0).abs() < 1e-6))
        .and_then(|f| f["index"].as_u64())
        .expect("top face");
    let before = h.app.machining.operation;
    run(&mut h.app, "machining.operation.add", &json!({"setup": 1, "tool": 1, "kind": "pocket", "face": {"body": "Plate", "index": top}}));
    assert!(h.app.machining.error.is_none(), "{:?}", h.app.machining.error);
    h.frame();
    let pocket = chosen_path(&h.app).expect("pocket toolpath");
    assert!(matches!(pocket.summary, Ok((1, _, _))), "one 1 mm pass: {:?}", pocket.summary);
    h.app.machining.operation = before;
    h.frame();

    // A tool too big for the outline: the card says why instead of drawing.
    let op = h.app.machining.operation;
    run(&mut h.app, "machining.operation.edit", &json!({"operation": op, "side": "inside", "stock_to_leave": 40}));
    h.frame();
    let path = chosen_path(&h.app).expect("a toolpath state");
    assert!(path.summary.is_err() && path.strokes.is_empty(), "{:?}", path.summary);
}

/// The chosen operation's toolpath, as the card keeps it.
fn chosen_path(app: &SolveApp) -> Option<&PathView> {
    app.machining.operation.and_then(|id| app.machining.path_of(id))
}

#[test]
fn only_what_a_toolpath_is_made_from_makes_it_again() {
    let report = |name: &str, hidden: bool, tool: u32| json!({"setups": [{"id": 1, "stock": 5, "operations": [{"id": 2, "name": name, "hidden": hidden, "tool": tool}]}]});
    let shown = wanted_paths(&report("a", false, 1), None);
    assert_eq!(shown.len(), 1);
    assert!(wanted_paths(&report("a", true, 1), None).is_empty(), "a closed eye draws nothing");
    assert_eq!(wanted_paths(&report("b", true, 1), Some(2)), shown, "the chosen one is still summed up");
    assert_ne!(wanted_paths(&report("a", false, 3), None), shown);
    let mut setup_hidden = report("a", false, 1);
    setup_hidden["setups"][0]["hidden"] = json!(true);
    assert!(wanted_paths(&setup_hidden, None).is_empty(), "so does its setup's");
    assert_eq!(wanted_paths(&setup_hidden, Some(2)), shown);
    assert!(wanted_paths(&Value::Null, Some(2)).is_empty());
}

#[test]
fn toolpath_replies_read_safely() {
    let odd = json!({"preview": [{"rapid": true, "points": [[0, 0, 5], [1, 1, 5]]}, {"rapid": "no"}, 7], "passes": -1});
    let view = read_path(&odd);
    assert_eq!(view.strokes.len(), 1);
    assert!(matches!(view.summary, Ok((0, _, _))));
    assert!(read_path(&Value::Null).strokes.is_empty());
}

#[test]
fn each_workspace_keeps_its_own_tabs() {
    let mut h = crate::scenario::Harness::new();
    let ticked = |app: &SolveApp| -> Vec<String> {
        let rows = crate::toolbar_custom::toolbar_items(app);
        rows.into_iter().filter(|i| i.id == "ui.toolbarTab" && i.shortcut == "current").map(|i| i.label).collect()
    };
    let design = crate::workspace::visible_tabs(&h.app);
    h.app.ui.tab = "VIEW".into();
    crate::workspace::enter(&mut h.app, WORKSPACE).expect("machining");
    assert_eq!(ticked(&h.app), [TAB_LABEL]);
    crate::toolbar_custom::run(&mut h.app, "ui.toolbarTab", &json!({"tab": "INSPECT", "shown": true}));
    crate::toolbar_custom::run(&mut h.app, "ui.toolbarTab", &json!({"tab": TAB, "shown": false}));
    assert_eq!(crate::workspace::visible_tabs(&h.app), [TAB, "INSPECT"], "its own tab stays");
    h.app.ui.tab = "INSPECT".into();
    h.frame();
    assert_eq!(h.app.ui.tab, "INSPECT");
    crate::workspace::enter(&mut h.app, "design").expect("design");
    assert_eq!(h.app.ui.tab, "VIEW", "the design tab it came from");
    crate::toolbar_custom::run(&mut h.app, "ui.toolbarTab", &json!({"tab": "INSPECT", "shown": false}));
    assert!(design.contains(&"INSPECT") && !crate::workspace::visible_tabs(&h.app).contains(&"INSPECT"));
    crate::workspace::enter(&mut h.app, WORKSPACE).expect("machining");
    assert_eq!(crate::workspace::visible_tabs(&h.app), [TAB, "INSPECT"], "still shown here");
}
