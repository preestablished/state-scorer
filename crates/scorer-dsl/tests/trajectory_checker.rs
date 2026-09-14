//! Unit tests of `scorer_dsl::trajectory::check` on hand-built label/eval
//! vectors (no artifacts, no bytes). Plan interim-goal-score-shaping-validation
//! WP2.

use scorer_dsl::trajectory::{
    check, validate_label, CheckSpec, FrameEval, FrameFacts, FrameLabel, TrajectoryKind, Verdict,
    PROPERTY_NAMES,
};

/// Look up a numeric count by key (insertion-ordered `Vec`, not a map).
fn count(p: &scorer_dsl::trajectory::PropertyResult, key: &str) -> Option<i64> {
    p.counts.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

fn label(i: u64, active: &[&str], highest: &str, prune: bool, goal: bool, fbc: bool) -> FrameLabel {
    FrameLabel {
        capture_id: format!("cap-{i:03}"),
        frame_index: i * 45,
        active_stages: active.iter().map(|s| s.to_string()).collect(),
        expected_highest_stage: highest.to_string(),
        prune,
        goal,
        first_boss_coverage: fbc,
    }
}

fn eval(
    i: u64,
    held: &[&str],
    stage_score: f64,
    shaping: f64,
    prune: bool,
    goal: bool,
) -> FrameEval {
    let held: Vec<String> = held.iter().map(|s| s.to_string()).collect();
    let highest = held.iter().rfind(|s| !s.starts_with("score_")).cloned();
    FrameEval {
        capture_id: format!("cap-{i:03}"),
        frame_index: i * 45,
        stage_score,
        progress_score: stage_score + shaping,
        shaping_score: shaping,
        held_stages: held,
        highest_milestone: highest,
        prune,
        goal_hit: goal,
        item_error: None,
    }
}

/// Covers every stage name used anywhere in this file's hand-built
/// label/eval fixtures, so the `coverage_stage` presence check never fires
/// spuriously on a test that predates `CheckSpec::stage_names`.
fn all_stage_names() -> Vec<String> {
    [
        "score_1k",
        "score_2k",
        "first_boss",
        "world1_boss",
        "world1_clear",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn spec(kind: TrajectoryKind, has_shaping: bool) -> CheckSpec {
    CheckSpec {
        kind,
        ladder_prefix: Some("score_".into()),
        has_shaping,
        stage_names: all_stage_names(),
        coverage_stage: "first_boss".into(),
    }
}

/// A consistent 6-frame main trajectory: root → first_boss → world1_boss →
/// world1_clear (goal), with a shaping term that rises 0 → 5 → 12.
fn main_case() -> (Vec<FrameLabel>, Vec<FrameEval>) {
    let labels = vec![
        label(0, &[], "root", false, false, false),
        label(1, &["first_boss"], "first_boss", false, false, true),
        label(2, &["first_boss"], "first_boss", false, false, true),
        label(
            3,
            &["first_boss", "world1_boss"],
            "world1_boss",
            false,
            false,
            true,
        ),
        label(
            4,
            &["first_boss", "world1_boss", "world1_clear"],
            "world1_clear",
            false,
            true,
            true,
        ),
        label(
            5,
            &["first_boss", "world1_boss", "world1_clear"],
            "world1_clear",
            false,
            true,
            true,
        ),
    ];
    let evals = vec![
        eval(0, &[], 0.0, 0.0, false, false),
        eval(1, &["first_boss"], 200.0, 0.0, false, false),
        eval(2, &["first_boss"], 200.0, 5.0, false, false),
        eval(3, &["first_boss", "world1_boss"], 500.0, 5.0, false, false),
        eval(
            4,
            &["first_boss", "world1_boss", "world1_clear"],
            900.0,
            12.0,
            false,
            true,
        ),
        eval(
            5,
            &["first_boss", "world1_boss", "world1_clear"],
            900.0,
            12.0,
            false,
            true,
        ),
    ];
    (labels, evals)
}

fn failing(v: &Verdict) -> Vec<&str> {
    v.properties
        .iter()
        .filter(|p| !p.pass)
        .map(|p| p.name)
        .collect()
}

#[test]
fn main_all_properties_pass_on_consistent_input() {
    let (labels, evals) = main_case();
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    assert!(v.pass, "{:?}", failing(&v));
    assert_eq!(v.properties.len(), 10);
    let pm = v.property("progress_monotone_over_alive").unwrap();
    assert_eq!(count(pm, "shaping_distinct_values"), Some(3));
    assert_eq!(
        v.property("strict_increase_at_transition").unwrap().counts,
        vec![("transitions", 3)]
    );
}

#[test]
fn monotone_violation_reports_first_frame() {
    let (labels, mut evals) = main_case();
    // dip at frame 2: 200 -> 150 (still first_boss held; wrong points)
    evals[2].stage_score = 150.0;
    evals[2].progress_score = 155.0;
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    assert!(!v.pass);
    let p = v.property("stage_monotone").unwrap();
    assert!(!p.pass);
    assert_eq!(p.violations, 1);
    assert_eq!(p.first.as_ref().unwrap().0, 2 * 45);
    // and the transition into world1_boss (150 -> 500) is still strict
    assert!(v.property("strict_increase_at_transition").unwrap().pass);
}

#[test]
fn transition_without_strict_increase_fails() {
    let (labels, mut evals) = main_case();
    // label says world1_boss appears at frame 3, but the score stays 200
    evals[3].stage_score = 200.0;
    evals[3].progress_score = 205.0;
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("strict_increase_at_transition").unwrap();
    assert!(!p.pass);
    assert_eq!(p.first.as_ref().unwrap().0, 3 * 45);
    assert!(p.first.as_ref().unwrap().1.contains("world1_boss"));
}

#[test]
fn sibling_ignores_post_game_over_regression() {
    // alive (score_2k rung, 20) -> dead in level (prune, 20) -> game over
    // (prune, score reset -> 0) -> menu (alive, 0)
    let labels = vec![
        label(
            0,
            &["score_1k", "score_2k"],
            "score_2k",
            false,
            false,
            false,
        ),
        label(1, &["score_1k", "score_2k"], "score_2k", true, false, false),
        label(2, &[], "root", true, false, false),
        label(3, &[], "root", false, false, false),
    ];
    let evals = vec![
        eval(0, &["score_1k", "score_2k"], 20.0, 0.0, false, false),
        eval(1, &["score_1k", "score_2k"], 20.0, 0.0, true, false),
        eval(2, &[], 0.0, 0.0, true, false),
        eval(3, &[], 0.0, 0.0, false, false),
    ];
    let v = check(&labels, &evals, &spec(TrajectoryKind::Sibling, false));
    assert!(v.pass, "{:?}", failing(&v));
    assert_eq!(
        v.property("stage_monotone").unwrap().counts,
        vec![("checked_pairs", 0)]
    );
    // The same sequence as a MAIN trajectory regresses (every pair is checked).
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, false));
    assert!(!v.property("stage_monotone").unwrap().pass);
    assert!(!v.property("progress_monotone_over_alive").unwrap().pass);
}

#[test]
fn main_allows_in_level_death_prune_labels_when_score_holds() {
    // The real first-boss trajectory carries in-level deaths (checkpoint
    // respawn, no game over): prune labeled, score unchanged — allowed.
    let (mut labels, mut evals) = main_case();
    labels[2].prune = true;
    evals[2].prune = true;
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    assert!(v.pass, "{:?}", failing(&v));
    assert_eq!(
        v.property("prune_iff_label").unwrap().counts,
        vec![("prune_labels", 1)]
    );
}

#[test]
fn prune_mismatch_fails() {
    let (labels, mut evals) = main_case();
    evals[1].prune = true; // scorer prunes an alive-labeled frame
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("prune_iff_label").unwrap();
    assert!(!p.pass);
    assert_eq!(p.first.as_ref().unwrap().0, 45);

    let (mut labels, evals) = main_case();
    labels[1].prune = true; // label says dead, scorer does not prune
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    assert!(!v.property("prune_iff_label").unwrap().pass);
}

#[test]
fn goal_mismatch_fails_and_sibling_goal_label_fails() {
    let (labels, mut evals) = main_case();
    evals[3].goal_hit = true; // fires before the latch
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("goal_iff_label").unwrap();
    assert!(!p.pass);
    assert_eq!(p.first.as_ref().unwrap().0, 3 * 45);

    // a sibling with a goal label is a defective artifact, even if the
    // scorer agrees
    let (labels, evals) = main_case();
    let v = check(&labels, &evals, &spec(TrajectoryKind::Sibling, true));
    let p = v.property("goal_iff_label").unwrap();
    assert!(!p.pass);
    assert!(p
        .first
        .as_ref()
        .unwrap()
        .1
        .contains("sibling_has_goal_label"));
}

#[test]
fn ladder_prefix_is_excluded_from_active_stage_comparison() {
    // labels omit the rungs; the eval holds them
    let labels = vec![
        label(0, &[], "root", false, false, false),
        label(1, &["first_boss"], "first_boss", false, false, true),
    ];
    let evals = vec![
        eval(0, &["score_1k"], 10.0, 0.0, false, false),
        eval(
            1,
            &["score_1k", "score_2k", "first_boss"],
            220.0,
            0.0,
            false,
            false,
        ),
    ];
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, false));
    assert!(v.pass, "{:?}", failing(&v));

    let no_prefix = CheckSpec {
        kind: TrajectoryKind::Main,
        ladder_prefix: None,
        has_shaping: false,
        stage_names: all_stage_names(),
        coverage_stage: "first_boss".into(),
    };
    let v = check(&labels, &evals, &no_prefix);
    assert!(!v.property("active_stages_match").unwrap().pass);
    // without a prefix the rung IS the highest held stage on frame 0 (the
    // reduction step computes that field; mimic it here)
    let mut evals = evals;
    evals[0].highest_milestone = Some("score_1k".into());
    let v = check(&labels, &evals, &no_prefix);
    assert!(!v.property("highest_milestone_match").unwrap().pass);
}

