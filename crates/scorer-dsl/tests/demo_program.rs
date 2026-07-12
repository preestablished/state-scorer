//! M2 accept-when: the reference-workload demo program
//! (testdata/scoring-programs/demo-game.yaml, placeholder offsets —
//! semantics not addresses) compiles against the demo feature map and
//! produces HAND-COMPUTED scores for crafted states.

use std::path::PathBuf;

use scorer_dsl::{compile_program, evaluate};
use scorer_features::{compile, compute_validity, decode, parse_feature_map, ExtractRange};

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

/// Compiled layout for the demo map: four ranges, out of address order not
/// required here (M1 pins that); chosen to cover every demo feature.
///   range 0: wram[0x0798..0x07A0) -> buf 0..8     (room_id, area_id)
///   range 1: wram[0x0998..0x09E8) -> buf 8..88    (game_mode, upgrade_flags,
///                                                  health, credits_flag)
///   range 2: wram[0x0AF0..0x0B00) -> buf 88..104  (player_x, player_y)
///   range 3: wram[0x7828..0x782A) -> buf 104..106 (boss_flags)
fn demo_layout() -> Vec<ExtractRange> {
    let r = |offset: u64, len: u32| ExtractRange {
        region: "wram".into(),
        layout_version: 1,
        offset,
        len,
    };
    vec![r(0x0798, 8), r(0x0998, 0x50), r(0x0AF0, 16), r(0x7828, 2)]
}

/// Buffer offsets, hand-derived from the layout above and the demo map's
/// authoring offsets:
///   room_id      = 0x079B - 0x0798             = 3
///   area_id      = 0x079F - 0x0798             = 7
///   game_mode    = 8   + (0x0998 - 0x0998)     = 8
///   upgrade_flags= 8   + (0x09A4 - 0x0998)     = 20  (2 bytes, le)
///   health       = 8   + (0x09C2 - 0x0998)     = 50  (2 bytes, le)
///   credits_flag = 8   + (0x09DA - 0x0998)     = 74
///   player_x     = 88  + (0x0AF6 - 0x0AF0)     = 94  (2 bytes, le)
///   player_y     = 88  + (0x0AFA - 0x0AF0)     = 98  (2 bytes, le)
///   boss_flags   = 104 + (0x7829 - 0x7828)     = 105
const TOTAL_LEN: usize = 106;

#[derive(Default, Clone, Copy)]
struct DemoState {
    room_id: u16,
    area_id: u8,
    game_mode: u8,
    upgrade_flags: u16,
    health: u16,
    credits_flag: u8,
    player_x: u16,
    player_y: u16,
    boss_flags: u8,
}

impl DemoState {
    fn bytes(&self) -> Vec<u8> {
        let mut b = vec![0u8; TOTAL_LEN];
        b[3..5].copy_from_slice(&self.room_id.to_le_bytes());
        b[7] = self.area_id;
        b[8] = self.game_mode;
        b[20..22].copy_from_slice(&self.upgrade_flags.to_le_bytes());
        b[50..52].copy_from_slice(&self.health.to_le_bytes());
        b[74] = self.credits_flag;
        b[94..96].copy_from_slice(&self.player_x.to_le_bytes());
        b[98..100].copy_from_slice(&self.player_y.to_le_bytes());
        b[105] = self.boss_flags;
        b
    }
}

fn load() -> (
    scorer_features::CompiledFeatureMap,
    scorer_dsl::CompiledScoringProgram,
) {
    let map_bytes = std::fs::read(testdata().join("feature-maps/demo-game.yaml")).unwrap();
    let doc = parse_feature_map(&map_bytes).unwrap();
    let (map, map_warnings) = compile(&doc, &map_bytes, &demo_layout(), None).unwrap();
    assert!(map_warnings.is_empty(), "{map_warnings:?}");
    assert_eq!(map.total_len, TOTAL_LEN);

    let prog_bytes = std::fs::read(testdata().join("scoring-programs/demo-game.yaml")).unwrap();
    let (program, prog_warnings) = compile_program(&prog_bytes, &map).unwrap();
    assert!(prog_warnings.is_empty(), "{prog_warnings:?}");
    (map, program)
}

fn eval_state(
    map: &scorer_features::CompiledFeatureMap,
    program: &scorer_dsl::CompiledScoringProgram,
    s: DemoState,
) -> scorer_dsl::Evaluation {
    let decoded = decode(map, &s.bytes()).unwrap();
    let validity = compute_validity(map, &decoded);
    evaluate(program, &decoded, &validity)
}

#[test]
fn demo_program_compiles_with_expected_structure() {
    let (_, program) = load();
    assert_eq!(
        program.stage_names(),
        [
            "left_start_area",
            "first_upgrade",
            "first_boss",
            "second_boss",
            "third_boss",
            "final_boss",
            "credits"
        ]
    );
    // component order: 7 stages, 2 shaping, 1 penalty
    assert_eq!(program.component_names().len(), 10);
    assert_eq!(program.component_names()[7], "upgrades_collected");
    assert_eq!(program.component_names()[9], "dead");
    assert!(program.goal_expr.contains("credits_flag"));
}

