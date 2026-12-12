//! Join Field through the tool, on tables read by the real CSV and Shapefile readers: an all-digit
//! id that one file types as a number and the other as text still joins (#1178).
use rustgis_analysis::{Inputs, Output};
use rustgis_data::io::{read_csv, read_path, write_path};
use rustgis_data::{Coord, Dataset, Field, FieldType, Geometry, GeometryType, Value};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Layers {
    data: HashMap<String, Dataset>,
    selected: HashMap<String, Vec<usize>>,
}
impl Inputs for Layers {
    fn dataset(&self, name: &str) -> Option<&Dataset> {
        self.data.get(name)
    }
    fn selection(&self, name: &str) -> &[usize] {
        self.selected.get(name).map(Vec::as_slice).unwrap_or(&[])
    }
}
impl Layers {
    fn with(mut self, ds: Dataset) -> Self {
        self.data.insert(ds.name.clone(), ds);
        self
    }
}

fn field_ty(ds: &Dataset, name: &str) -> FieldType {
    ds.fields.iter().find(|f| f.name == name).map(|f| f.ty).unwrap()
}
fn column<'a>(ds: &'a Dataset, name: &str) -> Vec<&'a Value> {
    let i = ds.fields.iter().position(|f| f.name == name).unwrap();
    ds.features.iter().map(|f| &f.attrs[i]).collect()
}