#[test]
fn label_rung_as_highest_stage_normalizes_to_milestone() {
    // The trace emitter writes the LAST active stage, which is a rung when
    // only rungs hold (rungs are listed first, so a milestone wins whenever
    // one holds). Both sides normalize to the highest non-rung, or root.
    let labels = vec![
        label(
            0,
            &["score_1k", "score_2k"],
            "score_2k",
            false,
            false,
            false,
        ),
        label(
            1,
            &["score_1k", "first_boss"],
            "first_boss",
            false,
            false,
            true,
        ),
    ];
    let evals = vec![
        eval(0, &["score_1k", "score_2k"], 20.0, 0.0, false, false),
        eval(1, &["score_1k", "first_boss"], 210.0, 0.0, false, false),
    ];
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, false));
    assert!(v.property("highest_milestone_match").unwrap().pass);
    assert!(v.pass, "{:?}", failing(&v));
}

#[test]
fn progress_monotone_sees_shaping_term() {
    // stage_score constant, shaping dips 50 -> 40 between alive frames
    let labels = vec![
        label(0, &["first_boss"], "first_boss", false, false, true),
        label(1, &["first_boss"], "first_boss", false, false, true),
        label(2, &["first_boss"], "first_boss", false, false, true),
    ];
    let evals = vec![
        eval(0, &["first_boss"], 200.0, 30.0, false, false),
        eval(1, &["first_boss"], 200.0, 50.0, false, false),
        eval(2, &["first_boss"], 200.0, 40.0, false, false),
    ];
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    assert!(v.property("stage_monotone").unwrap().pass);
    let p = v.property("progress_monotone_over_alive").unwrap();
    assert!(!p.pass);
    assert_eq!(p.first.as_ref().unwrap().0, 2 * 45);

    let evals = vec![
        eval(0, &["first_boss"], 200.0, 30.0, false, false),
        eval(1, &["first_boss"], 200.0, 40.0, false, false),
        eval(2, &["first_boss"], 200.0, 50.0, false, false),
    ];
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    assert!(v.property("progress_monotone_over_alive").unwrap().pass);
}

