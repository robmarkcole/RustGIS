//! Several grids on one map frame (#4019).

use super::*;

fn requires(project: &Value) -> bool {
    project["requires"].as_array().is_some_and(|r| r.contains(&json!("layout-multi-grid")))
}

fn saved_requires(s: &Session) -> bool {
    requires(&serde_json::to_value(&s.project).unwrap())
}

fn one_frame() -> (Session, u32) {
    let mut s = world();
    s.run("layout.new", &json!({"template": "map"})).unwrap();
    let frame = s.project.layouts[0].first_frame().unwrap();
    s.run("layout.update", &json!({"element": frame, "grid": false})).unwrap();
    (s, frame)
}

/// The steps of the frame's grids, in order.
fn steps(s: &Session, frame: u32) -> Vec<f64> {
    s.project.layouts[0].element(frame).unwrap().kind.grid_list().map(|g| g.step).collect()
}

fn add(s: &mut Session, frame: u32, index: usize, step: f64) -> Result<Value, String> {
    s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "index": index, "step": step}))
}

#[test]
fn a_frame_takes_up_to_four_grids_by_index() {
    let (mut s, frame) = one_frame();
    for (i, step) in [40.0, 30.0, 20.0, 10.0].into_iter().enumerate() {
        add(&mut s, frame, i, step).unwrap();
    }
    assert_eq!(steps(&s, frame), [40.0, 30.0, 20.0, 10.0]);
    assert!(saved_requires(&s));
    let before = s.project.layouts[0].clone();
    let err = add(&mut s, frame, 4, 5.0).unwrap_err();
    assert!(err.contains("a frame has at most 4 grids"), "{err}");
    assert_eq!(s.project.layouts[0], before);
}

#[test]
fn an_index_past_the_next_one_or_not_a_whole_number_is_refused() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    let before = s.project.layouts[0].clone();
    for bad in [json!(2), json!(-1), json!(0.5), json!("1"), json!(1_u64 << 32)] {
        s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "index": bad, "step": 10})).unwrap_err();
        s.run("layout.update", &json!({"element": frame, "grid": {"index": bad, "step": 10}})).unwrap_err();
    }
    assert_eq!(s.project.layouts[0], before);
}

#[test]
fn without_an_index_the_first_grid_is_the_one_changed() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    add(&mut s, frame, 1, 10.0).unwrap();
    s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "step": 30})).unwrap();
    s.run("layout.update", &json!({"element": frame, "grid": {"width": 2}})).unwrap();
    assert_eq!(steps(&s, frame), [30.0, 10.0]);
    s.run("layout.update", &json!({"element": frame, "grid": true})).unwrap();
    assert_eq!(steps(&s, frame), [30.0, 10.0]);
}

#[test]
fn update_changes_or_adds_the_grid_at_its_index() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    s.run("layout.update", &json!({"element": frame, "grid": {"index": 1, "step": 10}})).unwrap();
    s.run("layout.update", &json!({"element": frame, "grid": {"index": 1, "step": 20}})).unwrap();
    assert_eq!(steps(&s, frame), [40.0, 20.0]);
}

#[test]
fn removing_a_grid_moves_the_later_ones_up() {
    let (mut s, frame) = one_frame();
    for (i, step) in [40.0, 30.0, 20.0].into_iter().enumerate() {
        add(&mut s, frame, i, step).unwrap();
    }
    s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "index": 0, "off": true})).unwrap();
    assert_eq!(steps(&s, frame), [30.0, 20.0]);
    s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "off": true})).unwrap();
    assert_eq!(steps(&s, frame), [20.0]);
    assert!(!saved_requires(&s));
    add(&mut s, frame, 1, 10.0).unwrap();
    s.run("layout.update", &json!({"element": frame, "grid": false})).unwrap();
    assert!(steps(&s, frame).is_empty());
}

/// Removing a grid that isn't there changes nothing, whichever place past the last one it names
/// (the places a frame can't hold are still refused).
#[test]
fn removing_a_grid_past_the_end_changes_nothing() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    for index in [1, 2, 3] {
        s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "index": index, "off": true})).unwrap();
        assert_eq!(steps(&s, frame), [40.0], "index {index}");
    }
    s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "index": 4, "off": true})).unwrap_err();
}

/// One grid saves as it did: no `grids` key.
#[test]
fn a_frame_with_one_grid_saves_no_grids_key() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    let kind = serde_json::to_string(&s.project.layouts[0].element(frame).unwrap().kind).unwrap();
    assert!(!kind.contains("\"grids\""), "{kind}");
    assert!(!saved_requires(&s));
}

