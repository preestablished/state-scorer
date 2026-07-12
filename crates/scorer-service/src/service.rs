//! StateScorer RPC implementation (API.md §1; batch semantics
//! ARCHITECTURE §9.3; lifecycle §2).

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use prost::Message;
use tokio::sync::Semaphore;
use tonic::{Request, Response, Status};

use scorer_archive::Clock;
use scorer_dsl::compile_program;
use scorer_features::{compile, parse_feature_map, ExtractRange, FrameSpec};
use scorer_novelty::score_state;
use scorer_proto::pb;
use scorer_proto::StateScorer;

use crate::config::Config;
use crate::registry::{ExperimentContext, Registry};

pub struct ScorerService {
    pub registry: Arc<Registry>,
    pub config: Config,
    pub clock: Arc<dyn Clock>,
    inflight: Arc<Semaphore>,
}

impl ScorerService {
    pub fn new(config: Config, clock: Arc<dyn Clock>) -> Self {
        ScorerService {
            registry: Arc::new(Registry::default()),
            inflight: Arc::new(Semaphore::new(config.max_inflight_batches)),
            config,
            clock,
        }
    }

    /// Test hook (plan 05 §3 test 5): observe free inflight permits.
    pub fn available_inflight_permits(&self) -> usize {
        self.inflight.available_permits()
    }

    fn experiment(&self, id: &str) -> Result<Arc<ExperimentContext>, Status> {
        self.registry
            .get(id)
            .ok_or_else(|| Status::not_found(format!("unknown experiment {id:?}")))
    }
}

/// Path-component validation (API.md §1.3 for checkpoint_id; experiment_id
/// gets the same filesystem-safety rule — both become directory names).
fn validate_id(kind: &str, id: &str) -> Result<(), Status> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
        && id != "."
        && id != "..";
    if ok {
        Ok(())
    } else {
        Err(Status::invalid_argument(format!(
            "{kind} {id:?} must match [A-Za-z0-9._-]{{1,128}}"
        )))
    }
}

fn item_error(kind: pb::ItemErrorKind, detail: impl Into<String>) -> pb::ItemError {
    pb::ItemError {
        kind: kind as i32,
        detail: detail.into(),
    }
}

/// Validate an item's framebuffer against the registered FrameSpec. Visual
/// tiers are inert in this phase — frames are validated (and lz4 integrity
/// checked) then discarded.
fn check_framebuffer(input: &pb::StateInput, frame: Option<&FrameSpec>) -> Option<pb::ItemError> {
    use pb::state_input::Framebuffer;
    let fb = input.framebuffer.as_ref()?;
    if let Framebuffer::FbBlobRef(_) = fb {
        // reserved transport (API.md §1.1.1): no resolver configured in v1
        return Some(item_error(
            pb::ItemErrorKind::FbRefUnsupported,
            "fb_blob_ref is reserved; no blob resolver configured",
        ));
    }
    let Some(meta) = input.fb_meta.as_ref() else {
        return Some(item_error(
            pb::ItemErrorKind::FbMetaMismatch,
            "fb_meta is required when a framebuffer is set",
        ));
    };
    let Some(spec) = frame else {
        return Some(item_error(
            pb::ItemErrorKind::FbMetaMismatch,
            "no FrameSpec registered for this experiment (LoadFeatureMap.frame)",
        ));
    };
    if meta.width != spec.width || meta.height != spec.height || meta.format != spec.format {
        return Some(item_error(
            pb::ItemErrorKind::FbMetaMismatch,
            format!(
                "frame {}x{} fmt {} does not match registered {}x{} fmt {}",
                meta.width, meta.height, meta.format, spec.width, spec.height, spec.format
            ),
        ));
    }
    if let Framebuffer::FbLz4(data) = fb {
        // `uncompressed_len` sizes the output allocation up front: bound it
        // by the registered frame geometry (with a hard cap) or a single
        // request could force repeated multi-GiB allocations
        // (adversarial-review finding 3).
        const HARD_CAP: u64 = 64 * 1024 * 1024;
        let expected = (spec.stride as u64).saturating_mul(spec.height as u64);
        let max_len = expected.clamp(1, HARD_CAP);
        if meta.uncompressed_len as u64 > max_len {
            return Some(item_error(
                pb::ItemErrorKind::FbMetaMismatch,
                format!(
                    "uncompressed_len {} exceeds registered frame size {} (stride*height)",
                    meta.uncompressed_len, expected
                ),
            ));
        }
        match lz4_flex::block::decompress(data, meta.uncompressed_len as usize) {
            Ok(_) => {}
            Err(e) => {
                return Some(item_error(
                    pb::ItemErrorKind::FbDecompressFailed,
                    format!("lz4: {e}"),
                ))
            }
        }
    }
    None
}

