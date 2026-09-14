//! Evidence assembly + writers, and the private per-frame report
//! (thermo-nuclear review C1/I1/I6).

use serde::Serialize;

use scorer_dsl::trajectory::{FrameEval, Verdict};

use super::cli::{Args, Engine, Kind, TrajevalError};
use super::engine::Evaluated;
use super::inputs::Inputs;
use super::Result;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct EvidenceProperty {
    pub name: String,
    pub pass: bool,
    pub violations: usize,
    pub first_frame: Option<u64>,
    pub first_reason: Option<String>,
    /// Informational counts, insertion order (mirrors
    /// `scorer_dsl::trajectory::PropertyResult::counts`; review I6).
    pub counts: Vec<(String, i64)>,
    /// Non-numeric state flags (e.g. `no_shaping`).
    pub notes: Vec<String>,
}

/// Redacted evidence (K5): hashes, build, engine, counts, names, verdicts.
/// No paths, no offsets, no decoded values.
///
/// `Serialize`-only (review I1): nothing in the repository deserializes
/// this type — the integration test reads it back as text — so the serde
/// back-compatibility layer that used to live here (an `alias`, five
/// `#[serde(default)]`s, and a `capture_count` field duplicating
/// `evaluated_frame_count`) served no code path and has been removed. The
/// three evidence files committed at `docs/evidence/exit-gate/` under the
/// prior (`schema_version: 1`) shape are untouched and are never re-parsed
/// by this tool.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Evidence {
    pub schema_version: u32,
    pub kind: String,
    pub scorer_build: String,
    pub engine: String,
    pub trajectory_kind: String,
    pub ladder_prefix: Option<String>,
    /// `raw` (artifacts verified by len + blake3) or `repacked` (K2 fallback).
    pub bytes_source: String,
    pub feature_map_hash: String,
    pub program_hash: String,
    /// The `blake3` field DECLARED inside layout.json. Cross-checked
    /// against every `--captures` row's `layout_hash`; never recomputed by
    /// this tool over `layout.ranges`.
    pub layout_hash_declared: String,
    /// blake3 of the layout.json file bytes.
    pub layout_file_hash: String,
    pub captures_hash: Option<String>,
    pub trace_hash: String,
    pub feature_bytes_len: u32,
    /// Frames actually scored by the engine.
    pub evaluated_frame_count: usize,
    /// Labeled frames in `--trace`, independent of how many were scored
    /// (`evaluated_frame_count` can be lower when a capture row is missing
    /// and neither artifact bytes nor a trace-row repack are available).
    pub labeled_frame_count: usize,
    pub stage_names: Vec<String>,
    /// Shaping component names, artifact order; empty ⇒ no shaping term.
    pub shaping_names: Vec<String>,
    /// How many `stage_names` start with `ladder_prefix` (0 ⇒ inert).
    pub ladder_rung_count: usize,
    pub map_warning_count: usize,
    pub program_warning_count: usize,
    pub properties: Vec<EvidenceProperty>,
    pub pass: bool,
}

/// Private per-frame report row (`--report-out`).
#[derive(Debug, Clone, Serialize)]
pub struct ReportRow {
    pub capture_id: String,
    pub frame_index: u64,
    pub stage_score: f64,
    pub progress_score: f64,
    pub shaping_score: f64,
    pub held_stages: Vec<String>,
    pub highest_milestone: Option<String>,
    pub prune: bool,
    pub goal_hit: bool,
    pub item_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub verdict: Verdict,
    pub evidence: Evidence,
    /// In-memory evaluations (for engine cross-checks in tests).
    pub evals: Vec<FrameEval>,
}

