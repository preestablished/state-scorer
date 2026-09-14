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

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use clap::{Parser, ValueEnum};
use serde::{Deserialize, Serialize};
use tonic::Request;

use scorer_dsl::trajectory::{
    check, validate_label, CheckSpec, FrameEval, FrameLabel, TrajectoryKind, Verdict,
};
use scorer_dsl::{compile_program, evaluate, CompiledScoringProgram};
use scorer_features::{
    compile, compute_validity, decode, parse_feature_map, CompiledFeatureMap, DecodeError,
    ExtractRange, FeatureValue, FieldType,
};
use scorer_proto::pb;
use scorer_proto::StateScorerClient;

/// API.md §1.1 ScoreBatch cap; chunks never exceed it.
pub const MAX_CHUNK: usize = 256;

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
    /// grpc engine only: experiment id used for the bring-up.
    #[arg(long, env = "SCORER_TRAJ_EXPERIMENT_ID", default_value = "trajeval")]
    pub experiment_id: String,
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

type Result<T> = std::result::Result<T, TrajevalError>;

// ---------------------------------------------------------------------------
// Artifact documents (owned by reference-workload; field names are pinned)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct LayoutDoc {
    ranges: Vec<RangeDoc>,
    blake3: String,
    #[serde(default)]
    total_len: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct RangeDoc {
    region: String,
    layout_version: u32,
    offset: u64,
    len: u32,
}

#[derive(Debug, Deserialize)]
struct CaptureRow {
    capture_id: String,
    frame_index: u64,
    layout_hash: String,
    #[serde(default)]
    feature_bytes: Option<FeatureBytesRef>,
    #[serde(default)]
    decoded_order: Vec<String>,
    #[serde(default)]
    decoded_values: Vec<i64>,
}

#[derive(Debug, Deserialize)]
struct FeatureBytesRef {
    #[serde(rename = "ref")]
    path: String,
    len: usize,
    blake3: String,
}

#[derive(Debug, Deserialize)]
struct TraceRow {
    capture_id: String,
    frame_index: u64,
    active_stages: Vec<String>,
    expected_highest_stage: String,
    prune: bool,
    goal: bool,
    first_boss_coverage: bool,
    #[serde(default)]
    decoded_order: Vec<String>,
    #[serde(default)]
    decoded_values: Vec<i64>,
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvidenceProperty {
    pub name: String,
    pub pass: bool,
    pub violations: usize,
    pub first_frame: Option<u64>,
    pub first_reason: Option<String>,
    pub detail: Option<String>,
}

/// Redacted evidence (K5): hashes, build, engine, counts, names, verdicts.
/// No paths, no offsets, no decoded values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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
    /// `blake3` field declared inside layout.json (= every row's layout_hash).
    pub layout_hash: String,
    /// blake3 of the layout.json file bytes.
    pub layout_file_hash: String,
    pub captures_hash: Option<String>,
    pub trace_hash: String,
    pub feature_bytes_len: u32,
    pub capture_count: usize,
    pub stage_names: Vec<String>,
    pub map_warning_count: usize,
    pub program_warnings: Vec<String>,
    pub properties: Vec<EvidenceProperty>,
    pub pass: bool,
}

/// Private per-frame report row (`--report-out`).
#[derive(Debug, Clone, Serialize, Deserialize)]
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

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn b3(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

fn norm_hash(s: &str) -> &str {
    s.strip_prefix("blake3:").unwrap_or(s)
}

fn hash_eq(a: &str, b: &str) -> bool {
    norm_hash(a).eq_ignore_ascii_case(norm_hash(b))
}

fn read_flag(flag: &str, path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| TrajevalError::Input(format!("cannot read {flag}: {e}")))
}

fn parse_jsonl<T: for<'de> Deserialize<'de>>(flag: &str, bytes: &[u8]) -> Result<Vec<T>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| TrajevalError::Input(format!("{flag} is not UTF-8: {e}")))?;
    let mut rows = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: T = serde_json::from_str(line)
            .map_err(|e| TrajevalError::Input(format!("{flag} line {}: {e}", i + 1)))?;
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(TrajevalError::Input(format!("{flag} has no rows")));
    }
    Ok(rows)
}

