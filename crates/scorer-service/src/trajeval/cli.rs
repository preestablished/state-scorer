//! CLI surface: flags (`Args`), the engine/kind enums, and the error type.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};

use scorer_dsl::trajectory::TrajectoryKind;

use crate::config::MAX_BATCH;

/// API.md §1.1 ScoreBatch cap; chunks never exceed it. Shares its default
/// with `Config::max_batch` (`crate::config::MAX_BATCH`) so the two limits
/// cannot silently drift apart (thermo-nuclear review S2); a server
/// configured lower than this at runtime still produces the chunking error
/// at the `ScoreBatch` call site.
pub const MAX_CHUNK: usize = MAX_BATCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Kind {
    Main,
    Sibling,
}

impl From<Kind> for TrajectoryKind {
    fn from(k: Kind) -> TrajectoryKind {
        match k {
            Kind::Main => TrajectoryKind::Main,
            Kind::Sibling => TrajectoryKind::Sibling,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Engine {
    /// compile → decode → evaluate in this process (CI; no server).
    Inproc,
    /// LoadFeatureMap / LoadScoringProgram / ScoreBatch against `--addr`.
    Grpc,
}

/// CLI surface. Every flag has an `SCORER_TRAJ_<NAME>` environment fallback
/// so private paths never appear on a command line or in a committed file.
#[derive(Parser, Debug, Clone)]
#[command(
    name = "trajeval",
    version,
    about = "Evaluate a labeled trajectory through the scorer and check the gate-3 properties"
)]
pub struct Args {
    /// Feature-map YAML (passed opaquely to compile / LoadFeatureMap).
    #[arg(long, env = "SCORER_TRAJ_MAP")]
    pub map: PathBuf,
    /// Scoring-program YAML.
    #[arg(long, env = "SCORER_TRAJ_PROGRAM")]
    pub program: PathBuf,
    /// layout.json: {ranges:[{region,layout_version,offset,len}], blake3, total_len}.
    #[arg(long, env = "SCORER_TRAJ_LAYOUT")]
    pub layout: PathBuf,
    /// Capture index JSONL (host-capture rows). Optional: without it bytes
    /// are re-packed from the trace rows' decoded values.
    #[arg(long, env = "SCORER_TRAJ_CAPTURES")]
    pub captures: Option<PathBuf>,
    /// Root for `feature_bytes.ref` relative paths (raw bytes, verified by
    /// len + blake3). Without it bytes are re-packed from decoded values.
    #[arg(long, env = "SCORER_TRAJ_ARTIFACTS_ROOT")]
    pub artifacts_root: Option<PathBuf>,
    /// Labeled trajectory JSONL (trace rows).
    #[arg(long, env = "SCORER_TRAJ_TRACE")]
    pub trace: PathBuf,
    /// Expectation set: main (first-boss trajectory) or sibling (negative).
    #[arg(long, env = "SCORER_TRAJ_KIND", value_enum)]
    pub kind: Kind,
    /// Stage-name prefix of ladder rungs; empty disables rung handling.
    #[arg(long, env = "SCORER_TRAJ_LADDER_PREFIX", default_value = "score_")]
    pub ladder_prefix: String,
    /// Evaluation engine.
    #[arg(long, env = "SCORER_TRAJ_ENGINE", value_enum, default_value_t = Engine::Inproc)]
    pub engine: Engine,
    /// grpc engine only: scorer endpoint.
    #[arg(
        long,
        env = "SCORER_TRAJ_ADDR",
        default_value = "http://127.0.0.1:7440"
    )]
    pub addr: String,
    /// grpc engine only: experiment id used for the bring-up. Defaults to a
    /// per-process-unique value (`trajeval-<nonce>`) so two concurrent runs
    /// against one `state-scorerd` (e.g. main/death/timer in parallel)
    /// cannot clobber each other's registry entry; set explicitly to reuse
    /// a fixed id.
    #[arg(long, env = "SCORER_TRAJ_EXPERIMENT_ID")]
    pub experiment_id: Option<String>,
    /// Stage whose held-ness `first_boss_coverage_match` labels against the
    /// trace's `first_boss_coverage` field.
    #[arg(long, env = "SCORER_TRAJ_COVERAGE_STAGE", default_value = "first_boss")]
    pub coverage_stage: String,
    /// Redacted evidence JSON (hashes, build, counts, pass/fail).
    #[arg(long, env = "SCORER_TRAJ_EVIDENCE_OUT")]
    pub evidence_out: Option<PathBuf>,
    /// Private per-frame JSONL report (never commit).
    #[arg(long, env = "SCORER_TRAJ_REPORT_OUT")]
    pub report_out: Option<PathBuf>,
    /// Print counts and property names while running (never values/paths).
    #[arg(long, env = "SCORER_TRAJ_VERBOSE")]
    pub verbose: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum TrajevalError {
    /// Bad or inconsistent inputs (exit 2). Names the flag, not the path.
    #[error("input error: {0}")]
    Input(String),
    /// The engine could not produce evaluations (exit 2).
    #[error("engine error: {0}")]
    Engine(String),
}

pub type Result<T> = std::result::Result<T, TrajevalError>;
