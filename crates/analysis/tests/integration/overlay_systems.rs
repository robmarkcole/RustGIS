//! An overlay's output keeps its input's coordinate system for export (#4168): Clip does as Erase,
//! Intersect and Split do, for polygons, lines and points, and says an input or a mask read
//! incompletely, as they do. Every overlay's output also keeps the Z or M values lost on reading,
//! so an export says they are missing.
use rustgis_analysis::{Inputs, Output, OutputLayer, ToolResult};
use rustgis_data::raster::Crs;
use rustgis_data::{Coord, Dataset, Field, FieldType, Geometry, GeometryType, Value};
use std::collections::HashMap;

/// Layers given to a tool in UTM zone 16N, the system an overlay works in for a projected input.
struct Map(HashMap<String, Dataset>);
impl Inputs for Map {
    fn dataset(&self, layer: &str) -> Option<&Dataset> {
        self.0.get(layer)
    }
    fn work_crs(&self) -> Crs {
        Crs::Epsg(32616)
    }
    fn selection(&self, _: &str) -> &[usize] {
        &[]
    }
}

fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
    let c = Coord::new;
    Geometry::Polygon(vec![vec![vec![c(x0, y0), c(x1, y0), c(x1, y1), c(x0, y1), c(x0, y0)]]])
}

/// A layer of `geometries`, held in UTM zone 16N and read from a file in `crs`.
fn layer(name: &str, ty: GeometryType, geometries: Vec<Geometry>, crs: Option<Crs>) -> (String, Dataset) {
    let mut ds = Dataset::new(name, ty, vec![Field::new("name", FieldType::Text)]);
    for g in geometries {
        ds.push(Some(g), vec![Value::Text("a".into())]);
    }
    ds.crs = crs;
    (name.to_string(), ds)
}

/// Fields, a road and wells in Honduras, read from files in UTM zone 16N, and a mask over part of
/// each, with no system of its own.
fn honduras() -> Map {
    let utm = Some(Crs::Epsg(32616));
    let c = Coord::new;
    Map(HashMap::from([
        layer("fields", GeometryType::Polygon, vec![square(480e3, 1650e3, 500e3, 1670e3), square(500e3, 1650e3, 520e3, 1670e3)], utm),
        layer("roads", GeometryType::Polyline, vec![Geometry::Line(vec![vec![c(480e3, 1660e3), c(520e3, 1660e3)]])], utm),
        layer("wells", GeometryType::Point, vec![Geometry::Point(c(495e3, 1660e3)), Geometry::Point(c(485e3, 1660e3))], utm),
        layer("area", GeometryType::Polygon, vec![square(490e3, 1640e3, 510e3, 1680e3)], None),
    ]))
}

/// The layers a tool's result adds.
fn layers(r: ToolResult) -> Vec<Dataset> {
    match r.output {
        Output::Layer(d) | Output::Table(d) => vec![d],
        Output::Layers(ls) => ls
            .into_iter()
            .filter_map(|l| match l {
                OutputLayer::Vector(d) | OutputLayer::Table(d) => Some(d),
                OutputLayer::Raster { .. } => None,
            })
            .collect(),
        _ => panic!("expected layers"),
    }
}

fn run(m: &Map, tool: &str, input: &str) -> Vec<Dataset> {
    let mask = match tool {
        "erase" => "erase",
        "intersect" | "identity" | "union" | "symmetricalDifference" => "overlay",
        other => other,
    };
    let params = serde_json::json!({"input": input, (mask): "area"});
    let out = layers(rustgis_analysis::run(tool, m, &params).unwrap_or_else(|e| panic!("{tool} of {input}: {e}")));
    assert!(!out.is_empty(), "{tool} of {input}: no output");
    out
}

#[test]
fn clip_keeps_its_inputs_system_as_the_other_overlays_do() {
    let mut m = honduras();
    for input in ["fields", "roads", "wells"] {
        for tool in ["clip", "erase", "intersect", "split"] {
            for out in run(&m, tool, input) {
                assert_eq!(out.crs, Some(Crs::Epsg(32616)), "{tool} of {input}: the system an export writes");
                assert!(!out.crs_incomplete, "{tool} of {input}");
            }
        }
    }
    // An input, or a mask, that lost features on reading makes the output incomplete too.
    for incomplete in ["fields", "area"] {
        m.0.get_mut(incomplete).unwrap().crs_incomplete = true;
        for tool in ["clip", "erase"] {
            assert!(run(&m, tool, "fields").iter().all(|out| out.crs_incomplete), "{tool}, with {incomplete} read incompletely");
        }
        m.0.get_mut(incomplete).unwrap().crs_incomplete = false;
    }
}

#[test]
fn overlays_keep_the_z_and_m_values_their_input_lost_on_reading() {
    // Fields whose Z values were dropped on reading: every overlay's output says so, and so does
    // its export. A mask's loss carries over only where its own geometry goes into the output.
    let mut m = honduras();
    for (lost, mask_lost) in [(true, false), (false, true)] {
        m.0.get_mut("fields").unwrap().zm_dropped = lost;
        m.0.get_mut("area").unwrap().zm_dropped = mask_lost;
        for tool in ["clip", "erase", "intersect", "identity", "union", "symmetricalDifference", "update", "split"] {
            let copies_mask = matches!(tool, "union" | "symmetricalDifference" | "update");
            let said = lost || (mask_lost && copies_mask);
            for out in run(&m, tool, "fields") {
                assert_eq!(out.zm_dropped, said, "{tool}, with the mask's lost: {mask_lost}");
                assert_eq!(rustgis_data::zm_export_note([&out], "out.shp").is_some(), said, "{tool}: the export's note");
            }
        }
    }
}