/// A `feature_bytes.ref` must stay inside `--artifacts-root`.
fn safe_relative(rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(TrajevalError::Input(
            "feature_bytes.ref must be a plain relative path under --artifacts-root".into(),
        ));
    }
    Ok(p.to_path_buf())
}

fn bcd_pair(v: i64, feature: &str) -> Result<u8> {
    if !(0..=99).contains(&v) {
        return Err(TrajevalError::Input(format!(
            "repack: decoded value of feature {feature:?} is out of BCD pair range"
        )));
    }
    Ok((((v / 10) as u8) << 4) | (v % 10) as u8)
}

fn range_check(v: i64, lo: i64, hi: i64, feature: &str, ty: &str) -> Result<()> {
    if v < lo || v > hi {
        return Err(TrajevalError::Input(format!(
            "repack: decoded value of feature {feature:?} is out of range for type {ty}"
        )));
    }
    Ok(())
}

/// Inverse of `decode` (decision K2): scalar/flags per `FieldType`, BCD
/// re-encoded per digit pair, `bytes` fields zero-filled.
pub fn repack(map: &CompiledFeatureMap, order: &[String], values: &[i64]) -> Result<Vec<u8>> {
    if order.len() != map.fields.len() {
        return Err(TrajevalError::Input(format!(
            "repack: decoded_order has {} names; the map has {} fields",
            order.len(),
            map.fields.len()
        )));
    }
    if values.len() != order.len() {
        return Err(TrajevalError::Input(format!(
            "repack: decoded_values has {} entries; decoded_order has {}",
            values.len(),
            order.len()
        )));
    }
    for (i, f) in map.fields.iter().enumerate() {
        if order[i] != f.name {
            return Err(TrajevalError::Input(format!(
                "repack: decoded_order[{i}] is {:?}; map field {i} is {:?}",
                order[i], f.name
            )));
        }
    }
    let mut buf = vec![0u8; map.total_len];
    for f in &map.fields {
        let v = values[f.id as usize];
        let dst = &mut buf[f.buf_offset..f.buf_offset + f.width as usize];
        let name = f.name.as_str();
        let ty = f.ty.name();
        match f.ty {
            FieldType::U8 => {
                range_check(v, 0, u8::MAX as i64, name, ty)?;
                dst[0] = v as u8;
            }
            FieldType::U16Le => {
                range_check(v, 0, u16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u16).to_le_bytes());
            }
            FieldType::U16Be => {
                range_check(v, 0, u16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u16).to_be_bytes());
            }
            FieldType::U32Le => {
                range_check(v, 0, u32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u32).to_le_bytes());
            }
            FieldType::U32Be => {
                range_check(v, 0, u32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u32).to_be_bytes());
            }
            FieldType::I8 => {
                range_check(v, i8::MIN as i64, i8::MAX as i64, name, ty)?;
                dst[0] = (v as i8) as u8;
            }
            FieldType::I16Le => {
                range_check(v, i16::MIN as i64, i16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i16).to_le_bytes());
            }
            FieldType::I16Be => {
                range_check(v, i16::MIN as i64, i16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i16).to_be_bytes());
            }
            FieldType::I32Le => {
                range_check(v, i32::MIN as i64, i32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i32).to_le_bytes());
            }
            FieldType::I32Be => {
                range_check(v, i32::MIN as i64, i32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i32).to_be_bytes());
            }
            FieldType::Bitflags8 => {
                range_check(v, 0, u8::MAX as i64, name, ty)?;
                dst[0] = v as u8;
            }
            FieldType::Bitflags16Le => {
                range_check(v, 0, u16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u16).to_le_bytes());
            }
            FieldType::Bitflags32Le => {
                range_check(v, 0, u32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u32).to_le_bytes());
            }
            FieldType::Bcd8 => dst[0] = bcd_pair(v, name)?,
            FieldType::Bcd16Le => {
                range_check(v, 0, 9999, name, ty)?;
                dst[0] = bcd_pair(v % 100, name)?;
                dst[1] = bcd_pair(v / 100, name)?;
            }
            FieldType::Bytes { .. } => {} // zero-filled; excluded from predicates
        }
    }
    // decode(repack(v)) == v for every non-bytes field (K2 acceptance)
    let decoded = decode(map, &buf).map_err(|e| {
        TrajevalError::Input(format!(
            "repack_roundtrip: re-packed bytes do not decode ({e})"
        ))
    })?;
    for f in &map.fields {
        let want = values[f.id as usize];
        let ok = match decoded.values[f.id as usize] {
            FeatureValue::UInt(u) => u as i64 == want,
            FeatureValue::Int(i) => i == want,
            FeatureValue::Flags(u) => u as i64 == want,
            FeatureValue::Raw => true,
        };
        if !ok {
            return Err(TrajevalError::Input(format!(
                "repack_roundtrip: feature {:?} does not round-trip through decode",
                f.name
            )));
        }
    }
    Ok(buf)
}

