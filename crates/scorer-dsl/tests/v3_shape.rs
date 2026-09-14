//! Interim-goal plan WP1 (~/.agents/projects/state-scorer/plans/
//! interim-goal-score-shaping-validation): validates the SYNTHETIC v3-shape
//! fixture family (testdata/feature-maps/v3-shape.yaml and the five
//! testdata/scoring-programs/v3-shape-*.yaml programs). The fixtures mirror
//! the SHAPE (feature set, types, program structure) of reference-workload's
//! private feature map/program pair v3 — never its values or offsets — per
//! testdata/SOURCES.md. All hand-computed expectations below are derived
//! from the fixture YAML alone.

use std::path::PathBuf;

use scorer_dsl::{compile_program, evaluate, CompiledScoringProgram, Evaluation, ProgramError};
use scorer_features::{
    compile, compute_validity, decode, parse_feature_map, CompiledFeatureMap, DecodeError,
    ExtractRange, FeatureValue, PredError,
};

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

const TOTAL_LEN: usize = 26;

/// Single contiguous range covering the whole 26-byte buffer 1:1 with the
/// fixture's authoring offsets.
fn layout() -> Vec<ExtractRange> {
    vec![ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset: 0,
        len: 26,
    }]
}

fn load_map() -> CompiledFeatureMap {
    let map_bytes = std::fs::read(testdata().join("feature-maps/v3-shape.yaml")).unwrap();
    let doc = parse_feature_map(&map_bytes).unwrap();
    let (map, warnings) = compile(&doc, &map_bytes, &layout(), None).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(map.total_len, TOTAL_LEN);
    map
}

fn load(program_file: &str) -> (CompiledFeatureMap, CompiledScoringProgram, Vec<String>) {
    let map = load_map();
    let prog_bytes = std::fs::read(testdata().join("scoring-programs").join(program_file)).unwrap();
    let (program, warnings) = compile_program(&prog_bytes, &map).unwrap();
    (map, program, warnings)
}

/// Buffer offsets (= authoring offsets, single range from 0):
///   game_mode 0 | area_id 1 | room_id 2..4 | player_x 4..6 | player_y 6..8
///   health 8 | max_health 9 | lives 10 | score_lo 11..13 (bcd16le)
///   score_hi 13 (bcd8) | timer 14..16 | equipment_latch 16
///   midboss_latch 17 | boss_latch 18 | stage_clear 19 | credits_flag 20
///   score_hi_u8 21 | score_d10k 22 | score_d1k 23 | score_total 24..26 (u16le)
#[derive(Clone, Copy)]
struct State {
    game_mode: u8,
    area_id: u8,
    room_id: u16,
    player_x: u16,
    player_y: u16,
    health: u8,
    max_health: u8,
    lives: u8,
    /// Decimal value 0..=9999, packed as bcd16le by `bytes()`.
    score_lo: u16,
    /// Decimal value 0..=99, packed as bcd8 by `bytes()`.
    score_hi: u8,
    timer: u16,
    equipment_latch: u8,
    midboss_latch: u8,
    boss_latch: u8,
    stage_clear: u8,
    credits_flag: u8,
    score_hi_u8: u8,
    score_d10k: u8,
    score_d1k: u8,
    /// Whole score as a non-wrapping u16le counter (v3-shape-weight only).
    score_total: u16,
}

impl Default for State {
    fn default() -> Self {
        State {
            game_mode: 3,
            area_id: 0,
            room_id: 0,
            player_x: 0,
            player_y: 0,
            // health above capacity is deliberate: it keeps `capacity_upgrade`
            // (`max_health ge 4`) locked in the default baseline.
            health: 5,
            max_health: 3,
            lives: 3,
            score_lo: 0,
            score_hi: 0,
            timer: 300,
            equipment_latch: 0,
            midboss_latch: 0,
            boss_latch: 0,
            stage_clear: 0,
            credits_flag: 0,
            score_hi_u8: 0,
            score_d10k: 0,
            score_d1k: 0,
            score_total: 0,
        }
    }
}

/// One decimal digit-pair (0..=99) packed as a BCD byte.
fn bcd8(val: u8) -> u8 {
    debug_assert!(val <= 99);
    ((val / 10) << 4) | (val % 10)
}