/// What a later grid uses is required as what the first uses is.
#[test]
fn a_later_grids_own_step_across_is_required_too() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "index": 1, "step": 20, "stepY": 10})).unwrap();
    let saved = serde_json::to_value(&s.project).unwrap();
    assert!(saved["requires"].as_array().unwrap().contains(&json!("layout-grid-step-y")), "{}", saved["requires"]);
}

/// A file's grids are held to the same limits as the first.
#[test]
fn a_files_later_grids_are_held_to_the_limits() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    add(&mut s, frame, 1, 20.0).unwrap();
    let mut document = serde_json::to_value(&s.project).unwrap();
    for e in document["layouts"][0]["elements"].as_array_mut().unwrap() {
        if let Some(g) = e.pointer_mut("/kind/MapFrame/grids").and_then(Value::as_array_mut) {
            g[0]["width"] = json!(1e9);
        }
    }
    let loaded = Project::from_json(&document.to_string()).unwrap();
    let widths: Vec<f64> = loaded.layouts[0].element(frame).unwrap().kind.grid_list().map(|g| g.width).collect();
    assert!(widths[1] < 1e9, "{widths:?}");
}

#[test]
fn a_saved_command_naming_a_grid_index_requires_the_capability() {
    for (command, params, required) in [
        ("layout.addElement", json!({"kind": "grid", "index": 1}), true),
        ("layout.addElement", json!({"kind": "grid", "index": 0, "off": true}), true),
        ("layout.addElement", json!({"kind": "grid", "index": null}), false),
        ("layout.addElement", json!({"kind": "grid"}), false),
        ("layout.update", json!({"element": 1, "grid": {"index": 1}}), true),
        ("layout.update", json!({"element": 1, "grid": {"step": 2}}), false),
        ("script.run", json!({"script": "layout.update {\"element\": 1, \"grid\": {\"index\": 1}}"}), true),
    ] {
        let mut document = serde_json::to_value(Project::default()).unwrap();
        document["tasks"] = json!([{"name": "Task", "steps": [{"title": "Grid", "command": command, "params": params}]}]);
        let saved = serde_json::to_value(Project::from_json(&document.to_string()).unwrap()).unwrap();
        assert_eq!(requires(&saved), required, "{command} {params}");
    }
}

/// A saved import of a frame with two grids requires it, one with one doesn't.
#[test]
fn a_saved_import_of_two_grids_requires_the_capability() {
    let (mut s, frame) = one_frame();
    add(&mut s, frame, 0, 40.0).unwrap();
    let one = serde_json::to_string(&s.project.layouts[0]).unwrap();
    add(&mut s, frame, 1, 20.0).unwrap();
    let two = serde_json::to_string(&s.project.layouts[0]).unwrap();
    // A hand-written text whose only grid is in `grids`: an older reader has no such field.
    let mut only_in_grids = serde_json::to_value(&s.project.layouts[0]).unwrap();
    for e in only_in_grids["elements"].as_array_mut().unwrap() {
        if let Some(kind) = e.pointer_mut("/kind/MapFrame") {
            let first = kind["grid"].take();
            kind["grids"] = json!([first]);
        }
    }
    let only_in_grids = only_in_grids.to_string();
    for (command, text, required) in [
        ("layout.import", &two, true),
        ("layout.import", &one, false),
        ("report.existingTemplate", &two, true),
        ("layout.import", &only_in_grids, true),
    ] {
        let mut document = serde_json::to_value(Project::default()).unwrap();
        document["tasks"] = json!([{"name": "Task", "steps": [{"title": "Grid", "command": command, "params": {"text": text}}]}]);
        let saved = serde_json::to_value(Project::from_json(&document.to_string()).unwrap()).unwrap();
        assert_eq!(requires(&saved), required, "{command}: {text}");
    }
}

/// A file's fifth grid is kept but not drawn, and an import says so; four say nothing (#4019).
#[test]
fn an_import_of_a_fifth_grid_says_it_is_left_undrawn() {
    let (mut s, frame) = one_frame();
    for (i, step) in [40.0, 30.0, 20.0, 10.0].into_iter().enumerate() {
        add(&mut s, frame, i, step).unwrap();
    }
    let mut layout = serde_json::to_value(&s.project.layouts[0]).unwrap();
    let said = |layout: &Value| {
        let mut other = Session::new(Project::default());
        let mark = other.notice_mark();
        other.run("layout.import", &json!({"text": layout.to_string()})).unwrap();
        other.notices_since(mark).iter().filter(|n| n.text.contains("grids past the fourth left undrawn")).count()
    };
    assert_eq!(said(&layout), 0);
    let frame = layout["elements"].as_array_mut().unwrap().iter_mut().find(|e| e["id"] == frame).unwrap();
    let grids = frame["kind"]["MapFrame"]["grids"].as_array_mut().unwrap();
    grids.push(grids[0].clone());
    assert_eq!(said(&layout), 1);
}
