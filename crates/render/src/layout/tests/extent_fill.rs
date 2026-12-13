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

/// A frame whose edge is wholly behind a globe still fills the visible disc when it encloses
/// the side facing the observer (#4293).
#[test]
fn a_hidden_extent_around_the_visible_side_fills_the_disc() {
    let mut map = Map::new("overview");
    map.set_projection(rustgis_map::Projection::Globe);
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(0.0, 0.0), 2e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 600.0, pixels_per_point: 1.0, camera, sky: false };
    let ring: Vec<_> = [
        (-150.0, -82.0),
        (-30.0, -82.0),
        (30.0, -82.0),
        (150.0, -82.0),
        (150.0, 82.0),
        (30.0, 82.0),
        (-30.0, 82.0),
        (-150.0, 82.0),
        (-150.0, -82.0),
    ]
    .into_iter()
    .map(|(lon, lat)| Some(Coord::new(lon, lat)))
    .collect();
    let mut canvas = Canvas::new(600, 600).unwrap();

    fill_outline(&mut canvas, &map, &view, &ring, false, Rgba::rgb(0, 0, 255));

    let pm = canvas.into_pixmap();
    let g = rustgis_map::globe::Globe::new(&view.camera, view.width, view.height);
    let (x, y) = g.center();
    let centre = pm.pixel(x as u32, y as u32).unwrap();
    assert_eq!((centre.red(), centre.green(), centre.blue(), centre.alpha()), (0, 0, 255, 255));
}

/// A wholly hidden frame on the far side does not fill the visible disc when its extent does not
/// contain the overview's centre.
#[test]
fn a_hidden_extent_away_from_the_visible_side_stays_unfilled() {
    let mut map = Map::new("overview");
    map.set_projection(rustgis_map::Projection::Globe);
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(0.0, 0.0), 2e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 600.0, pixels_per_point: 1.0, camera, sky: false };
    let ring = [(150.0, -10.0), (210.0, -10.0), (210.0, 10.0), (150.0, 10.0), (150.0, -10.0)]
        .into_iter()
        .map(|(lon, lat)| Some(Coord::new(lon, lat)))
        .collect::<Vec<_>>();
    let mut canvas = Canvas::new(600, 600).unwrap();

    fill_outline(&mut canvas, &map, &view, &ring, false, Rgba::rgb(0, 0, 255));

    let pm = canvas.into_pixmap();
    let (x, y) = rustgis_map::globe::Globe::new(&view.camera, view.width, view.height).center();
    assert_eq!(pm.pixel(x as u32, y as u32).unwrap().alpha(), 0);
}

/// A clockwise globe-frame ring round the north pole closes over that pole even when its whole
/// boundary is behind an overview looking north. Globe targets are clamped to 89 degrees.
#[test]
fn a_hidden_polar_extent_fills_when_the_overview_looks_at_its_pole() {
    let mut map = Map::new("overview");
    map.set_projection(rustgis_map::Projection::Globe);
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(0.0, 89.0), 2e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 600.0, pixels_per_point: 1.0, camera, sky: false };
    let ring = [(180.0, 0.0), (90.0, 0.0), (0.0, 0.0), (-90.0, 0.0), (-180.0, 0.0)]
        .into_iter()
        .map(|(lon, lat)| Some(Coord::new(lon, lat)))
        .collect::<Vec<_>>();
    let mut canvas = Canvas::new(600, 600).unwrap();

    fill_outline(&mut canvas, &map, &view, &ring, true, Rgba::rgb(0, 0, 255));

    let pm = canvas.into_pixmap();
    let (x, y) = rustgis_map::globe::Globe::new(&view.camera, view.width, view.height).center();
    assert_eq!(pm.pixel(x as u32, y as u32).unwrap().blue(), 255);
}

/// A polar ring can start on a different longitude turn from the overview centre. The centre's
/// equivalent longitude inside that turn still makes the hidden extent fill the disc.
#[test]
fn a_hidden_polar_extent_on_another_turn_fills_the_disc() {
    let mut map = Map::new("overview");
    map.set_projection(rustgis_map::Projection::Globe);
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(150.0, 89.0), 2e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 600.0, pixels_per_point: 1.0, camera, sky: false };
    let ring = [(-45.0, 0.0), (-135.0, 0.0), (-225.0, 0.0), (-315.0, 0.0), (-405.0, 0.0)]
        .into_iter()
        .map(|(lon, lat)| Some(Coord::new(lon, lat)))
        .collect::<Vec<_>>();
    let mut canvas = Canvas::new(600, 600).unwrap();

    fill_outline(&mut canvas, &map, &view, &ring, true, Rgba::rgb(0, 0, 255));

    let pm = canvas.into_pixmap();
    let (x, y) = rustgis_map::globe::Globe::new(&view.camera, view.width, view.height).center();
    assert_eq!(pm.pixel(x as u32, y as u32).unwrap().blue(), 255);
}

