//! An extent indicator's fill, under its outline (#4019).

use super::*;

/// The outline of a box over 20°W–20°E and 10°S–10°N on a 600 × 400 canvas, drawn with `fill`; its
/// pixels, and where its middle and its left edge are.
fn drawn(fill: Option<Rgba>) -> (Pixmap, (u32, u32), (u32, u32)) {
    let map = Map::new("overview");
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(0.0, 0.0), 1e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 400.0, pixels_per_point: 1.0, camera, sky: false };
    let at = |lon, lat| {
        let (x, y) = camera.try_to_screen(map.to_map(Coord::new(lon, lat)).unwrap(), view.width, view.height).unwrap();
        (x as u32, y as u32)
    };
    let ring: Vec<_> = [(-20.0, -10.0), (20.0, -10.0), (20.0, 10.0), (-20.0, 10.0), (-20.0, -10.0)]
        .into_iter()
        .map(|(lon, lat)| Some(Coord::new(lon, lat)))
        .collect();
    let mut canvas = Canvas::new(600, 400).unwrap();
    if let Some(fill) = fill {
        fill_outline(&mut canvas, &map, &view, &ring, false, fill);
    }
    outline_lonlat(&mut canvas, &map, &view, &ring, false, Rgba::rgb(255, 0, 0), 4.0);
    (canvas.into_pixmap(), at(0.0, 0.0), at(-20.0, 0.0))
}

#[test]
fn an_outline_without_a_fill_leaves_what_it_encloses_clear() {
    let (pm, middle, _) = drawn(None);
    assert_eq!(pm.pixel(middle.0, middle.1).unwrap().alpha(), 0);
}

#[test]
fn a_fill_covers_what_the_outline_encloses_and_nothing_outside_it() {
    let (pm, middle, left) = drawn(Some(Rgba::rgb(0, 0, 255)));
    let p = pm.pixel(middle.0, middle.1).unwrap();
    assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (0, 0, 255, 255));
    // Outside the box there is nothing.
    assert_eq!(pm.pixel(left.0 - 20, left.1).unwrap().alpha(), 0);
}

/// The outline is drawn over the fill, so its colour holds where the two meet.
#[test]
fn the_outline_is_drawn_over_the_fill() {
    let (pm, _, left) = drawn(Some(Rgba::rgb(0, 0, 255)));
    let p = pm.pixel(left.0, left.1).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (255, 0, 0));
}

/// A clear fill is stored and draws nothing, as a clear outline does.
#[test]
fn a_clear_fill_draws_nothing() {
    let (pm, middle, _) = drawn(Some(Rgba::new(0, 0, 255, 0)));
    assert_eq!(pm.pixel(middle.0, middle.1).unwrap().alpha(), 0);
}

/// A half-clear fill lets what is under it show through.
#[test]
fn a_translucent_fill_keeps_its_alpha() {
    let (pm, middle, _) = drawn(Some(Rgba::new(0, 0, 255, 128)));
    let a = pm.pixel(middle.0, middle.1).unwrap().alpha();
    assert!((120..=136).contains(&a), "alpha {a}");
}

/// An outline with a gap (a point with no place on the Earth) is drawn, and encloses nothing.
#[test]
fn an_outline_with_a_gap_is_drawn_without_its_fill() {
    let map = Map::new("overview");
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(0.0, 0.0), 1e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 400.0, pixels_per_point: 1.0, camera, sky: false };
    let ring: Vec<_> = [Some((-20.0, -10.0)), Some((20.0, -10.0)), None, Some((20.0, 10.0)), Some((-20.0, 10.0))]
        .into_iter()
        .map(|p| p.map(|(lon, lat)| Coord::new(lon, lat)))
        .collect();
    let mut canvas = Canvas::new(600, 400).unwrap();
    fill_outline(&mut canvas, &map, &view, &ring, false, Rgba::rgb(0, 0, 255));
    outline_lonlat(&mut canvas, &map, &view, &ring, false, Rgba::rgb(255, 0, 0), 4.0);
    let pm = canvas.into_pixmap();
    assert_eq!(pm.pixel(300, 200).unwrap().alpha(), 0);
    assert!(pm.pixels().iter().any(|p| p.red() == 255), "the outline is drawn");
}

