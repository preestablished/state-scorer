//! M2 accept-when property tests (proptest): generated random predicates
//! evaluate without panic; eval is pure (same input ⇒ same output across
//! 10³ calls).

use proptest::prelude::*;

use scorer_dsl::{compile_pred, eval, PredDoc};
use scorer_features::{compile, compute_validity, decode, parse_feature_map, ExtractRange};

fn test_map() -> scorer_features::CompiledFeatureMap {
    let yaml = r#"
schema_version: 1
kind: feature-map
meta: { name: prop-map, version: 1 }
regions:
  - { name: wram, size: 16 }
features:
  - { name: a, region: wram, offset: 0, type: u8, semantics: counter, stability: stable }
  - { name: b, region: wram, offset: 1, type: u16le, semantics: counter, stability: stable }
  - { name: c, region: wram, offset: 3, type: i16be, semantics: counter, stability: stable }
  - { name: f, region: wram, offset: 5, type: bitflags16le, semantics: flags, stability: stable }
"#;
    let doc = parse_feature_map(yaml.as_bytes()).unwrap();
    let layout = vec![ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: 7,
    }];
    compile(&doc, yaml.as_bytes(), &layout, None).unwrap().0
}

/// Random predicate docs over the fixed map's stable features.
fn pred_strategy() -> impl Strategy<Value = PredDoc> {
    let leaf = prop_oneof![
        (prop_oneof!["a", "b", "c"], 0..6usize, any::<i32>()).prop_map(|(feat, op, v)| {
            let ops = ["eq", "ne", "lt", "le", "gt", "ge"];
            serde_yaml::from_str(&format!(
                "{{ feature: {feat}, op: {}, value: {} }}",
                ops[op], v
            ))
            .unwrap()
        }),
        (0..2usize, 0u32..16).prop_map(|(op, bit)| {
            let ops = ["bit_set", "bit_clear"];
            serde_yaml::from_str(&format!("{{ feature: f, op: {}, bit: {bit} }}", ops[op])).unwrap()
        }),
    ];
    leaf.prop_recursive(4, 32, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 1..4).prop_map(|all| PredDoc::All { all }),
            prop::collection::vec(inner.clone(), 1..4).prop_map(|any| PredDoc::Any { any }),
            inner.prop_map(|p| PredDoc::Not { not: Box::new(p) }),
        ]
    })
}

proptest! {
    #[test]
    fn random_predicates_never_panic(pred in pred_strategy(), bytes in prop::collection::vec(any::<u8>(), 7)) {
        let map = test_map();
        // compile may reject (e.g. bit out of width) — that's fine; it must
        // not panic, and successful compiles must evaluate without panic.
        if let Ok(bc) = compile_pred(&pred, &map) {
            let state = decode(&map, &bytes).unwrap();
            let validity = compute_validity(&map, &state);
            let _ = eval(&bc, &state, &validity);
        }
    }

    #[test]
    fn eval_is_pure(pred in pred_strategy(), bytes in prop::collection::vec(any::<u8>(), 7)) {
        let map = test_map();
        if let Ok(bc) = compile_pred(&pred, &map) {
            let state = decode(&map, &bytes).unwrap();
            let validity = compute_validity(&map, &state);
            let first = eval(&bc, &state, &validity);
            for _ in 0..1000 {
                prop_assert_eq!(eval(&bc, &state, &validity), first);
            }
        }
    }
}
