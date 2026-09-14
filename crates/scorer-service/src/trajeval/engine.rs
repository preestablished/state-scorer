//! Evaluation engines (thermo-nuclear review C1): in-process
//! (compile → decode → evaluate) and gRPC (LoadFeatureMap /
//! LoadScoringProgram / ScoreBatch against a live `state-scorerd`). Both
//! terminate in `FrameEval::from_components` / `from_evaluation` and feed
//! the same pure checker, so the CI run and the live-service evidence run
//! cannot drift.
//!
//! `evaluate` (below `run_inproc`/`run_grpc`) is the phase-4 orchestration
//! (review C2): it dispatches to the selected engine, then splices a
//! `MISSING_CAPTURE` item error at every frame the bytes phase could not
//! recover (review I5: a total zip over `Vec<Option<Frame>>`, not a
//! positional `missing_at` scan).

use std::collections::BTreeSet;

use tonic::Request;

use scorer_dsl::trajectory::{FrameEval, FrameFacts, FrameLabel};
use scorer_dsl::CompiledScoringProgram;
use scorer_features::{compute_validity, decode, CompiledFeatureMap, DecodeError};
use scorer_proto::pb;
use scorer_proto::StateScorerClient;

use super::artifacts::hash_eq;
use super::cli::{Args, Engine, TrajevalError, MAX_CHUNK};
use super::inputs::Inputs;
use super::Result;

pub(crate) struct Frame {
    pub capture_id: String,
    pub frame_index: u64,
    pub bytes: Vec<u8>,
}

pub(crate) fn item_error_kind(e: &DecodeError) -> String {
    match e {
        DecodeError::LenMismatch { .. } => "FEATURE_LEN_MISMATCH".to_string(),
        // A kind, never a decoded value or a private feature name: this
        // string reaches `Evidence.properties[].first_reason`, which is
        // committed under `docs/evidence/exit-gate/`.
        DecodeError::BadBcd { .. } => "DECODE_FAILED".to_string(),
    }
}

fn run_inproc(
    map: &CompiledFeatureMap,
    program: &CompiledScoringProgram,
    frames: &[&Frame],
    prefix: Option<&str>,
) -> Vec<FrameEval> {
    frames
        .iter()
        .map(|f| match decode(map, &f.bytes) {
            Ok(state) => {
                let validity = compute_validity(map, &state);
                let e = scorer_dsl::evaluate(program, &state, &validity);
                FrameEval::from_evaluation(&f.capture_id, f.frame_index, program, &e, prefix)
            }
            Err(e) => FrameEval::errored(&f.capture_id, f.frame_index, item_error_kind(&e)),
        })
        .collect()
}

pub(crate) struct GrpcBringUp {
    pub stage_names: Vec<String>,
    pub map_warning_count: usize,
    pub program_warning_count: usize,
}

/// Borrowed inputs to [`run_grpc`], grouped into one struct instead of
/// twelve positional parameters (thermo-nuclear review I4) — most of them
/// are fields of, or trivially derived from, [`Inputs`].
pub(crate) struct GrpcRun<'a> {
    pub addr: &'a str,
    pub experiment_id: &'a str,
    pub nonce: u128,
    pub inputs: &'a Inputs,
    pub frames: &'a [&'a Frame],
    pub prefix: Option<&'a str>,
    pub verbose: bool,
}

