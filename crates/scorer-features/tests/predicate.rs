//! Predicate-core unit tests at the scorer-features level: full grammar for
//! `valid_when`, guard-failure semantics (leaf ⇒ false, pinned including the
//! non-conservative `not{leaf}` ⇒ true case), validity computation.

use scorer_features::predicate::{compile_pred, eval, PredDoc};
use scorer_features::{compile, compute_validity, decode, parse_feature_map, ExtractRange};

fn map_yaml() -> String {
    r#"
schema_version: 1
kind: feature-map
meta: { name: pred-map, version: 1 }
regions:
  - { name: wram, size: 16 }
features:
  - { name: mode, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }
  - name: gated
    region: wram
    offset: 1
    type: u8
    semantics: opaque
    stability: stable
    valid_when:
      all:
        - { feature: mode, op: eq, value: 7 }
        - { not: { feature: flags, op: bit_set, bit: 3 } }
  - { name: flags, region: wram, offset: 2, type: bitflags8, semantics: flags, stability: stable }
"#
    .to_string()
}

fn compiled() -> (scorer_features::CompiledFeatureMap, String) {
    let yaml = map_yaml();
    let doc = parse_feature_map(yaml.as_bytes()).expect("parse");
    let layout = vec![ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: 3,
    }];
    let (map, warnings) = compile(&doc, yaml.as_bytes(), &layout, None).expect("compile");
    assert!(warnings.is_empty());
    (map, yaml)
}

#[test]
fn valid_when_accepts_full_grammar() {
    // The map above compiles with an `all`/`not`-nested valid_when — the
    // full §2.3 grammar, not just leaf form (ARCHITECTURE §4.2).
    let (map, _) = compiled();
    let gated = map.by_name["gated"];
    assert!(map.fields[gated as usize].valid_when.is_some());
}

#[test]
fn validity_follows_guard() {
    let (map, _) = compiled();
    let gated = map.by_name["gated"] as usize;

    // mode == 7, flags bit 3 clear -> guard holds
    let state = decode(&map, &[7, 42, 0]).unwrap();
    assert!(compute_validity(&map, &state)[gated]);

    // mode != 7 -> guard fails
    let state = decode(&map, &[6, 42, 0]).unwrap();
    assert!(!compute_validity(&map, &state)[gated]);

    // mode == 7 but flags bit 3 set -> `not` leg fails -> guard fails
    let state = decode(&map, &[7, 42, 0x08]).unwrap();
    assert!(!compute_validity(&map, &state)[gated]);
}

#[test]
fn failed_guard_leaf_evaluates_false_and_not_leaf_true() {
    let (map, _) = compiled();
    let state = decode(&map, &[6, 42, 0]).unwrap(); // guard for `gated` fails
    let validity = compute_validity(&map, &state);

    // leaf over the failed-guard feature ⇒ false, even though 42 == 42
    let leaf: PredDoc = serde_yaml::from_str("{ feature: gated, op: eq, value: 42 }").unwrap();
    let bc = compile_pred(&leaf, &map).unwrap();
    assert!(!eval(&bc, &state, &validity));

    // ne over the failed-guard feature is ALSO false (leaf-level falsity)
    let leaf_ne: PredDoc = serde_yaml::from_str("{ feature: gated, op: ne, value: 42 }").unwrap();
    let bc_ne = compile_pred(&leaf_ne, &map).unwrap();
    assert!(!eval(&bc_ne, &state, &validity));

    // …which makes `not{leaf}` evaluate TRUE — deliberately pinned; this is
    // the non-conservative corner flagged to reference-workload in the
    // request resolution.
    let not_leaf: PredDoc =
        serde_yaml::from_str("{ not: { feature: gated, op: eq, value: 42 } }").unwrap();
    let bc_not = compile_pred(&not_leaf, &map).unwrap();
    assert!(eval(&bc_not, &state, &validity));
}

#[test]
fn combinators_and_bit_ops() {
    let (map, _) = compiled();
    let state = decode(&map, &[7, 1, 0b0000_0101]).unwrap();
    let validity = compute_validity(&map, &state);

    for (pred, want) in [
        ("{ feature: flags, op: bit_set, bit: 0 }", true),
        ("{ feature: flags, op: bit_set, bit: 1 }", false),
        ("{ feature: flags, op: bit_clear, bit: 1 }", true),
        ("{ all: [ { feature: mode, op: ge, value: 7 }, { feature: mode, op: le, value: 7 } ] }", true),
        ("{ any: [ { feature: mode, op: eq, value: 9 }, { feature: flags, op: bit_set, bit: 2 } ] }", true),
        ("{ not: { feature: mode, op: lt, value: 7 } }", true),
        ("{ feature: mode, op: gt, value: 7 }", false),
    ] {
        let doc: PredDoc = serde_yaml::from_str(pred).unwrap();
        let bc = compile_pred(&doc, &map).unwrap();
        assert_eq!(eval(&bc, &state, &validity), want, "{pred}");
    }
}

#[test]
fn hex_values_accepted() {
    let (map, _) = compiled();
    let state = decode(&map, &[0x19, 0, 0]).unwrap();
    let validity = compute_validity(&map, &state);
    let doc: PredDoc = serde_yaml::from_str(r#"{ feature: mode, op: eq, value: "0x19" }"#).unwrap();
    let bc = compile_pred(&doc, &map).unwrap();
    assert!(eval(&bc, &state, &validity));
}
