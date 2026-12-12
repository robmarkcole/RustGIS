//! The page drawn on its own thread (#3253).

use crate::RustGisApp;
use egui::vec2;
use serde_json::json;

type View = egui_kittest::Harness<'static, RustGisApp>;

/// An app on the desktop's reads, with a blank layout "Page" open on a map frame.
fn app() -> RustGisApp {
    let mut app = RustGisApp::with_sample();
    app.reads_off_frame = true;
    app.run("layout.new", json!({"name": "Page", "template": "blank"})).unwrap();
    app.run("layout.addFrame", json!({})).unwrap();
    app
}

/// The view after the frame that asks for its page: a drawing lands only in a later frame.
fn view(app: RustGisApp) -> View {
    let mut fonts = false;
    egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).with_max_steps(1).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
                return;
            }
            super::super::show(app, ui);
        },
        app,
    )
}

/// Runs frames until no page is being drawn.
fn settle(h: &mut View) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    h.step();
    while h.state().page_drawing() {
        assert!(std::time::Instant::now() < end, "the page never landed");
        std::thread::sleep(std::time::Duration::from_millis(5)); // test-wait: the page's thread publishes to a channel the frame polls
        h.step();
    }
}

fn said(h: &View, part: &str) -> usize {
    h.state().session.notices.iter().filter(|n| n.text.contains(part)).count()
}

fn current(h: &View) -> bool {
    h.state().layout.key.is_some_and(|k| k.0 == h.state().session.revision)
}

#[test]
fn the_first_page_is_drawn_on_the_thread_and_then_shown() {
    let mut h = view(app());
    h.step();
    assert!(h.state().page_drawing());
    assert!(h.state().layout.texture.is_none(), "nothing to show yet");
    assert_eq!(super::super::tests::busy_marks(&h), 1);
    settle(&mut h);
    assert!(h.state().layout.texture.is_some());
    assert!(current(&h));
    assert_eq!(super::super::tests::busy_marks(&h), 0);
}

#[test]
fn an_edit_during_a_drawing_is_drawn_after_it() {
    let mut h = view(app());
    h.step();
    assert!(h.state().page_drawing(), "edited while the first one is drawn");
    h.state_mut().run("layout.addElement", json!({"kind": "rectangle"})).unwrap();
    settle(&mut h);
    assert!(h.state().layout.texture.is_some());
    assert!(current(&h), "the page as edited");
}

#[test]
fn a_redraw_asked_during_a_drawing_is_not_lost() {
    let mut h = view(app());
    h.step();
    h.state_mut().layout.redraw();
    let first = |h: &View| h.state().layout.worker.flight.as_ref().map(|f| f.started);
    let started = first(&h);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while h.state().layout.texture.is_none() {
        assert!(std::time::Instant::now() < end, "the page never landed");
        std::thread::sleep(std::time::Duration::from_millis(5)); // test-wait: the page's thread publishes to a channel the frame polls
        h.step();
    }
    assert!(h.state().page_drawing() && first(&h) != started, "a second drawing started");
}

#[test]
fn a_layout_removed_during_a_drawing_shows_nothing_of_it() {
    let mut h = view(app());
    h.step();
    h.state_mut().run("project.new", json!({})).unwrap();
    let ctx = h.ctx.clone();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while h.state().page_drawing() {
        assert!(std::time::Instant::now() < end, "the page never landed");
        std::thread::sleep(std::time::Duration::from_millis(5)); // test-wait: the page's thread publishes to a channel the frame polls
        super::release(h.state_mut(), &ctx);
    }
    assert!(h.state().layout.texture.is_none());
    assert!(h.state().layout.worker.copy.is_none(), "the maps' copy is let go");
}

#[test]
fn leaving_the_layout_lets_the_copy_go() {
    let mut h = view(app());
    settle(&mut h);
    assert!(h.state().layout.worker.copy.is_some(), "kept for a zoom or a resize");
    h.state_mut().session.active_layout = None;
    let ctx = h.ctx.clone();
    super::release(h.state_mut(), &ctx);
    assert!(h.state().layout.worker.copy.is_none());
}