fn proto_layout(layout: Option<&pb::CompiledLayout>) -> Result<Vec<ExtractRange>, Status> {
    let layout = layout
        .ok_or_else(|| Status::invalid_argument("layout is required (compiled ExtractRanges)"))?;
    Ok(layout
        .ranges
        .iter()
        .map(|r| ExtractRange {
            region: r.region.clone(),
            layout_version: r.layout_version,
            offset: r.offset,
            len: r.len,
        })
        .collect())
}

fn to_32(bytes: &[u8], what: &str) -> Result<[u8; 32], Status> {
    bytes.try_into().map_err(|_| {
        Status::invalid_argument(format!("{what} must be 32 bytes, got {}", bytes.len()))
    })
}

#[tonic::async_trait]
impl StateScorer for ScorerService {
    async fn score_batch(
        &self,
        request: Request<pb::ScoreBatchRequest>,
    ) -> Result<Response<pb::ScoreBatchResponse>, Status> {
        // Inflight permit FIRST, held for the whole RPC; replays not exempt
        // (review-pinned ordering, plan 05 §2).
        let _permit = self.inflight.clone().try_acquire_owned().map_err(|_| {
            Status::resource_exhausted("inflight batch limit reached; retry with backoff")
        })?;

        let started = Instant::now();
        let req = request.into_inner();
        let ctx = self.experiment(&req.experiment_id)?;

        if req.states.is_empty() {
            return Err(Status::invalid_argument("empty batch"));
        }
        if req.states.len() > self.config.max_batch {
            return Err(Status::invalid_argument(format!(
                "batch of {} exceeds max {}",
                req.states.len(),
                self.config.max_batch
            )));
        }

        let score_only = req.archive_update == pb::ArchiveUpdateMode::ScoreOnly as i32;

        // ---- scoring phase: read lock = the epoch (ARCHITECTURE §9.3) -----
        struct Scored {
            result: pb::ScoreResult,
            insert: Option<([u8; 32], u64)>,
            novelty: Option<f64>,
        }
        let (mut results, epoch_seq): (Vec<Scored>, u64) = {
            let state = ctx.state.read();
            // step 0: batch-ID dedup — replay recorded response byte-identically
            if !req.client_batch_id.is_empty() {
                if let Some(bytes) = state.archives.recent_batches.get(&req.client_batch_id) {
                    ctx.stats
                        .retries_deduped_total
                        .fetch_add(1, Ordering::Relaxed);
                    let resp = pb::ScoreBatchResponse::decode(bytes)
                        .map_err(|e| Status::internal(format!("recorded response: {e}")))?;
                    return Ok(Response::new(resp));
                }
            }
            let (Some(map), Some(program)) = (state.feature_map.clone(), state.program.clone())
            else {
                return Err(Status::failed_precondition(
                    "feature map and scoring program must be loaded before ScoreBatch",
                ));
            };

            let scored = req
                .states
                .iter()
                .map(|input| {
                    if let Some(err) = check_framebuffer(input, map.frame.as_ref()) {
                        return Scored {
                            result: pb::ScoreResult {
                                node_ref: input.node_ref.clone(),
                                error: Some(err),
                                ..Default::default()
                            },
                            insert: None,
                            novelty: None,
                        };
                    }
                    match score_state(&map, &program, &state.archives.count, &input.feature_bytes) {
                        Err(e) => {
                            let kind = match &e {
                                scorer_features::DecodeError::LenMismatch { .. } => {
                                    pb::ItemErrorKind::FeatureLenMismatch
                                }
                                scorer_features::DecodeError::BadBcd { .. } => {
                                    pb::ItemErrorKind::DecodeFailed
                                }
                            };
                            Scored {
                                result: pb::ScoreResult {
                                    node_ref: input.node_ref.clone(),
                                    error: Some(item_error(kind, e.to_string())),
                                    ..Default::default()
                                },
                                insert: None,
                                novelty: None,
                            }
                        }
                        Ok(s) => {
                            let decoded = if req.return_decoded {
                                s.decoded
                                    .values
                                    .iter()
                                    .zip(s.validity.iter())
                                    .map(|(v, ok)| match (v, ok) {
                                        (_, false) => f64::NAN,
                                        (scorer_features::FeatureValue::UInt(v), _) => *v as f64,
                                        (scorer_features::FeatureValue::Int(v), _) => *v as f64,
                                        (scorer_features::FeatureValue::Flags(v), _) => *v as f64,
                                        (scorer_features::FeatureValue::Raw, _) => f64::NAN,
                                    })
                                    .collect()
                            } else {
                                Vec::new()
                            };
                            let result = pb::ScoreResult {
                                node_ref: input.node_ref.clone(),
                                error: None,
                                progress_score: s.eval.progress_score,
                                novelty_score: s.novelty_score,
                                state_hash: s.state_hash.to_vec(),
                                goal_hit: s.eval.goal_hit,
                                duplicate: s.duplicate,
                                stage: s.eval.stage,
                                prune: s.eval.prune,
                                decoded,
                                component_breakdown: s
                                    .eval
                                    .components
                                    .iter()
                                    .map(|c| pb::ComponentScore {
                                        name: c.name.clone(),
                                        value: c.value,
                                        unlocked: c.unlocked,
                                    })
                                    .collect(),
                                novelty_detail: Some(pb::NoveltyDetail {
                                    count_novelty: s.count_novelty,
                                    cell_key: s.cell_key,
                                    cell_count: s.cell_count,
                                    visual_novelty: 0.0,
                                    phash: 0,
                                    phash_min_hamming: 0,
                                    rnd_error: 0.0,
                                    knn_distance: 0.0,
                                }),
                            };
                            Scored {
                                insert: Some((s.state_hash, s.cell_key)),
                                novelty: Some(s.count_novelty),
                                result,
                            }
                        }
                    }
                })
                .collect();
            (scored, state.archives.seq)
        };

        // ---- commit phase -------------------------------------------------
        // Commit (inserts in item order + seq++), response construction, and
        // the dedup-window record all happen inside ONE write-lock critical
        // section: a concurrent retry of the same client_batch_id must
        // either see the recorded response (and replay it) or lose the race
        // entirely — a gap between commit and record would let it
        // double-apply the archive mutation (adversarial-review finding 1).
        let response = if score_only {
            pb::ScoreBatchResponse {
                client_batch_id: req.client_batch_id.clone(),
                archive_seq: epoch_seq,
                results: results
                    .iter_mut()
                    .map(|s| std::mem::take(&mut s.result))
                    .collect(),
            }
        } else {
            let mut state = ctx.state.write();
            // a concurrent retry of the same id may have landed between the
            // locks; replay its recorded response instead of double-applying
            if !req.client_batch_id.is_empty() {
                if let Some(bytes) = state.archives.recent_batches.get(&req.client_batch_id) {
                    ctx.stats
                        .retries_deduped_total
                        .fetch_add(1, Ordering::Relaxed);
                    let resp = pb::ScoreBatchResponse::decode(bytes)
                        .map_err(|e| Status::internal(format!("recorded response: {e}")))?;
                    return Ok(Response::new(resp));
                }
            }
            for s in &results {
                if let Some((hash, key)) = &s.insert {
                    state.archives.count.commit_scored(hash, *key);
                }
            }
            // seq counts APPLIED batches — including batches whose items all
            // errored (they consumed a client_batch_id and were recorded in
            // the dedup window; pinned by test all_error_batch_still_applies)
            state.archives.seq += 1;
            let response = pb::ScoreBatchResponse {
                client_batch_id: req.client_batch_id.clone(),
                archive_seq: state.archives.seq,
                results: results
                    .iter_mut()
                    .map(|s| std::mem::take(&mut s.result))
                    .collect(),
            };
            if !req.client_batch_id.is_empty() {
                state
                    .archives
                    .recent_batches
                    .record(req.client_batch_id.clone(), response.encode_to_vec());
            }
            response
        };

        // ---- stats ---------------------------------------------------------
        ctx.stats
            .states_total
            .fetch_add(response.results.len() as u64, Ordering::Relaxed);
        for r in &response.results {
            if r.error.is_some() {
                ctx.stats.item_errors_total.fetch_add(1, Ordering::Relaxed);
            }
            if r.duplicate {
                ctx.stats.duplicates_total.fetch_add(1, Ordering::Relaxed);
            }
            if r.goal_hit {
                ctx.stats.goal_hits_total.fetch_add(1, Ordering::Relaxed);
            }
            if r.prune {
                ctx.stats
                    .prune_verdicts_total
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
        ctx.stats.record_batch(
            started.elapsed().as_micros() as u64,
            results.iter().filter_map(|s| s.novelty),
        );

        Ok(Response::new(response))
    }

    async fn load_feature_map(
        &self,
        request: Request<pb::LoadFeatureMapRequest>,
    ) -> Result<Response<pb::LoadFeatureMapResponse>, Status> {
        let req = request.into_inner();
        validate_id("experiment_id", &req.experiment_id)?;
        let bytes = match req.source {
            Some(pb::load_feature_map_request::Source::InlineYaml(b)) => b,
            Some(pb::load_feature_map_request::Source::ArtifactRef(_)) => {
                return Err(Status::unimplemented(
                    "artifact_ref fetching is feature-flagged off in this build; use inline_yaml",
                ))
            }
            None => return Err(Status::invalid_argument("source is required")),
        };
        let layout = proto_layout(req.layout.as_ref())?;
        let frame = req.frame.as_ref().map(|f| FrameSpec {
            width: f.width,
            height: f.height,
            stride: f.stride,
            format: f.format,
        });

        let doc = parse_feature_map(&bytes)
            .map_err(|e| Status::invalid_argument(format!("feature map: {e}")))?;
        let (map, warnings) = compile(&doc, &bytes, &layout, frame).map_err(|errs| {
            Status::invalid_argument(format!(
                "feature map validation failed: [{}]",
                errs.iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            ))
        })?;
        let map = Arc::new(map);

        let ctx = self
            .registry
            .get_or_create(&req.experiment_id, self.config.batch_dedup_window);
        let mut state = ctx.state.write();

        if let Some(existing) = &state.feature_map {
            let identical = existing.map_hash == map.map_hash && existing.layout == map.layout;
            if identical {
                // idempotent reload: no-op success. This also covers
                // rebin=true with a byte-identical artifact — a real re-bin
                // requires a NEW map version; same-hash must never drop the
                // cell archive (spec-audit finding 9).
            } else if state.archives.is_empty() {
                state.archives.bound_map_hash = map.map_hash;
                state.archives.count.rebin(map.map_hash); // fresh empty bind
                state.feature_map = Some(map.clone());
                state.program = None; // must be (re)loaded against the new map
            } else if req.rebin {
                // re-bin rule (API.md §1.2): the revision may change ONLY
                // discretize parameters and meta.version. The stable-layout
                // hash covers stable fields; additionally require the full
                // field list unchanged in everything except discretize —
                // otherwise volatile-field insertion would shift FieldIds
                // under the kept program bytecode (spec-audit finding 9).
                if existing.stable_layout_hash != map.stable_layout_hash {
                    return Err(Status::failed_precondition(
                        "rebin=true load must not change the stable layout (a re-bin may change binning, never hash identity)",
                    ));
                }
                let fields_match = existing.fields.len() == map.fields.len()
                    && existing.fields.iter().zip(map.fields.iter()).all(|(a, b)| {
                        a.name == b.name
                            && a.region == b.region
                            && a.region_offset == b.region_offset
                            && a.ty == b.ty
                            && a.stability == b.stability
                    });
                if !fields_match {
                    return Err(Status::failed_precondition(
                        "rebin=true load may change only discretize parameters and meta.version; the field list (names, offsets, types, stability) must be unchanged",
                    ));
                }
                if existing.layout != map.layout {
                    return Err(Status::failed_precondition(
                        "compiled layout must not change across a re-bin while archives are non-empty",
                    ));
                }
                tracing::warn!(
                    experiment = %req.experiment_id,
                    dropped_cells = state.archives.count.cells.len(),
                    "re-bin: dropping cell-count archive (cheap to rebuild); seen-set retained"
                );
                state.archives.count.rebin(map.map_hash);
                state.archives.bound_map_hash = map.map_hash;
                state.feature_map = Some(map.clone());
                // program keeps working: FieldIds are unchanged (enforced
                // just above)
            } else if existing.map_hash != map.map_hash {
                return Err(Status::failed_precondition(format!(
                    "archive bound to feature_map_hash blake3:{}, got blake3:{}",
                    hex::encode_upper_lower(&existing.map_hash),
                    hex::encode_upper_lower(&map.map_hash),
                )));
            } else {
                // same artifact, different layout, non-empty archives
                return Err(Status::failed_precondition(
                    "compiled layout differs from the registered one while archives are non-empty",
                ));
            }
        } else {
            state.archives.bound_map_hash = map.map_hash;
            state.archives.count.rebin(map.map_hash);
            state.feature_map = Some(map.clone());
        }

        Ok(Response::new(pb::LoadFeatureMapResponse {
            feature_map_hash: map.map_hash.to_vec(),
            field_count: map.fields.len() as u32,
            feature_bytes_len: map.total_len as u32,
            warnings: warnings.into_iter().map(|w| w.0).collect(),
        }))
    }

    async fn load_scoring_program(
        &self,
        request: Request<pb::LoadScoringProgramRequest>,
    ) -> Result<Response<pb::LoadScoringProgramResponse>, Status> {
        let req = request.into_inner();
        validate_id("experiment_id", &req.experiment_id)?;
        let bytes = match req.source {
            Some(pb::load_scoring_program_request::Source::InlineYaml(b)) => b,
            Some(pb::load_scoring_program_request::Source::ArtifactRef(_)) => {
                return Err(Status::unimplemented(
                    "artifact_ref fetching is feature-flagged off in this build; use inline_yaml",
                ))
            }
            None => return Err(Status::invalid_argument("source is required")),
        };
        let ctx = self
            .registry
            .get(&req.experiment_id)
            .ok_or_else(|| Status::failed_precondition("feature map must be loaded first"))?;
        let mut state = ctx.state.write();
        let map = state
            .feature_map
            .clone()
            .ok_or_else(|| Status::failed_precondition("feature map must be loaded first"))?;

        let (program, warnings) = compile_program(&bytes, &map).map_err(|errs| {
            Status::invalid_argument(format!(
                "scoring program compile failed: [{}]",
                errs.iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            ))
        })?;
        let program = Arc::new(program);

        if let Some(existing) = &state.program {
            if existing.program_hash != program.program_hash && !state.archives.is_empty() {
                return Err(Status::failed_precondition(format!(
                    "archive bound to scoring_program_hash blake3:{}, got blake3:{}",
                    hex::encode_upper_lower(&existing.program_hash),
                    hex::encode_upper_lower(&program.program_hash),
                )));
            }
        }
        state.archives.bound_program_hash = program.program_hash;
        state.program = Some(program.clone());

        Ok(Response::new(pb::LoadScoringProgramResponse {
            program_hash: program.program_hash.to_vec(),
            component_names: program.component_names(),
            goal_expr: program.goal_expr.clone(),
            warnings,
            stage_names: program.stage_names(),
        }))
    }

    async fn checkpoint_archive(
        &self,
        request: Request<pb::CheckpointArchiveRequest>,
    ) -> Result<Response<pb::CheckpointArchiveResponse>, Status> {
        let req = request.into_inner();
        validate_id("experiment_id", &req.experiment_id)?;
        validate_id("checkpoint_id", &req.checkpoint_id)?;
        let ctx = self.experiment(&req.experiment_id)?;
        let state = ctx.state.write(); // write lock fences straggler batches
        if state.feature_map.is_none() || state.program.is_none() {
            return Err(Status::failed_precondition(
                "artifacts must be loaded before checkpointing",
            ));
        }
        // fsync-heavy blocking I/O: block_in_place keeps the tokio worker
        // thread usable by others while the (intentional) per-experiment
        // write-lock fence holds (adversarial-review finding 11)
        let info = tokio::task::block_in_place(|| {
            scorer_archive::checkpoint(
                &self.config.data_dir,
                &req.experiment_id,
                &req.checkpoint_id,
                &state.archives,
                self.clock.as_ref(),
            )
        })
        .map_err(map_archive_err)?;
        let protect = state.last_restored.clone();
        drop(state);
        let _ = scorer_archive::prune_checkpoints(
            &self.config.data_dir,
            &req.experiment_id,
            self.config.keep_checkpoints,
            protect.as_deref(),
        );
        Ok(Response::new(pb::CheckpointArchiveResponse {
            archive_ref: info.archive_ref,
            archive_hash: info.archive_hash.to_vec(),
            archive_seq: info.archive_seq,
            cell_count: info.cell_count,
            phash_count: 0,
            embedding_count: 0,
            blob_bytes: info.blob_bytes,
        }))
    }

    async fn restore_archive(
        &self,
        request: Request<pb::RestoreArchiveRequest>,
    ) -> Result<Response<pb::RestoreArchiveResponse>, Status> {
        let req = request.into_inner();
        validate_id("experiment_id", &req.experiment_id)?;
        validate_id("checkpoint_id", &req.checkpoint_id)?;
        let ctx = self.experiment(&req.experiment_id)?;
        let mut state = ctx.state.write();
        let (Some(map), Some(program)) = (state.feature_map.clone(), state.program.clone()) else {
            return Err(Status::failed_precondition(
                "artifacts must be loaded before restore",
            ));
        };
        let (mut archives, info) = tokio::task::block_in_place(|| {
            scorer_archive::restore(
                &self.config.data_dir,
                &req.experiment_id,
                &req.checkpoint_id,
                &req.archive_ref,
            )
        })
        .map_err(map_archive_err)?;
        // the serialized window capacity must not override config
        // (adversarial-review finding 8)
        archives
            .recent_batches
            .set_capacity(self.config.batch_dedup_window);
        // bound hashes must match the currently loaded artifacts; mismatch
        // ⇒ FAILED_PRECONDITION and NOTHING is loaded (INTEGRATION §3.2)
        if info.bound_feature_map_hash != map.map_hash
            || info.bound_scoring_program_hash != program.program_hash
        {
            return Err(Status::failed_precondition(
                "archive bound to different artifact hashes; load the matching artifact versions first",
            ));
        }
        let seq = archives.seq;
        let cells = archives.count.cells.len() as u64;
        state.archives = archives;
        state.last_restored = Some(req.checkpoint_id.clone());
        Ok(Response::new(pb::RestoreArchiveResponse {
            archive_seq: seq,
            cell_count: cells,
            phash_count: 0,
            embedding_count: 0,
            bound_feature_map_hash: info.bound_feature_map_hash.to_vec(),
            bound_scoring_program_hash: info.bound_scoring_program_hash.to_vec(),
        }))
    }

    async fn replay_commits(
        &self,
        request: Request<pb::ReplayCommitsRequest>,
    ) -> Result<Response<pb::ReplayCommitsResponse>, Status> {
        let req = request.into_inner();
        let ctx = self.experiment(&req.experiment_id)?;
        if req.states.len() > self.config.max_replay_items {
            return Err(Status::invalid_argument(format!(
                "{} items exceeds max {} per call; chunk the list",
                req.states.len(),
                self.config.max_replay_items
            )));
        }
        let mut state = ctx.state.write();
        if state.feature_map.is_none() || state.program.is_none() {
            return Err(Status::failed_precondition(
                "artifacts must be loaded before ReplayCommits",
            ));
        }
        let (mut applied, mut skipped) = (0u64, 0u64);
        for item in &req.states {
            let hash = to_32(&item.state_hash, "state_hash")?;
            match state.archives.count.replay(&hash, item.cell_key) {
                scorer_novelty::ReplayOutcome::Applied => applied += 1,
                scorer_novelty::ReplayOutcome::Skipped => skipped += 1,
            }
        }
        // no seq bump, no dedup-window entry (API.md §1.3)
        Ok(Response::new(pb::ReplayCommitsResponse {
            applied,
            skipped,
        }))
    }

    async fn stats(
        &self,
        request: Request<pb::StatsRequest>,
    ) -> Result<Response<pb::StatsResponse>, Status> {
        let req = request.into_inner();
        let mut resp = pb::StatsResponse {
            gpu: Some(pb::GpuInfo {
                present: false,
                name: String::new(),
                mem_used: 0,
                backend: "cpu".into(),
            }),
            ..Default::default()
        };
        let contexts = if req.experiment_id.is_empty() {
            self.registry.all()
        } else {
            vec![self.experiment(&req.experiment_id)?]
        };
        for ctx in &contexts {
            resp.batches_total += ctx.stats.batches_total.load(Ordering::Relaxed);
            resp.states_total += ctx.stats.states_total.load(Ordering::Relaxed);
            resp.item_errors_total += ctx.stats.item_errors_total.load(Ordering::Relaxed);
            resp.goal_hits_total += ctx.stats.goal_hits_total.load(Ordering::Relaxed);
        }
        if let [ctx] = &contexts[..] {
            let state = ctx.state.read();
            resp.dedup_rate = ctx.stats.dedup_rate();
            resp.cell_count = state.archives.count.cells.len() as u64;
            resp.mean_count_novelty_last_1k = ctx.stats.mean_count_novelty_last_1k();
            resp.archive_seq = state.archives.seq;
            let (p50, p90, p99, max) = ctx.stats.latency_percentiles();
            resp.batch_latency = Some(pb::LatencyHistogram {
                p50_us: p50,
                p90_us: p90,
                p99_us: p99,
                max_us: max,
            });
            if let Some(map) = &state.feature_map {
                resp.loaded_feature_map_hash = map.map_hash.to_vec();
            }
            if let Some(program) = &state.program {
                resp.loaded_scoring_program_hash = program.program_hash.to_vec();
            }
        }
        Ok(Response::new(resp))
    }

    async fn health(
        &self,
        _request: Request<pb::HealthRequest>,
    ) -> Result<Response<pb::HealthResponse>, Status> {
        Ok(Response::new(pb::HealthResponse {
            status: pb::ServingStatus::Serving as i32,
            version: crate::version_string(),
        }))
    }
}

fn map_archive_err(e: scorer_archive::ArchiveError) -> Status {
    use scorer_archive::ArchiveError::*;
    match e {
        NotFound(p) => Status::not_found(format!("checkpoint blob missing: {}", p.display())),
        DataLoss(d) => Status::data_loss(d),
        BadFormat(d) => Status::data_loss(format!("bad archive format: {d}")),
        Io { path, source } => Status::internal(format!("io at {}: {source}", path.display())),
    }
}

mod hex {
    pub fn encode_upper_lower(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }
}
