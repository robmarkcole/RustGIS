//! Presentation slide presets (#3860), using the existing page dimensions.
use super::*;
use rustgis_map::layout::{ElementKind, Layout};

const SLIDES: [(&str, f64); 2] = [("slide-16x9", 16.0 / 9.0), ("slide-4x3", 4.0 / 3.0)];

fn dimensions(l: &Layout, ratio: f64) {
    assert!((l.height - 190.5).abs() < 1e-9);
    assert!((l.width / l.height - ratio).abs() < 1e-9, "{} × {}", l.width, l.height);
}

fn publish_slide(s: &mut Session, profile: &str, extra: Value) -> Value {
    let mut p = json!({"profile": profile, "extent": [-2.0, -2.0, 2.0, 2.0], "title": "A slide", "subtitle": "A map for a talk", "sources": ["Synthetic data"]});
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    s.run("layout.publication", &p).unwrap_or_else(|e| panic!("{profile} {extra}: {e}"))
}

#[test]
fn slide_page_presets_work_in_new_and_page_and_undo() {
    for (id, ratio) in SLIDES {
        let mut s = world();
        s.run("layout.new", &json!({"page": id, "template": "blank"})).unwrap();
        dimensions(s.project.layouts.last().unwrap(), ratio);
        s.run("layout.page", &json!({"page": "a4", "orientation": "portrait"})).unwrap();
        s.run("layout.page", &json!({"page": id})).unwrap();
        dimensions(s.project.layouts.last().unwrap(), ratio);
        s.run("edit.undo", &Value::Null).unwrap();
        assert_eq!((s.project.layouts.last().unwrap().width, s.project.layouts.last().unwrap().height), (210.0, 297.0));
        let e = s.run("layout.page", &json!({"page": id, "orientation": "portrait"})).unwrap_err();
        assert!(e.contains("landscape"), "{e}");
    }
}

#[test]
fn slide_publication_profiles_are_fixed_landscape_and_default_to_panel() {
    for (id, ratio) in SLIDES {
        let mut s = world();
        let r = publish_slide(&mut s, id, json!({}));
        assert_eq!(r["profile"], id);
        assert_eq!(r["style"], "panel");
        dimensions(s.project.layouts.last().unwrap(), ratio);
        let profiles = &crate::cmd::layout::PUBLICATION_PROFILES;
        assert!(profiles.iter().any(|p| p.id == id && p.sheet));
        assert!(!profiles.iter().any(|p| p.id == format!("{id}-portrait") || p.id == format!("{id}-landscape")));
        let count = s.project.layouts.len();
        s.run("edit.undo", &Value::Null).unwrap();
        assert_eq!(s.project.layouts.len(), count - 1);
    }
}

#[test]
fn slide_publications_fit_every_style_and_keep_presentation_text_sizes() {
    for (id, ratio) in SLIDES {
        for style in crate::cmd::layout::PUBLICATION_STYLES.iter().map(|(id, _)| *id).chain(["mosaic"]) {
            let mut s = world();
            let mut p = json!({"style": style});
            if style == "mosaic" {
                p["panels"] = json!([{"extent": [-1.0, -1.0, 1.0, 1.0], "label": "Detail"}]);
            }
            let r = publish_slide(&mut s, id, p);
            assert_eq!(r["style"], style);
            let l = s.project.layouts.last().unwrap();
            dimensions(l, ratio);
            for e in &l.elements {
                assert!(
                    e.x >= -1e-6 && e.y >= -1e-6 && e.x + e.w <= l.width + 1e-6 && e.y + e.h <= l.height + 1e-6,
                    "{id} {style}: {} off page at ({}, {}, {}, {})",
                    e.name,
                    e.x,
                    e.y,
                    e.w,
                    e.h
                );
                if let ElementKind::Text { size, .. } = &e.kind {
                    assert!(*size >= 12.0, "{id} {style}: {} is only {size} pt", e.name);
                    if e.name == "Title" {
                        assert!((28.0..=32.0).contains(size), "{id} {style}: title {size} pt");
                    }
                }
            }
            let frame = l.elements.iter().find(|e| e.name == "Map Frame").unwrap();
            assert!(frame.w >= 60.0 && frame.h >= 40.0, "{id} {style}: map {} × {}", frame.w, frame.h);
            let ElementKind::MapFrame { grid: Some(grid), scale, .. } = &frame.kind else { panic!("no grid") };
            // Reserve A4's 9/6 mm label strips in proportion to the actual grid font, not margins.
            let text_scale = grid.label_size / rustgis_map::layout::GRID_LABEL_PT;
            let extent = rustgis_geom::Extent::new(-2.0, -2.0, 2.0, 2.0);
            let fits =
                rustgis_map::layout::fit_scale(s.map(), &extent, frame.w - 18.0 * text_scale, frame.h - 12.0 * text_scale).unwrap().1;
            assert!(*scale >= fits * (1.0 - 1e-9), "{id} {style}: grid labels cover the area at 1:{scale}; need 1:{fits}");
        }
    }
}

#[test]
fn slide_canvas_does_not_shrink_to_a_wide_map() {
    for (id, ratio) in SLIDES {
        for style in ["panel", "editorial"] {
            let mut s = world();
            publish_slide(&mut s, id, json!({"style": style, "extent": [-40.0, -2.0, 40.0, 2.0]}));
            dimensions(s.project.layouts.last().unwrap(), ratio);
        }
    }
}

#[test]
fn slide_defaults_do_not_change_existing_paper_profiles() {
    let mut s = world();
    let r = s.run("layout.publication", &json!({"profile": "a4", "extent": [-2.0, -2.0, 2.0, 2.0], "title": "Paper"})).unwrap();
    assert_eq!(r["style"], "classic");
    let l = s.project.layouts.last().unwrap();
    let title = l.elements.iter().find(|e| e.name == "Title").unwrap();
    assert!(matches!(&title.kind, ElementKind::Text { size, .. } if (*size - 18.0).abs() < 1e-9));
}