#[test]
fn main_requires_progress_to_rise_and_shaping_to_move() {
    // flat trajectory: last == first ⇒ the "score going up" half is unproven
    let labels = vec![
        label(0, &[], "root", false, false, false),
        label(1, &[], "root", false, false, false),
    ];
    let evals = vec![
        eval(0, &[], 0.0, 7.0, false, false),
        eval(1, &[], 0.0, 7.0, false, false),
    ];
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("progress_monotone_over_alive").unwrap();
    assert!(!p.pass);
    assert_eq!(p.violations, 2, "{p:?}"); // not above first + shaping flat
    assert_eq!(count(p, "shaping_distinct_values"), Some(1));

    // without shaping the distinct-values sub-check records no_shaping
    let evals = vec![
        eval(0, &[], 0.0, 0.0, false, false),
        eval(1, &["first_boss"], 200.0, 0.0, false, false),
    ];
    let labels = vec![
        label(0, &[], "root", false, false, false),
        label(1, &["first_boss"], "first_boss", false, false, true),
    ];
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, false));
    let p = v.property("progress_monotone_over_alive").unwrap();
    assert!(p.pass, "{p:?}");
    assert!(p.notes.contains(&"no_shaping"));
}

#[test]
fn first_boss_coverage_mismatch_fails() {
    let (mut labels, evals) = main_case();
    labels[2].first_boss_coverage = false; // eval holds first_boss on frame 2
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("first_boss_coverage_match").unwrap();
    assert!(!p.pass);
    assert_eq!(p.first.as_ref().unwrap().0, 2 * 45);
}