/// A flat source frame can keep a continuous longitude span on a different turn from the
/// overview centre. The equivalent centre longitude inside that span fills its hidden extent.
#[test]
fn a_hidden_flat_source_extent_on_another_turn_fills_the_disc() {
    let mut map = Map::new("overview");
    map.set_projection(rustgis_map::Projection::Globe);
    let camera = rustgis_map::layout::frame_camera(&map, Coord::new(-170.0, 0.0), 2e8, 0.0, 0.0);
    let view = View { width: 600.0, height: 600.0, pixels_per_point: 1.0, camera, sky: false };
    let ring = [
        (-20.0, -82.0),
        (100.0, -82.0),
        (220.0, -82.0),
        (320.0, -82.0),
        (320.0, 82.0),
        (220.0, 82.0),
        (100.0, 82.0),
        (-20.0, 82.0),
        (-20.0, -82.0),
    ]
    .into_iter()
    .map(|(lon, lat)| Some(Coord::new(lon, lat)))
    .collect::<Vec<_>>();
    let mut canvas = Canvas::new(600, 600).unwrap();

    fill_outline(&mut canvas, &map, &view, &ring, false, Rgba::rgb(0, 0, 255));

    let pm = canvas.into_pixmap();
    let (x, y) = rustgis_map::globe::Globe::new(&view.camera, view.width, view.height).center();
    assert_eq!(pm.pixel(x as u32, y as u32).unwrap().blue(), 255);
}

/// Guards against a polygonal limb leaving clear pixels inside the backdrop disc.
#[test]
fn a_large_hidden_extent_fills_between_limb_samples() {
    let mut map = Map::new("overview");
    map.set_projection(rustgis_map::Projection::Globe);
    let camera = rustgis_map::Camera { center: rustgis_geom::lonlat_to_merc(Coord::new(0.0, 0.0)), res: 4_000.0, bearing: 0.0, pitch: 0.0 };
    let view = View { width: 4_000.0, height: 4_000.0, pixels_per_point: 1.0, camera, sky: false };
    let ring: Vec<_> = [
        (-150.0, -82.0),
        (-30.0, -82.0),
        (30.0, -82.0),
        (150.0, -82.0),
        (150.0, 82.0),
        (30.0, 82.0),
        (-30.0, 82.0),
        (-150.0, 82.0),
        (-150.0, -82.0),
    ]
    .into_iter()
    .map(|(lon, lat)| Some(Coord::new(lon, lat)))
    .collect();
    let g = rustgis_map::globe::Globe::new(&view.camera, view.width, view.height);
    let (cx, cy) = g.center();
    let radius = g.disc_radius();
    let step = std::f64::consts::TAU / 126.0;
    let mut nearest = None;
    for sample in 0..126 {
        let angle = (f64::from(sample) + 0.5) * step;
        let target = (cx + (radius - 0.1) * angle.cos(), cy + (radius - 0.1) * angle.sin());
        for dy in -2..=2 {
            for dx in -2..=2 {
                let (x, y) = (target.0.floor() as i32 + dx, target.1.floor() as i32 + dy);
                let (px, py) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let inside = radius - px.hypot(py);
                let difference = (py.atan2(px).rem_euclid(std::f64::consts::TAU) - angle).abs();
                let from_midpoint = difference.min(std::f64::consts::TAU - difference);
                if (0.0..=0.25).contains(&inside) && from_midpoint < step / 4.0 && nearest.is_none_or(|(_, _, best)| inside < best) {
                    nearest = Some((x as u32, y as u32, inside));
                }
            }
        }
    }
    let Some((x, y, inside)) = nearest else { panic!("no pixel just inside the limb") };
    let mut canvas = Canvas::new(4_000, 4_000).unwrap();

    fill_outline(&mut canvas, &map, &view, &ring, false, Rgba::rgb(0, 0, 255));

    let pm = canvas.into_pixmap();
    assert!(pm.pixel(x, y).unwrap().blue() > 0, "pixel {inside} px inside the limb is clear");
}
