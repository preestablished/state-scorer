//! M3 accept-when: cell tests (grid per-room separation, bucket floors,
//! threshold intervals incl. edges, bits arity, INVALID sentinel), bonus
//! math, visit-vs-replay semantics, re-bin lifecycle.

use scorer_features::{compile, compute_validity, decode, parse_feature_map, ExtractRange};
use scorer_novelty::{
    bonus, canonical_hash, cell_key, cell_tuple, score_state, CountArchive, ReplayOutcome,
    INVALID_SENTINEL,
};

/// Map with one feature per discretize kind (+ guard + grid), i16le values
/// so negative bucket/threshold behavior is exercised.
fn kinds_map() -> scorer_features::CompiledFeatureMap {
    let yaml = r#"
schema_version: 1
kind: feature-map
meta: { name: kinds-map, version: 1 }
regions:
  - { name: wram, size: 32 }
features:
  - { name: mode, region: wram, offset: 0, type: u8, semantics: mode, stability: stable, discretize: { kind: identity } }
  - { name: bucketed, region: wram, offset: 1, type: i16le, semantics: counter, stability: stable, discretize: { kind: bucket, size: 16 } }
  - { name: edged, region: wram, offset: 3, type: i16le, semantics: health, stability: stable, discretize: { kind: threshold, edges: [1, 30, 100, 300] } }
  - { name: flagged, region: wram, offset: 5, type: bitflags8, semantics: flags, stability: stable, discretize: { kind: bits } }
  - name: guarded
    region: wram
    offset: 6
    type: u8
    semantics: counter
    stability: stable
    discretize: { kind: identity }
    valid_when: { feature: mode, op: eq, value: 7 }
  - { name: room, region: wram, offset: 7, type: u8, semantics: room_id, stability: stable, discretize: { kind: identity } }
  - { name: px, region: wram, offset: 8, type: u16le, semantics: position_x, stability: volatile, discretize: { kind: grid, x: px, y: py, room: room, cell_w: 32, cell_h: 16 } }
  - { name: py, region: wram, offset: 10, type: u16le, semantics: position_y, stability: volatile, discretize: { kind: none } }
"#;
    let doc = parse_feature_map(yaml.as_bytes()).unwrap();
    let layout = vec![ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: 12,
    }];
    compile(&doc, yaml.as_bytes(), &layout, None).unwrap().0
}

struct S {
    mode: u8,
    bucketed: i16,
    edged: i16,
    flagged: u8,
    guarded: u8,
    room: u8,
    px: u16,
    py: u16,
}

impl Default for S {
    fn default() -> Self {
        S {
            mode: 7,
            bucketed: 0,
            edged: 0,
            flagged: 0,
            guarded: 0,
            room: 0,
            px: 0,
            py: 0,
        }
    }
}

fn tuple_of(map: &scorer_features::CompiledFeatureMap, s: &S) -> Vec<u64> {
    let mut b = vec![0u8; 12];
    b[0] = s.mode;
    b[1..3].copy_from_slice(&s.bucketed.to_le_bytes());
    b[3..5].copy_from_slice(&s.edged.to_le_bytes());
    b[5] = s.flagged;
    b[6] = s.guarded;
    b[7] = s.room;
    b[8..10].copy_from_slice(&s.px.to_le_bytes());
    b[10..12].copy_from_slice(&s.py.to_le_bytes());
    let state = decode(map, &b).unwrap();
    let validity = compute_validity(map, &state);
    cell_tuple(map, &state, &validity).to_vec()
}

// tuple layout: [mode, bucketed, edged, flagged×8 bits, guarded, room,
//                grid room, grid x, grid y] = 3 + 8 + 2 + 3 = 16 elements

#[test]
fn bucket_floors_including_negatives() {
    let map = kinds_map();
    // floor(v/16) with EUCLIDEAN division: -1 -> -1 (not 0), -16 -> -1,
    // -17 -> -2, 15 -> 0, 16 -> 1.
    for (v, want) in [
        (0i16, 0i64),
        (15, 0),
        (16, 1),
        (-1, -1),
        (-16, -1),
        (-17, -2),
        (31, 1),
    ] {
        let t = tuple_of(
            &map,
            &S {
                bucketed: v,
                ..Default::default()
            },
        );
        assert_eq!(t[1], want as u64, "bucket({v})");
    }
}

#[test]
fn threshold_intervals_including_edge_values() {
    let map = kinds_map();
    // bin = number of edges <= v; edges [1, 30, 100, 300]
    for (v, want) in [
        (0i16, 0u64),
        (1, 1), // edge belongs to the interval to its right
        (29, 1),
        (30, 2),
        (100, 3),
        (299, 3),
        (300, 4),
        (12000, 4),
        (-5, 0),
    ] {
        let t = tuple_of(
            &map,
            &S {
                edged: v,
                ..Default::default()
            },
        );
        assert_eq!(t[2], want, "threshold({v})");
    }
}

