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

/// Per-frame scalars/identity for [`FrameEval::from_components`], grouped so
/// the constructor takes one borrow instead of five positional parameters
/// (thermo-nuclear review I4).
pub struct FrameFacts {
    pub capture_id: String,
    pub frame_index: u64,
    pub progress_score: f64,
    pub prune: bool,
    pub goal_hit: bool,
}

impl FrameEval {
    /// Reduce a component breakdown (name, value, unlocked) — the shape both
    /// `Evaluation.components` and `ScoreResult.component_breakdown` share.
    /// `stage_names` is the program's artifact-order stage list; names
    /// starting with `ladder_prefix` are rungs, excluded from
    /// `highest_milestone`.
    ///
    /// Callers must ensure component names are distinct; `trajeval::run`
    /// enforces this at load (over `program.component_names()`, which is
    /// exactly stages + shaping + penalties), so this pure reduction does
    /// not re-check it.
    pub fn from_components<'a>(
        facts: FrameFacts,
        stage_names: &[String],
        components: impl IntoIterator<Item = (&'a str, f64, bool)>,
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
        // `held` is pushed in component-iteration order, which is only
        // "artifact order" because `evaluate` and `ScoreBatch` both happen
        // to preserve it (program.rs, service.rs). Sort defensively so
        // `highest_milestone` does not depend on that being true forever.
        held.sort_by_key(|n| {
            stage_names
                .iter()
                .position(|s| s == n)
                .unwrap_or(usize::MAX)
        });
        let highest_milestone = held.iter().rfind(|n| !is_rung(n, ladder_prefix)).cloned();
        FrameEval {
            capture_id: facts.capture_id,
            frame_index: facts.frame_index,
            stage_score,
            progress_score: facts.progress_score,
            shaping_score,
            held_stages: held,
            highest_milestone,
            prune: facts.prune,
            goal_hit: facts.goal_hit,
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
            FrameFacts {
                capture_id: capture_id.into(),
                frame_index,
                progress_score: eval.progress_score,
                prune: eval.prune,
                goal_hit: eval.goal_hit,
            },
            &stage_names,
            eval.components
                .iter()
                .map(|c| (c.name.as_str(), c.value, c.unlocked)),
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
    /// The compiled program's stage names, artifact order. Only used to
    /// detect a misconfigured `coverage_stage` (below); not consulted by
    /// any other property.
    pub stage_names: Vec<String>,
    /// Stage whose held-ness `first_boss_coverage_match` labels against
    /// `FrameLabel::first_boss_coverage` (default "first_boss").
    pub coverage_stage: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropertyResult {
    /// Stable name used in evidence files.
    pub name: &'static str,
    pub pass: bool,
    pub violations: usize,
    /// First violation: (frame_index, reason). Names/scores only.
    pub first: Option<(u64, String)>,
    /// Informational counts, stable keys, insertion order (e.g.
    /// `checked_pairs`, `prune_labels`, `shaping_distinct_values`). Numeric
    /// by construction, so this field cannot carry a name or a decoded
    /// value (thermo-nuclear review I6).
    pub counts: Vec<(&'static str, i64)>,
    /// Non-numeric state flags, from a closed set (e.g. `no_shaping`).
    pub notes: Vec<&'static str>,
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
    if s != ROOT && !label.active_stages.iter().any(|a| a == s) {
        return Err(format!(
            "capture {:?} (frame {}): expected_highest_stage {:?} is not in active_stages {:?}",
            label.capture_id, label.frame_index, label.expected_highest_stage, label.active_stages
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
    counts: Vec<(&'static str, i64)>,
    notes: Vec<&'static str>,
}

impl Acc {
    fn new(name: &'static str) -> Acc {
        Acc {
            name,
            violations: 0,
            first: None,
            counts: Vec::new(),
            notes: Vec::new(),
        }
    }
    fn violate(&mut self, frame: u64, reason: impl FnOnce() -> String) {
        self.violations += 1;
        if self.first.is_none() {
            self.first = Some((frame, reason()));
        }
    }
    /// Record one informational count, in insertion order (rendered by
    /// `trajeval::summary` in the same order).
    fn count(&mut self, key: &'static str, value: i64) {
        self.counts.push((key, value));
    }
    /// Record one non-numeric state flag (e.g. `no_shaping`).
    fn note(&mut self, note: &'static str) {
        self.notes.push(note);
    }
    fn finish(self) -> PropertyResult {
        PropertyResult {
            name: self.name,
            pass: self.violations == 0,
            violations: self.violations,
            first: self.first,
            counts: self.counts,
            notes: self.notes,
        }
    }
}

/// The common (labels, evals, spec) view every property reads.
struct Joined<'a> {
    labels: &'a [FrameLabel],
    evals: &'a [FrameEval],
    n: usize,
    prefix: Option<&'a str>,
    spec: &'a CheckSpec,
}

impl<'a> Joined<'a> {
    fn new(labels: &'a [FrameLabel], evals: &'a [FrameEval], spec: &'a CheckSpec) -> Joined<'a> {
        Joined {
            labels,
            evals,
            n: labels.len().min(evals.len()),
            prefix: spec.ladder_prefix.as_deref(),
            spec,
        }
    }

    /// A pair `(i, i+1)` is "checked" for score monotonicity when both
    /// frames scored and, on a sibling, both are labeled alive (K3).
    fn checked_pair(&self, i: usize) -> bool {
        let (l0, l1) = (&self.labels[i], &self.labels[i + 1]);
        let (e0, e1) = (&self.evals[i], &self.evals[i + 1]);
        if e0.item_error.is_some() || e1.item_error.is_some() {
            return false;
        }
        match self.spec.kind {
            TrajectoryKind::Main => true,
            TrajectoryKind::Sibling => !l0.prune && !l1.prune,
        }
    }

    /// Frames the engine actually scored (no item error), over the common
    /// prefix `0..n`.
    fn scored(&self) -> impl Iterator<Item = &'a FrameEval> {
        self.evals[..self.n]
            .iter()
            .filter(|e| e.item_error.is_none())
    }
}

// ---------------------------------------------------------------------------
// Properties (one free function each, over the shared `Joined` view)
// ---------------------------------------------------------------------------

fn join_complete(j: &Joined<'_>) -> PropertyResult {
    let (labels, evals, n) = (j.labels, j.evals, j.n);
    let mut acc = Acc::new("join_complete");
    if labels.len() != evals.len() {
        // A real frame index (the first labeled one) rather than a literal
        // `0`, which is a valid frame index in most traces and would read
        // as "the trouble is at frame 0" for a whole-file condition.
        let at = labels.first().map(|l| l.frame_index).unwrap_or(0);
        acc.violate(at, || {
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
            acc.violate(l.frame_index, || {
                format!(
                    "capture_id order differs at position {i}: label {:?} vs eval {:?}",
                    l.capture_id, e.capture_id
                )
            });
        } else if l.frame_index != e.frame_index {
            acc.violate(l.frame_index, || {
                format!(
                    "capture {:?}: frame_index {} in labels vs {} in evaluations",
                    l.capture_id, l.frame_index, e.frame_index
                )
            });
        }
        if i > 0 && labels[i - 1].frame_index >= l.frame_index {
            acc.violate(l.frame_index, || {
                format!(
                    "frame_index not strictly increasing: {} then {}",
                    labels[i - 1].frame_index,
                    l.frame_index
                )
            });
        }
    }
    acc.count("frames", n as i64);
    acc.count("labels", labels.len() as i64);
    acc.count("evals", evals.len() as i64);
    if n == 0 {
        acc.violate(0, || "no (label, evaluation) pairs to check".to_string());
    }
    acc.finish()
}

fn no_item_errors(j: &Joined<'_>) -> PropertyResult {
    let mut acc = Acc::new("no_item_errors");
    for e in &j.evals[..j.n] {
        if let Some(kind) = &e.item_error {
            // Report the frame index only: `capture_id` is input-derived
            // data and `kind` must already be a bare kind (never a decoded
            // value or feature name) since this reason lands in the
            // committed evidence file's `first_reason`.
            acc.violate(e.frame_index, || kind.clone());
        }
    }
    acc.finish()
}

/// One monotonicity property (replaces two copy-pasted loops, thermo-nuclear
/// review I3): scans every `checked_pair`, comparing `get(eval)` frame to
/// frame. Returns the accumulator (not yet `finish`ed) so
/// `progress_monotone_over_alive` can add its main-only checks before
/// finishing, plus the number of checked pairs.
fn monotone(
    j: &Joined<'_>,
    name: &'static str,
    field: &'static str,
    get: fn(&FrameEval) -> f64,
) -> (Acc, usize) {
    let mut acc = Acc::new(name);
    let mut checked_pairs = 0usize;
    for i in 0..j.n.saturating_sub(1) {
        if !j.checked_pair(i) {
            continue;
        }
        checked_pairs += 1;
        let (e0, e1) = (&j.evals[i], &j.evals[i + 1]);
        let (v0, v1) = (get(e0), get(e1));
        if v1 < v0 {
            let (f0, f1) = (e0.frame_index, e1.frame_index);
            acc.violate(e1.frame_index, || {
                format!("{field} {v0} -> {v1} (frames {f0} -> {f1})")
            });
        }
    }
    acc.count("checked_pairs", checked_pairs as i64);
    (acc, checked_pairs)
}

/// The MAIN-only extra checks on `progress_monotone_over_alive`: the score
/// must end above where it started, and (when the program has shaping) the
/// shaping term must actually move at least once.
fn main_only_progress_checks(j: &Joined<'_>, acc: &mut Acc) {
    if j.spec.kind != TrajectoryKind::Main {
        return;
    }
    let scored: Vec<&FrameEval> = j.scored().collect();
    if let (Some(first), Some(last)) = (scored.first(), scored.last()) {
        if scored.len() >= 2 && last.progress_score <= first.progress_score {
            let (fp, lp) = (first.progress_score, last.progress_score);
            acc.violate(last.frame_index, || {
                format!(
                    "progress_score at the last frame ({lp}) is not above the first frame ({fp})"
                )
            });
        }
        acc.count("first_progress", first.progress_score as i64);
        acc.count("last_progress", last.progress_score as i64);
    }
    if j.spec.has_shaping {
        // Normalise -0.0 to 0.0 first: `to_bits()` would otherwise count
        // them as two distinct values, letting a numerically constant
        // shaping term look exercised.
        let key = |v: f64| (if v == 0.0 { 0.0f64 } else { v }).to_bits();
        let distinct: BTreeSet<u64> = scored.iter().map(|e| key(e.shaping_score)).collect();
        acc.count("shaping_distinct_values", distinct.len() as i64);
        if scored.len() >= 2 && distinct.len() < 2 {
            let f = scored[scored.len() - 1].frame_index;
            acc.violate(f, || {
                "shaping_score never changes across the trajectory (score term not exercised)"
                    .to_string()
            });
        }
    } else {
        acc.note("no_shaping");
    }
}

/// Any stage that newly becomes active (a set difference on
/// `active_stages`, rungs excluded) must come with a strictly higher
/// stage score, on both kinds. Driven off the SET of newly-active stages
/// rather than a change in `expected_highest_stage`: keying off the
/// highest label alone misses a stage that unlocks while a later-ordered
/// stage already holds (its unlock never changes the "highest" field, so
/// it would otherwise go unchecked).
fn strict_increase_at_transition(j: &Joined<'_>) -> PropertyResult {
    let mut acc = Acc::new("strict_increase_at_transition");
    let mut transitions = 0usize;
    for i in 0..j.n.saturating_sub(1) {
        let (l0, l1) = (&j.labels[i], &j.labels[i + 1]);
        let (e0, e1) = (&j.evals[i], &j.evals[i + 1]);
        if e0.item_error.is_some() || e1.item_error.is_some() {
            continue;
        }
        let a0: BTreeSet<&str> = l0.active_stages.iter().map(String::as_str).collect();
        let a1: BTreeSet<&str> = l1.active_stages.iter().map(String::as_str).collect();
        let newly: Vec<&str> = a1
            .difference(&a0)
            .copied()
            .filter(|s| !is_rung(s, j.prefix))
            .collect();
        if newly.is_empty() {
            continue;
        }
        transitions += 1;
        if e1.stage_score <= e0.stage_score {
            acc.violate(e1.frame_index, || {
                format!(
                    "stages {newly:?} newly active but stage_score {} -> {}",
                    e0.stage_score, e1.stage_score
                )
            });
        }
    }
    acc.count("transitions", transitions as i64);
    acc.finish()
}

fn active_stages_match(j: &Joined<'_>) -> PropertyResult {
    let mut acc = Acc::new("active_stages_match");
    let mut frames_with_stage = 0usize;
    for i in 0..j.n {
        let (l, e) = (&j.labels[i], &j.evals[i]);
        if e.item_error.is_some() {
            continue;
        }
        // Ordered comparison (not a set): the module header pins the
        // emitter's convention ("in artifact order"), so a label that
        // violates it fails HERE with a localised message instead of
        // failing `highest_milestone_match` with an opaque one.
        let ls: Vec<&str> = l
            .active_stages
            .iter()
            .map(String::as_str)
            .filter(|s| !is_rung(s, j.prefix))
            .collect();
        let es: Vec<&str> = e
            .held_stages
            .iter()
            .map(String::as_str)
            .filter(|s| !is_rung(s, j.prefix))
            .collect();
        if !es.is_empty() {
            frames_with_stage += 1;
        }
        if ls != es {
            acc.violate(l.frame_index, || format!("label {:?} vs held {:?}", ls, es));
        }
    }
    acc.count("frames_with_any_stage", frames_with_stage as i64);
    acc.finish()
}

fn highest_milestone_match(j: &Joined<'_>) -> PropertyResult {
    let mut acc = Acc::new("highest_milestone_match");
    for i in 0..j.n {
        let (l, e) = (&j.labels[i], &j.evals[i]);
        if e.item_error.is_some() {
            continue;
        }
        let want = label_highest_milestone(l, j.prefix);
        let got = e.highest_milestone.as_deref().unwrap_or(ROOT);
        if want != got {
            acc.violate(l.frame_index, || format!("label {want:?} vs eval {got:?}"));
        }
    }
    acc.finish()
}

fn first_boss_coverage_match(j: &Joined<'_>) -> PropertyResult {
    let mut acc = Acc::new("first_boss_coverage_match");
    let mut covered = 0usize;
    if !j
        .spec
        .stage_names
        .iter()
        .any(|s| s == &j.spec.coverage_stage)
    {
        // A misconfigured coverage_stage is an input error, not a scorer
        // disagreement: report it once, at frame 0, rather than letting
        // every frame silently compare against `false`.
        acc.violate(0, || {
            format!(
                "coverage_stage {:?} is not one of stage_names {:?}",
                j.spec.coverage_stage, j.spec.stage_names
            )
        });
    }
    for i in 0..j.n {
        let (l, e) = (&j.labels[i], &j.evals[i]);
        if e.item_error.is_some() {
            continue;
        }
        let held = e
            .held_stages
            .iter()
            .any(|s| s == j.spec.coverage_stage.as_str());
        if held {
            covered += 1;
        }
        if l.first_boss_coverage != held {
            acc.violate(l.frame_index, || {
                format!(
                    "label first_boss_coverage {} vs {} held {}",
                    l.first_boss_coverage, j.spec.coverage_stage, held
                )
            });
        }
    }
    acc.count("frames_with_first_boss", covered as i64);
    acc.finish()
}

// Counting convention (kept consistent between `prune_iff_label` and
// `goal_iff_label`): label-derived counts (`prune_labels`, `goal_labels`)
// are counted unconditionally; eval-derived counts (`covered` above,
// `frames_with_any_stage`) are counted only on scored frames (after the
// `item_error` guard) — so the two kinds of count are never silently
// comparable across a run with item errors. Both properties keep their own
// unfiltered loop rather than sharing `Joined::scored`, since their
// label-side counts must run before that guard.

fn prune_iff_label(j: &Joined<'_>) -> PropertyResult {
    let mut acc = Acc::new("prune_iff_label");
    let mut prune_labels = 0usize;
    for i in 0..j.n {
        let (l, e) = (&j.labels[i], &j.evals[i]);
        if l.prune {
            prune_labels += 1;
        }
        if e.item_error.is_some() {
            continue;
        }
        if l.prune != e.prune {
            acc.violate(l.frame_index, || {
                format!("label prune {} vs eval prune {}", l.prune, e.prune)
            });
        }
    }
    acc.count("prune_labels", prune_labels as i64);
    acc.finish()
}

fn goal_iff_label(j: &Joined<'_>) -> PropertyResult {
    let mut acc = Acc::new("goal_iff_label");
    let mut goal_labels = 0usize;
    for i in 0..j.n {
        let (l, e) = (&j.labels[i], &j.evals[i]);
        if l.goal {
            goal_labels += 1;
            if j.spec.kind == TrajectoryKind::Sibling {
                acc.violate(l.frame_index, || {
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
            acc.violate(l.frame_index, || {
                format!("label goal {} vs eval goal_hit {}", l.goal, e.goal_hit)
            });
        }
    }
    acc.count("goal_labels", goal_labels as i64);
    acc.finish()
}

/// Run every property over the joined (label, eval) sequence.
///
/// `labels` and `evals` are expected in the same order (the evaluator
/// joins them on `capture_id`); `join_complete` reports any disagreement
/// and the remaining properties run over the common prefix.
///
/// The order and count of `properties` always matches [`PROPERTY_NAMES`];
/// `crates/scorer-dsl/tests/trajectory_checker.rs` asserts this so the
/// contract is checked at test time, not by a production panic.
pub fn check(labels: &[FrameLabel], evals: &[FrameEval], spec: &CheckSpec) -> Verdict {
    let j = Joined::new(labels, evals, spec);
    let (stage_mono, _) = monotone(&j, "stage_monotone", "stage_score", |e| e.stage_score);
    let (mut prog_mono, _) = monotone(&j, "progress_monotone_over_alive", "progress_score", |e| {
        e.progress_score
    });
    main_only_progress_checks(&j, &mut prog_mono);
    let properties = vec![
        join_complete(&j),
        no_item_errors(&j),
        stage_mono.finish(),
        prog_mono.finish(),
        strict_increase_at_transition(&j),
        active_stages_match(&j),
        highest_milestone_match(&j),
        first_boss_coverage_match(&j),
        prune_iff_label(&j),
        goal_iff_label(&j),
    ];
    let pass = properties.iter().all(|p| p.pass);
    Verdict { properties, pass }
}