pub(crate) async fn run_grpc(r: GrpcRun<'_>) -> Result<(GrpcBringUp, Vec<FrameEval>)> {
    let eng = |e: String| TrajevalError::Engine(e);
    let mut client = StateScorerClient::connect(r.addr.to_string())
        .await
        .map_err(|e| eng(format!("connect to --addr failed: {e}")))?;

    let layout = pb::CompiledLayout {
        ranges: r
            .inputs
            .ranges
            .iter()
            .map(|rr| pb::ExtractRange {
                region: rr.region.clone(),
                layout_version: rr.layout_version,
                offset: rr.offset,
                len: rr.len,
            })
            .collect(),
    };
    let lm = client
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: r.experiment_id.to_string(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                r.inputs.map_bytes.clone(),
            )),
            layout: Some(layout),
            frame: None,
            rebin: false,
        }))
        .await
        .map_err(|s| eng(format!("LoadFeatureMap: {} {}", s.code(), s.message())))?
        .into_inner();
    if lm.feature_bytes_len != r.inputs.expected_len {
        return Err(eng(format!(
            "LoadFeatureMap.feature_bytes_len {} != Σ layout.ranges.len {}",
            lm.feature_bytes_len, r.inputs.expected_len
        )));
    }
    if lm.field_count as usize != r.inputs.map.fields.len() {
        return Err(eng(format!(
            "LoadFeatureMap.field_count {} != local compiled map's {} fields (server/compiler skew?)",
            lm.field_count, r.inputs.map.fields.len()
        )));
    }
    let served_map_hash = format!(
        "blake3:{}",
        crate::hex::encode_upper_lower(&lm.feature_map_hash)
    );
    if !hash_eq(&served_map_hash, &r.inputs.map_hash) {
        return Err(eng(
            "LoadFeatureMap returned a feature_map_hash that differs from the local blake3 of --map"
                .into(),
        ));
    }
    let lp = client
        .load_scoring_program(Request::new(pb::LoadScoringProgramRequest {
            experiment_id: r.experiment_id.to_string(),
            source: Some(pb::load_scoring_program_request::Source::InlineYaml(
                r.inputs.program_bytes.clone(),
            )),
        }))
        .await
        .map_err(|s| eng(format!("LoadScoringProgram: {} {}", s.code(), s.message())))?
        .into_inner();
    let served_program_hash = format!(
        "blake3:{}",
        crate::hex::encode_upper_lower(&lp.program_hash)
    );
    if !hash_eq(&served_program_hash, &r.inputs.program_hash) {
        return Err(eng(
            "LoadScoringProgram returned a program_hash that differs from the local blake3 of --program"
                .into(),
        ));
    }
    let stage_names = lp.stage_names.clone();
    let program_warning_count = lp.warnings.len();

    let mut evals = Vec::with_capacity(r.frames.len());
    for (ci, chunk) in r.frames.chunks(MAX_CHUNK).enumerate() {
        let req = pb::ScoreBatchRequest {
            experiment_id: r.experiment_id.to_string(),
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
            // Unique client_batch_id per chunk AND per run: the dedup
            // window would otherwise replay a previous run's response.
            client_batch_id: format!("trajeval-{:x}-{ci}", r.nonce),
            // Never read below (only `component_breakdown`,
            // `progress_score`, `prune` and `goal_hit` are consumed):
            // asking for it makes the server serialize every decoded
            // private feature value for every frame, for nothing.
            return_decoded: false,
        };
        let resp = client
            .score_batch(Request::new(req))
            .await
            .map_err(|s| {
                let msg = s.message();
                if s.code() == tonic::Code::InvalidArgument && msg.contains("exceeds max") {
                    eng(format!(
                        "ScoreBatch chunk {ci}: server rejected a batch of {} (trajeval's MAX_CHUNK is {MAX_CHUNK}); \
                         the server's --max-batch must be >= {MAX_CHUNK}: {msg}",
                        chunk.len()
                    ))
                } else {
                    eng(format!("ScoreBatch chunk {ci}: {} {msg}", s.code()))
                }
            })?
            .into_inner();
        if resp.results.len() != chunk.len() {
            return Err(eng(format!(
                "ScoreBatch chunk {ci}: {} results for {} states",
                resp.results.len(),
                chunk.len()
            )));
        }
        for (f, res) in chunk.iter().zip(resp.results.iter()) {
            if res.node_ref != f.capture_id {
                return Err(eng(format!(
                    "ScoreBatch chunk {ci}: result order differs from request order"
                )));
            }
            let fe = match &res.error {
                Some(err) => {
                    let kind = pb::ItemErrorKind::try_from(err.kind)
                        .map(|k| k.as_str_name().to_string())
                        .unwrap_or_else(|_| format!("ITEM_ERROR_{}", err.kind));
                    FrameEval::errored(&f.capture_id, f.frame_index, kind)
                }
                None => {
                    // A truncated or empty component_breakdown would make
                    // every derived field read "no stage held", which is
                    // indistinguishable from a legitimately stage-free
                    // frame — so `active_stages_match` /
                    // `highest_milestone_match` / `stage_monotone` would
                    // pass vacuously. Reject it explicitly instead.
                    let got: BTreeSet<&str> = res
                        .component_breakdown
                        .iter()
                        .map(|c| c.name.as_str())
                        .collect();
                    if let Some(missing) = stage_names.iter().find(|s| !got.contains(s.as_str())) {
                        return Err(eng(format!(
                            "ScoreBatch chunk {ci}: component_breakdown omits stage {missing:?}"
                        )));
                    }
                    FrameEval::from_components(
                        FrameFacts {
                            capture_id: f.capture_id.clone(),
                            frame_index: f.frame_index,
                            progress_score: res.progress_score,
                            prune: res.prune,
                            goal_hit: res.goal_hit,
                        },
                        &stage_names,
                        res.component_breakdown
                            .iter()
                            .map(|c| (c.name.as_str(), c.value, c.unlocked)),
                        r.prefix,
                    )
                }
            };
            evals.push(fe);
        }
        if r.verbose {
            eprintln!("trajeval: chunk {ci}: {} states scored", chunk.len());
        }
    }
    Ok((
        GrpcBringUp {
            stage_names,
            map_warning_count: lm.warnings.len(),
            program_warning_count,
        },
        evals,
    ))
}