#[test]
fn bits_expand_per_bit_with_fixed_arity() {
    let map = kinds_map();
    let t = tuple_of(
        &map,
        &S {
            flagged: 0b1010_0101,
            ..Default::default()
        },
    );
    assert_eq!(&t[3..11], &[1, 0, 1, 0, 0, 1, 0, 1], "b0..b7 of 0xA5");
    let t0 = tuple_of(&map, &S::default());
    assert_eq!(t.len(), t0.len(), "arity never varies");
}

#[test]
fn failed_valid_when_yields_sentinel_without_changing_arity() {
    let map = kinds_map();
    let ok = tuple_of(
        &map,
        &S {
            guarded: 42,
            ..Default::default()
        },
    );
    assert_eq!(ok[11], 42);
    let failed = tuple_of(
        &map,
        &S {
            mode: 6,
            guarded: 42,
            ..Default::default()
        },
    );
    assert_eq!(failed[11], INVALID_SENTINEL);
    assert_eq!(ok.len(), failed.len());
    // sentinel is distinct from every real bin, so the two states land in
    // different cells
    assert_ne!(cell_key(&ok), cell_key(&failed));
}

#[test]
fn grid_separates_identical_coords_in_different_rooms() {
    let map = kinds_map();
    let a = tuple_of(
        &map,
        &S {
            room: 1,
            px: 69,
            py: 33,
            ..Default::default()
        },
    );
    let b = tuple_of(
        &map,
        &S {
            room: 2,
            px: 69,
            py: 33,
            ..Default::default()
        },
    );
    // tuple: [12]=room identity bin, [13]=grid room, [14]=grid x, [15]=grid y
    // same (x,y) quantization, different room value in the grid triple
    assert_eq!(a[14..], b[14..]); // grid x, y identical
    assert_ne!(a[13], b[13]); // grid room differs
    assert_ne!(cell_key(&a), cell_key(&b));

    // same room, same 32x16 cell: (68,40) and (95,47) both -> (2,2)
    let c = tuple_of(
        &map,
        &S {
            room: 1,
            px: 68,
            py: 40,
            ..Default::default()
        },
    );
    let d = tuple_of(
        &map,
        &S {
            room: 1,
            px: 95,
            py: 47,
            ..Default::default()
        },
    );
    assert_eq!(c, d);
    // crossing the cell border splits: 96 -> x-cell 3
    let e = tuple_of(
        &map,
        &S {
            room: 1,
            px: 96,
            py: 40,
            ..Default::default()
        },
    );
    assert_ne!(c, e);
}

#[test]
fn bonus_math_exact() {
    // M3 accept-when: N=0 ⇒ 1.0, N=3 ⇒ 0.5, N=99 ⇒ 0.1
    assert_eq!(bonus(0), 1.0);
    assert_eq!(bonus(3), 0.5);
    assert_eq!(bonus(99), 0.1);
}

// ---- CountArchive semantics -------------------------------------------------

fn h(n: u8) -> [u8; 32] {
    [n; 32]
}

#[test]
fn commit_scored_is_visit_semantics_duplicates_still_bump() {
    // ARCHITECTURE §6.2: counts increment on every SCORED state — a
    // duplicate hash still bumps its cell (visit semantics). Only
    // ReplayCommits is seen-gated.
    let mut a = CountArchive::new(h(9));
    a.commit_scored(&h(1), 100);
    a.commit_scored(&h(1), 100); // same hash, same cell — still a visit
    assert_eq!(a.cell_count(100), 2);
    assert_eq!(a.total_visits, 2);
    assert!(a.is_duplicate(&h(1)));
}

#[test]
fn epoch_reads_are_pre_batch() {
    // Two same-hash items in one batch: both score against the epoch
    // (duplicate=false, N=0), then commit applies both visits.
    let a = CountArchive::new(h(9));
    assert!(!a.is_duplicate(&h(1)));
    assert_eq!(a.cell_count(5), 0);
    let mut a = a;
    a.commit_scored(&h(1), 5);
    a.commit_scored(&h(1), 5);
    assert_eq!(a.cell_count(5), 2);
}

#[test]
fn replay_is_seen_gated_max_once() {
    let mut a = CountArchive::new(h(9));
    assert_eq!(a.replay(&h(1), 100), ReplayOutcome::Applied);
    assert_eq!(a.cell_count(100), 1);
    // replaying the same identity again: full no-op
    assert_eq!(a.replay(&h(1), 100), ReplayOutcome::Skipped);
    assert_eq!(a.replay(&h(1), 200), ReplayOutcome::Skipped); // even other cell
    assert_eq!(a.cell_count(100), 1);
    assert_eq!(a.cell_count(200), 0);
    // a hash already scored organically is also skipped
    a.commit_scored(&h(2), 300);
    assert_eq!(a.replay(&h(2), 300), ReplayOutcome::Skipped);
    assert_eq!(a.cell_count(300), 1);
}