/// bcd16le: value = pair(hi) * 100 + pair(lo); returns (lo_byte, hi_byte).
fn bcd16(val: u16) -> (u8, u8) {
    debug_assert!(val <= 9999);
    let lo = bcd8((val % 100) as u8);
    let hi = bcd8((val / 100) as u8);
    (lo, hi)
}

impl State {
    fn bytes(&self) -> Vec<u8> {
        let mut b = vec![0u8; TOTAL_LEN];
        b[0] = self.game_mode;
        b[1] = self.area_id;
        b[2..4].copy_from_slice(&self.room_id.to_le_bytes());
        b[4..6].copy_from_slice(&self.player_x.to_le_bytes());
        b[6..8].copy_from_slice(&self.player_y.to_le_bytes());
        b[8] = self.health;
        b[9] = self.max_health;
        b[10] = self.lives;
        let (lo, hi) = bcd16(self.score_lo);
        b[11] = lo;
        b[12] = hi;
        b[13] = bcd8(self.score_hi);
        b[14..16].copy_from_slice(&self.timer.to_le_bytes());
        b[16] = self.equipment_latch;
        b[17] = self.midboss_latch;
        b[18] = self.boss_latch;
        b[19] = self.stage_clear;
        b[20] = self.credits_flag;
        b[21] = self.score_hi_u8;
        b[22] = self.score_d10k;
        b[23] = self.score_d1k;
        b[24..26].copy_from_slice(&self.score_total.to_le_bytes());
        b
    }
}

fn eval_state(map: &CompiledFeatureMap, program: &CompiledScoringProgram, s: State) -> Evaluation {
    let decoded = decode(map, &s.bytes()).unwrap();
    let validity = compute_validity(map, &decoded);
    evaluate(program, &decoded, &validity)
}

fn min_points(program: &CompiledScoringProgram) -> f64 {
    program
        .stages
        .iter()
        .map(|s| s.points)
        .fold(f64::INFINITY, f64::min)
}

fn component<'a>(e: &'a Evaluation, name: &str) -> &'a scorer_dsl::ComponentScore {
    e.components.iter().find(|c| c.name == name).unwrap()
}

// ---------------------------------------------------------------------------
// Structural compile checks
// ---------------------------------------------------------------------------

#[test]
fn ladder_compiles_with_expected_structure() {
    // 9 ladder rungs (score_1k..score_10k) then 5 milestones, in artifact
    // order; 14 stages + 0 shaping + 3 penalties = 17 components.
    let (_, program, warnings) = load("v3-shape-ladder.yaml");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        program.stage_names(),
        [
            "score_1k",
            "score_2k",
            "score_3k",
            "score_4k",
            "score_5k",
            "score_6k",
            "score_7k",
            "score_8k",
            "score_10k",
            "capacity_upgrade",
            "equipment",
            "first_boss",
            "world1_boss",
            "world1_clear",
        ]
    );
    assert!(program.shaping.is_empty());
    assert_eq!(program.penalties.len(), 3);
    assert_eq!(program.component_names().len(), 17);
    assert!(program.goal_expr.contains("stage_clear"));
}

#[test]
fn weight_compiles_with_expected_structure() {
    // 5 milestones + 1 shaping term (score_points) + 3 penalties = 9.
    let (_, program, warnings) = load("v3-shape-weight.yaml");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(program.shaping.len(), 1);
    assert_eq!(program.shaping[0].0, "score_points");
    let names = program.component_names();
    assert_eq!(names.len(), 9);
    assert_eq!(names[5], "score_points");
}

// ---------------------------------------------------------------------------
// Coarse (one-byte) shaping slices: bound holds at the type maximum
// ---------------------------------------------------------------------------