/// Every fill goes under every outline: a later indicator's fill hides none drawn before it.
#[test]
fn a_later_fill_hides_no_earlier_outline() {
    let mut l = Layout::new("L", 100.0, 100.0);
    let frame = |extra: serde_json::Value| -> ElementKind {
        let mut kind = serde_json::json!({"MapFrame": {"map": "m", "center": Coord::new(0.0, 0.0), "scale": 1e8, "border_width": 0}});
        kind["MapFrame"].as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(kind).unwrap()
    };
    // Two frames to outline, the second showing more around the same centre, so its outline goes
    // around the first's.
    let small = l.add("Small", (0.0, 0.0, 10.0, 10.0), frame(serde_json::json!({})));
    let big = l.add("Big", (0.0, 20.0, 30.0, 30.0), frame(serde_json::json!({})));
    let outlines = serde_json::json!({
        "extent_of": small, "extent_color": [255, 0, 0, 255], "extent_width": 4,
        "more_extents": [{"of": big, "color": [255, 0, 0, 255], "width": 4, "fill": [0, 0, 255, 255]}]
    });
    l.add("Key", (40.0, 40.0, 50.0, 50.0), frame(outlines));
    let pm = render(&l, &mut [Map::new("m")], 254.0, &PageInfo::default()).unwrap();
    // The small outline's left side, 5 mm left of the middle of the 50 mm frame.
    let (r, _, b) = rgb(&pm, 600, 650);
    assert!(r > 200 && b < 80, "{r} {b}");
}

/// An opaque fill over the whole frame leaves its map's credit to be read.
#[test]
fn a_fill_hides_no_credit() {
    let map = Map::new("overview");
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(0.0, 0.0), 1e8, 0.0, 0.0);
    let view = View { width: 300.0, height: 200.0, pixels_per_point: 1.0, camera, sky: false };
    let ring: Vec<_> = [(-170.0, -80.0), (170.0, -80.0), (170.0, 80.0), (-170.0, 80.0), (-170.0, -80.0)]
        .into_iter()
        .map(|(lon, lat)| Some(Coord::new(lon, lat)))
        .collect();
    let img = crate::Rendered {
        pixmap: Pixmap::new(300, 200).unwrap(),
        labels: Vec::new(),
        unplaced: Vec::new(),
        attribution: vec!["© OpenStreetMap contributors".to_string()],
        tiles_pending: false,
        data_pending: false,
        tile_errors: Vec::new(),
        absent: Vec::new(),
        partial: Vec::new(),
        pending_in_place: Vec::new(),
        recorded: None,
        label_layers: Default::default(),
    };
    let fills = [(ring.as_slice(), false, Rgba::rgb(0, 0, 255))];
    let framed = finish_frame(img, &map, 1.0, None, &[], Some((&view, &fills)), None).0;
    let pm = framed.pixmap();
    assert_eq!(pm.pixel(150, 100).unwrap().blue(), 255, "the frame is filled");
    assert!(pm.pixels().iter().any(|p| p.red() > 0), "the credit is drawn over the fill");
}

/// A ring round a pole is closed over the pole it goes round, however the outlined frame is turned:
/// turned half a circle, its first corner is south of the equator while it holds the north pole.
#[test]
fn a_fill_round_a_pole_takes_the_pole_inside() {
    let mut globe = Map::new("detail");
    globe.set_projection(rustgis_map::Projection::from_code("globe").unwrap());
    let side = 100.0 * 72.0 / 25.4;
    let map = Map::new("overview");
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(0.0, 0.0), 3e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 600.0, pixels_per_point: 1.0, camera, sky: false };
    for bearing in [0.0, 180.0] {
        let of = rustgis_map::layout::frame_camera(&globe, Coord::new(0.0, 55.0), 1e8, bearing, 0.0);
        let ring = frame_outline_lonlat(&globe, &of, side, side);
        let mut canvas = Canvas::new(600, 600).unwrap();
        fill_outline(&mut canvas, &map, &view, &ring, true, Rgba::rgb(0, 0, 255));
        let pm = canvas.into_pixmap();
        let filled = |lat| {
            let (x, y) = camera.try_to_screen(map.to_map(Coord::new(0.0, lat)).unwrap(), 600.0, 600.0).unwrap();
            pm.pixel(x as u32, y as u32).unwrap().blue() == 255
        };
        assert!(filled(55.0), "the frame's centre, bearing {bearing}");
        assert!(!filled(-60.0), "the far south, bearing {bearing}");
    }
}
