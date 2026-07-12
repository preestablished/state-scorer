//! M2 accept-when: type/stability compile errors rejected with the
//! offending predicate in the error; requires-gating semantics; structural
//! validation per API.md §4.

use scorer_dsl::{compile_program, evaluate, ProgramError};
use scorer_features::{compile, compute_validity, decode, parse_feature_map, ExtractRange};

fn test_map() -> (scorer_features::CompiledFeatureMap, String) {
    let yaml = r#"
schema_version: 1
kind: feature-map
meta: { name: test-map, version: 1 }
regions:
  - { name: wram, size: 32 }
features:
  - { name: mode, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }
  - { name: flags, region: wram, offset: 1, type: bitflags8, semantics: flags, stability: stable }
  - { name: timer, region: wram, offset: 2, type: u16le, semantics: timer, stability: volatile }
  - { name: blob, region: wram, offset: 4, type: bytes, width: 4, semantics: opaque, stability: stable }
  - { name: level, region: wram, offset: 8, type: u8, semantics: counter, stability: stable }
"#
    .to_string();
    let doc = parse_feature_map(yaml.as_bytes()).unwrap();
    let layout = vec![ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: 9,
    }];
    let (map, _) = compile(&doc, yaml.as_bytes(), &layout, None).unwrap();
    (map, yaml)
}

fn base_program(stages: &str, extra: &str) -> String {
    format!(
        r#"
schema_version: 1
kind: scoring-program
meta: {{ name: test-prog, feature_map: test-map, version: 1 }}
stages:
  monotone: true
  list:
{stages}
{extra}
goal:
  name: done
  predicate: {{ feature: mode, op: eq, value: 1 }}
"#
    )
}

const OK_STAGE: &str =
    "    - { name: s1, points: 10, when: { feature: mode, op: ne, value: 0 } }\n";

fn compile_err(program: &str) -> Vec<ProgramError> {
    let (map, _) = test_map();
    compile_program(program.as_bytes(), &map).unwrap_err()
}

#[test]
fn rejects_unknown_ident_with_offending_predicate() {
    let errs = compile_err(&base_program(
        "    - { name: s1, points: 10, when: { feature: ghost, op: eq, value: 1 } }\n",
        "",
    ));
    let msg = errs[0].to_string();
    // The error carries the offending predicate text (M2 accept-when).
    assert!(
        msg.contains("ghost") && msg.contains("{feature: ghost, op: eq, value: 1}"),
        "{msg}"
    );
}

#[test]
fn rejects_volatile_feature_in_stage_predicate() {
    let errs = compile_err(&base_program(
        "    - { name: s1, points: 10, when: { feature: timer, op: gt, value: 100 } }\n",
        "",
    ));
    let msg = errs[0].to_string();
    assert!(msg.contains("volatile") && msg.contains("timer"), "{msg}");
}

#[test]
fn rejects_bytes_feature_in_predicate() {
    let errs = compile_err(&base_program(
        "    - { name: s1, points: 10, when: { feature: blob, op: eq, value: 1 } }\n",
        "",
    ));
    let msg = errs[0].to_string();
    assert!(msg.contains("bytes") && msg.contains("blob"), "{msg}");
}

#[test]
fn rejects_bit_set_on_non_flags() {
    let errs = compile_err(&base_program(
        "    - { name: s1, points: 10, when: { feature: mode, op: bit_set, bit: 0 } }\n",
        "",
    ));
    let msg = errs[0].to_string();
    assert!(
        msg.contains("bit_set") && msg.contains("non-bitflags"),
        "{msg}"
    );
}

#[test]
fn rejects_bit_beyond_field_width() {
    // stricter than the published schema (spec observation in resolution)
    let errs = compile_err(&base_program(
        "    - { name: s1, points: 10, when: { feature: flags, op: bit_set, bit: 9 } }\n",
        "",
    ));
    let msg = errs[0].to_string();
    assert!(msg.contains("bit 9") && msg.contains("8-bit"), "{msg}");
}