#[test]
fn a_bug_in_drawing_is_said_once_and_the_thread_goes_on() {
    let mut app = app();
    app.layout.worker.panic = true;
    let mut h = view(app);
    settle(&mut h);
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(said(&h, "failed unexpectedly"), 1);
    assert!(!h.state().page_drawing());
    assert_eq!(super::super::tests::busy_marks(&h), 0);
    h.state_mut().layout.worker.panic = false;
    h.state_mut().run("layout.addElement", json!({"kind": "rectangle"})).unwrap();
    settle(&mut h);
    assert!(h.state().layout.texture.is_some());
}

#[test]
fn a_thread_refused_is_said_once_and_the_page_drawn_anyway() {
    let mut app = app();
    app.layout.worker.refuse = true;
    let mut h = view(app);
    h.step();
    assert!(!h.state().page_drawing());
    assert!(h.state().layout.texture.is_some(), "drawn on the interface's thread");
    h.state_mut().layout.redraw();
    h.step();
    assert_eq!(said(&h, "no thread could be started"), 1);
}

/// A time step or a raster landing moves no revision: the copy made before would draw without it.
#[test]
fn a_redraw_draws_on_a_new_copy() {
    let mut h = view(app());
    settle(&mut h);
    assert!(h.state().layout.worker.copy.is_some());
    h.state_mut().layout.redraw();
    assert!(h.state().layout.worker.copy.is_none());
}

#[test]
fn a_copy_of_an_earlier_revision_is_not_kept() {
    let mut h = view(app());
    h.step();
    h.state_mut().session.active_layout = None;
    h.state_mut().run("layout.addElement", json!({"layout": "Page", "kind": "rectangle"})).unwrap();
    h.state_mut().session.active_layout = None;
    let ctx = h.ctx.clone();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while h.state().page_drawing() {
        assert!(std::time::Instant::now() < end, "the page never landed");
        std::thread::sleep(std::time::Duration::from_millis(5)); // test-wait: the page's thread publishes to a channel the frame polls
        super::land(h.state_mut(), &ctx, None);
    }
    assert!(h.state().layout.worker.copy.is_none());
}

#[test]
fn a_thread_that_ends_without_answering_is_said() {
    let mut h = view(app());
    h.step();
    h.state_mut().layout.worker.flight.as_mut().expect("drawing").done = std::sync::mpsc::channel().1;
    h.step();
    assert_eq!(said(&h, "ended unexpectedly"), 1);
    assert!(!h.state().page_drawing());
}

/// A copy kept with a layer read in place would hold its rows twice for as long as the layout is
/// shown.
#[test]
fn a_copy_that_read_a_layer_in_place_is_not_kept() {
    let (_dir, _shp, mut app) = super::super::drawn_tests::framing_a_streamed_layer();
    app.reads_off_frame = true;
    let mut h = view(app);
    settle(&mut h);
    assert!(h.state().layout.texture.is_some());
    assert!(h.state().layout.worker.copy.is_none());
}

#[test]
fn leaving_the_layout_lets_the_pictures_go_whether_or_not_a_copy_is_kept() {
    let (_dir, _shp, mut app) = super::super::drawn_tests::framing_a_streamed_layer();
    app.reads_off_frame = true;
    let mut h = view(app);
    settle(&mut h);
    assert!(h.state().layout.worker.copy.is_none(), "a copy that read a layer in place isn't kept");
    assert!(h.state().layout.worker.pictures_held);
    h.state_mut().session.active_layout = None;
    let ctx = h.ctx.clone();
    super::release(h.state_mut(), &ctx);
    assert!(!h.state().layout.worker.pictures_held);
}

#[test]
fn a_thread_that_ends_while_no_page_is_shown_is_said_too() {
    let mut h = view(app());
    h.step();
    h.state_mut().layout.worker.flight.as_mut().expect("drawing").done = std::sync::mpsc::channel().1;
    let ctx = h.ctx.clone();
    super::land(h.state_mut(), &ctx, None);
    assert_eq!(said(&h, "ended unexpectedly"), 1);
    assert!(!h.state().page_drawing());
}

