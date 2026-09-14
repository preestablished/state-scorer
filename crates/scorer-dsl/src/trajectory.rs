//! Trajectory checker: turns (per-frame labels, per-frame evaluations) into
//! named property verdicts for the Phase 4 gate-3 "labeled trajectory" run
//! (plan interim-goal-score-shaping-validation, WP2; decisions K3/K4).
//!
//! Pure: no I/O, no bytes, no paths. Inputs are names, booleans and scores
//! only, so every output of this module is safe to print or commit. The
//! same checker serves the in-process CI engine and the live-service
//! (`trajeval --engine grpc`) evidence run, so the two cannot drift.
//!
//! Label semantics follow the reference-workload trace emitter
//! (`refwork-verify trace`, `TraceRow`): `active_stages` = stages whose
//! `when` predicate holds, in artifact order; `expected_highest_stage` =
//! the last of those, or the literal `"root"` when none holds.

use std::collections::BTreeSet;

use crate::{CompiledScoringProgram, Evaluation};

/// Sentinel the trace emitter writes when no stage holds.
pub const ROOT: &str = "root";

/// Which expectation set applies (decision K3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrajectoryKind {
    /// The hand-played first-boss trajectory: no game over, so scores are
    /// checked on EVERY consecutive frame pair (in-level deaths may be
    /// labeled `prune` — the score does not reset on a checkpoint respawn)
    /// and `goal` is expected exactly where labeled.
    Main,
    /// A negative (death / timer) sibling: scores are checked only on
    /// alive-to-alive pairs (post-game-over frames regress by design —
    /// the scorer holds no trajectory memory), and `goal` must never be
    /// labeled.
    Sibling,
}

/// One trace row (owned shape: reference-workload `TraceRow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameLabel {
    pub capture_id: String,
    pub frame_index: u64,
    pub active_stages: Vec<String>,
    /// Literal `"root"` when no stage holds; any other sentinel is a
    /// parse error (see [`validate_label`]).
    pub expected_highest_stage: String,
    pub prune: bool,
    pub goal: bool,
    pub first_boss_coverage: bool,
}

/// One `Evaluation` (or `ScoreResult`), reduced to what the checker reads.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameEval {
    pub capture_id: String,
    pub frame_index: u64,
    /// Σ value of held components named in `stage_names` (shaping excluded).
    pub stage_score: f64,
    /// `progress_score` as returned: stages + shaping. The only place a
    /// shaping-based score term (e.g. `score_progress_*`) is visible.
    pub progress_score: f64,
    /// Σ value of non-stage components (penalties are always 0).
    pub shaping_score: f64,
    /// Held stages, artifact order.
    pub held_stages: Vec<String>,
    /// Highest held stage whose name is not a ladder rung; `None` ⇒ root.
    pub highest_milestone: Option<String>,
    pub prune: bool,
    pub goal_hit: bool,
    /// Per-item error kind (never a decoded value), e.g. `DECODE_FAILED`.
    pub item_error: Option<String>,
}

impl FrameEval {
    /// Reduce a component breakdown (name, value, unlocked) — the shape both
    /// `Evaluation.components` and `ScoreResult.component_breakdown` share.
    /// `stage_names` is the program's artifact-order stage list; names
    /// starting with `ladder_prefix` are rungs, excluded from
    /// `highest_milestone`.
    #[allow(clippy::too_many_arguments)]
    pub fn from_components<'a>(
        capture_id: impl Into<String>,
        frame_index: u64,
        stage_names: &[String],
        components: impl IntoIterator<Item = (&'a str, f64, bool)>,
        progress_score: f64,
        prune: bool,
        goal_hit: bool,
        ladder_prefix: Option<&str>,
    ) -> FrameEval {
        let mut stage_score = 0.0;
        let mut shaping_score = 0.0;
        let mut held: Vec<String> = Vec::new();
        for (name, value, unlocked) in components {
            if stage_names.iter().any(|s| s == name) {
                if unlocked {
                    stage_score += value;
                    held.push(name.to_string());
                }
            } else {
                shaping_score += value;
            }
        }
        let highest_milestone = held.iter().rfind(|n| !is_rung(n, ladder_prefix)).cloned();
        FrameEval {
            capture_id: capture_id.into(),
            frame_index,
            stage_score,
            progress_score,
            shaping_score,
            held_stages: held,
            highest_milestone,
            prune,
            goal_hit,
            item_error: None,
        }
    }

