//! Phase 2 (thermo-nuclear review C2): parse `--trace` into trace rows and
//! reduce each to a [`FrameLabel`], rejecting duplicate `capture_id`s and
//! any label the checker cannot make sense of.

use scorer_dsl::trajectory::{validate_label, FrameLabel};

use super::artifacts::{parse_jsonl, TraceRow};
use super::cli::TrajevalError;
use super::Result;

pub(crate) fn parse_labels(trace_bytes: &[u8]) -> Result<(Vec<TraceRow>, Vec<FrameLabel>)> {
    let inp = |m: String| TrajevalError::Input(m);

    let trace_rows: Vec<TraceRow> = parse_jsonl("--trace", trace_bytes)?;
    let mut labels: Vec<FrameLabel> = Vec::with_capacity(trace_rows.len());
    let mut seen_trace_ids: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for (i, r) in trace_rows.iter().enumerate() {
        if !seen_trace_ids.insert(r.capture_id.as_str()) {
            return Err(inp(format!("--trace line {}: duplicate capture_id", i + 1)));
        }
        let l = FrameLabel {
            capture_id: r.capture_id.clone(),
            frame_index: r.frame_index,
            active_stages: r.active_stages.clone(),
            expected_highest_stage: r.expected_highest_stage.clone(),
            prune: r.prune,
            goal: r.goal,
            first_boss_coverage: r.first_boss_coverage,
        };
        validate_label(&l).map_err(|e| inp(format!("--trace: {e}")))?;
        labels.push(l);
    }
    Ok((trace_rows, labels))
}
