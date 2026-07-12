//! Golden decode tests (M1 accept-when): hand-written
//! (layout, feature_bytes, expected DecodedState) triples from
//! testdata/golden/*.yaml against testdata/feature-maps/*.yaml.

use std::path::PathBuf;

use scorer_features::{compile, decode, parse_feature_map, ExtractRange, FeatureValue};
use serde::Deserialize;

#[derive(Deserialize)]
struct GoldenFile {
    map: String,
    layout: Vec<LayoutDoc>,
    cases: Vec<CaseDoc>,
}

#[derive(Deserialize)]
struct LayoutDoc {
    region: String,
    layout_version: u32,
    offset: u64,
    len: u32,
}

#[derive(Deserialize)]
struct CaseDoc {
    name: String,
    feature_bytes: String,
    expect: serde_yaml::Mapping,
}

#[derive(Deserialize, Debug, Default)]
struct ExpectValue {
    uint: Option<u64>,
    int: Option<i64>,
    flags: Option<u64>,
}

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

fn parse_hex(s: &str) -> Vec<u8> {
    s.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap_or_else(|e| panic!("bad hex byte {b:?}: {e}")))
        .collect()
}

fn run_golden_file(name: &str) {
    let golden_path = testdata().join("golden").join(name);
    let golden: GoldenFile =
        serde_yaml::from_slice(&std::fs::read(&golden_path).expect("read golden file"))
            .expect("parse golden file");

    let map_bytes =
        std::fs::read(testdata().join("feature-maps").join(&golden.map)).expect("read map");
    let doc = parse_feature_map(&map_bytes).expect("parse map");
    let layout: Vec<ExtractRange> = golden
        .layout
        .iter()
        .map(|l| ExtractRange {
            region: l.region.clone(),
            layout_version: l.layout_version,
            offset: l.offset,
            len: l.len,
        })
        .collect();
    let (map, warnings) = compile(&doc, &map_bytes, &layout, None)
        .unwrap_or_else(|e| panic!("compile {name}: {e:?}"));
    assert!(
        warnings.is_empty(),
        "unexpected warnings in {name}: {warnings:?}"
    );

    assert!(golden.cases.len() >= 8, "{name}: need >= 8 golden pairs");
    for case in &golden.cases {
        let bytes = parse_hex(&case.feature_bytes);
        assert_eq!(
            bytes.len(),
            map.total_len,
            "{name}/{}: fixture length",
            case.name
        );
        let decoded = decode(&map, &bytes)
            .unwrap_or_else(|e| panic!("{name}/{}: decode failed: {e}", case.name));

        for (k, v) in &case.expect {
            let feature = k.as_str().expect("feature name key");
            let id = *map
                .by_name
                .get(feature)
                .unwrap_or_else(|| panic!("{name}/{}: unknown feature {feature}", case.name));
            let got = decoded.values[id as usize];
            // `raw` (a bare string) marks bytes fields.
            if v.as_str() == Some("raw") {
                assert_eq!(
                    got,
                    FeatureValue::Raw,
                    "{name}/{}: {feature} expected Raw",
                    case.name
                );
                continue;
            }
            let want: ExpectValue = serde_yaml::from_value(v.clone())
                .unwrap_or_else(|e| panic!("{name}/{}: bad expect for {feature}: {e}", case.name));
            let want = match (want.uint, want.int, want.flags) {
                (Some(v), None, None) => FeatureValue::UInt(v),
                (None, Some(v), None) => FeatureValue::Int(v),
                (None, None, Some(v)) => FeatureValue::Flags(v),
                other => panic!(
                    "{name}/{}: expect for {feature} must set exactly one of uint/int/flags: {other:?}",
                    case.name
                ),
            };
            assert_eq!(got, want, "{name}/{}: field {feature}", case.name);
        }
        // Every field must be covered by the fixture's expectations so a
        // fixture can't silently under-assert.
        assert_eq!(
            case.expect.len(),
            map.fields.len(),
            "{name}/{}: fixture must assert every field",
            case.name
        );
    }
}

#[test]
fn golden_map_a() {
    run_golden_file("map-a.yaml");
}

#[test]
fn golden_map_b() {
    run_golden_file("map-b.yaml");
}

#[test]
fn golden_map_c() {
    run_golden_file("map-c.yaml");
}

#[test]
fn golden_map_d() {
    run_golden_file("map-d.yaml");
}