#[test]
fn coarse_compiles_and_bound_holds_at_type_max() {
    // v3-shape-coarse: score_hi is bcd8, type max decodes to 99;
    // weight 2 * 99 = 198 <= 0.5 * 400 (min milestone points).
    {
        let (map, program, warnings) = load("v3-shape-coarse.yaml");
        assert!(warnings.is_empty(), "{warnings:?}");
        let w = program.shaping[0].2;
        let bound = w * 99.0;
        assert_eq!(bound, 198.0);
        assert!(
            bound <= 0.5 * min_points(&program),
            "{bound} vs {}",
            min_points(&program)
        );

        let e = eval_state(
            &map,
            &program,
            State {
                score_hi: 99,
                ..Default::default()
            },
        );
        assert_eq!(e.progress_score, 198.0);
        assert_eq!(e.stage, 0);
    }
    // v3-shape-coarse-u8: score_hi_u8 is a plain u8, type max is 255;
    // weight 1 * 255 = 255 <= 0.5 * 600 (min milestone points).
    {
        let (map, program, warnings) = load("v3-shape-coarse-u8.yaml");
        assert!(warnings.is_empty(), "{warnings:?}");
        let w = program.shaping[0].2;
        let bound = w * 255.0;
        assert_eq!(bound, 255.0);
        assert!(
            bound <= 0.5 * min_points(&program),
            "{bound} vs {}",
            min_points(&program)
        );

        let e = eval_state(
            &map,
            &program,
            State {
                score_hi_u8: 255,
                ..Default::default()
            },
        );
        assert_eq!(e.progress_score, 255.0);
        assert_eq!(e.stage, 0);
    }
}

#[test]
fn coarse_slice_moves_progress() {
    // score_hi 5 -> 2*5 = 10; score_hi 7 -> 2*7 = 14; the slice must move
    // progress even though no stage/milestone changes.
    let (map, program, _) = load("v3-shape-coarse.yaml");
    let e5 = eval_state(
        &map,
        &program,
        State {
            score_hi: 5,
            ..Default::default()
        },
    );
    let e7 = eval_state(
        &map,
        &program,
        State {
            score_hi: 7,
            ..Default::default()
        },
    );
    assert_eq!(e5.progress_score, 10.0);
    assert_eq!(e7.progress_score, 14.0);
    assert_ne!(e5.progress_score, e7.progress_score);
}

// ---------------------------------------------------------------------------
// Per-digit mirror of the real v3 program shape
// ---------------------------------------------------------------------------

#[test]
fn digits_mirror_compiles_and_bound_holds_at_digit_max() {
    // Domain-based bound (not type-based): digits are 0..=9 by construction
    // of the per-digit array, so 10*9 + 1*9 = 99 <= 0.5 * 200.
    let (map, program, warnings) = load("v3-shape-digits.yaml");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        program.stage_names(),
        [
            "capacity_upgrade",
            "equipment_upgrade",
            "first_boss",
            "world1_boss",
            "world1_clear",
        ]
    );
    assert_eq!(program.shaping.len(), 2);
    assert_eq!(program.shaping[0].0, "score_progress_10k");
    assert_eq!(program.shaping[1].0, "score_progress_1k");
    assert_eq!(min_points(&program), 200.0);

    let e = eval_state(
        &map,
        &program,
        State {
            score_d10k: 9,
            score_d1k: 9,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 99.0);
    assert_eq!(e.stage, 0);
    assert!(99.0 <= 0.5 * min_points(&program));

    let e2 = eval_state(
        &map,
        &program,
        State {
            equipment_latch: 1,
            ..Default::default()
        },
    );
    assert_eq!(e2.progress_score, 200.0);
    assert!(e2.progress_score > 99.0);
}

#[test]
fn digits_mirror_sum_is_floor_score_over_1000() {
    let (map, program, _) = load("v3-shape-digits.yaml");
    let cases: [((u8, u8), f64); 3] = [((1, 2), 12.0), ((0, 7), 7.0), ((3, 0), 30.0)];
    for ((d10k, d1k), expected) in cases {
        let e = eval_state(
            &map,
            &program,
            State {
                score_d10k: d10k,
                score_d1k: d1k,
                ..Default::default()
            },
        );
        assert_eq!(e.progress_score, expected);
    }
}

// ---------------------------------------------------------------------------
// Bound invariants recorded in the fixture headers
// ---------------------------------------------------------------------------