// ---------------------------------------------------------------------------
// Phase 4 (review C2): dispatch + the MISSING_CAPTURE splice
// ---------------------------------------------------------------------------

pub(crate) struct Evaluated {
    pub stage_names: Vec<String>,
    pub map_warning_count: usize,
    pub program_warning_count: usize,
    pub evaluated_frame_count: usize,
    pub evals: Vec<FrameEval>,
}

pub(crate) async fn evaluate(
    args: &Args,
    inputs: &Inputs,
    frames: &[Option<Frame>],
    labels: &[FrameLabel],
    prefix: Option<&str>,
    experiment_id: &str,
    nonce: u128,
) -> Result<Evaluated> {
    let scored: Vec<&Frame> = frames.iter().flatten().collect();
    let (stage_names, map_warning_count, program_warning_count, engine_evals) = match args.engine {
        Engine::Inproc => (
            inputs.program.stage_names(),
            inputs.map_warning_count,
            inputs.program_warning_count,
            run_inproc(&inputs.map, &inputs.program, &scored, prefix),
        ),
        Engine::Grpc => {
            let (bring_up, evals) = run_grpc(GrpcRun {
                addr: &args.addr,
                experiment_id,
                nonce,
                inputs,
                frames: &scored,
                prefix,
                verbose: args.verbose,
            })
            .await?;
            if bring_up.stage_names != inputs.program.stage_names() {
                return Err(TrajevalError::Engine(
                    "LoadScoringProgram.stage_names differ from the locally compiled program"
                        .into(),
                ));
            }
            (
                bring_up.stage_names,
                bring_up.map_warning_count,
                bring_up.program_warning_count,
                evals,
            )
        }
    };
    let evaluated_frame_count = frames.iter().flatten().count();

    // Splice a `MISSING_CAPTURE` item error at every position the bytes
    // step could not recover (neither an artifact nor a trace-row repack),
    // keeping the label<->eval join 1:1 instead of shifting every later
    // index by the number of frames dropped before it.
    let mut produced = engine_evals.into_iter();
    let evals: Vec<FrameEval> = frames
        .iter()
        .zip(labels.iter())
        .map(|(f, l)| match f {
            Some(_) => produced.next().expect("one eval per scored frame"),
            None => FrameEval::errored(
                l.capture_id.clone(),
                l.frame_index,
                "MISSING_CAPTURE".to_string(),
            ),
        })
        .collect();

    Ok(Evaluated {
        stage_names,
        map_warning_count,
        program_warning_count,
        evaluated_frame_count,
        evals,
    })
}
