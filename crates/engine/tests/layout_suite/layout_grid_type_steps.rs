//! A change of a map frame's grid type clears the steps it had (#4067): said with a loss code,
//! once per call, so `--strict`, Python and MCP see it.

use super::*;
use rustgis_data::loss::LossCode;

/// The texts of the notices since `mark` that carry the grid type's loss code.
fn cleared(s: &Session, mark: u64) -> Vec<String> {
    s.notices_since(mark).iter().filter(|n| n.loss() == Some(LossCode::ChangedGridTypeStep)).map(|n| n.text.clone()).collect()
}

/// A layout with a map frame whose grid has the options in `grid`; the frame's element id.
fn frame_with_grid(s: &mut Session, grid: Value) -> u64 {
    s.run("layout.new", &json!({"template": "map"})).unwrap();
    let mut add = json!({"kind": "grid"});
    add.as_object_mut().unwrap().extend(grid.as_object().unwrap().clone());
    s.run("layout.addElement", &add).unwrap()["element"].as_u64().unwrap()
}

#[test]
fn a_grid_type_change_says_the_steps_it_cleared_once() {
    for (grid, change, says) in [
        // Both steps, one notice naming both.
        (json!({"step": 10, "stepY": 5}), json!({"type": "measured"}), Some(vec!["step of 10°", "step across of 5°"])),
        (json!({"step": 10}), json!({"type": "measured"}), Some(vec!["step of 10°"])),
        // A step given with the type takes the old one's place: only the one across is lost.
        (json!({"step": 10, "stepY": 5}), json!({"type": "measured", "step": 1000}), Some(vec!["step across of 5°"])),
        // A measured grid's steps are in its system's units, which can be feet as well as metres.
        (json!({"type": "measured", "step": 1000}), json!({"type": "graticule"}), Some(vec!["step of 1000 map units"])),
        // A null step is no step given, so the old one is cleared all the same.
        (json!({"step": 10}), json!({"type": "measured", "step": null}), Some(vec!["step of 10°"])),
        // A null step across asks for the step's, and 0 for a step picked: asked for, not lost.
        (json!({"step": 10, "stepY": 5}), json!({"type": "measured", "stepY": null}), Some(vec!["step of 10°"])),
        (json!({"step": 10}), json!({"type": "measured", "step": 0}), None),
        (json!({"step": 10, "stepY": 5}), json!({"type": "measured", "stepY": 0}), Some(vec!["step of 10°"])),
        // Nothing of its own to clear, both given again, or the same type: nothing said.
        (json!({}), json!({"type": "measured"}), None),
        (json!({"step": 10, "stepY": 5}), json!({"type": "measured", "step": 1000, "stepY": 500}), None),
        (json!({"step": 10}), json!({"type": "graticule"}), None),
    ] {
        let mut s = world();
        let id = frame_with_grid(&mut s, grid.clone());
        let mark = s.notice_mark();
        s.run("layout.update", &json!({"element": id, "grid": change})).unwrap();
        let said = cleared(&s, mark);
        match &says {
            Some(parts) => {
                assert_eq!(said.len(), 1, "{grid} then {change}: {said:?}");
                for part in parts {
                    assert!(said[0].contains(part), "{grid} then {change}: {:?} should say {part:?}", said[0]);
                }
                // One step cleared: the notice names only that one.
                if parts.len() == 1 {
                    let other = if parts[0].starts_with("step across") { "its step of" } else { "step across" };
                    assert!(!said[0].contains(other), "{grid} then {change}: {:?} should name only {:?}", said[0], parts[0]);
                }
            }
            None => assert!(said.is_empty(), "{grid} then {change}: {said:?}"),
        }
    }
}

/// The Format pane's type box and `layout.addElement` over a frame's grid change the type too.
#[test]
fn adding_a_grid_of_another_type_over_one_says_the_step_it_cleared() {
    let mut s = world();
    frame_with_grid(&mut s, json!({"step": 10}));
    let mark = s.notice_mark();
    s.run("layout.addElement", &json!({"kind": "grid", "type": "measured"})).unwrap();
    let said = cleared(&s, mark);
    assert!(said.len() == 1 && said[0].contains("step of 10°"), "{said:?}");
}

/// A frame's second grid changing type says the step it cleared, and adding one says nothing.
#[test]
fn a_second_grids_type_change_says_the_step_it_cleared() {
    let mut s = world();
    let frame = frame_with_grid(&mut s, json!({"step": 10}));
    let mark = s.notice_mark();
    s.run("layout.addElement", &json!({"kind": "grid", "frame": frame, "index": 1, "step": 5})).unwrap();
    assert!(cleared(&s, mark).is_empty(), "{:?}", cleared(&s, mark));
    let mark = s.notice_mark();
    s.run("layout.update", &json!({"element": frame, "grid": {"index": 1, "type": "measured"}})).unwrap();
    let said = cleared(&s, mark);
    assert!(said.len() == 1 && said[0].contains("step of 5°"), "{said:?}");
}