#[test]
fn ladder_sum_below_min_milestone() {
    // Sigma points(score_*) = 90 < 100 = min milestone points.
    let (_, program, _) = load("v3-shape-ladder.yaml");
    let rung_sum: f64 = program
        .stages
        .iter()
        .filter(|s| s.name.starts_with("score_"))
        .map(|s| s.points)
        .sum();
    let min_milestone = program
        .stages
        .iter()
        .filter(|s| !s.name.starts_with("score_"))
        .map(|s| s.points)
        .fold(f64::INFINITY, f64::min);
    assert_eq!(rung_sum, 90.0);
    assert_eq!(min_milestone, 100.0);
    assert!(rung_sum < min_milestone);
}

#[test]
fn weight_bound_below_min_milestone() {
    // 1 * max(score_total) = 65535 < 100000 = min milestone points.
    let (map, program, _) = load("v3-shape-weight.yaml");
    let w = program.shaping[0].2;
    let min_milestone = min_points(&program);
    assert_eq!(w * 65535.0, 65535.0);
    assert!(w * 65535.0 < min_milestone);

    let e = eval_state(
        &map,
        &program,
        State {
            score_total: 65535,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 65535.0);
    assert_eq!(e.stage, 0);

    let e2 = eval_state(
        &map,
        &program,
        State {
            equipment_latch: 1,
            ..Default::default()
        },
    );
    assert_eq!(e2.progress_score, 100000.0);
    assert!(e2.progress_score > 65535.0);
}

// ---------------------------------------------------------------------------
// Predicate semantics: bit_set, requires chains, monotone stage reporting
// ---------------------------------------------------------------------------

#[test]
fn bit_set_stage_holds_only_on_named_bit() {
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let unlocked = |latch: u8| -> bool {
        let e = eval_state(
            &map,
            &program,
            State {
                equipment_latch: latch,
                ..Default::default()
            },
        );
        component(&e, "equipment").unlocked
    };
    assert!(unlocked(0x01));
    assert!(!unlocked(0x02));
    assert!(unlocked(0x03));
}

#[test]
fn requires_chain_gates_through_middle_link() {
    let (map, program, _) = load("v3-shape-ladder.yaml");

    // boss_latch and stage_clear both set, but the middle link
    // (midboss_latch -> first_boss) is missing: world1_boss and
    // world1_clear must not unlock even though their own `when` holds.
    let e = eval_state(
        &map,
        &program,
        State {
            stage_clear: 1,
            boss_latch: 1,
            midboss_latch: 0,
            ..Default::default()
        },
    );
    assert!(!component(&e, "world1_boss").unlocked);
    assert!(!component(&e, "world1_clear").unlocked);

    // With midboss_latch set, the whole chain unlocks: 200 + 300 + 400.
    let e2 = eval_state(
        &map,
        &program,
        State {
            stage_clear: 1,
            boss_latch: 1,
            midboss_latch: 1,
            ..Default::default()
        },
    );
    assert!(component(&e2, "first_boss").unlocked);
    assert!(component(&e2, "world1_boss").unlocked);
    assert!(component(&e2, "world1_clear").unlocked);
    assert_eq!(e2.progress_score, 200.0 + 300.0 + 400.0);
}

#[test]
fn score_rises_monotone_and_bounded() {
    // A rising score_lo sequence, a 10,000-point rollover pair, then a
    // final state with score_hi = 1 (14 states total). No MILESTONE
    // component ever unlocks along the way, `stage` stays within the
    // 9-rung range, and progress is non-decreasing, topping out at the
    // rung sum (90.0).
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let states = [
        State {
            score_lo: 0,
            ..Default::default()
        },
        State {
            score_lo: 500,
            ..Default::default()
        },
        State {
            score_lo: 1000,
            ..Default::default()
        },
        State {
            score_lo: 1999,
            ..Default::default()
        },
        State {
            score_lo: 2000,
            ..Default::default()
        },
        State {
            score_lo: 3000,
            ..Default::default()
        },
        State {
            score_lo: 4000,
            ..Default::default()
        },
        State {
            score_lo: 5000,
            ..Default::default()
        },
        State {
            score_lo: 6000,
            ..Default::default()
        },
        State {
            score_lo: 7000,
            ..Default::default()
        },
        State {
            score_lo: 8000,
            ..Default::default()
        },
        // The physically adjacent 10,000-point rollover pair (review
        // finding B-I1): score_lo wraps 9999 -> 0 while score_hi
        // increments 0 -> 1. With the fixed ladder (each rung ORs in
        // `score_hi >= 1`) this must not regress: all 9 rungs hold once
        // score_hi >= 1, regardless of score_lo's wrapped value.
        State {
            score_lo: 9999,
            ..Default::default()
        },
        State {
            score_lo: 0,
            score_hi: 1,
            ..Default::default()
        },
        State {
            score_lo: 8000,
            score_hi: 1,
            ..Default::default()
        },
    ];
    let milestone_names = [
        "capacity_upgrade",
        "equipment",
        "first_boss",
        "world1_boss",
        "world1_clear",
    ];
    let mut prev = f64::NEG_INFINITY;
    for s in states {
        let e = eval_state(&map, &program, s);
        assert!(e.progress_score >= prev, "{} < {prev}", e.progress_score);
        prev = e.progress_score;
        assert!(e.stage <= 9, "stage {} exceeded the 9-rung range", e.stage);
        for name in milestone_names {
            assert!(
                !component(&e, name).unlocked,
                "{name} unlocked unexpectedly"
            );
        }
    }
    assert_eq!(prev, 90.0);
}

#[test]
fn stage_reports_highest_milestone_when_ladder_and_milestone_hold() {
    // score_lo 5000 holds rungs score_1k..score_5k (indices 1..5); adding
    // midboss_latch holds first_boss, the 12th stage in artifact order
    // (9 rungs + capacity_upgrade + equipment + first_boss).
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let e = eval_state(
        &map,
        &program,
        State {
            score_lo: 5000,
            midboss_latch: 1,
            ..Default::default()
        },
    );
    assert_eq!(e.stage, 12);
    assert_eq!(e.progress_score, 50.0 + 200.0);
}

// ---------------------------------------------------------------------------
// BCD decode semantics (risk R2: whole-state error on a bad nibble)
// ---------------------------------------------------------------------------

#[test]
fn bcd_score_decodes_digit_order() {
    // bytes [0x34, 0x12] at score_lo (bcd16le) decode to
    // pair(0x12)*100 + pair(0x34) = 12*100 + 34 = 1234. score_hi 0x07 -> 7.
    let map = load_map();
    let mut b = State::default().bytes();
    b[11] = 0x34;
    b[12] = 0x12;
    b[13] = 0x07;
    let decoded = decode(&map, &b).unwrap();
    assert_eq!(decoded.values[8], FeatureValue::UInt(1234));
    assert_eq!(decoded.values[9], FeatureValue::UInt(7));
}

#[test]
fn bcd_score_invalid_nibble_errors_item() {
    // A bad nibble in score_lo's low byte fails the WHOLE decode (R2), not
    // just that one feature.
    let map = load_map();
    let mut b = State::default().bytes();
    b[11] = 0xA0;
    let err = decode(&map, &b).unwrap_err();
    assert_eq!(
        err,
        DecodeError::BadBcd {
            feature: "score_lo".to_string(),
            byte: 0xA0,
        }
    );
}

// ---------------------------------------------------------------------------
// Penalties (verdict-only pruning) and the goal predicate
// ---------------------------------------------------------------------------

#[test]
fn death_in_level_prunes_without_score_mutation() {
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let e_dead = eval_state(
        &map,
        &program,
        State {
            health: 0,
            midboss_latch: 1,
            ..Default::default()
        },
    );
    let e_alive = eval_state(
        &map,
        &program,
        State {
            health: 5,
            midboss_latch: 1,
            ..Default::default()
        },
    );
    assert!(e_dead.prune);
    assert_eq!(e_dead.progress_score, e_alive.progress_score);
    assert_eq!(e_dead.progress_score, 200.0);

    // Same health-0 reading outside a level (hub, game_mode 2) must not
    // prune: dead_in_level requires game_mode == 3.
    let e_hub = eval_state(
        &map,
        &program,
        State {
            health: 0,
            game_mode: 2,
            midboss_latch: 1,
            ..Default::default()
        },
    );
    assert!(!e_hub.prune);
}

#[test]
fn game_over_prunes_and_ladder_regresses_by_design() {
    // The scorer is stateless: a game_mode 9 (game-over) read with the
    // counter reset to 0 shows the ladder un-held. The orchestrator, not
    // the scorer, is responsible for keeping the monotone floor.
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let a = eval_state(
        &map,
        &program,
        State {
            score_lo: 5000,
            ..Default::default()
        },
    );
    assert_eq!(a.progress_score, 50.0);
    assert!(!a.prune);

    let b = eval_state(
        &map,
        &program,
        State {
            game_mode: 9,
            score_lo: 0,
            ..Default::default()
        },
    );
    assert!(b.prune);
    assert_eq!(b.progress_score, 0.0);
}

#[test]
fn timer_expired_prunes_only_in_level() {
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let e_level = eval_state(
        &map,
        &program,
        State {
            timer: 0,
            ..Default::default()
        },
    );
    assert!(e_level.prune);

    let e_hub = eval_state(
        &map,
        &program,
        State {
            timer: 0,
            game_mode: 2,
            ..Default::default()
        },
    );
    assert!(!e_hub.prune);
}

#[test]
fn goal_fires_only_on_world1_clear_not_credits() {
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let e1 = eval_state(
        &map,
        &program,
        State {
            credits_flag: 1,
            stage_clear: 0,
            ..Default::default()
        },
    );
    assert!(!e1.goal_hit);

    let e2 = eval_state(
        &map,
        &program,
        State {
            stage_clear: 1,
            credits_flag: 0,
            ..Default::default()
        },
    );
    assert!(e2.goal_hit);

    let e3 = eval_state(
        &map,
        &program,
        State {
            stage_clear: 1,
            credits_flag: 1,
            ..Default::default()
        },
    );
    assert!(e3.goal_hit);
}

#[test]
fn requires_gates_world1_clear_points_but_not_goal() {
    // requires gates the STAGE's points; the goal predicate is a separate,
    // independent expression over the same feature.
    let (map, program, _) = load("v3-shape-ladder.yaml");
    let e = eval_state(
        &map,
        &program,
        State {
            stage_clear: 1,
            boss_latch: 0,
            midboss_latch: 1,
            ..Default::default()
        },
    );
    assert!(!component(&e, "world1_clear").unlocked);
    assert!(component(&e, "first_boss").unlocked);
    assert_eq!(e.progress_score, 200.0);
    assert!(e.goal_hit);
}

// ---------------------------------------------------------------------------
// Volatile features: usable for the spatial grid discretizer only
// ---------------------------------------------------------------------------

#[test]
fn volatile_position_in_grid_only() {
    for filename in ["v3-shape-ladder.yaml", "v3-shape-weight.yaml"] {
        let (_, _program, warnings) = load(filename);
        assert!(warnings.is_empty(), "{filename}: {warnings:?}");
        let text =
            std::fs::read_to_string(testdata().join("scoring-programs").join(filename)).unwrap();
        assert!(
            !text.contains("feature: player_"),
            "{filename} references player_x/player_y in a predicate"
        );
    }

    // Negative sub-case: a stage predicate directly on the volatile
    // player_x feature must fail compilation.
    let map = load_map();
    let bad_program = r#"
schema_version: 1
kind: scoring-program
meta: { name: v3-shape-bad, feature_map: v3-shape, version: 1 }
stages:
  monotone: true
  list:
    - { name: bad_stage, points: 10, when: { feature: player_x, op: gt, value: 0 } }
goal: { name: done, predicate: { feature: game_mode, op: eq, value: 1 } }
"#;
    let errs = compile_program(bad_program.as_bytes(), &map).unwrap_err();
    assert_eq!(errs.len(), 1);
    let msg = errs[0].to_string();
    assert!(msg.contains("volatile feature"), "{msg}");
    match &errs[0] {
        ProgramError::Pred {
            source: PredError::VolatileFeature { feature, .. },
            ..
        } => assert_eq!(feature, "player_x"),
        other => panic!("expected ProgramError::Pred/VolatileFeature, got {other:?}"),
    }
}
