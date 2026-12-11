//! A layout grid's labels outside its map frame (#3847).

use super::*;

/// A map layout whose frame has a grid added with `params`; the grid command's element id.
fn gridded(params: Value) -> (Session, u64) {
    let mut s = world();
    map_layout(&mut s);
    let mut p = params;
    p["kind"] = json!("grid");
    p["step"] = json!(30);
    let id = s.run("layout.addElement", &p).unwrap()["element"].as_u64().unwrap();
    (s, id)
}

/// The grid of frame `id`, as the project saves it.
fn grid(s: &Session, id: u64) -> Value {
    let e = s.project.layouts[0].elements.iter().find(|e| u64::from(e.id) == id).unwrap();
    serde_json::to_value(&e.kind).unwrap()["MapFrame"]["grid"].clone()
}

fn update(s: &mut Session, id: u64, options: Value) -> Result<Value, String> {
    s.run("layout.update", &json!({"element": id, "grid": options}))
}

fn requires(project: &Value) -> bool {
    project["requires"].as_array().is_some_and(|r| r.contains(&json!("layout-grid-labels-outside")))
}

fn requires_outside(s: &Session) -> bool {
    requires(&serde_json::to_value(&s.project).unwrap())
}

fn svg(s: &mut Session) -> String {
    rustgis_render::svg::layout_svg(&s.project.layouts[0], &mut s.project.maps, 72.0, &Default::default()).unwrap().0
}

