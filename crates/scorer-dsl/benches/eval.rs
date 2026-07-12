//! M2 accept-when bench: ≤ 2 µs per state for a 20-stage program on one core.

use criterion::{criterion_group, criterion_main, Criterion};
use std::hint::black_box;

use scorer_dsl::{compile_program, evaluate};
use scorer_features::{compile, compute_validity, decode, parse_feature_map, ExtractRange};

fn setup() -> (
    scorer_features::CompiledFeatureMap,
    scorer_dsl::CompiledScoringProgram,
    Vec<u8>,
) {
    // 8-feature map; 20-stage program with shaping + penalties + goal.
    let map_yaml = r#"
schema_version: 1
kind: feature-map
meta: { name: bench-map, version: 1 }
regions:
  - { name: wram, size: 64 }
features:
  - { name: mode, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }
  - { name: area, region: wram, offset: 1, type: u8, semantics: room_id, stability: stable }
  - { name: level, region: wram, offset: 2, type: u16le, semantics: counter, stability: stable }
  - { name: gold, region: wram, offset: 4, type: u32le, semantics: resource, stability: stable }
  - { name: upgrades, region: wram, offset: 8, type: bitflags16le, semantics: flags, stability: stable }
  - { name: bosses, region: wram, offset: 10, type: bitflags8, semantics: progress_flag, stability: stable }
  - { name: health, region: wram, offset: 11, type: u16le, semantics: health, stability: stable }
  - { name: credits, region: wram, offset: 13, type: u8, semantics: progress_flag, stability: stable }
"#;
    let doc = parse_feature_map(map_yaml.as_bytes()).unwrap();
    let layout = vec![ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: 14,
    }];
    let (map, _) = compile(&doc, map_yaml.as_bytes(), &layout, None).unwrap();

    let mut stages = String::new();
    for i in 0..20 {
        // mix of compare and bit predicates with all/any nesting
        if i % 3 == 0 {
            stages.push_str(&format!(
                "    - {{ name: s{i}, points: {}, when: {{ all: [ {{ feature: level, op: ge, value: {} }}, {{ feature: mode, op: ne, value: 0 }} ] }} }}\n",
                (i + 1) * 10,
                i * 5
            ));
        } else if i % 3 == 1 {
            stages.push_str(&format!(
                "    - {{ name: s{i}, points: {}, when: {{ feature: upgrades, op: bit_set, bit: {} }} }}\n",
                (i + 1) * 10,
                i % 16
            ));
        } else {
            stages.push_str(&format!(
                "    - {{ name: s{i}, points: {}, when: {{ any: [ {{ feature: gold, op: gt, value: {} }}, {{ feature: bosses, op: bit_set, bit: {} }} ] }} }}\n",
                (i + 1) * 10,
                i * 100,
                i % 8
            ));
        }
    }
    let prog_yaml = format!(
        r#"
schema_version: 1
kind: scoring-program
meta: {{ name: bench-prog, feature_map: bench-map, version: 1 }}
stages:
  monotone: true
  list:
{stages}
shaping:
  - {{ name: upgrade_count, weight: 10, expr: {{ feature: upgrades, reduce: popcount }} }}
  - {{ name: gold_level, weight: 0.5, expr: {{ feature: gold, reduce: identity }} }}
penalties:
  - {{ name: dead, when: {{ feature: mode, op: eq, value: 25 }}, action: prune }}
goal:
  name: credits_reached
  predicate: {{ feature: credits, op: ne, value: 0 }}
"#
    );
    let (program, _) = compile_program(prog_yaml.as_bytes(), &map).unwrap();

    let mut bytes = vec![0u8; 14];
    bytes[0] = 7; // mode
    bytes[1] = 3; // area
    bytes[2..4].copy_from_slice(&40u16.to_le_bytes()); // level
    bytes[4..8].copy_from_slice(&1500u32.to_le_bytes()); // gold
    bytes[8..10].copy_from_slice(&0b1010_1010_1010u16.to_le_bytes()); // upgrades
    bytes[10] = 0b101; // bosses
    bytes[11..13].copy_from_slice(&220u16.to_le_bytes()); // health
    (map, program, bytes)
}

fn bench_eval(c: &mut Criterion) {
    let (map, program, bytes) = setup();
    // The 2 µs budget covers decode + validity + program evaluation per
    // state (the full per-state DSL cost in the M4 pipeline).
    c.bench_function("decode_and_evaluate_20_stage_program", |b| {
        b.iter(|| {
            let state = decode(&map, black_box(&bytes)).unwrap();
            let validity = compute_validity(&map, &state);
            black_box(evaluate(&program, &state, &validity))
        })
    });
    // Evaluation only (pre-decoded), matching the plan's "per state" figure.
    let state = decode(&map, &bytes).unwrap();
    let validity = compute_validity(&map, &state);
    c.bench_function("evaluate_20_stage_program", |b| {
        b.iter(|| black_box(evaluate(&program, black_box(&state), black_box(&validity))))
    });
}

criterion_group!(benches, bench_eval);
criterion_main!(benches);