#[test]
fn item_error_fails_no_item_errors_and_is_skipped_elsewhere() {
    let (labels, mut evals) = main_case();
    evals[2] = FrameEval::errored("cap-002", 90, "DECODE_FAILED: feature score_lo".into());
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("no_item_errors").unwrap();
    assert!(!p.pass);
    assert_eq!(p.first.as_ref().unwrap().0, 90);
    assert!(p.first.as_ref().unwrap().1.contains("DECODE_FAILED"));
    // the errored frame does not also trip the comparison properties
    for name in [
        "stage_monotone",
        "active_stages_match",
        "highest_milestone_match",
        "prune_iff_label",
        "goal_iff_label",
    ] {
        assert!(v.property(name).unwrap().pass, "{name}");
    }
}

#[test]
fn join_mismatch_is_reported() {
    let (labels, mut evals) = main_case();
    evals.pop();
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("join_complete").unwrap();
    assert!(!p.pass);
    assert!(p
        .first
        .as_ref()
        .unwrap()
        .1
        .contains("6 labeled frames but 5"));

    let (labels, mut evals) = main_case();
    evals.swap(1, 2);
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    let p = v.property("join_complete").unwrap();
    assert!(!p.pass);
    assert!(p.first.as_ref().unwrap().1.contains("capture_id order"));

    let (mut labels, evals) = main_case();
    labels[3].frame_index = labels[2].frame_index; // not strictly increasing
    let v = check(&labels, &evals, &spec(TrajectoryKind::Main, true));
    assert!(!v.property("join_complete").unwrap().pass);
}

#[test]
fn empty_trajectory_fails_join_complete_rather_than_passing_vacuously() {
    // Zero frames must not report "all ten properties PASS": that reading
    // is a trap for any future caller of this pub `check` function.
    let v = check(&[], &[], &spec(TrajectoryKind::Main, true));
    assert!(!v.pass);
    let p = v.property("join_complete").unwrap();
    assert!(!p.pass);
    assert_eq!(p.violations, 1);
    assert!(p
        .first
        .as_ref()
        .unwrap()
        .1
        .contains("no (label, evaluation) pairs"));
}

#[test]
fn root_sentinel_matches_no_milestone() {
    let l = label(0, &[], "root", false, false, false);
    assert!(validate_label(&l).is_ok());
    let e = eval(0, &[], 0.0, 0.0, false, false);
    let v = check(&[l], &[e], &spec(TrajectoryKind::Main, false));
    assert!(v.property("highest_milestone_match").unwrap().pass);

    for bad in ["", "none", "NONE", "null", "  "] {
        let l = label(0, &[], bad, false, false, false);
        let err = validate_label(&l).unwrap_err();
        assert!(err.contains("expected_highest_stage"), "{err}");
    }
}

#[test]
fn from_components_reduces_stage_shaping_and_highest_milestone() {
    let stage_names: Vec<String> = ["score_1k", "score_2k", "first_boss", "world1_boss"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let components = [
        ("score_1k", 10.0, true),
        ("score_2k", 0.0, false),
        ("first_boss", 200.0, true),
        ("world1_boss", 0.0, false),
        ("score_points", 1234.0, true),
        ("dead", 0.0, false),
    ];
    let fe = FrameEval::from_components(
        FrameFacts {
            capture_id: "cap-1".to_string(),
            frame_index: 45,
            progress_score: 1444.0,
            prune: false,
            goal_hit: false,
        },
        &stage_names,
        components.iter().map(|(n, v, u)| (*n, *v, *u)),
        Some("score_"),
    );
    assert_eq!(fe.stage_score, 210.0);
    assert_eq!(fe.shaping_score, 1234.0);
    assert_eq!(fe.progress_score, 1444.0);
    assert_eq!(fe.held_stages, ["score_1k", "first_boss"]);
    assert_eq!(fe.highest_milestone.as_deref(), Some("first_boss"));
    assert!(fe.item_error.is_none());
}

#[test]
fn property_names_match_check_assembly_order() {
    // `check`'s hand-built `properties` vec must agree with `PROPERTY_NAMES`
    // in both length and order (thermo-nuclear review I3: this used to be a
    // production `assert_eq!`/`debug_assert!` pair inside `check` itself;
    // it belongs here instead).
    let v = check(&[], &[], &spec(TrajectoryKind::Main, true));
    assert_eq!(v.properties.len(), PROPERTY_NAMES.len());
    assert!(v
        .properties
        .iter()
        .zip(PROPERTY_NAMES.iter())
        .all(|(p, n)| p.name == *n));
}
