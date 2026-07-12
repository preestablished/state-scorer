# Proto Audit — control-plane `proto-v0.2.0` vs state-scorer API.md

- **Proto under audit:** control-plane
  `crates/determinism-proto/proto/determinism/scorer/v1/scorer.proto`
  at tag `proto-v0.2.0` (commit `1a9fb946b48f6bf5b328823a5e2004aa075ff79c`),
  file blake3 `048fa5b98e9642d834f744c540ecb4da19b95e60a50ff99808fe818f8c368192`,
  sha256 `d8cda3e1ab818ba34f054425c161b2f636d7357ee26e60edf3b0dca023fb193a`.
  Verified identical to control-plane `main` at audit time
  (`git diff proto-v0.2.0 main -- …scorer.proto` empty).
- **Spec:** `~/.agents/projects/determinism/docs/state-scorer/API.md` §1
  (this repo's API.md is the spec the proto must implement, per its header).
- **Method:** every RPC, message, field (name, number, type, oneof
  membership), and enum variant/value compared both directions
  (spec→proto: nothing missing; proto→spec: nothing extra).
- **Audit date:** 2026-07-12. **Result: zero unresolved divergences.**

## Service RPCs (8/8)

| RPC | Spec | Proto | Verdict |
|---|---|---|---|
| ScoreBatch | ScoreBatchRequest → ScoreBatchResponse | same | matches |
| LoadFeatureMap | LoadFeatureMapRequest → LoadFeatureMapResponse | same | matches |
| LoadScoringProgram | LoadScoringProgramRequest → LoadScoringProgramResponse | same | matches |
| CheckpointArchive | CheckpointArchiveRequest → CheckpointArchiveResponse | same | matches |
| RestoreArchive | RestoreArchiveRequest → RestoreArchiveResponse | same | matches |
| ReplayCommits | ReplayCommitsRequest → ReplayCommitsResponse | same | matches |
| Stats | StatsRequest → StatsResponse | same | matches |
| Health | HealthRequest → HealthResponse | same | matches |

## Messages and enums

| Message/enum | Fields checked | Verdict |
|---|---|---|
| ScoreBatchRequest | experiment_id=1 string, states=2 repeated StateInput, archive_update=3 ArchiveUpdateMode, client_batch_id=4 string, return_decoded=5 bool | matches |
| ArchiveUpdateMode | UNSPECIFIED=0, SCORE_AND_INSERT=1, SCORE_ONLY=2 | matches |
| StateInput | node_ref=1, feature_bytes=2, oneof framebuffer{fb_lz4=3, fb_raw=4, fb_blob_ref=5}, fb_meta=6 | matches |
| FramebufferMeta | width=1, height=2, format=3 PixelFormat, uncompressed_len=4 | matches |
| PixelFormat | UNSPECIFIED=0, RGB888=1, RGB555_LE=2, GRAY8=3, XRGB8888=4 | matches |
| ScoreBatchResponse | client_batch_id=1, archive_seq=2 uint64, results=3 repeated ScoreResult | matches |
| ScoreResult | node_ref=1, error=2 ItemError, progress_score=3 double, novelty_score=4 double, state_hash=5 bytes, goal_hit=6 bool, duplicate=7 bool, component_breakdown=8, novelty_detail=9, stage=10 uint32, prune=11 bool, decoded=12 repeated double | matches (declaration order differs — spec lists 10–12 before 8–9; field numbers/types identical, wire-equivalent) |
| ComponentScore | name=1, value=2 double, unlocked=3 bool | matches |
| NoveltyDetail | count_novelty=1, cell_key=2 uint64, cell_count=3 uint32, visual_novelty=4, phash=5 uint64, phash_min_hamming=6 uint32, rnd_error=7, knn_distance=8 | matches |
| ItemError | kind=1 ItemErrorKind, detail=2 string | matches |
| ItemErrorKind | UNSPECIFIED=0, FEATURE_LEN_MISMATCH=1, DECODE_FAILED=2, FB_META_MISMATCH=3, FB_DECOMPRESS_FAILED=4, FB_REF_UNSUPPORTED=5 | matches |
| LoadFeatureMapRequest | experiment_id=1, oneof source{inline_yaml=2 bytes, artifact_ref=3 string}, layout=4 CompiledLayout, frame=5 FrameSpec, rebin=6 bool | matches |
| LoadFeatureMapResponse | feature_map_hash=1 bytes, field_count=2 uint32, feature_bytes_len=3 uint32, warnings=4 repeated string | matches |
| CompiledLayout | ranges=1 repeated ExtractRange | matches |
| ExtractRange | region=1 string, layout_version=2 uint32, offset=3 uint64, len=4 uint32 | matches |
| FrameSpec | width=1, height=2, stride=3, format=4 PixelFormat | matches |
| LoadScoringProgramRequest | experiment_id=1, oneof source{inline_yaml=2, artifact_ref=3} | matches |
| LoadScoringProgramResponse | program_hash=1 bytes, component_names=2, goal_expr=3 string, warnings=4, stage_names=5 | matches |
| CheckpointArchiveRequest | experiment_id=1, checkpoint_id=2 | matches |
| CheckpointArchiveResponse | archive_ref=1 string, archive_hash=2 bytes, archive_seq=3, cell_count=4, phash_count=5, embedding_count=6, blob_bytes=7 (all uint64) | matches |
| RestoreArchiveRequest | experiment_id=1, checkpoint_id=2, archive_ref=3 | matches |
| RestoreArchiveResponse | archive_seq=1, cell_count=2, phash_count=3, embedding_count=4, bound_feature_map_hash=5 bytes, bound_scoring_program_hash=6 bytes | matches |
| ReplayCommitsRequest | experiment_id=1, states=2 repeated CommittedState | matches |
| CommittedState | state_hash=1 bytes, cell_key=2 uint64 | matches |
| ReplayCommitsResponse | applied=1 uint64, skipped=2 uint64 | matches |
| StatsRequest | experiment_id=1 | matches |
| StatsResponse | batches_total=1, states_total=2, item_errors_total=3, dedup_rate=4 double, cell_count=5, mean_count_novelty_last_1k=6 double, phash_count=7, embedding_count=8, archive_seq=9, goal_hits_total=10, batch_latency=11 LatencyHistogram, gpu=12 GpuInfo, loaded_feature_map_hash=13 bytes, loaded_scoring_program_hash=14 bytes | matches |
| LatencyHistogram | p50_us=1, p90_us=2, p99_us=3, max_us=4 (uint64) | matches (spec names it inline as `{p50_us, p90_us, p99_us, max_us}` — same shape) |
| GpuInfo | present=1 bool, name=2 string, mem_used=3 uint64, backend=4 string | matches (spec comment enumerates backend values; string type identical) |
| HealthRequest | (empty) | matches |
| HealthResponse | status=1 ServingStatus, version=2 string | matches |
| ServingStatus | SERVING_STATUS_UNSPECIFIED=0, SERVING=1, NOT_SERVING=2 | matches (spec comment shows `SERVING \| NOT_SERVING`; the proto adds the mandatory proto3 zero value — not a semantic divergence) |

## Divergences requiring a control-plane change request

None.
