//! `trajeval` — trajectory evaluator (plan interim-goal-score-shaping-validation,
//! WP2; decisions K2/K4/K5).
//!
//! Loads a feature map + scoring program + `layout.json`, a capture index
//! (JSONL) with raw `feature_bytes` artifacts, and a labeled trace (JSONL,
//! reference-workload `TraceRow` shape); scores every labeled frame either
//! in-process or through a live `state-scorerd` (`ScoreBatch`, `SCORE_ONLY`);
//! and feeds the same pure checker (`scorer_dsl::trajectory::check`) either
//! way, so the CI run and the evidence run cannot drift.
//!
//! Redaction by construction (K5): the evidence file carries only blake3
//! hashes of the inputs, the build string, counts, names and pass/fail;
//! per-frame detail goes only to the optional private `--report-out`.
//! Error messages name the FLAG whose input failed, never its path.
//!
//! Split into a directory module (thermo-nuclear code quality review C1):
//! `cli` (flags/enums/error), `artifacts` (reference-workload document
//! shapes + IO/parsing/hash helpers), `inputs` (load + compile phase),
//! `labels` (trace-parsing phase), `bytes` (byte-resolution phase, review
//! I5), `engine` (in-process/gRPC evaluation, review I4), `evidence`
//! (assembly + writers, review I1/I6). `run` is a short assembly of those
//! phases (review C2) — every symbol `src/bin/trajeval.rs` and
//! `tests/trajeval.rs` import keeps its `trajeval::` path via the
//! re-exports below.

mod artifacts;
mod bytes;
mod cli;
mod engine;
mod evidence;
mod inputs;
mod labels;

use scorer_dsl::trajectory::{check, CheckSpec};

pub use cli::{Args, Engine, Kind, TrajevalError, MAX_CHUNK};
pub use evidence::{summary, Evidence, EvidenceProperty, Outcome, ReportRow};

pub(crate) use cli::Result;

/// Load, join, evaluate, check, and write evidence/report. `Err` ⇒ exit 2;
/// `Ok(outcome)` ⇒ exit 0 iff `outcome.verdict.pass`.
pub async fn run(args: &Args) -> Result<Outcome> {
    let prefix: Option<&str> = if args.ladder_prefix.is_empty() {
        None
    } else {
        Some(args.ladder_prefix.as_str())
    };
    // Computed once and reused both for `--experiment-id`'s default and for
    // every `client_batch_id` (grpc engine only): a per-process-unique
    // value so two concurrent runs against one `state-scorerd` (e.g.
    // main/death/timer in parallel) cannot clobber each other's registry
    // entry or dedup window.
    let nonce: u128 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        ^ ((std::process::id() as u128) << 96);
    let experiment_id = args
        .experiment_id
        .clone()
        .unwrap_or_else(|| format!("trajeval-{nonce:x}"));

    let inputs = inputs::load(args)?;
    let (trace_rows, labels) = labels::parse_labels(&inputs.trace_bytes)?;
    let (frames, bytes_source) = bytes::resolve(args, &inputs, &trace_rows, &labels)?;
    let labeled_frame_count = labels.len();

    let ev = engine::evaluate(
        args,
        &inputs,
        &frames,
        &labels,
        prefix,
        &experiment_id,
        nonce,
    )
    .await?;

    let spec = CheckSpec {
        kind: args.kind.into(),
        ladder_prefix: prefix.map(str::to_string),
        has_shaping: inputs.has_shaping,
        stage_names: ev.stage_names.clone(),
        coverage_stage: args.coverage_stage.clone(),
    };
    let verdict = check(&labels, &ev.evals, &spec);

    let evidence = evidence::build(
        args,
        &inputs,
        bytes_source,
        labeled_frame_count,
        &ev,
        prefix,
        &verdict,
    );
    evidence::write(args, &evidence, &ev.evals)?;

    Ok(Outcome {
        verdict,
        evidence,
        evals: ev.evals,
    })
}
