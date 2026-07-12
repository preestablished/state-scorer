//! Rejection tests (M1 accept-when): every validation rule in state-scorer
//! API.md §3 / §1.2 and ARCHITECTURE §3.4 has a fixture violating exactly
//! that rule, asserted against the structured error variant — including the
//! compiled-layout checks (uncovered feature, overlapping ranges,
//! out-of-bounds range).

use scorer_features::{
    compile, decode, parse_feature_map, DecodeError, ExtractRange, MapError, PredError,
};

const WRAM: u64 = 64;

fn base_yaml(features: &str) -> String {
    format!(
        r#"
schema_version: 1
kind: feature-map
meta: {{ name: reject-map, version: 1 }}
regions:
  - {{ name: wram, size: {WRAM} }}
features:
{features}
"#
    )
}

fn full_layout() -> Vec<ExtractRange> {
    vec![ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: WRAM as u32,
    }]
}

/// Compile a map given inline feature YAML; return the error list.
fn compile_err(features: &str) -> Vec<MapError> {
    compile_err_with_layout(features, full_layout())
}

fn compile_err_with_layout(features: &str, layout: Vec<ExtractRange>) -> Vec<MapError> {
    let yaml = base_yaml(features);
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    match compile(&doc, yaml.as_bytes(), &layout, None) {
        Ok(_) => panic!("expected rejection, compiled OK:\n{features}"),
        Err(errors) => errors,
    }
}

const OK_FEATURE: &str =
    "  - { name: ok, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }\n";

#[test]
fn rejects_unknown_schema_version() {
    let yaml = base_yaml(OK_FEATURE).replace("schema_version: 1", "schema_version: 2");
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let errs = compile(&doc, yaml.as_bytes(), &full_layout(), None).unwrap_err();
    assert!(errs.contains(&MapError::SchemaVersion(2)), "{errs:?}");
}

#[test]
fn rejects_wrong_kind() {
    let yaml = base_yaml(OK_FEATURE).replace("kind: feature-map", "kind: scoring-program");
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let errs = compile(&doc, yaml.as_bytes(), &full_layout(), None).unwrap_err();
    assert!(
        errs.contains(&MapError::Kind("scoring-program".into())),
        "{errs:?}"
    );
}

#[test]
fn rejects_bad_meta_name() {
    let yaml = base_yaml(OK_FEATURE).replace("name: reject-map", "name: Reject_Map");
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let errs = compile(&doc, yaml.as_bytes(), &full_layout(), None).unwrap_err();
    assert!(
        errs.contains(&MapError::MetaName("Reject_Map".into())),
        "{errs:?}"
    );
}

#[test]
fn rejects_duplicate_region() {
    let yaml = r#"
schema_version: 1
kind: feature-map
meta: { name: reject-map, version: 1 }
regions:
  - { name: wram, size: 64 }
  - { name: wram, size: 32 }
features:
  - { name: ok, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }
"#;
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let errs = compile(&doc, yaml.as_bytes(), &full_layout(), None).unwrap_err();
    assert!(
        errs.contains(&MapError::DuplicateRegion("wram".into())),
        "{errs:?}"
    );
}

#[test]
fn rejects_bad_feature_name() {
    // must match [a-z][a-z0-9_]* — leading digit and uppercase both illegal
    for bad in ["9lives", "BossFlags", "boss-flags"] {
        let errs = compile_err(&format!(
            "  - {{ name: {bad}, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }}\n"
        ));
        assert!(
            errs.contains(&MapError::BadFeatureName(bad.into())),
            "{bad}: {errs:?}"
        );
    }
}

#[test]
fn rejects_duplicate_feature_name() {
    let errs = compile_err(concat!(
        "  - { name: dup, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }\n",
        "  - { name: dup, region: wram, offset: 1, type: u8, semantics: mode, stability: stable }\n",
    ));
    assert!(
        errs.contains(&MapError::DuplicateFeatureName("dup".into())),
        "{errs:?}"
    );
}