#[test]
fn rejects_popcount_on_non_flags() {
    let errs = compile_err(&base_program(
        OK_STAGE,
        "shaping:\n  - { name: sh1, weight: 1, expr: { feature: level, reduce: popcount } }\n",
    ));
    assert!(
        errs.contains(&ProgramError::PopcountOnNonFlags {
            shaping: "sh1".into(),
            feature: "level".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn volatile_in_shaping_is_warning_not_error() {
    let (map, _) = test_map();
    let program = base_program(
        OK_STAGE,
        "shaping:\n  - { name: sh1, weight: 2, expr: { feature: timer, reduce: identity } }\n",
    );
    let (_, warnings) = compile_program(program.as_bytes(), &map).unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("volatile") && warnings[0].contains("timer"),
        "{warnings:?}"
    );
}

#[test]
fn rejects_monotone_false_as_reserved() {
    let program = base_program(OK_STAGE, "").replace("monotone: true", "monotone: false");
    assert!(compile_err(&program).contains(&ProgramError::MonotoneFalse));
}

#[test]
fn rejects_non_prune_action() {
    let errs = compile_err(&base_program(
        OK_STAGE,
        "penalties:\n  - { name: p1, when: { feature: mode, op: eq, value: 9 }, action: kill }\n",
    ));
    assert!(
        errs.contains(&ProgramError::BadAction {
            penalty: "p1".into(),
            action: "kill".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_requires_referencing_later_or_unknown_stage() {
    // s1 requires s2, but s2 is LATER — earlier-only rule (cycles impossible)
    let errs = compile_err(&base_program(
        concat!(
            "    - { name: s1, points: 10, when: { feature: mode, op: ne, value: 0 }, requires: [s2] }\n",
            "    - { name: s2, points: 10, when: { feature: mode, op: ne, value: 1 } }\n",
        ),
        "",
    ));
    assert!(
        errs.contains(&ProgramError::RequiresNotEarlier {
            stage: "s1".into(),
            referenced: "s2".into()
        }),
        "{errs:?}"
    );
}

#[test]
fn rejects_empty_stage_list() {
    let program = r#"
schema_version: 1
kind: scoring-program
meta: { name: test-prog, feature_map: test-map, version: 1 }
stages: { monotone: true, list: [] }
goal: { name: done, predicate: { feature: mode, op: eq, value: 1 } }
"#;
    assert!(compile_err(program).contains(&ProgramError::StageCount(0)));
}

#[test]
fn rejects_bad_visual_tier_and_warns_on_inert_tier() {
    let errs = compile_err(&base_program(
        OK_STAGE,
        "novelty: { visual_tier: hologram }\n",
    ));
    assert!(
        errs.contains(&ProgramError::BadVisualTier("hologram".into())),
        "{errs:?}"
    );

    let (map, _) = test_map();
    let program = base_program(
        OK_STAGE,
        "novelty: { visual_tier: phash, visual_weight: 0.5 }\n",
    );
    let (compiled, warnings) = compile_program(program.as_bytes(), &map).unwrap();
    assert_eq!(
        compiled.novelty_cfg.visual_tier,
        scorer_dsl::VisualTier::Phash
    );
    assert!(warnings.iter().any(|w| w.contains("inert")), "{warnings:?}");
}

#[test]
fn requires_gated_stage_stays_inert_until_prerequisites_hold() {
    let (map, _) = test_map();
    // s2 requires s1: holds only when both its predicate AND s1 hold.
    let program = base_program(
        concat!(
            "    - { name: s1, points: 100, when: { feature: mode, op: eq, value: 7 } }\n",
            "    - { name: s2, points: 50, when: { feature: flags, op: bit_set, bit: 0 }, requires: [s1] }\n",
        ),
        "",
    );
    let (compiled, _) = compile_program(program.as_bytes(), &map).unwrap();

    let eval_bytes = |bytes: &[u8]| {
        let state = decode(&map, bytes).unwrap();
        let validity = compute_validity(&map, &state);
        evaluate(&compiled, &state, &validity)
    };

    // flags bit0 set but mode != 7: s2's own predicate holds, gate does not.
    // HAND-COMPUTED: s1 not held (0), s2 gated off (0). Total 0, stage 0.
    let e = eval_bytes(&[0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(e.progress_score, 0.0);
    assert_eq!(e.stage, 0);
    assert!(!e.components[1].unlocked);

    // mode == 7 AND bit0: both hold. HAND-COMPUTED: 100 + 50 = 150, stage 2.
    let e = eval_bytes(&[7, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(e.progress_score, 150.0);
    assert_eq!(e.stage, 2);

    // mode == 7 only: s1 holds, s2 predicate false. 100, stage 1.
    let e = eval_bytes(&[7, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(e.progress_score, 100.0);
    assert_eq!(e.stage, 1);
}