#[test]
fn the_systems_a_page_drawn_on_the_thread_used_reach_the_session() {
    let mut app = app();
    app.run("map.projection", json!({"type": "EPSG:2056"})).unwrap();
    // What the command and the frames so far noted on this thread isn't the drawing's.
    let _ = rustgis_engine::data::raster::crs::take_used();
    app.session.crs_used_elsewhere.clear();
    let mut h = view(app);
    settle(&mut h);
    assert!(
        h.state().session.crs_used_elsewhere.iter().any(|(_, label)| label.contains("2056")),
        "{:?}",
        h.state().session.crs_used_elsewhere
    );
}

#[test]
fn a_bug_that_happens_again_is_the_same_failure_whatever_its_incident() {
    use rustgis_engine::data::incident::message;
    let (first, again) = (message("Layout view", false, "7F3A2C"), message("Layout view", false, "91B0D4"));
    assert_ne!(first, again);
    assert_eq!(super::super::without_incident(&first), super::super::without_incident(&again));
    assert_ne!(super::super::without_incident(&first), super::super::without_incident("another failure"));
}

#[test]
fn low_memory_lets_go_the_copy_and_clears_the_drawing_under_way_where_it_lands() {
    let mut h = view(app());
    settle(&mut h);
    assert!(h.state().layout.worker.copy.is_some(), "kept after a drawing");
    assert!(h.state().layout.worker.pictures_held, "the thread has drawn");
    h.state_mut().layout.release_memory();
    assert!(h.state().layout.worker.copy.is_none());
    assert!(!h.state().layout.worker.pictures_held, "its decoded pictures are let go too");
    h.state_mut().layout.redraw();
    h.step();
    assert!(h.state().page_drawing());
    h.state_mut().layout.release_memory();
    assert!(h.state().layout.worker.flight.as_ref().is_some_and(|f| f.trimmed));
    settle(&mut h);
    assert!(h.state().layout.worker.copy.is_none(), "what it returned isn't kept");
}

#[test]
fn a_drawing_that_ends_behind_project_backstage_is_taken() {
    let mut h = view(app());
    h.step();
    assert!(h.state().page_drawing());
    h.state_mut().ui.backstage = true;
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while h.state().page_drawing() {
        assert!(std::time::Instant::now() < end, "left unread");
        std::thread::sleep(std::time::Duration::from_millis(5)); // test-wait: the page's thread publishes to a channel the frame polls
        let ctx = h.ctx.clone();
        super::release(h.state_mut(), &ctx);
    }
}

/// A view that opens Project backstage as soon as its page is being drawn, as a frame does (the
/// page isn't shown then, and `release` is what takes its drawing).
fn view_hidden_once(app: RustGisApp) -> View {
    let mut fonts = false;
    egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).with_max_steps(1).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
            } else if app.ui.backstage {
                super::release(app, &ui.ctx().clone());
            } else {
                super::super::show(app, ui);
                app.ui.backstage = app.page_drawing();
            }
        },
        app,
    )
}

#[test]
fn a_bug_in_a_drawing_that_ends_behind_project_backstage_is_said() {
    let mut app = app();
    app.layout.worker.panic = true;
    let mut h = view_hidden_once(app);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    h.step();
    assert!(h.state().ui.backstage, "its drawing began");
    while h.state().page_drawing() {
        assert!(std::time::Instant::now() < end, "left unread");
        std::thread::sleep(std::time::Duration::from_millis(5)); // test-wait: the page's thread publishes to a channel the frame polls
        h.step();
    }
    assert_eq!(said(&h, "failed unexpectedly"), 1);
    assert!(h.state().layout.page_error.is_none(), "page_error is of the page shown: another layout's same failure is said too");
}