    /// Reduce an in-process `Evaluation`.
    pub fn from_evaluation(
        capture_id: impl Into<String>,
        frame_index: u64,
        program: &CompiledScoringProgram,
        eval: &Evaluation,
        ladder_prefix: Option<&str>,
    ) -> FrameEval {
        let stage_names = program.stage_names();
        FrameEval::from_components(
            capture_id,
            frame_index,
            &stage_names,
            eval.components
                .iter()
                .map(|c| (c.name.as_str(), c.value, c.unlocked)),
            eval.progress_score,
            eval.prune,
            eval.goal_hit,
            ladder_prefix,
        )
    }

    /// An item that errored (decode failure); scores are meaningless.
    pub fn errored(capture_id: impl Into<String>, frame_index: u64, kind: String) -> FrameEval {
        FrameEval {
            capture_id: capture_id.into(),
            frame_index,
            stage_score: 0.0,
            progress_score: 0.0,
            shaping_score: 0.0,
            held_stages: Vec::new(),
            highest_milestone: None,
            prune: false,
            goal_hit: false,
            item_error: Some(kind),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckSpec {
    pub kind: TrajectoryKind,
    /// Stage-name prefix of ladder rungs (decision K1 primary), excluded
    /// from milestone comparisons on BOTH the label and the eval side.
    pub ladder_prefix: Option<String>,
    /// Whether the program has any shaping component; when false the
    /// shaping-distinct-values sub-check records `no_shaping` and passes.
    pub has_shaping: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropertyResult {
    /// Stable name used in evidence files.
    pub name: &'static str,
    pub pass: bool,
    pub violations: usize,
    /// First violation: (frame_index, reason). Names/scores only.
    pub first: Option<(u64, String)>,
    /// Informational detail (counts, `no_shaping`, …).
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub properties: Vec<PropertyResult>,
    /// Conjunction of every property.
    pub pass: bool,
}

impl Verdict {
    pub fn property(&self, name: &str) -> Option<&PropertyResult> {
        self.properties.iter().find(|p| p.name == name)
    }
}

/// Property names, in evidence order.
pub const PROPERTY_NAMES: [&str; 10] = [
    "join_complete",
    "no_item_errors",
    "stage_monotone",
    "progress_monotone_over_alive",
    "strict_increase_at_transition",
    "active_stages_match",
    "highest_milestone_match",
    "first_boss_coverage_match",
    "prune_iff_label",
    "goal_iff_label",
];

/// Reject sentinels other than `"root"` for "no stage holds" (the trace
/// emitter writes only `"root"`; `""` / `"none"` mean a wrong artifact).
pub fn validate_label(label: &FrameLabel) -> Result<(), String> {
    let s = label.expected_highest_stage.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("null") {
        return Err(format!(
            "capture {:?} (frame {}): field expected_highest_stage is {:?}; the only no-stage sentinel is \"root\"",
            label.capture_id, label.frame_index, label.expected_highest_stage
        ));
    }
    Ok(())
}

fn is_rung(name: &str, prefix: Option<&str>) -> bool {
    match prefix {
        Some(p) if !p.is_empty() => name.starts_with(p),
        _ => false,
    }
}

/// The label side of `highest_milestone_match`: the emitter's
/// `expected_highest_stage` may name a ladder rung; normalize it to the
/// highest non-rung active stage (or root), exactly as the eval side does.
fn label_highest_milestone(label: &FrameLabel, prefix: Option<&str>) -> String {
    if label.expected_highest_stage == ROOT || !is_rung(&label.expected_highest_stage, prefix) {
        return label.expected_highest_stage.clone();
    }
    label
        .active_stages
        .iter()
        .rfind(|n| !is_rung(n, prefix))
        .cloned()
        .unwrap_or_else(|| ROOT.to_string())
}

struct Acc {
    name: &'static str,
    violations: usize,
    first: Option<(u64, String)>,
    detail: Option<String>,
}

impl Acc {
    fn new(name: &'static str) -> Acc {
        Acc {
            name,
            violations: 0,
            first: None,
            detail: None,
        }
    }
    fn violate(&mut self, frame: u64, reason: impl FnOnce() -> String) {
        self.violations += 1;
        if self.first.is_none() {
            self.first = Some((frame, reason()));
        }
    }
    fn finish(self) -> PropertyResult {
        PropertyResult {
            name: self.name,
            pass: self.violations == 0,
            violations: self.violations,
            first: self.first,
            detail: self.detail,
        }
    }
}

/// Run every property over the joined (label, eval) sequence.
///
/// `labels` and `evals` are expected in the same order (the evaluator
/// joins them on `capture_id`); `join_complete` reports any disagreement
/// and the remaining properties run over the common prefix.
pub fn check(labels: &[FrameLabel], evals: &[FrameEval], spec: &CheckSpec) -> Verdict {
    let prefix = spec.ladder_prefix.as_deref();
    let n = labels.len().min(evals.len());

    // -- join_complete -------------------------------------------------------
    let mut join = Acc::new("join_complete");
    if labels.len() != evals.len() {
        join.violate(0, || {
            format!(
                "{} labeled frames but {} evaluations",
                labels.len(),
                evals.len()
            )
        });
    }
    for i in 0..n {
        let (l, e) = (&labels[i], &evals[i]);
        if l.capture_id != e.capture_id {
            join.violate(l.frame_index, || {
                format!(
                    "capture_id order differs at position {i}: label {:?} vs eval {:?}",
                    l.capture_id, e.capture_id
                )
            });
        } else if l.frame_index != e.frame_index {
            join.violate(l.frame_index, || {
                format!(
                    "capture {:?}: frame_index {} in labels vs {} in evaluations",
                    l.capture_id, l.frame_index, e.frame_index
                )
            });
        }
        if i > 0 && labels[i - 1].frame_index >= l.frame_index {
            join.violate(l.frame_index, || {
                format!(
                    "frame_index not strictly increasing: {} then {}",
                    labels[i - 1].frame_index,
                    l.frame_index
                )
            });
        }
    }
    join.detail = Some(format!("frames: {n}"));

    // -- no_item_errors --------------------------------------------------------
    let mut errs = Acc::new("no_item_errors");
    for e in &evals[..n] {
        if let Some(kind) = &e.item_error {
            errs.violate(e.frame_index, || {
                format!("capture {:?}: {kind}", e.capture_id)
            });
        }
    }

    // A pair is "checked" for score monotonicity when both frames scored
    // and, on a sibling, both are labeled alive (decision K3).
    let checked_pair = |i: usize| -> bool {
        let (l0, l1) = (&labels[i], &labels[i + 1]);
        let (e0, e1) = (&evals[i], &evals[i + 1]);
        if e0.item_error.is_some() || e1.item_error.is_some() {
            return false;
        }
        match spec.kind {
            TrajectoryKind::Main => true,
            TrajectoryKind::Sibling => !l0.prune && !l1.prune,
        }
    };

    // -- stage_monotone -------------------------------------------------------
    let mut stage_mono = Acc::new("stage_monotone");
    let mut checked_pairs = 0usize;
    for i in 0..n.saturating_sub(1) {
        if !checked_pair(i) {
            continue;
        }
        checked_pairs += 1;
        let (e0, e1) = (&evals[i], &evals[i + 1]);
        if e1.stage_score < e0.stage_score {
            stage_mono.violate(e1.frame_index, || {
                format!(
                    "stage_score {} -> {} (frames {} -> {})",
                    e0.stage_score, e1.stage_score, e0.frame_index, e1.frame_index
                )
            });
        }
    }
    stage_mono.detail = Some(format!("checked_pairs: {checked_pairs}"));

    // -- progress_monotone_over_alive ----------------------------------------
    let mut prog_mono = Acc::new("progress_monotone_over_alive");
    for i in 0..n.saturating_sub(1) {
        if !checked_pair(i) {
            continue;
        }
        let (e0, e1) = (&evals[i], &evals[i + 1]);
        if e1.progress_score < e0.progress_score {
            prog_mono.violate(e1.frame_index, || {
                format!(
                    "progress_score {} -> {} (frames {} -> {})",
                    e0.progress_score, e1.progress_score, e0.frame_index, e1.frame_index
                )
            });
        }
    }
    let scored: Vec<&FrameEval> = evals[..n]
        .iter()
        .filter(|e| e.item_error.is_none())
        .collect();
    let mut prog_detail: Vec<String> = Vec::new();
    if spec.kind == TrajectoryKind::Main {
        if let (Some(first), Some(last)) = (scored.first(), scored.last()) {
            if scored.len() >= 2 && last.progress_score <= first.progress_score {
                prog_mono.violate(last.frame_index, || {
                    format!(
                        "progress_score at the last frame ({}) is not above the first frame ({})",
                        last.progress_score, first.progress_score
                    )
                });
            }
            prog_detail.push(format!(
                "first_progress: {}, last_progress: {}",
                first.progress_score, last.progress_score
            ));
        }
        if spec.has_shaping {
            let distinct: BTreeSet<u64> =
                scored.iter().map(|e| e.shaping_score.to_bits()).collect();
            prog_detail.push(format!("shaping_distinct_values: {}", distinct.len()));
            if scored.len() >= 2 && distinct.len() < 2 {
                let f = scored.last().map(|e| e.frame_index).unwrap_or(0);
                prog_mono.violate(f, || {
                    "shaping_score never changes across the trajectory (score term not exercised)"
                        .to_string()
                });
            }
        } else {
            prog_detail.push("no_shaping".to_string());
        }
    } else {
        prog_detail.push(format!("checked_pairs: {checked_pairs}"));
    }
    prog_mono.detail = Some(prog_detail.join(", "));

    // -- strict_increase_at_transition ---------------------------------------
    // Any change of the label's highest stage to a non-root name must come
    // with a strictly higher stage score, on both kinds. Assumption: latches
    // only clear all at once (game over ⇒ `root`, which is exempt); a
    // partial clear landing on a lower non-root name would be reported here
    // as a violation, which is the conservative outcome.
    let mut strict = Acc::new("strict_increase_at_transition");
    let mut transitions = 0usize;
    for i in 0..n.saturating_sub(1) {
        let (l0, l1) = (&labels[i], &labels[i + 1]);
        let (e0, e1) = (&evals[i], &evals[i + 1]);
        if l1.expected_highest_stage == l0.expected_highest_stage
            || l1.expected_highest_stage == ROOT
        {
            continue;
        }
        if e0.item_error.is_some() || e1.item_error.is_some() {
            continue;
        }
        transitions += 1;
        if e1.stage_score <= e0.stage_score {
            strict.violate(e1.frame_index, || {
                format!(
                    "label transition {:?} -> {:?} but stage_score {} -> {}",
                    l0.expected_highest_stage,
                    l1.expected_highest_stage,
                    e0.stage_score,
                    e1.stage_score
                )
            });
        }
    }
    strict.detail = Some(format!("transitions: {transitions}"));

    // -- active_stages_match --------------------------------------------------
    let mut active = Acc::new("active_stages_match");
    for i in 0..n {
        let (l, e) = (&labels[i], &evals[i]);
        if e.item_error.is_some() {
            continue;
        }
        let ls: BTreeSet<&str> = l
            .active_stages
            .iter()
            .map(String::as_str)
            .filter(|s| !is_rung(s, prefix))
            .collect();
        let es: BTreeSet<&str> = e
            .held_stages
            .iter()
            .map(String::as_str)
            .filter(|s| !is_rung(s, prefix))
            .collect();
        if ls != es {
            active.violate(l.frame_index, || format!("label {:?} vs held {:?}", ls, es));
        }
    }

    // -- highest_milestone_match ---------------------------------------------
    let mut highest = Acc::new("highest_milestone_match");
    for i in 0..n {
        let (l, e) = (&labels[i], &evals[i]);
        if e.item_error.is_some() {
            continue;
        }
        let want = label_highest_milestone(l, prefix);
        let got = e.highest_milestone.as_deref().unwrap_or(ROOT);
        if want != got {
            highest.violate(l.frame_index, || format!("label {want:?} vs eval {got:?}"));
        }
    }

    // -- first_boss_coverage_match -------------------------------------------
    let mut fbc = Acc::new("first_boss_coverage_match");
    let mut covered = 0usize;
    for i in 0..n {
        let (l, e) = (&labels[i], &evals[i]);
        if e.item_error.is_some() {
            continue;
        }
        let held = e.held_stages.iter().any(|s| s == "first_boss");
        if held {
            covered += 1;
        }
        if l.first_boss_coverage != held {
            fbc.violate(l.frame_index, || {
                format!(
                    "label first_boss_coverage {} vs first_boss held {}",
                    l.first_boss_coverage, held
                )
            });
        }
    }
    fbc.detail = Some(format!("frames_with_first_boss: {covered}"));

    // -- prune_iff_label -------------------------------------------------------
    let mut prune = Acc::new("prune_iff_label");
    let mut prune_labels = 0usize;
    for i in 0..n {
        let (l, e) = (&labels[i], &evals[i]);
        if l.prune {
            prune_labels += 1;
        }
        if e.item_error.is_some() {
            continue;
        }
        if l.prune != e.prune {
            prune.violate(l.frame_index, || {
                format!("label prune {} vs eval prune {}", l.prune, e.prune)
            });
        }
    }
    prune.detail = Some(format!("prune_labels: {prune_labels}"));

    // -- goal_iff_label ---------------------------------------------------------
    let mut goal = Acc::new("goal_iff_label");
    let mut goal_labels = 0usize;
    for i in 0..n {
        let (l, e) = (&labels[i], &evals[i]);
        if l.goal {
            goal_labels += 1;
            if spec.kind == TrajectoryKind::Sibling {
                goal.violate(l.frame_index, || {
                    "sibling_has_goal_label: a negative trajectory must never label goal"
                        .to_string()
                });
                continue;
            }
        }
        if e.item_error.is_some() {
            continue;
        }
        if l.goal != e.goal_hit {
            goal.violate(l.frame_index, || {
                format!("label goal {} vs eval goal_hit {}", l.goal, e.goal_hit)
            });
        }
    }
    goal.detail = Some(format!("goal_labels: {goal_labels}"));

    let properties = vec![
        join.finish(),
        errs.finish(),
        stage_mono.finish(),
        prog_mono.finish(),
        strict.finish(),
        active.finish(),
        highest.finish(),
        fbc.finish(),
        prune.finish(),
        goal.finish(),
    ];
    debug_assert!(properties
        .iter()
        .zip(PROPERTY_NAMES.iter())
        .all(|(p, n)| p.name == *n));
    let pass = properties.iter().all(|p| p.pass);
    Verdict { properties, pass }
}