#[test]
fn rejects_unknown_region_reference() {
    let errs = compile_err(
        "  - { name: f, region: vram, offset: 0, type: u8, semantics: mode, stability: stable }\n",
    );
    assert!(
        errs.contains(&MapError::UnknownRegion {
            feature: "f".into(),
            region: "vram".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_malformed_hex_offset() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: \"0xZZ\", type: u8, semantics: mode, stability: stable }\n",
    );
    assert!(
        matches!(&errs[0], MapError::BadOffset { feature, .. } if feature == "f"),
        "{errs:?}"
    );
}

#[test]
fn rejects_unknown_type() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: u64le, semantics: mode, stability: stable }\n",
    );
    assert!(
        errs.contains(&MapError::UnknownType {
            feature: "f".into(),
            ty: "u64le".into(),
            width_declared: false
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_bytes_without_width() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: bytes, semantics: opaque, stability: stable }\n",
    );
    assert!(
        errs.contains(&MapError::UnknownType {
            feature: "f".into(),
            ty: "bytes".into(),
            width_declared: false
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_width_conflicting_with_type() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: u16le, width: 4, semantics: mode, stability: stable }\n",
    );
    assert!(
        errs.contains(&MapError::WidthMismatch {
            feature: "f".into(),
            declared: 4,
            derived: 2
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_offset_out_of_region_bounds() {
    // u32le at offset 62 needs bytes 62..66 but wram is 64
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 62, type: u32le, semantics: mode, stability: stable }\n",
    );
    assert!(
        errs.contains(&MapError::OutOfRegionBounds {
            feature: "f".into(),
            offset: 62,
            width: 4,
            region: "wram".into(),
            size: WRAM,
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_unknown_stability() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: u8, semantics: mode, stability: sometimes }\n",
    );
    assert!(
        errs.contains(&MapError::BadStability {
            feature: "f".into(),
            stability: "sometimes".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_bitflags_with_non_bits_discretize() {
    // refwork §1.3 rule 2: bitflags* only with discretize bits | none
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: bitflags8, semantics: flags, stability: stable, discretize: { kind: bucket, size: 4 } }\n",
    );
    assert!(
        errs.contains(&MapError::BitflagsDiscretize {
            feature: "f".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_zero_bucket_size() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: u8, semantics: counter, stability: stable, discretize: { kind: bucket, size: 0 } }\n",
    );
    assert!(
        errs.contains(&MapError::BadBucketSize {
            feature: "f".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_non_ascending_threshold_edges() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: u8, semantics: health, stability: stable, discretize: { kind: threshold, edges: [10, 10, 5] } }\n",
    );
    assert!(
        errs.contains(&MapError::BadThresholdEdges {
            feature: "f".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_zero_grid_cell() {
    let errs = compile_err(concat!(
        "  - { name: room, region: wram, offset: 0, type: u8, semantics: room_id, stability: stable }\n",
        "  - { name: px, region: wram, offset: 1, type: u16le, semantics: position_x, stability: volatile, discretize: { kind: grid, x: px, y: py, room: room, cell_w: 0, cell_h: 16 } }\n",
        "  - { name: py, region: wram, offset: 3, type: u16le, semantics: position_y, stability: volatile }\n",
    ));
    assert!(
        errs.contains(&MapError::BadGridCell {
            feature: "px".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_grid_with_unknown_reference() {
    let errs = compile_err(concat!(
        "  - { name: room, region: wram, offset: 0, type: u8, semantics: room_id, stability: stable }\n",
        "  - { name: px, region: wram, offset: 1, type: u16le, semantics: position_x, stability: volatile, discretize: { kind: grid, x: px, y: ghost, room: room, cell_w: 32, cell_h: 16 } }\n",
    ));
    assert!(
        errs.contains(&MapError::GridUnknownFeature {
            feature: "px".into(),
            role: "y".into(),
            referenced: "ghost".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_grid_with_non_scalar_axis() {
    // refwork §1.3 rule 7: x/y must be integer scalar — not bitflags/bcd/bytes
    let errs = compile_err(concat!(
        "  - { name: room, region: wram, offset: 0, type: u8, semantics: room_id, stability: stable }\n",
        "  - { name: px, region: wram, offset: 1, type: bcd8, semantics: position_x, stability: volatile, discretize: { kind: grid, x: px, y: py, room: room, cell_w: 32, cell_h: 16 } }\n",
        "  - { name: py, region: wram, offset: 2, type: u16le, semantics: position_y, stability: volatile }\n",
    ));
    assert!(
        errs.contains(&MapError::GridNotScalar {
            feature: "px".into(),
            role: "x".into(),
            referenced: "px".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_grid_with_volatile_room() {
    let errs = compile_err(concat!(
        "  - { name: room, region: wram, offset: 0, type: u8, semantics: room_id, stability: volatile }\n",
        "  - { name: px, region: wram, offset: 1, type: u16le, semantics: position_x, stability: volatile, discretize: { kind: grid, x: px, y: py, room: room, cell_w: 32, cell_h: 16 } }\n",
        "  - { name: py, region: wram, offset: 3, type: u16le, semantics: position_y, stability: volatile }\n",
    ));
    assert!(
        errs.contains(&MapError::GridRoomVolatile {
            feature: "px".into(),
            referenced: "room".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_grid_axis_double_counting() {
    // refwork §1.3 rule 7: y must not carry its own non-none discretize
    let errs = compile_err(concat!(
        "  - { name: room, region: wram, offset: 0, type: u8, semantics: room_id, stability: stable }\n",
        "  - { name: px, region: wram, offset: 1, type: u16le, semantics: position_x, stability: volatile, discretize: { kind: grid, x: px, y: py, room: room, cell_w: 32, cell_h: 16 } }\n",
        "  - { name: py, region: wram, offset: 3, type: u16le, semantics: position_y, stability: volatile, discretize: { kind: identity } }\n",
    ));
    assert!(
        errs.contains(&MapError::GridDoubleCount {
            feature: "px".into(),
            referenced: "py".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_valid_when_referencing_volatile_feature() {
    let errs = compile_err(concat!(
        "  - { name: vol, region: wram, offset: 0, type: u8, semantics: timer, stability: volatile }\n",
        "  - { name: f, region: wram, offset: 1, type: u8, semantics: mode, stability: stable, valid_when: { feature: vol, op: eq, value: 1 } }\n",
    ));
    assert!(
        errs.contains(&MapError::ValidWhenVolatile {
            feature: "f".into(),
            referenced: "vol".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_valid_when_with_unknown_feature() {
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: u8, semantics: mode, stability: stable, valid_when: { feature: ghost, op: eq, value: 1 } }\n",
    );
    assert!(
        matches!(
            &errs[0],
            MapError::ValidWhen { feature, source: PredError::UnknownFeature { feature: referenced, .. } }
                if feature == "f" && referenced == "ghost"
        ),
        "{errs:?}"
    );
}

// ---- compiled-layout checks (API.md §1.2) --------------------------------

#[test]
fn rejects_layout_range_referencing_unknown_region() {
    let errs = compile_err_with_layout(
        OK_FEATURE,
        vec![
            ExtractRange {
                region: "wram".into(),
                layout_version: 1,
                offset: 0,
                len: 8,
            },
            ExtractRange {
                region: "vram".into(),
                layout_version: 1,
                offset: 0,
                len: 8,
            },
        ],
    );
    assert!(
        errs.contains(&MapError::LayoutUnknownRegion {
            index: 1,
            region: "vram".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_layout_range_out_of_bounds() {
    let errs = compile_err_with_layout(
        OK_FEATURE,
        vec![ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 60,
            len: 8,
        }],
    );
    assert!(
        errs.contains(&MapError::LayoutRangeOutOfBounds {
            index: 0,
            region: "wram".into(),
            offset: 60,
            len: 8,
            size: WRAM,
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_overlapping_layout_ranges() {
    let errs = compile_err_with_layout(
        OK_FEATURE,
        vec![
            ExtractRange {
                region: "wram".into(),
                layout_version: 1,
                offset: 0,
                len: 16,
            },
            ExtractRange {
                region: "wram".into(),
                layout_version: 1,
                offset: 8,
                len: 16,
            },
        ],
    );
    assert!(
        errs.contains(&MapError::LayoutOverlap {
            a: 0,
            b: 1,
            region: "wram".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_zero_length_layout_range() {
    let errs = compile_err_with_layout(
        OK_FEATURE,
        vec![
            ExtractRange {
                region: "wram".into(),
                layout_version: 1,
                offset: 0,
                len: 8,
            },
            ExtractRange {
                region: "wram".into(),
                layout_version: 1,
                offset: 8,
                len: 0,
            },
        ],
    );
    assert!(
        errs.contains(&MapError::LayoutZeroLen { index: 1 }),
        "{errs:?}"
    );
}

#[test]
fn rejects_empty_layout() {
    let errs = compile_err_with_layout(OK_FEATURE, vec![]);
    assert!(errs.contains(&MapError::EmptyLayout), "{errs:?}");
}

#[test]
fn rejects_feature_not_covered_by_layout() {
    // feature at offset 32 but the layout only extracts bytes 0..8
    let errs = compile_err_with_layout(
        "  - { name: f, region: wram, offset: 32, type: u8, semantics: mode, stability: stable }\n",
        vec![ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 0,
            len: 8,
        }],
    );
    assert!(
        errs.contains(&MapError::UncoveredFeature {
            feature: "f".into(),
            region: "wram".into(),
            offset: 32,
            width: 1,
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_feature_straddling_two_ranges() {
    // u16le at offset 7 straddles ranges [0..8) and [8..16): must be fully
    // contained in exactly ONE range (API.md §1.2 check 2)
    let errs = compile_err_with_layout(
        "  - { name: f, region: wram, offset: 7, type: u16le, semantics: mode, stability: stable }\n",
        vec![
            ExtractRange { region: "wram".into(), layout_version: 1, offset: 0, len: 8 },
            ExtractRange { region: "wram".into(), layout_version: 1, offset: 8, len: 8 },
        ],
    );
    assert!(
        errs.contains(&MapError::UncoveredFeature {
            feature: "f".into(),
            region: "wram".into(),
            offset: 7,
            width: 2,
        }),
        "{errs:?}"
    );
}

// ---- non-fatal warnings ---------------------------------------------------

#[test]
fn unknown_semantics_warns_and_compiles_as_opaque() {
    let yaml = base_yaml(
        "  - { name: f, region: wram, offset: 0, type: u8, semantics: mystery_meter, stability: stable }\n",
    );
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let (map, warnings) = compile(&doc, yaml.as_bytes(), &full_layout(), None).expect("compiles");
    assert_eq!(map.fields[0].semantics, scorer_features::Semantics::Opaque);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].0.contains("mystery_meter"), "{warnings:?}");
}

// ---- decode rejections ------------------------------------------------------

fn tiny_map() -> (scorer_features::CompiledFeatureMap, String) {
    let yaml = base_yaml(
        "  - { name: score, region: wram, offset: 0, type: bcd8, semantics: counter, stability: stable }\n",
    );
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let (map, _) = compile(
        &doc,
        yaml.as_bytes(),
        &[ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 0,
            len: 1,
        }],
        None,
    )
    .expect("compiles");
    (map, yaml)
}

#[test]
fn decode_rejects_length_mismatch() {
    let (map, _) = tiny_map();
    assert_eq!(
        decode(&map, &[0u8; 2]).unwrap_err(),
        DecodeError::LenMismatch {
            expected: 1,
            got: 2
        }
    );
}

#[test]
fn decode_rejects_bad_bcd_nibble() {
    let (map, _) = tiny_map();
    // 0x5A: low nibble 0xA > 9 — this is how corrupted reads surface
    assert_eq!(
        decode(&map, &[0x5A]).unwrap_err(),
        DecodeError::BadBcd {
            feature: "score".into(),
            byte: 0x5A
        }
    );
}

// ---- review-round-2 validation rules ---------------------------------------

#[test]
fn rejects_discretize_on_bytes_field() {
    // adversarial-review finding 5: bytes fields are hash-exclusion only;
    // `bits` on a wide bytes field would emit 8*width tuple elements
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: bytes, width: 4, semantics: opaque, stability: stable, discretize: { kind: bits } }\n",
    );
    assert!(
        errs.contains(&MapError::BytesDiscretize {
            feature: "f".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_oversized_region() {
    // adversarial-review finding 2: a u64::MAX region size used to pass the
    // saturating bounds check and let later end-offset adds wrap
    let yaml = base_yaml(OK_FEATURE).replace("size: 64", "size: 18446744073709551615");
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let errs = compile(&doc, yaml.as_bytes(), &full_layout(), None).unwrap_err();
    assert!(
        errs.iter()
            .any(|e| matches!(e, MapError::RegionTooLarge { .. })),
        "{errs:?}"
    );
}

#[test]
fn rejects_discretize_params_above_i64_max() {
    // adversarial-review finding 9: floor division runs in i64; a larger
    // u64 divisor flips negative
    let errs = compile_err(
        "  - { name: f, region: wram, offset: 0, type: u8, semantics: counter, stability: stable, discretize: { kind: bucket, size: 9223372036854775808 } }\n",
    );
    assert!(
        errs.iter()
            .any(|e| matches!(e, MapError::DiscretizeParamTooLarge { .. })),
        "{errs:?}"
    );
}