/// Removes the directory when dropped, a failing test's too.
struct Removed(std::path::PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn refused(s: &mut Session, command: &str, params: Value, said: &str) {
    let before = serde_json::to_value(&s.project).unwrap();
    let undo = s.undo_label();
    let err = s.run(command, &params).expect_err(&params.to_string());
    assert!(err.contains(said), "{params}: {err}");
    assert_eq!(serde_json::to_value(&s.project).unwrap(), before, "{params}");
    assert_eq!(s.undo_label(), undo, "{params}");
}

#[test]
fn a_grid_with_its_labels_inside_saves_and_draws_as_before() {
    let (mut plain, id) = gridded(json!({}));
    let usual = svg(&mut plain);
    for params in [json!({"labelPosition": "inside"}), json!({"labelPosition": null})] {
        let (mut s, other) = gridded(params.clone());
        assert_eq!(grid(&s, other), grid(&plain, id), "{params}");
        assert!(grid(&s, other)["label_position"].is_null(), "{params}");
        assert!(!requires_outside(&s), "{params}");
        assert_eq!(svg(&mut s), usual, "{params}");
    }
}

#[test]
fn a_grids_labels_go_outside_and_come_back_by_undo_or_by_inside() {
    let (mut s, id) = gridded(json!({}));
    let usual = svg(&mut s);
    update(&mut s, id, json!({"labelPosition": "outside"})).unwrap();
    assert_eq!(grid(&s, id)["label_position"], json!("outside"));
    assert!(requires_outside(&s));
    assert_ne!(svg(&mut s), usual);
    let saved = serde_json::to_value(&s.project.layouts[0]).unwrap();
    let back: rustgis_map::layout::Layout = serde_json::from_value(saved).unwrap();
    assert_eq!(back, s.project.layouts[0]);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(svg(&mut s), usual);
    assert!(!requires_outside(&s));
    // And by choosing inside again.
    update(&mut s, id, json!({"labelPosition": "outside"})).unwrap();
    update(&mut s, id, json!({"labelPosition": "inside"})).unwrap();
    assert_eq!(svg(&mut s), usual);
    assert!(grid(&s, id)["label_position"].is_null() && !requires_outside(&s));
}

/// On a map frame, `layout.update` takes it among the grid's options, and says so.
#[test]
fn a_label_position_outside_the_grids_options_says_where_it_goes() {
    let (mut s, id) = gridded(json!({}));
    refused(&mut s, "layout.update", json!({"element": id, "labelPosition": "outside"}), "in its \"grid\" options");
}

/// Another kind given a scale bar's detail is told only scale bars take it, a grid's `labelPosition` apart.
#[test]
fn the_refusal_for_other_kinds_says_a_grid_takes_label_position() {
    let (mut s, _) = gridded(json!({}));
    let said = "a grid takes labelPosition too";
    refused(&mut s, "layout.addElement", json!({"kind": "legend", "labelPosition": "outside"}), said);
}

#[test]
fn a_bad_label_position_is_refused() {
    let (mut s, id) = gridded(json!({}));
    for bad in [json!("around"), json!(3)] {
        let said = "labelPosition";
        refused(&mut s, "layout.addElement", json!({"kind": "grid", "labelPosition": bad}), said);
        refused(&mut s, "layout.update", json!({"element": id, "grid": {"labelPosition": bad}}), said);
    }
}

/// A file's position that can't be read opens as inside, and the open says so.
#[test]
fn a_damaged_label_position_opens_inside_and_is_counted() {
    let (s, id) = gridded(json!({"labelPosition": "outside"}));
    let saved = serde_json::to_value(&s.project.layouts[0]).unwrap();
    let at = s.project.layouts[0].elements.iter().position(|e| u64::from(e.id) == id).unwrap();
    for damaged in [json!("around"), json!(5), json!({})] {
        let mut l = saved.clone();
        l["elements"][at]["kind"]["MapFrame"]["grid"]["label_position"] = damaged.clone();
        let mut l: rustgis_map::layout::Layout = serde_json::from_value(l).unwrap();
        let repairs = l.clamp();
        assert_eq!((repairs.label_positions_unread, repairs.elements_adjusted), (1, 0), "{damaged}");
        let k = serde_json::to_value(&l.elements[at].kind).unwrap();
        assert!(k["MapFrame"]["grid"]["label_position"].is_null(), "{damaged}");
    }
}

/// A publication given `parts`, and its map frame's box.
fn published(parts: Value) -> (Session, (f64, f64, f64, f64)) {
    let mut s = world();
    let mut p = json!({"profile": "a4-portrait", "extent": [-30.0, -30.0, -20.0, -22.0]});
    p.as_object_mut().unwrap().extend(parts.as_object().unwrap().clone());
    s.run("layout.publication", &p).unwrap();
    let f = s.project.layouts[0].elements.iter().find(|e| e.name == "Map Frame").unwrap();
    let at = (f.x, f.y, f.w, f.h);
    (s, at)
}

#[test]
fn a_publication_gives_its_frame_a_ring_for_labels_outside_on_the_edges_labelled() {
    let (_, (x, y, w, h)) = published(json!({}));
    let (s, (ox, oy, ow, oh)) = published(json!({"grid": {"labelPosition": "outside"}}));
    // Labels on all four edges: the same area, the frame inside it by the strip the labels took.
    let (side, end) = (ox - x, oy - y);
    assert!(side > 5.0 && end > 3.0, "{side} {end}");
    assert!((x + w - (ox + ow) - side).abs() < 1e-6 && (y + h - (oy + oh) - end).abs() < 1e-6);
    assert!(requires_outside(&s));
    let (_, (bx, by, bw, bh)) = published(json!({"grid": {"labelPosition": "outside", "edges": ["bottom"]}}));
    assert_eq!((bx, by, bw), (x, y, w), "only the bottom edge is written on");
    assert!((y + h - (by + bh) - end).abs() < 1e-6);
}

#[test]
fn a_publication_with_its_labels_outside_keeps_no_strip_inside_the_frame() {
    let room = |s: &Session| {
        let find = |n: &str| s.project.layouts[0].elements.iter().find(|e| e.name == n).map(|e| (e.x, e.w)).unwrap();
        let (frame, arrow) = (find("Map Frame"), find("North Arrow"));
        frame.0 + frame.1 - (arrow.0 + arrow.1)
    };
    let (outside, _) = published(json!({"grid": {"labelPosition": "outside"}}));
    assert!((room(&outside) - 4.0).abs() < 1e-6, "{}", room(&outside));
}

#[test]
fn a_publication_figure_keeps_its_labels_outside_on_the_page() {
    let (_, (x, y, w, h)) = published(json!({"profile": "figure-1col"}));
    let (_, (ox, oy, ow, oh)) = published(json!({"profile": "figure-1col", "grid": {"labelPosition": "outside"}}));
    // A figure labels its left and bottom edges: the frame leaves the page's edge there only.
    assert!(ox > x && oy == y && (ox + ow - (x + w)).abs() < 1e-6 && oh < h, "{ox} {oy} {ow} {oh}");
}

/// Neither a measured grid's numbers nor a graticule's fractions of a degree, either format, leave
/// the page on a figure, whose map starts at its edge.
#[test]
fn a_publication_figure_does_not_cut_long_labels_outside() {
    for (case, mut grid) in
        [json!({"type": "measured"}), json!({"step": 0.005, "format": "dms"}), json!({"step": 0.005, "format": "decimal"})]
            .into_iter()
            .enumerate()
    {
        grid["labelPosition"] = json!("outside");
        let (mut s, _) = published(json!({"profile": "figure-1col", "extent": [-30.0, -30.02, -29.98, -30.0], "grid": grid}));
        let dir = std::env::temp_dir().join(format!("rustgis-4069-{}-{case}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _removed = Removed(dir.clone());
        let cut = |s: &mut Session| {
            let mark = s.notice_mark();
            s.run("layout.export", &json!({"path": dir.join("figure.png"), "dpi": 72})).unwrap();
            s.notices_since(mark).iter().any(|n| n.text.contains("grid labels"))
        };
        assert!(!cut(&mut s), "{grid}");
        // The same labels run off once the frame is at the page's edge: they are drawn at all.
        let frame = s.project.layouts[0].elements.iter().find(|e| e.name == "Map Frame").unwrap().id;
        s.run("layout.update", &json!({"element": frame, "x": 0})).unwrap();
        assert!(cut(&mut s), "{grid}");
    }
}

/// A sheet is not cut so short that the ring takes more than half its frame (which is refused).
#[test]
fn a_publication_is_not_cut_below_what_its_outside_labels_need() {
    let (_, (.., h)) = published(json!({
        "style": "editorial", "extent": [-30.0, 0.0, -20.0, 0.1], "title": "", "subtitle": "", "legend": "none", "locator": "none",
        "grid": {"labelPosition": "outside", "labelSize": 40, "edges": ["top", "bottom"]}
    }));
    // The two rings are 30 mm each (6 mm per 8 pt of a 40 pt label), and the frame keeps as much.
    assert!(h >= 60.0 - 1e-6, "{h}");
}

#[test]
fn a_publication_refuses_outside_labels_so_large_they_leave_no_frame() {
    let mut s = world();
    let params =
        json!({"profile": "a4-portrait", "extent": [-30.0, -30.0, -20.0, -22.0], "grid": {"labelPosition": "outside", "labelSize": 100}});
    refused(&mut s, "layout.publication", params, "labelSize");
}

#[test]
fn an_edge_sheet_refuses_labels_outside() {
    let mut s = world();
    let params =
        json!({"profile": "a4-portrait", "style": "edge", "extent": [-30.0, -30.0, -20.0, -22.0], "grid": {"labelPosition": "outside"}});
    refused(&mut s, "layout.publication", params, "edge sheet");
}

#[test]
fn a_saved_command_that_puts_labels_outside_requires_it() {
    for (command, params, required) in [
        ("layout.addElement", json!({"kind": "grid", "labelPosition": "outside"}), true),
        ("layout.addElement", json!({"kind": "grid", "labelPosition": "inside"}), false),
        ("layout.addElement", json!({"kind": "grid"}), false),
        // `off` removes the grid, so nothing outside is saved.
        ("layout.addElement", json!({"kind": "grid", "labelPosition": "outside", "off": true}), false),
        ("layout.addElement", json!({"kind": "grid", "labelPosition": "outside", "off": "yes"}), false),
        ("layout.update", json!({"element": 1, "grid": {"labelPosition": "outside"}}), true),
        ("layout.update", json!({"element": 1, "grid": {"step": 5}}), false),
        ("layout.publication", json!({"grid": {"labelPosition": "outside"}}), true),
        ("layout.publication", json!({"grid": {"labelPosition": "inside"}}), false),
        ("script.run", json!({"script": "layout.addElement {\"kind\": \"grid\", \"labelPosition\": \"outside\"}"}), true),
    ] {
        let mut document = serde_json::to_value(Project::default()).unwrap();
        document["tasks"] = json!([{"name": "Task", "steps": [{"title": "Grid", "command": command, "params": params}]}]);
        let saved = serde_json::to_value(Project::from_json(&document.to_string()).unwrap()).unwrap();
        assert_eq!(requires(&saved), required, "{command} {params}");
    }
}

/// Frames against the page's edge draw what fits, and each export says the rest is cut, once,
/// counting and naming them, as a loss.
#[test]
fn labels_that_leave_the_page_are_said_by_an_export() {
    let (mut s, id) = gridded(json!({"labelPosition": "outside"}));
    let dir = std::env::temp_dir().join(format!("rustgis-3847-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let _removed = Removed(dir.clone());
    // What an export says of grid labels, per format.
    let said = |s: &mut Session, ext: &str| {
        let mark = s.notice_mark();
        s.run("layout.export", &json!({"path": dir.join(format!("page.{ext}")), "dpi": 72})).unwrap();
        s.notices_since(mark).iter().filter(|n| n.text.contains("grid labels")).map(|n| (n.text.clone(), n.loss())).collect::<Vec<_>>()
    };
    for ext in ["png", "svg", "pdf"] {
        assert!(said(&mut s, ext).is_empty(), "{ext}");
    }
    s.run("layout.update", &json!({"element": id, "x": 0, "y": 0})).unwrap();
    let second = s.run("layout.addFrame", &json!({"x": 0, "y": 100, "w": 60, "h": 60})).unwrap();
    s.run("layout.addElement", &json!({"kind": "grid", "frame": second["element"], "step": 30, "labelPosition": "outside"})).unwrap();
    for ext in ["png", "svg", "pdf"] {
        let found = said(&mut s, ext);
        assert_eq!(found.len(), 1, "{ext}: {found:?}");
        assert!(found[0].0.contains("2 map frame(s)"), "{ext}: {found:?}");
        assert_eq!(found[0].1, Some(rustgis_data::loss::LossCode::DroppedOffPage), "{ext}");
    }
}

#[test]
fn opening_a_damaged_label_position_says_so() {
    let (s, id) = gridded(json!({"labelPosition": "outside"}));
    let clean = serde_json::to_value(&s.project).unwrap();
    let at = s.project.layouts[0].elements.iter().position(|e| u64::from(e.id) == id).unwrap();
    let mut damaged = clean.clone();
    damaged["layouts"][0]["elements"][at]["kind"]["MapFrame"]["grid"]["label_position"] = json!("around");
    // What opening `project` says of label positions: each notice, and whether it is a loss.
    let said = |project: &Value| {
        let mut s = crate::common::new_session(Project::default());
        let mark = s.notice_mark();
        s.run("project.openText", &json!({"text": project.to_string()})).unwrap();
        s.notices_since(mark).iter().filter(|n| n.text.contains("label position")).map(|n| n.loss().is_some()).collect::<Vec<_>>()
    };
    assert_eq!(said(&damaged), [true]);
    assert_eq!(said(&clean), [] as [bool; 0]);
}

#[test]
fn a_saved_import_of_a_grid_with_labels_outside_requires_it() {
    for (params, required) in [(json!({"labelPosition": "outside"}), true), (json!({}), false)] {
        let (s, _) = gridded(params);
        let mut document = serde_json::to_value(Project::default()).unwrap();
        let import = json!({"text": serde_json::to_string(&s.project.layouts[0]).unwrap()});
        document["tasks"] = json!([{"name": "Task", "steps": [{"title": "Grid", "command": "layout.import", "params": import}]}]);
        let saved = serde_json::to_value(Project::from_json(&document.to_string()).unwrap()).unwrap();
        assert_eq!(requires(&saved), required);
    }
}