#[test]
fn rebin_drops_cells_retains_seen() {
    let mut a = CountArchive::new(h(9));
    a.commit_scored(&h(1), 100);
    a.commit_scored(&h(2), 200);
    a.rebin(h(10));
    assert_eq!(a.bound_map_hash, h(10));
    assert_eq!(a.cell_count(100), 0);
    assert_eq!(a.total_visits, 0);
    // seen-set retained: duplicate verdicts unaffected by the re-bin
    assert!(a.is_duplicate(&h(1)));
    assert!(a.is_duplicate(&h(2)));
}

// ---- score_state composition (goal wired through) ---------------------------

#[test]
fn score_state_composes_goal_novelty_duplicate() {
    let map = kinds_map();
    let prog_yaml = r#"
schema_version: 1
kind: scoring-program
meta: { name: kinds-prog, feature_map: kinds-map, version: 1 }
stages:
  monotone: true
  list:
    - { name: moved, points: 100, when: { feature: room, op: ne, value: 0 } }
goal: { name: done, predicate: { feature: mode, op: eq, value: 9 } }
novelty: { count_weight: 2.0 }
"#;
    let (program, _) = scorer_dsl::compile_program(prog_yaml.as_bytes(), &map).unwrap();
    let mut archive = CountArchive::new(map.map_hash);

    let mut bytes = vec![0u8; 12];
    bytes[0] = 7;
    bytes[7] = 1; // room 1
    let s1 = score_state(&map, &program, &archive, &bytes).unwrap();
    assert_eq!(s1.eval.progress_score, 100.0);
    assert!(!s1.eval.goal_hit);
    assert!(!s1.duplicate);
    assert_eq!(s1.cell_count, 0);
    assert_eq!(s1.count_novelty, 1.0);
    assert_eq!(s1.novelty_score, 2.0); // count_weight 2.0 × 1.0

    archive.commit_scored(&s1.state_hash, s1.cell_key);

    // identical state re-scored: duplicate, N=1 ⇒ bonus 1/sqrt(2)
    let s2 = score_state(&map, &program, &archive, &bytes).unwrap();
    assert!(s2.duplicate);
    assert_eq!(s2.cell_count, 1);
    assert_eq!(s2.count_novelty, 1.0 / f64::sqrt(2.0));
    assert_eq!(s2.state_hash, s1.state_hash);
    assert_eq!(s2.cell_key, s1.cell_key);

    // goal fires on mode 9
    bytes[0] = 9;
    let s3 = score_state(&map, &program, &archive, &bytes).unwrap();
    assert!(s3.eval.goal_hit);
    // hash differs (mode is stable)
    assert_ne!(s3.state_hash, s1.state_hash);
    let _ = canonical_hash(&map, &bytes); // same path as s3.state_hash
}

#[test]
fn grid_triple_is_sentinel_when_any_referenced_guard_fails() {
    // spec-audit finding 6: a guard-failed room/x/y must not mint fake
    // per-room cells — the whole triple becomes the sentinel.
    let yaml = r#"
schema_version: 1
kind: feature-map
meta: { name: guarded-grid, version: 1 }
regions:
  - { name: wram, size: 16 }
features:
  - { name: mode, region: wram, offset: 0, type: u8, semantics: mode, stability: stable }
  - name: room
    region: wram
    offset: 1
    type: u8
    semantics: room_id
    stability: stable
    valid_when: { feature: mode, op: eq, value: 7 }
  - { name: px, region: wram, offset: 2, type: u16le, semantics: position_x, stability: volatile, discretize: { kind: grid, x: px, y: py, room: room, cell_w: 32, cell_h: 16 } }
  - { name: py, region: wram, offset: 4, type: u16le, semantics: position_y, stability: volatile, discretize: { kind: none } }
"#;
    let doc = parse_feature_map(yaml.as_bytes()).unwrap();
    let layout = vec![scorer_features::ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: 6,
    }];
    let (map, _) = compile(&doc, yaml.as_bytes(), &layout, None).unwrap();

    let tuple = |mode: u8| {
        let b = [mode, 3, 69, 0, 33, 0];
        let state = decode(&map, &b).unwrap();
        let validity = compute_validity(&map, &state);
        cell_tuple(&map, &state, &validity).to_vec()
    };
    // guard holds: real triple (room 3, x 69/32=2, y 33/16=2)
    assert_eq!(tuple(7), vec![3, 2, 2]);
    // room's guard fails: whole triple is the sentinel
    assert_eq!(
        tuple(6),
        vec![INVALID_SENTINEL, INVALID_SENTINEL, INVALID_SENTINEL]
    );
}