// ---- ≥6 hand-computed score states (M2 accept-when) -----------------------

#[test]
fn state1_fresh_start_scores_zero() {
    let (map, program) = load();
    // area_id 0, no upgrades, no bosses, gameplay mode 0x07, credits 0.
    // HAND-COMPUTED: no stage holds -> 0; shaping: 10*popcount(0)=0 +
    // 0*room_id=0. Total 0. stage 0. no prune, no goal.
    let e = eval_state(
        &map,
        &program,
        DemoState {
            game_mode: 0x07,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 0.0);
    assert_eq!(e.stage, 0);
    assert!(!e.prune);
    assert!(!e.goal_hit);
}

#[test]
fn state2_left_start_area_scores_100() {
    let (map, program) = load();
    // area_id 1 -> left_start_area (100). No other stage.
    // HAND-COMPUTED: 100 + shaping 0 = 100; stage 1 (1-based).
    let e = eval_state(
        &map,
        &program,
        DemoState {
            area_id: 1,
            game_mode: 0x07,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 100.0);
    assert_eq!(e.stage, 1);
    assert!(!e.prune);
    assert!(!e.goal_hit);
    assert!(e.components[0].unlocked);
    assert_eq!(e.components[0].value, 100.0);
}

#[test]
fn state3_two_upgrades_shaping_sums_exactly() {
    let (map, program) = load();
    // area_id 1, upgrade_flags 0b101 (bits 0 and 2 -> popcount 2).
    // HAND-COMPUTED: stages: left_start_area 100 + first_upgrade (bit0 set)
    // 200 = 300. shaping: upgrades_collected 10*2 = 20; rooms weight 0 -> 0.
    // Total 320. stage 2 = first_upgrade (highest held index).
    let e = eval_state(
        &map,
        &program,
        DemoState {
            area_id: 1,
            upgrade_flags: 0b101,
            game_mode: 0x07,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 320.0);
    assert_eq!(e.stage, 2);
    // component breakdown: upgrades_collected = 20
    let up = e
        .components
        .iter()
        .find(|c| c.name == "upgrades_collected")
        .unwrap();
    assert_eq!(up.value, 20.0);
    assert!(up.unlocked);
}

#[test]
fn state4_first_boss_stage_reports_3() {
    let (map, program) = load();
    // area_id 2, upgrade_flags 0b1 (pc 1), boss_flags bit0.
    // HAND-COMPUTED: 100 + 200 + 400 = 700; shaping 10*1 = 10. Total 710.
    // stage 3 = first_boss.
    let e = eval_state(
        &map,
        &program,
        DemoState {
            area_id: 2,
            upgrade_flags: 0b1,
            boss_flags: 0b1,
            game_mode: 0x07,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 710.0);
    assert_eq!(e.stage, 3);
    assert!(!e.goal_hit);
}

#[test]
fn state5_death_state_prunes_without_score_mutation() {
    let (map, program) = load();
    // game_mode 0x19 (death) with area_id 1: prune verdict fires; the score
    // is NOT mutated (refwork §2.2: penalties are verdict-only).
    // HAND-COMPUTED score: 100 (left_start_area) + 0 shaping = 100.
    let e = eval_state(
        &map,
        &program,
        DemoState {
            area_id: 1,
            game_mode: 0x19,
            ..Default::default()
        },
    );
    assert!(e.prune);
    assert_eq!(e.progress_score, 100.0);
    assert_eq!(e.stage, 1);
    let dead = e.components.iter().find(|c| c.name == "dead").unwrap();
    assert!(dead.unlocked);
    assert_eq!(dead.value, 0.0);
}

#[test]
fn state6_credits_goal_fires_with_full_sum() {
    let (map, program) = load();
    // area_id 5, upgrade_flags 0xFFFF (pc 16), all 4 boss bits, credits 1.
    // HAND-COMPUTED stages: 100 (area != 0) + 200 (bit0) + 400 + 400 + 400
    //  + 800 (bosses) + 2000 (credits) = 4300.
    // shaping: 10*16 = 160; rooms 0*room_id = 0. Total 4460.
    // stage 7 = credits (highest). goal_hit = true.
    let e = eval_state(
        &map,
        &program,
        DemoState {
            area_id: 5,
            upgrade_flags: 0xFFFF,
            boss_flags: 0b1111,
            credits_flag: 1,
            game_mode: 0x26,
            room_id: 12,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 4460.0);
    assert_eq!(e.stage, 7);
    assert!(e.goal_hit);
    assert!(!e.prune);
}

#[test]
fn state7_sequence_skip_still_scores() {
    let (map, program) = load();
    // Stages are independent predicates, not a strict ladder (refwork §2.1):
    // boss bit1 without bit0.
    // HAND-COMPUTED: area 1 -> 100; second_boss 400 (bit1). first_boss does
    // NOT hold. Total 500. stage 4 = second_boss (highest held index).
    let e = eval_state(
        &map,
        &program,
        DemoState {
            area_id: 1,
            boss_flags: 0b10,
            game_mode: 0x07,
            ..Default::default()
        },
    );
    assert_eq!(e.progress_score, 500.0);
    assert_eq!(e.stage, 4);
}