fn item_error_kind(e: &DecodeError) -> String {
    match e {
        DecodeError::LenMismatch { .. } => "FEATURE_LEN_MISMATCH".to_string(),
        DecodeError::BadBcd { feature, .. } => format!("DECODE_FAILED: feature {feature:?}"),
    }
}

struct Frame {
    capture_id: String,
    frame_index: u64,
    bytes: Vec<u8>,
}

// ---------------------------------------------------------------------------
// Engines
// ---------------------------------------------------------------------------

fn run_inproc(
    map: &CompiledFeatureMap,
    program: &CompiledScoringProgram,
    frames: &[Frame],
    prefix: Option<&str>,
) -> Vec<FrameEval> {
    frames
        .iter()
        .map(|f| match decode(map, &f.bytes) {
            Ok(state) => {
                let validity = compute_validity(map, &state);
                let e = evaluate(program, &state, &validity);
                FrameEval::from_evaluation(&f.capture_id, f.frame_index, program, &e, prefix)
            }
            Err(e) => FrameEval::errored(&f.capture_id, f.frame_index, item_error_kind(&e)),
        })
        .collect()
}

struct GrpcBringUp {
    stage_names: Vec<String>,
    map_warning_count: usize,
    program_warnings: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
async fn run_grpc(
    args: &Args,
    map_bytes: &[u8],
    program_bytes: &[u8],
    ranges: &[ExtractRange],
    expected_len: u32,
    map_hash: &str,
    program_hash: &str,
    frames: &[Frame],
    prefix: Option<&str>,
) -> Result<(GrpcBringUp, Vec<FrameEval>)> {
    let eng = |e: String| TrajevalError::Engine(e);
    let mut client = StateScorerClient::connect(args.addr.clone())
        .await
        .map_err(|e| eng(format!("connect to --addr failed: {e}")))?;

    let layout = pb::CompiledLayout {
        ranges: ranges
            .iter()
            .map(|r| pb::ExtractRange {
                region: r.region.clone(),
                layout_version: r.layout_version,
                offset: r.offset,
                len: r.len,
            })
            .collect(),
    };
    let lm = client
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: args.experiment_id.clone(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                map_bytes.to_vec(),
            )),
            layout: Some(layout),
            frame: None,
            rebin: false,
        }))
        .await
        .map_err(|s| eng(format!("LoadFeatureMap: {} {}", s.code(), s.message())))?
        .into_inner();
    if lm.feature_bytes_len != expected_len {
        return Err(eng(format!(
            "LoadFeatureMap.feature_bytes_len {} != Σ layout.ranges.len {}",
            lm.feature_bytes_len, expected_len
        )));
    }
    let served_map_hash = format!("blake3:{}", hex(&lm.feature_map_hash));
    if !hash_eq(&served_map_hash, map_hash) {
        return Err(eng(
            "LoadFeatureMap returned a feature_map_hash that differs from the local blake3 of --map"
                .into(),
        ));
    }
    let lp = client
        .load_scoring_program(Request::new(pb::LoadScoringProgramRequest {
            experiment_id: args.experiment_id.clone(),
            source: Some(pb::load_scoring_program_request::Source::InlineYaml(
                program_bytes.to_vec(),
            )),
        }))
        .await
        .map_err(|s| eng(format!("LoadScoringProgram: {} {}", s.code(), s.message())))?
        .into_inner();
    let served_program_hash = format!("blake3:{}", hex(&lp.program_hash));
    if !hash_eq(&served_program_hash, program_hash) {
        return Err(eng(
            "LoadScoringProgram returned a program_hash that differs from the local blake3 of --program"
                .into(),
        ));
    }
    let stage_names = lp.stage_names.clone();

    // Unique client_batch_id per chunk AND per run: the dedup window would
    // otherwise replay a previous run's recorded response.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        ^ ((std::process::id() as u128) << 96);
    let mut evals = Vec::with_capacity(frames.len());
    for (ci, chunk) in frames.chunks(MAX_CHUNK).enumerate() {
        let req = pb::ScoreBatchRequest {
            experiment_id: args.experiment_id.clone(),
            states: chunk
                .iter()
                .map(|f| pb::StateInput {
                    node_ref: f.capture_id.clone(),
                    feature_bytes: f.bytes.clone(),
                    framebuffer: None,
                    fb_meta: None,
                })
                .collect(),
            archive_update: pb::ArchiveUpdateMode::ScoreOnly as i32,
            client_batch_id: format!("trajeval-{nonce:x}-{ci}"),
            return_decoded: true,
        };
        let resp = client
            .score_batch(Request::new(req))
            .await
            .map_err(|s| {
                eng(format!(
                    "ScoreBatch chunk {ci}: {} {}",
                    s.code(),
                    s.message()
                ))
            })?
            .into_inner();
        if resp.results.len() != chunk.len() {
            return Err(eng(format!(
                "ScoreBatch chunk {ci}: {} results for {} states",
                resp.results.len(),
                chunk.len()
            )));
        }
        for (f, r) in chunk.iter().zip(resp.results.iter()) {
            if r.node_ref != f.capture_id {
                return Err(eng(format!(
                    "ScoreBatch chunk {ci}: result order differs from request order"
                )));
            }
            let fe = match &r.error {
                Some(err) => {
                    let kind = pb::ItemErrorKind::try_from(err.kind)
                        .map(|k| k.as_str_name().to_string())
                        .unwrap_or_else(|_| format!("ITEM_ERROR_{}", err.kind));
                    FrameEval::errored(&f.capture_id, f.frame_index, kind)
                }
                None => FrameEval::from_components(
                    &f.capture_id,
                    f.frame_index,
                    &stage_names,
                    r.component_breakdown
                        .iter()
                        .map(|c| (c.name.as_str(), c.value, c.unlocked)),
                    r.progress_score,
                    r.prune,
                    r.goal_hit,
                    prefix,
                ),
            };
            evals.push(fe);
        }
        if args.verbose {
            eprintln!("trajeval: chunk {ci}: {} states scored", chunk.len());
        }
    }
    Ok((
        GrpcBringUp {
            stage_names,
            map_warning_count: lm.warnings.len(),
            program_warnings: lp.warnings,
        },
        evals,
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

/// Load, join, evaluate, check, and write evidence/report. `Err` ⇒ exit 2;
/// `Ok(outcome)` ⇒ exit 0 iff `outcome.verdict.pass`.
pub async fn run(args: &Args) -> Result<Outcome> {
    let inp = |m: String| TrajevalError::Input(m);
    let prefix: Option<&str> = if args.ladder_prefix.is_empty() {
        None
    } else {
        Some(args.ladder_prefix.as_str())
    };

    // -- inputs + hashes -----------------------------------------------------
    let map_bytes = read_flag("--map", &args.map)?;
    let program_bytes = read_flag("--program", &args.program)?;
    let layout_bytes = read_flag("--layout", &args.layout)?;
    let trace_bytes = read_flag("--trace", &args.trace)?;
    let captures_bytes = match &args.captures {
        Some(p) => Some(read_flag("--captures", p)?),
        None => None,
    };
    let map_hash = b3(&map_bytes);
    let program_hash = b3(&program_bytes);
    let layout_file_hash = b3(&layout_bytes);
    let trace_hash = b3(&trace_bytes);
    let captures_hash = captures_bytes.as_deref().map(b3);

    // -- layout ----------------------------------------------------------------
    let layout: LayoutDoc = serde_json::from_slice(&layout_bytes)
        .map_err(|e| inp(format!("--layout is not a layout.json: {e}")))?;
    if layout.ranges.is_empty() {
        return Err(inp("--layout has no ranges".into()));
    }
    let ranges: Vec<ExtractRange> = layout
        .ranges
        .iter()
        .map(|r| ExtractRange {
            region: r.region.clone(),
            layout_version: r.layout_version,
            offset: r.offset,
            len: r.len,
        })
        .collect();
    let sum_len: u64 = ranges.iter().map(|r| r.len as u64).sum();
    if let Some(t) = layout.total_len {
        if t != sum_len {
            return Err(inp(format!(
                "--layout total_len {t} != Σ ranges.len {sum_len}"
            )));
        }
    }
    let expected_len =
        u32::try_from(sum_len).map_err(|_| inp("--layout Σ ranges.len exceeds u32".into()))?;

    // -- compile (both engines need the map for repack/len checks) -----------
    let map_doc =
        parse_feature_map(&map_bytes).map_err(|e| inp(format!("--map does not parse: {e}")))?;
    let (map, map_warnings) = compile(&map_doc, &map_bytes, &ranges, None).map_err(|errs| {
        inp(format!(
            "--map does not compile against --layout ({} error(s)): {}",
            errs.len(),
            errs.iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    if map.total_len as u64 != sum_len {
        return Err(inp(format!(
            "compiled map total_len {} != Σ layout.ranges.len {}",
            map.total_len, sum_len
        )));
    }
    let (program, program_warnings) = compile_program(&program_bytes, &map).map_err(|errs| {
        inp(format!(
            "--program does not compile ({} error(s)): {}",
            errs.len(),
            errs.iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    let has_shaping = !program.shaping.is_empty();

    // -- labels ------------------------------------------------------------------
    let trace_rows: Vec<TraceRow> = parse_jsonl("--trace", &trace_bytes)?;
    let mut labels: Vec<FrameLabel> = Vec::with_capacity(trace_rows.len());
    for r in &trace_rows {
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

    // -- captures (optional) + layout_hash cross-check ---------------------------
    let mut captures: HashMap<String, CaptureRow> = HashMap::new();
    if let Some(bytes) = &captures_bytes {
        let rows: Vec<CaptureRow> = parse_jsonl("--captures", bytes)?;
        for (i, row) in rows.into_iter().enumerate() {
            if !hash_eq(&row.layout_hash, &layout.blake3) {
                return Err(inp(format!(
                    "layout_hash_mismatch: --captures line {} carries a layout_hash that differs from --layout blake3",
                    i + 1
                )));
            }
            if let Some(fb) = &row.feature_bytes {
                if fb.len as u64 != sum_len {
                    return Err(inp(format!(
                        "--captures line {}: feature_bytes.len {} != Σ layout.ranges.len {}",
                        i + 1,
                        fb.len,
                        sum_len
                    )));
                }
            }
            if captures.insert(row.capture_id.clone(), row).is_some() {
                return Err(inp(format!(
                    "--captures line {}: duplicate capture_id",
                    i + 1
                )));
            }
        }
    }
    if args.artifacts_root.is_some() && captures_bytes.is_none() {
        return Err(inp("--artifacts-root requires --captures".into()));
    }

    // -- bytes per labeled frame (K2: raw preferred, repack fallback) ------------
    let bytes_source = if args.artifacts_root.is_some() {
        "raw"
    } else {
        "repacked"
    };
    let mut frames: Vec<Frame> = Vec::with_capacity(labels.len());
    let mut missing = 0usize;
    for (r, l) in trace_rows.iter().zip(labels.iter()) {
        let cap = captures.get(&l.capture_id);
        if captures_bytes.is_some() && cap.is_none() {
            // labeled frame without a capture row: join_complete reports it
            missing += 1;
            continue;
        }
        let bytes = match (&args.artifacts_root, cap) {
            (Some(root), Some(cap)) => {
                let fb = cap.feature_bytes.as_ref().ok_or_else(|| {
                    inp(format!(
                        "--captures row for capture {:?} has no feature_bytes; use the repack fallback (omit --artifacts-root)",
                        cap.capture_id
                    ))
                })?;
                let rel = safe_relative(&fb.path)?;
                let data = std::fs::read(root.join(rel)).map_err(|e| {
                    inp(format!(
                        "cannot read feature_bytes artifact for capture {:?} under --artifacts-root: {e}",
                        cap.capture_id
                    ))
                })?;
                if data.len() != fb.len || !hash_eq(&b3(&data), &fb.blake3) {
                    return Err(inp(format!(
                        "feature_bytes integrity failure for capture {:?} (len or blake3 differs from the index row)",
                        cap.capture_id
                    )));
                }
                data
            }
            (None, Some(cap)) => repack(&map, &cap.decoded_order, &cap.decoded_values)
                .map_err(|e| inp(format!("capture {:?}: {e}", cap.capture_id)))?,
            (_, None) => repack(&map, &r.decoded_order, &r.decoded_values)
                .map_err(|e| inp(format!("trace capture {:?}: {e}", r.capture_id)))?,
        };
        if cap.is_some_and(|c| c.frame_index != l.frame_index) {
            return Err(inp(format!(
                "capture {:?}: frame_index differs between --captures and --trace",
                l.capture_id
            )));
        }
        frames.push(Frame {
            capture_id: l.capture_id.clone(),
            frame_index: l.frame_index,
            bytes,
        });
    }
    if args.verbose {
        eprintln!(
            "trajeval: {} labeled frames, {} with bytes ({bytes_source}), {} missing captures",
            labels.len(),
            frames.len(),
            missing
        );
    }

    // -- evaluate --------------------------------------------------------------------
    let (stage_names, map_warning_count, served_warnings, evals) = match args.engine {
        Engine::Inproc => (
            program.stage_names(),
            map_warnings.len(),
            program_warnings.clone(),
            run_inproc(&map, &program, &frames, prefix),
        ),
        Engine::Grpc => {
            let (bring_up, evals) = run_grpc(
                args,
                &map_bytes,
                &program_bytes,
                &ranges,
                expected_len,
                &map_hash,
                &program_hash,
                &frames,
                prefix,
            )
            .await?;
            if bring_up.stage_names != program.stage_names() {
                return Err(TrajevalError::Engine(
                    "LoadScoringProgram.stage_names differ from the locally compiled program"
                        .into(),
                ));
            }
            (
                bring_up.stage_names,
                bring_up.map_warning_count,
                bring_up.program_warnings,
                evals,
            )
        }
    };

    // -- check ---------------------------------------------------------------------------
    let spec = CheckSpec {
        kind: args.kind.into(),
        ladder_prefix: prefix.map(str::to_string),
        has_shaping,
    };
    let verdict = check(&labels, &evals, &spec);

    let evidence = Evidence {
        schema_version: 1,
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
        feature_map_hash: map_hash,
        program_hash,
        layout_hash: layout.blake3.clone(),
        layout_file_hash,
        captures_hash,
        trace_hash,
        feature_bytes_len: expected_len,
        capture_count: evals.len(),
        stage_names,
        map_warning_count,
        program_warnings: served_warnings,
        properties: verdict
            .properties
            .iter()
            .map(|p| EvidenceProperty {
                name: p.name.to_string(),
                pass: p.pass,
                violations: p.violations,
                first_frame: p.first.as_ref().map(|f| f.0),
                first_reason: p.first.as_ref().map(|f| f.1.clone()),
                detail: p.detail.clone(),
            })
            .collect(),
        pass: verdict.pass,
    };

    if let Some(p) = &args.evidence_out {
        let text = serde_json::to_string_pretty(&evidence)
            .map_err(|e| inp(format!("serialize evidence: {e}")))?;
        std::fs::write(p, text + "\n")
            .map_err(|e| inp(format!("cannot write --evidence-out: {e}")))?;
    }
    if let Some(p) = &args.report_out {
        let mut out = String::new();
        for e in &evals {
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

    Ok(Outcome {
        verdict,
        evidence,
        evals,
    })
}

/// Human summary (names, counts, verdicts only — safe to print).
pub fn summary(evidence: &Evidence) -> String {
    let mut s = format!(
        "trajeval: build {} engine {} kind {} bytes {} captures {} stages {:?}\n",
        evidence.scorer_build,
        evidence.engine,
        evidence.trajectory_kind,
        evidence.bytes_source,
        evidence.capture_count,
        evidence.stage_names
    );
    for p in &evidence.properties {
        s.push_str(&format!(
            "  {:<32} {} violations={}{}{}\n",
            p.name,
            if p.pass { "PASS" } else { "FAIL" },
            p.violations,
            p.detail
                .as_ref()
                .map(|d| format!(" [{d}]"))
                .unwrap_or_default(),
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