/// A view whose page is edited in the frame that starts its drawing, so the drawing is of an
/// earlier revision whenever it ends.
fn view_edited_once(app: RustGisApp, still_failing: bool) -> View {
    let (mut fonts, mut edited) = (false, false);
    egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).with_max_steps(1).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
                return;
            }
            super::super::show(app, ui);
            if app.page_drawing() && !edited {
                edited = true;
                app.layout.worker.panic = still_failing;
                app.run("layout.addElement", json!({"kind": "rectangle"})).unwrap();
            }
        },
        app,
    )
}

#[test]
fn a_bug_in_a_drawing_the_page_edited_since_is_said() {
    let mut app = app();
    app.layout.worker.panic = true;
    let mut h = view_edited_once(app, false);
    settle(&mut h);
    assert_eq!(said(&h, "failed unexpectedly"), 1);
    assert!(h.state().layout.texture.is_some(), "the edited page is drawn after it");
}

#[test]
fn the_same_bug_in_a_drawing_and_the_one_after_it_is_said_once() {
    let mut app = app();
    app.layout.worker.panic = true;
    let mut h = view_edited_once(app, true);
    settle(&mut h);
    assert_eq!(said(&h, "failed unexpectedly"), 1);
}

#[test]
fn an_archive_changed_under_a_page_that_isnt_shown_is_not_a_failure() {
    let mut a = app();
    super::say_not_drawn(&mut a, (1, "Page"), rustgis_engine::render::ARCHIVE_CHANGED);
    assert_eq!(a.session.notices.iter().filter(|n| n.text.contains("couldn't be drawn")).count(), 0);
    super::say_not_drawn(&mut a, (1, "Page"), "another failure");
    assert_eq!(a.session.notices.iter().filter(|n| n.text.contains("couldn't be drawn")).count(), 1);
}

#[test]
fn a_failure_is_told_by_the_layout_it_is_of_not_the_name_it_had() {
    let mut a = app();
    let (id, other) = (a.session.project.layouts[0].instance_id(), u64::MAX);
    a.run("layout.rename", json!({"name": "Page", "newName": "Renamed"})).unwrap();
    // Its drawing started under the old name: said under the name it has now, and once.
    super::say_not_drawn(&mut a, (id, "Page"), "a bug");
    super::say_not_drawn(&mut a, (id, "Page"), "a bug");
    // Another layout that fails alike isn't hidden by it.
    super::say_not_drawn(&mut a, (other, "Other"), "a bug");
    let said: Vec<_> = a.session.notices.iter().filter(|n| n.text.contains("couldn't be drawn")).map(|n| n.text.clone()).collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("'Renamed'"), "{said:?}");
}

/// A view whose project is replaced in the frame that starts its drawing.
fn view_replaced_once(app: RustGisApp) -> View {
    let (mut fonts, mut replaced) = (false, false);
    egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).with_max_steps(1).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
                return;
            }
            super::super::show(app, ui);
            if app.page_drawing() && !replaced {
                replaced = true;
                app.layout.worker.panic = false;
                app.session.opened += 1;
            }
        },
        app,
    )
}

#[test]
fn a_bug_in_a_drawing_of_a_project_since_replaced_is_said() {
    let mut app = app();
    app.layout.worker.panic = true;
    let mut h = view_replaced_once(app);
    settle(&mut h);
    assert_eq!(said(&h, "failed unexpectedly"), 1);
}

#[test]
fn a_hidden_layer_read_in_place_lets_the_copy_be_kept() {
    let (_dir, _shp, mut app) = super::super::drawn_tests::framing_a_streamed_layer();
    app.reads_off_frame = true;
    app.run("layer.visibility", json!({"visible": false})).unwrap();
    let streamed: Vec<_> = app.session.map().layers.iter().filter(|l| l.source.is_some()).map(|l| l.visible).collect();
    assert_eq!(streamed, [false], "the streamed layer is hidden");
    let mut h = view(app);
    settle(&mut h);
    assert!(h.state().layout.worker.copy.is_some(), "nothing was read in place");
}