/// Census tracts as a TIGER/Line shapefile holds them (`GEOID` a character field), written and
/// read back through the Shapefile reader.
fn tracts() -> Dataset {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let mut ds =
        Dataset::new("tracts", GeometryType::Point, vec![Field::new("GEOID", FieldType::Text), Field::new("NAMELSAD", FieldType::Text)]);
    for (geoid, x) in [("47157000100", -90.05), ("47157000200", -90.04), ("47157000300", -90.03), ("47157980100", -90.02)] {
        ds.push_next(Some(Geometry::Point(Coord::new(x, 35.1))), vec![Value::Text(geoid.into()), Value::Text(format!("Tract {geoid}"))]);
    }
    let dir = std::env::temp_dir().join(format!("rustgis-join-field-{}-{}", std::process::id(), CALLS.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    write_path(&ds, &dir.join("tracts.shp")).unwrap();
    let (read, _) = read_path(&dir.join("tracts.shp")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(read.name, "tracts");
    assert_eq!(field_ty(&read, "GEOID"), FieldType::Text, "premise: the Shapefile reader keeps an all-digit character GEOID as text");
    read
}

/// The Census Gazetteer's tract table as a CSV: the reader types an all-digit `GEOID` as a number.
fn gazetteer() -> Dataset {
    let csv = "GEOID,ALAND,AWATER\n47157000300,3000,30\n47157000100,1000,10\n47157000200,2000,20\n47157999999,9,0\n";
    let (ds, _) = read_csv(csv, "gazetteer").unwrap();
    assert_eq!(field_ty(&ds, "GEOID"), FieldType::Integer, "premise: the CSV reader types GEOID as Integer");
    ds
}

#[test]
fn census_gazetteer_joins_tiger_tracts_by_geoid() {
    let layers = Layers::default().with(tracts()).with(gazetteer());
    let res =
        rustgis_analysis::run("joinField", &layers, &json!({"target":"tracts","targetField":"GEOID","joinTable":"gazetteer"})).unwrap();
    let Output::Layer(out) = res.output else { panic!("a layer target gives a layer") };
    assert_eq!(column(&out, "ALAND"), [&Value::Int(1000), &Value::Int(2000), &Value::Int(3000), &Value::Null]);
    assert_eq!(column(&out, "AWATER"), [&Value::Int(10), &Value::Int(20), &Value::Int(30), &Value::Null]);
    // The target's key, rows, ids and geometry are kept as they were.
    let before = tracts();
    assert_eq!(field_ty(&out, "GEOID"), FieldType::Text);
    assert_eq!(column(&out, "GEOID"), column(&before, "GEOID"));
    assert_eq!(out.features.iter().map(|f| f.id).collect::<Vec<_>>(), before.features.iter().map(|f| f.id).collect::<Vec<_>>());
    assert!(out.features.iter().zip(before.features.iter()).all(|(a, b)| a.geometry == b.geometry));
    assert!(res.messages.iter().any(|m| m.contains("3/4 records matched")), "{:?}", res.messages);
    assert!(!res.messages.iter().any(|m| m.contains("leading zeros")), "no zeros were lost: {:?}", res.messages);
}

#[test]
fn a_number_key_target_joins_a_text_key_source() {
    let layers = Layers::default().with(tracts()).with(gazetteer());
    let res = rustgis_analysis::run(
        "joinField",
        &layers,
        &json!({"target":"gazetteer","targetField":"GEOID","joinTable":"tracts","fields":["NAMELSAD"]}),
    )
    .unwrap();
    let Output::Table(out) = res.output else { panic!("a table target gives a table") };
    assert_eq!(field_ty(&out, "GEOID"), FieldType::Integer, "the target key keeps its type");
    assert_eq!(field_ty(&out, "NAMELSAD"), FieldType::Text);
    assert_eq!(
        column(&out, "NAMELSAD"),
        [
            &Value::Text("Tract 47157000300".into()),
            &Value::Text("Tract 47157000100".into()),
            &Value::Text("Tract 47157000200".into()),
            &Value::Null
        ]
    );
}

#[test]
fn codes_with_leading_zeros_only_match_as_written() {
    // The CSV reader keeps `01001` as text; a layer stores the same county as the number 1001.
    let (codes, _) = read_csv("FIPS,county\n01001,Autauga\n01003,Baldwin\n1005,Barbour\n", "codes").unwrap();
    assert_eq!(field_ty(&codes, "FIPS"), FieldType::Text, "premise: a leading zero keeps the column text");
    let (counties, _) = read_csv("FIPS,pop\n1001,58805\n1003,231767\n1005,25223\n", "counties").unwrap();
    assert_eq!(field_ty(&counties, "FIPS"), FieldType::Integer);
    let layers = Layers::default().with(codes).with(counties);
    let res = rustgis_analysis::run("joinField", &layers, &json!({"target":"counties","targetField":"FIPS","joinTable":"codes"})).unwrap();
    let Output::Table(out) = res.output else { panic!("a table target gives a table") };
    // No leading zeros are made up: only the code written without one matches.
    assert_eq!(column(&out, "county"), [&Value::Null, &Value::Null, &Value::Text("Barbour".into())]);
    assert!(res.messages.iter().any(|m| m.contains("1/3 records matched")), "{:?}", res.messages);
    // The two codes that lost their zero are named, not only counted.
    let notice = res.messages.iter().find(|m| m.contains("leading zeros")).unwrap_or_else(|| panic!("{:?}", res.messages));
    assert!(notice.contains("2 record(s) left unmatched"), "{notice}");
    assert!(notice.contains("target key 1001, source key \"01001\""), "{notice}");
}

#[test]
fn selections_are_honoured_with_mixed_key_types() {
    let mut layers = Layers::default().with(tracts()).with(gazetteer());
    layers.selected.insert("tracts".into(), vec![0, 1, 3]);
    layers.selected.insert("gazetteer".into(), vec![0, 1]);
    let res =
        rustgis_analysis::run("joinField", &layers, &json!({"target":"tracts","targetField":"GEOID","joinTable":"gazetteer"})).unwrap();
    let Output::Layer(out) = res.output else { panic!("a layer target gives a layer") };
    assert_eq!(
        column(&out, "GEOID"),
        [&Value::Text("47157000100".into()), &Value::Text("47157000200".into()), &Value::Text("47157980100".into())]
    );
    // 47157000100 matches a selected record; 47157000200 is in the gazetteer but not among its
    // selected records.
    assert_eq!(column(&out, "ALAND"), [&Value::Int(1000), &Value::Null, &Value::Null]);
}

#[test]
fn duplicate_strategies_apply_to_mixed_key_types() {
    let (dups, _) = read_csv("GEOID,ALAND\n47157000100,1\n47157000100,2\n", "dups").unwrap();
    let layers = Layers::default().with(tracts()).with(dups);
    let run = |duplicates: &str| {
        rustgis_analysis::run(
            "joinField",
            &layers,
            &json!({"target":"tracts","targetField":"GEOID","joinTable":"dups","duplicates":duplicates}),
        )
    };
    let Output::Layer(first) = run("First").unwrap().output else { panic!() };
    assert_eq!(column(&first, "ALAND")[0], &Value::Int(1));
    let Output::Layer(last) = run("Last").unwrap().output else { panic!() };
    assert_eq!(column(&last, "ALAND")[0], &Value::Int(2));
    let err = run("Error").err().unwrap();
    assert!(err.contains("duplicate key \"47157000100\""), "{err}");
}

#[test]
fn other_key_type_pairs_are_refused_with_the_way_out() {
    let (decimal, _) = read_csv("GEOID,v\n47157000100.5,1\n", "decimal").unwrap();
    assert_eq!(field_ty(&decimal, "GEOID"), FieldType::Double);
    let layers = Layers::default().with(tracts()).with(decimal);
    let err =
        rustgis_analysis::run("joinField", &layers, &json!({"target":"tracts","targetField":"GEOID","joinTable":"decimal"})).err().unwrap();
    assert!(err.contains("target field 'GEOID' is Text, but source field 'GEOID' is Double"), "{err}");
    assert!(err.contains("Add Field and Calculate Field"), "{err}");
}

/// A table of text keys, the first column of `rows` as `key`.
fn keyed(name: &str, key: &str, keys: &[&str]) -> Dataset {
    let mut ds = Dataset::new(name, GeometryType::None, vec![Field::new(key, FieldType::Text), Field::new("n", FieldType::Integer)]);
    for (i, k) in keys.iter().enumerate() {
        ds.push(None, vec![Value::Text((*k).into()), Value::Int(i as i64)]);
    }
    ds
}

fn join_names(layers: &Layers, target_field: &str, join_field: &str, join_table: &str) -> rustgis_analysis::ToolResult {
    let params = json!({"target":"regions","targetField":target_field,"joinTable":join_table,"joinField":join_field});
    rustgis_analysis::run("joinField", layers, &params).unwrap()
}

#[test]
fn unmatched_keys_and_near_misses_are_named_on_both_sides() {
    let regions = keyed("regions", "name", &["Alpha", "C\u{f4}te Nord", "Gamma Republic", "Delta", "Epsilon"]);
    let csv = "region,affected\nAlpha,\"12,345\"\nCote Nord,\"6,789\"\ngamma republic,\"1,234,567\"\nDelta ,900\nCo\u{302}te Nord,42\n";
    let (floods, _) = read_csv(csv, "floods").unwrap();
    let layers = Layers::default().with(regions).with(floods);
    let res = join_names(&layers, "name", "region", "floods");
    let m = &res.messages;
    assert!(m.iter().any(|l| l == "Join Field on 'regions': 1/5 records matched (4 unmatched, 1 fields added)"), "{m:?}");
    assert!(m.iter().any(|l| l == "4 of 5 target records have no match: 'C\u{f4}te Nord', 'Gamma Republic', 'Delta', 'Epsilon'"), "{m:?}");
    assert!(
        m.iter().any(|l| l == "4 of 5 join-table rows matched no target: 'Cote Nord', 'gamma republic', 'Delta ', 'Co\u{302}te Nord'"),
        "{m:?}"
    );
    let near = "3 keys would match if compared loosely: 'gamma republic' ~ 'Gamma Republic' (case), 'Delta ' ~ 'Delta' (trailing space), \
                'Co\u{302}te Nord' ~ 'C\u{f4}te Nord' (accent written as two characters)";
    assert!(m.iter().any(|l| l == near), "{m:?}");
    assert!(!m.iter().any(|l| l.contains("'Cote Nord' ~")), "a real spelling difference is not a near miss: {m:?}");
}

#[test]
fn near_misses_cover_character_forms_whitespace_only_keys_and_case_with_composition() {
    // Angstrom sign against the letter with ring, case plus a decomposed caron, and blanks that differ.
    let regions = keyed("regions", "name", &["\u{c5}", "\u{1f0}", " ", "Plain"]);
    let other = keyed("other", "name", &["\u{212b}", "J\u{30c}", "  ", "Other"]);
    let layers = Layers::default().with(regions).with(other);
    let res = join_names(&layers, "name", "name", "other");
    let near = res.messages.iter().find(|l| l.contains("compared loosely")).unwrap_or_else(|| panic!("{:?}", res.messages));
    assert!(near.starts_with("3 keys would match if compared loosely: "), "{near}");
    assert!(near.contains("'\u{212b}' ~ '\u{c5}' (a different character form of the same letters)"), "{near}");
    assert!(!near.contains("()"), "{near}");
    assert!(near.contains("'J\u{30c}' ~ '\u{1f0}' ("), "{near}");
    assert!(near.contains("'  ' ~ ' ' ("), "{near}");
    assert!(!near.contains("Other"), "{near}");
}

#[test]
fn a_join_where_every_key_matches_says_nothing_about_misses() {
    let layers = Layers::default().with(keyed("regions", "name", &["Alpha", "Beta"])).with(keyed("other", "name", &["Beta", "Alpha"]));
    let res = join_names(&layers, "name", "name", "other");
    assert!(res.messages.iter().any(|l| l.contains("2/2 records matched")), "{:?}", res.messages);
    assert!(
        !res.messages.iter().any(|l| l.contains("have no match") || l.contains("matched no target") || l.contains("compared loosely")),
        "{:?}",
        res.messages
    );
}

#[test]
fn more_than_ten_unmatched_keys_are_counted_after_the_first_ten() {
    let target_keys: Vec<String> = (0..13).map(|i| format!("t{i:02}")).collect();
    let join_keys: Vec<String> = (0..12).map(|i| format!("j{i:02}")).collect();
    let layers =
        Layers::default().with(keyed("regions", "name", &as_strs(&target_keys))).with(keyed("other", "name", &as_strs(&join_keys)));
    let res = join_names(&layers, "name", "name", "other");
    let listed = |keys: &[String]| keys.iter().take(10).map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
    let target_line = format!("13 of 13 target records have no match: {}, … and 3 more", listed(&target_keys));
    let join_line = format!("12 of 12 join-table rows matched no target: {}, … and 2 more", listed(&join_keys));
    assert!(res.messages.contains(&target_line), "{:?}", res.messages);
    assert!(res.messages.contains(&join_line), "{:?}", res.messages);
}

#[test]
fn more_than_ten_near_misses_are_capped() {
    let target_keys: Vec<String> = (0..12).map(|i| format!("Key{i:02}")).collect();
    let join_keys: Vec<String> = (0..12).map(|i| format!("key{i:02}")).collect();
    let layers =
        Layers::default().with(keyed("regions", "name", &as_strs(&target_keys))).with(keyed("other", "name", &as_strs(&join_keys)));
    let res = join_names(&layers, "name", "name", "other");
    let line = res.messages.iter().find(|l| l.contains("compared loosely")).unwrap_or_else(|| panic!("{:?}", res.messages));
    assert!(line.starts_with("12 keys would match if compared loosely: 'key00' ~ 'Key00' (case), "), "{line}");
    assert!(line.ends_with("'key09' ~ 'Key09' (case), … and 2 more"), "{line}");
}

#[test]
fn numeric_keys_get_no_near_miss_line() {
    let (codes, _) = read_csv("FIPS,county\n01001,Autauga\n01003,Baldwin\n1005,Barbour\n", "codes").unwrap();
    let (counties, _) = read_csv("FIPS,pop\n1001,58805\n1003,231767\n1005,25223\n", "counties").unwrap();
    let layers = Layers::default().with(codes).with(counties);
    let res = rustgis_analysis::run("joinField", &layers, &json!({"target":"counties","targetField":"FIPS","joinTable":"codes"})).unwrap();
    assert!(res.messages.iter().any(|m| m.contains("leading zeros")), "{:?}", res.messages);
    assert!(!res.messages.iter().any(|m| m.contains("compared loosely")), "{:?}", res.messages);
}

#[test]
fn null_keys_are_shown_as_empty() {
    let mut regions = keyed("regions", "name", &["A"]);
    regions.push(None, vec![Value::Null, Value::Int(9)]);
    let mut other = keyed("other", "name", &["A"]);
    other.push(None, vec![Value::Null, Value::Int(9)]);
    let layers = Layers::default().with(regions).with(other);
    let res = join_names(&layers, "name", "name", "other");
    assert!(res.messages.iter().any(|l| l == "1 of 2 target records have no match: (empty)"), "{:?}", res.messages);
    assert!(res.messages.iter().any(|l| l == "1 of 2 join-table rows matched no target: (empty)"), "{:?}", res.messages);
}

fn as_strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}