pub(crate) fn build(
    args: &Args,
    inputs: &Inputs,
    bytes_source: &str,
    labeled_frame_count: usize,
    ev: &Evaluated,
    prefix: Option<&str>,
    verdict: &Verdict,
) -> Evidence {
    let ladder_rung_count = ev
        .stage_names
        .iter()
        .filter(|n| prefix.is_some_and(|p| !p.is_empty() && n.starts_with(p)))
        .count();

    Evidence {
        schema_version: 2,
        kind: "trajeval-evidence".into(),
        scorer_build: crate::version_string(),
        engine: match args.engine {
            Engine::Inproc => "inproc".into(),
            Engine::Grpc => "grpc".into(),
        },
        trajectory_kind: match args.kind {
            Kind::Main => "main".into(),
            Kind::Sibling => "sibling".into(),
        },
        ladder_prefix: prefix.map(str::to_string),
        bytes_source: bytes_source.into(),
        feature_map_hash: inputs.map_hash.clone(),
        program_hash: inputs.program_hash.clone(),
        layout_hash_declared: inputs.layout.blake3.clone(),
        layout_file_hash: inputs.layout_file_hash.clone(),
        captures_hash: inputs.captures_hash.clone(),
        trace_hash: inputs.trace_hash.clone(),
        feature_bytes_len: inputs.expected_len,
        evaluated_frame_count: ev.evaluated_frame_count,
        labeled_frame_count,
        stage_names: ev.stage_names.clone(),
        shaping_names: inputs.shaping_names.clone(),
        ladder_rung_count,
        map_warning_count: ev.map_warning_count,
        program_warning_count: ev.program_warning_count,
        properties: verdict
            .properties
            .iter()
            .map(|p| EvidenceProperty {
                name: p.name.to_string(),
                pass: p.pass,
                violations: p.violations,
                first_frame: p.first.as_ref().map(|f| f.0),
                first_reason: p.first.as_ref().map(|f| f.1.clone()),
                counts: p.counts.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
                notes: p.notes.iter().map(|n| n.to_string()).collect(),
            })
            .collect(),
        pass: verdict.pass,
    }
}

pub(crate) fn write(args: &Args, evidence: &Evidence, evals: &[FrameEval]) -> Result<()> {
    let inp = |m: String| TrajevalError::Input(m);
    if let Some(p) = &args.evidence_out {
        let text = serde_json::to_string_pretty(evidence)
            .map_err(|e| inp(format!("serialize evidence: {e}")))?;
        std::fs::write(p, text + "\n")
            .map_err(|e| inp(format!("cannot write --evidence-out: {e}")))?;
    }
    if let Some(p) = &args.report_out {
        let mut out = String::new();
        for e in evals {
            let row = ReportRow {
                capture_id: e.capture_id.clone(),
                frame_index: e.frame_index,
                stage_score: e.stage_score,
                progress_score: e.progress_score,
                shaping_score: e.shaping_score,
                held_stages: e.held_stages.clone(),
                highest_milestone: e.highest_milestone.clone(),
                prune: e.prune,
                goal_hit: e.goal_hit,
                item_error: e.item_error.clone(),
            };
            out.push_str(&serde_json::to_string(&row).map_err(|e| inp(e.to_string()))?);
            out.push('\n');
        }
        std::fs::write(p, out).map_err(|e| inp(format!("cannot write --report-out: {e}")))?;
    }
    Ok(())
}

/// Human summary (names, counts, verdicts only — safe to print).
pub fn summary(evidence: &Evidence) -> String {
    let mut s = format!(
        "trajeval: build {} engine {} kind {} bytes {} captures {} stages {:?}\n",
        evidence.scorer_build,
        evidence.engine,
        evidence.trajectory_kind,
        evidence.bytes_source,
        evidence.evaluated_frame_count,
        evidence.stage_names
    );
    for p in &evidence.properties {
        let detail: String = p
            .counts
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .chain(p.notes.iter().cloned())
            .collect::<Vec<_>>()
            .join(", ");
        s.push_str(&format!(
            "  {:<32} {} violations={}{}{}\n",
            p.name,
            if p.pass { "PASS" } else { "FAIL" },
            p.violations,
            if detail.is_empty() {
                String::new()
            } else {
                format!(" [{detail}]")
            },
            match (&p.first_frame, &p.first_reason) {
                (Some(f), Some(r)) => format!(" first@{f}: {r}"),
                _ => String::new(),
            }
        ));
    }
    s.push_str(&format!(
        "  overall: {}\n",
        if evidence.pass { "PASS" } else { "FAIL" }
    ));
    s
}
