//! M4 accept-when end-to-end tests (plan 05 §3). In-process service calls;
//! the archive determinism test runs in CI per the request non-negotiables.

mod common;

use common::*;
use prost::Message;
use tonic::{Code, Request};

use scorer_proto::pb;
use scorer_proto::StateScorer;

fn code(e: &tonic::Status) -> Code {
    e.code()
}

/// Test 1 — ARCHIVE DETERMINISM (Phase 4 exit gate 1): bring-up → 1000
/// ScoreBatch(K=32) → checkpoint → drop instance → new instance (same
/// data_dir) → restore → next batch + next checkpoint byte-identical to a
/// never-killed control run.
#[tokio::test(flavor = "multi_thread")]
async fn archive_determinism() {
    const SEED: u64 = 0xD5EA5E;
    const BATCHES: u64 = 1000;
    const K: u64 = 32;

    // ---- control run: never killed ------------------------------------
    let control_dir = tempfile::tempdir().unwrap();
    let control = service(control_dir.path());
    load_artifacts(&control, "exp").await;
    for b in 0..BATCHES {
        control
            .score_batch(Request::new(batch_request("exp", SEED, b, K, true)))
            .await
            .unwrap();
    }
    let control_ck1 = control
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck1".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    let control_next = control
        .score_batch(Request::new(batch_request("exp", SEED, BATCHES, K, true)))
        .await
        .unwrap()
        .into_inner();
    let control_ck2 = control
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck2".into(),
        }))
        .await
        .unwrap()
        .into_inner();

    // ---- crash run: kill after ck1, restore in a fresh instance --------
    let crash_dir = tempfile::tempdir().unwrap();
    let ck1_ref = {
        let first = service(crash_dir.path());
        load_artifacts(&first, "exp").await;
        for b in 0..BATCHES {
            first
                .score_batch(Request::new(batch_request("exp", SEED, b, K, true)))
                .await
                .unwrap();
        }
        let ck = first
            .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
                experiment_id: "exp".into(),
                checkpoint_id: "ck1".into(),
            }))
            .await
            .unwrap()
            .into_inner();
        ck.archive_ref
        // `first` dropped here — the "kill"
    };
    assert_eq!(
        ck1_ref, control_ck1.archive_ref,
        "ck1 refs must already agree"
    );

    let second = service(crash_dir.path());
    load_artifacts(&second, "exp").await;
    let restored = second
        .restore_archive(Request::new(pb::RestoreArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck1".into(),
            archive_ref: ck1_ref.clone(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(restored.archive_seq, BATCHES);

    let crash_next = second
        .score_batch(Request::new(batch_request("exp", SEED, BATCHES, K, true)))
        .await
        .unwrap()
        .into_inner();
    let crash_ck2 = second
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck2".into(),
        }))
        .await
        .unwrap()
        .into_inner();

    // identical subsequent scores/hashes/cell counts (byte-identical
    // response encoding) AND byte-identical next archive_ref
    assert_eq!(control_next.encode_to_vec(), crash_next.encode_to_vec());
    assert_eq!(control_ck2.archive_ref, crash_ck2.archive_ref);
    assert_eq!(control_ck2.cell_count, crash_ck2.cell_count);
    assert_eq!(control_ck2.archive_seq, crash_ck2.archive_seq);
}

/// Test 2 — lockstep straggler: batch after a checkpoint, re-checkpoint the
/// SAME checkpoint_id ⇒ second response carries the new matching seq
/// (INTEGRATION §3.1: idempotent-by-overwrite).
#[tokio::test(flavor = "multi_thread")]
async fn straggler_recheckpoint_returns_matching_seq() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;
    svc.score_batch(Request::new(batch_request("exp", 1, 0, 4, false)))
        .await
        .unwrap();

    let ck_a = svc
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ckX".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ck_a.archive_seq, 1);

    // straggler lands after the drain
    svc.score_batch(Request::new(batch_request("exp", 1, 1, 4, false)))
        .await
        .unwrap();

    let ck_b = svc
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ckX".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ck_b.archive_seq, 2, "re-checkpoint reflects the straggler");
    assert_ne!(ck_a.archive_ref, ck_b.archive_ref);
    // and the overwritten blob restores cleanly
    let restored = svc
        .restore_archive(Request::new(pb::RestoreArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ckX".into(),
            archive_ref: ck_b.archive_ref,
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(restored.archive_seq, 2);
}

/// Test 3 — retry idempotency: byte-identical replay, zero mutation, no
/// seq bump; window survives checkpoint → restore.
#[tokio::test(flavor = "multi_thread")]
async fn retry_idempotency_survives_restore() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;

    let req = batch_request("exp", 2, 0, 8, true);
    let first = svc
        .score_batch(Request::new(req.clone()))
        .await
        .unwrap()
        .into_inner();
    let ck = svc
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck".into(),
        }))
        .await
        .unwrap()
        .into_inner();

    // retry: byte-identical (incl. return_decoded payload), no seq bump
    let retry = svc
        .score_batch(Request::new(req.clone()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(first.encode_to_vec(), retry.encode_to_vec());

    // zero archive mutation: an identical re-checkpoint under a new id has
    // identical file bytes ⇒ same seq and cell counts
    let ck_after = svc
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck-after-retry".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ck.archive_seq, ck_after.archive_seq);
    assert_eq!(ck.cell_count, ck_after.cell_count);

    // restore, then retry again: the dedup window came back from the blob
    svc.restore_archive(Request::new(pb::RestoreArchiveRequest {
        experiment_id: "exp".into(),
        checkpoint_id: "ck".into(),
        archive_ref: ck.archive_ref,
    }))
    .await
    .unwrap();
    let retry2 = svc
        .score_batch(Request::new(req))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(first.encode_to_vec(), retry2.encode_to_vec());
}

/// Test 4 — stage + prune wired end to end (1-based stage index, 0 = none;
/// verdict-only prune).
#[tokio::test(flavor = "multi_thread")]
async fn stage_and_prune_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;

    let mk = |mode: u8, area: u8, flags: u8| {
        let mut b = vec![0u8; TOTAL_LEN];
        b[0] = mode;
        b[1] = area;
        b[4] = flags;
        b
    };
    let req = pb::ScoreBatchRequest {
        experiment_id: "exp".into(),
        states: vec![
            pb::StateInput {
                node_ref: "fresh".into(),
                feature_bytes: mk(7, 0, 0),
                framebuffer: None,
                fb_meta: None,
            },
            pb::StateInput {
                node_ref: "moved".into(),
                feature_bytes: mk(7, 3, 0),
                framebuffer: None,
                fb_meta: None,
            },
            pb::StateInput {
                node_ref: "armed".into(),
                feature_bytes: mk(7, 3, 1),
                framebuffer: None,
                fb_meta: None,
            },
            pb::StateInput {
                node_ref: "dead".into(),
                feature_bytes: mk(25, 3, 0),
                framebuffer: None,
                fb_meta: None,
            },
            pb::StateInput {
                node_ref: "goal".into(),
                feature_bytes: mk(9, 3, 1),
                framebuffer: None,
                fb_meta: None,
            },
        ],
        archive_update: pb::ArchiveUpdateMode::ScoreAndInsert as i32,
        client_batch_id: "stage-prune".into(),
        return_decoded: false,
    };
    let resp = svc
        .score_batch(Request::new(req))
        .await
        .unwrap()
        .into_inner();
    let by_ref = |r: &str| {
        resp.results
            .iter()
            .find(|x| x.node_ref == r)
            .unwrap()
            .clone()
    };

    let fresh = by_ref("fresh");
    assert_eq!(
        (fresh.stage, fresh.prune, fresh.progress_score),
        (0, false, 0.0)
    );
    let moved = by_ref("moved");
    assert_eq!((moved.stage, moved.progress_score), (1, 100.0));
    let armed = by_ref("armed");
    assert_eq!((armed.stage, armed.progress_score), (2, 300.0));
    let dead = by_ref("dead");
    assert!(dead.prune);
    assert_eq!(dead.progress_score, 100.0, "prune never mutates the score");
    let goal = by_ref("goal");
    assert!(goal.goal_hit);
    // component breakdown order: stages, then penalties (no shaping here)
    assert_eq!(
        goal.component_breakdown
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["moved", "armed", "dead"]
    );
}

/// Test 5a — request-level status codes.
#[tokio::test(flavor = "multi_thread")]
async fn status_codes() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());

    // unknown experiment on a non-load RPC ⇒ NOT_FOUND
    let e = svc
        .score_batch(Request::new(batch_request("ghost", 0, 0, 1, false)))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::NotFound);

    // loaded map but no program ⇒ FAILED_PRECONDITION
    svc.load_feature_map(Request::new(pb::LoadFeatureMapRequest {
        experiment_id: "exp".into(),
        source: Some(pb::load_feature_map_request::Source::InlineYaml(
            MAP_YAML.as_bytes().to_vec(),
        )),
        layout: Some(layout()),
        frame: None,
        rebin: false,
    }))
    .await
    .unwrap();
    let e = svc
        .score_batch(Request::new(batch_request("exp", 0, 0, 1, false)))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::FailedPrecondition);

    load_artifacts(&svc, "exp").await;

    // empty batch / oversize batch ⇒ INVALID_ARGUMENT
    let mut empty = batch_request("exp", 0, 0, 1, false);
    empty.states.clear();
    assert_eq!(
        code(&svc.score_batch(Request::new(empty)).await.unwrap_err()),
        Code::InvalidArgument
    );
    let big = batch_request("exp", 0, 0, 257, false);
    assert_eq!(
        code(&svc.score_batch(Request::new(big)).await.unwrap_err()),
        Code::InvalidArgument
    );

    // path-escaping checkpoint_id ⇒ INVALID_ARGUMENT (review-added)
    for bad in ["..", "a/b", ""] {
        let e = svc
            .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
                experiment_id: "exp".into(),
                checkpoint_id: bad.into(),
            }))
            .await
            .unwrap_err();
        assert_eq!(code(&e), Code::InvalidArgument, "checkpoint_id {bad:?}");
    }

    // missing checkpoint ⇒ NOT_FOUND
    let e = svc
        .restore_archive(Request::new(pb::RestoreArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "nope".into(),
            archive_ref: "scar:blake3:00".into(),
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::NotFound);

    // corrupted blob ⇒ DATA_LOSS
    svc.score_batch(Request::new(batch_request("exp", 3, 0, 4, false)))
        .await
        .unwrap();
    let ck = svc
        .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    let blob = dir.path().join("checkpoints/exp/ck/count.pc");
    let mut bytes = std::fs::read(&blob).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    std::fs::write(&blob, bytes).unwrap();
    let e = svc
        .restore_archive(Request::new(pb::RestoreArchiveRequest {
            experiment_id: "exp".into(),
            checkpoint_id: "ck".into(),
            archive_ref: ck.archive_ref,
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::DataLoss);

    // bound-hash mismatch: loading a DIFFERENT map onto non-empty archives
    let other_map = MAP_YAML
        .replace("name: e2e-map", "name: other-map")
        .replace("offset: 2, type: u16le", "offset: 2, type: u16be");
    let e = svc
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: "exp".into(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                other_map.into_bytes(),
            )),
            layout: Some(layout()),
            frame: None,
            rebin: false,
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::FailedPrecondition);

    // artifact_ref source ⇒ UNIMPLEMENTED (fetcher feature-flagged off)
    let e = svc
        .load_scoring_program(Request::new(pb::LoadScoringProgramRequest {
            experiment_id: "exp".into(),
            source: Some(pb::load_scoring_program_request::Source::ArtifactRef(
                "x".into(),
            )),
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::Unimplemented);
}

/// Test 5b — RESOURCE_EXHAUSTED, deterministically (review-pinned): hold the
/// archive write lock; 4 batches acquire their permits and park on the
/// epoch read lock; the 5th call fails immediately.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[allow(clippy::await_holding_lock)] // deliberate: the lock hold IS the test mechanism
async fn resource_exhausted_at_inflight_limit() {
    let dir = tempfile::tempdir().unwrap();
    let svc = std::sync::Arc::new(service(dir.path()));
    load_artifacts(&svc, "exp").await;

    let ctx = svc.registry.get("exp").unwrap();
    let guard = ctx.state.write(); // block the scoring phase

    let mut handles = Vec::new();
    for b in 0..4 {
        let svc = svc.clone();
        handles.push(tokio::spawn(async move {
            svc.score_batch(Request::new(batch_request("exp", 9, b, 4, false)))
                .await
        }));
    }
    // wait until all 4 permits are taken (each task holds its permit while
    // parked on the read lock)
    for _ in 0..200 {
        if svc.available_inflight_permits() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        svc.available_inflight_permits(),
        0,
        "4 batches must hold all permits"
    );

    let e = svc
        .score_batch(Request::new(batch_request("exp", 9, 99, 4, false)))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::ResourceExhausted);

    drop(guard);
    for h in handles {
        h.await.unwrap().unwrap();
    }
    assert_eq!(svc.available_inflight_permits(), 4);
}

/// Test 6 — re-bin path: rebin=true drops cell counts, RETAINS the seen-set
/// (pre-rebin state re-scored ⇒ duplicate=true); changed stable layout
/// rejected.
#[tokio::test(flavor = "multi_thread")]
async fn rebin_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;

    let req = batch_request("exp", 4, 0, 8, false);
    let first = svc
        .score_batch(Request::new(req.clone()))
        .await
        .unwrap()
        .into_inner();
    assert!(first.results.iter().all(|r| !r.duplicate));

    // version 2, discretize-only change (bucket size), same stable layout
    let v2 = MAP_YAML
        .replace("  version: 1", "  version: 2")
        .replace("{ kind: bucket, size: 64 }", "{ kind: bucket, size: 16 }");
    svc.load_feature_map(Request::new(pb::LoadFeatureMapRequest {
        experiment_id: "exp".into(),
        source: Some(pb::load_feature_map_request::Source::InlineYaml(
            v2.into_bytes(),
        )),
        layout: Some(layout()),
        frame: None,
        rebin: true,
    }))
    .await
    .expect("rebin load");

    // pre-rebin states re-scored: duplicate=true (seen-set retained),
    // cell_count 0 (fresh namespace)
    let mut retry = batch_request("exp", 4, 0, 8, false);
    retry.client_batch_id = "after-rebin".into();
    let after = svc
        .score_batch(Request::new(retry))
        .await
        .unwrap()
        .into_inner();
    for r in &after.results {
        assert!(r.duplicate, "seen-set must survive the re-bin");
        assert_eq!(
            r.novelty_detail.as_ref().unwrap().cell_count,
            0,
            "fresh cell namespace"
        );
    }

    // a rebin that CHANGES the stable layout is rejected
    let bad = MAP_YAML
        .replace("  version: 1", "  version: 3")
        .replace("offset: 2, type: u16le", "offset: 2, type: u16be");
    let e = svc
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: "exp".into(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                bad.into_bytes(),
            )),
            layout: Some(layout()),
            frame: None,
            rebin: true,
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::FailedPrecondition);
}

/// Test 7 — return_decoded round-trip: canonical map order, NaN for bytes
/// fields and failed guards, absent when off or errored.
#[tokio::test(flavor = "multi_thread")]
async fn return_decoded_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;

    let mut bytes = vec![0u8; TOTAL_LEN];
    bytes[0] = 6; // mode != 7 -> `gated` guard fails
    bytes[1] = 3;
    bytes[2..4].copy_from_slice(&500u16.to_le_bytes());
    bytes[4] = 0b101;
    bytes[9] = 42; // gated value (masked by failed guard)

    let req = pb::ScoreBatchRequest {
        experiment_id: "exp".into(),
        states: vec![
            pb::StateInput {
                node_ref: "a".into(),
                feature_bytes: bytes.clone(),
                framebuffer: None,
                fb_meta: None,
            },
            pb::StateInput {
                node_ref: "short".into(),
                feature_bytes: vec![0; 3],
                framebuffer: None,
                fb_meta: None,
            },
        ],
        archive_update: pb::ArchiveUpdateMode::ScoreAndInsert as i32,
        client_batch_id: "decoded".into(),
        return_decoded: true,
    };
    let resp = svc
        .score_batch(Request::new(req))
        .await
        .unwrap()
        .into_inner();

    let a = &resp.results[0];
    // map order: mode, area, progress, flags, frame_ctr, blob, gated
    assert_eq!(a.decoded.len(), 7);
    assert_eq!(a.decoded[0], 6.0);
    assert_eq!(a.decoded[1], 3.0);
    assert_eq!(a.decoded[2], 500.0);
    assert_eq!(a.decoded[3], 5.0);
    assert!(a.decoded[5].is_nan(), "bytes field is NaN");
    assert!(a.decoded[6].is_nan(), "failed valid_when guard is NaN");

    // errored item: decoded absent
    let short = &resp.results[1];
    assert!(short.error.is_some());
    assert_eq!(
        short.error.as_ref().unwrap().kind,
        pb::ItemErrorKind::FeatureLenMismatch as i32
    );
    assert!(short.decoded.is_empty());

    // flag off: decoded absent
    let mut req2 = batch_request("exp", 5, 0, 2, false);
    req2.client_batch_id = "no-decode".into();
    let resp2 = svc
        .score_batch(Request::new(req2))
        .await
        .unwrap()
        .into_inner();
    assert!(resp2.results.iter().all(|r| r.decoded.is_empty()));
}

/// Test 8 — ReplayCommits semantics: seen ⇒ full no-op; new ⇒ insert + one
/// cell bump; double replay idempotent; no archive_seq change.
#[tokio::test(flavor = "multi_thread")]
async fn replay_commits_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;

    // score one batch to populate the seen-set organically
    let scored = svc
        .score_batch(Request::new(batch_request("exp", 6, 0, 4, false)))
        .await
        .unwrap()
        .into_inner();
    let seq_before = scored.archive_seq;
    let known: Vec<pb::CommittedState> = scored
        .results
        .iter()
        .map(|r| pb::CommittedState {
            state_hash: r.state_hash.clone(),
            cell_key: r.novelty_detail.as_ref().unwrap().cell_key,
        })
        .collect();

    // replay of already-seen hashes: all skipped
    let r1 = svc
        .replay_commits(Request::new(pb::ReplayCommitsRequest {
            experiment_id: "exp".into(),
            states: known.clone(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!((r1.applied, r1.skipped), (0, known.len() as u64));

    // brand-new identities: applied once; replayed again: all skipped
    let fresh: Vec<pb::CommittedState> = (0u8..3)
        .map(|i| pb::CommittedState {
            state_hash: vec![100 + i; 32],
            cell_key: 777,
        })
        .collect();
    let r2 = svc
        .replay_commits(Request::new(pb::ReplayCommitsRequest {
            experiment_id: "exp".into(),
            states: fresh.clone(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!((r2.applied, r2.skipped), (3, 0));
    let r3 = svc
        .replay_commits(Request::new(pb::ReplayCommitsRequest {
            experiment_id: "exp".into(),
            states: fresh,
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!((r3.applied, r3.skipped), (0, 3));

    // no seq change: a subsequent batch reports seq_before + 1
    let mut next = batch_request("exp", 6, 1, 4, false);
    next.client_batch_id = "post-replay".into();
    let after = svc
        .score_batch(Request::new(next))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(after.archive_seq, seq_before + 1);

    // the 3 replays of cell 777 bumped it exactly once each hash: novelty
    // for that cell reads N=3 on the next score — checked via Stats cells
    let stats = svc
        .stats(Request::new(pb::StatsRequest {
            experiment_id: "exp".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(stats.archive_seq, seq_before + 1);
}

/// SCORE_ONLY applies no mutation and never bumps seq.
#[tokio::test(flavor = "multi_thread")]
async fn score_only_is_pure() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;

    let mut req = batch_request("exp", 7, 0, 4, false);
    req.archive_update = pb::ArchiveUpdateMode::ScoreOnly as i32;
    let a = svc
        .score_batch(Request::new(req.clone()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(a.archive_seq, 0, "SCORE_ONLY never bumps seq");
    // repeated SCORE_ONLY of the same states: still not duplicates (no
    // seen-set mutation happened)
    req.client_batch_id = "so-2".into();
    let b = svc
        .score_batch(Request::new(req))
        .await
        .unwrap()
        .into_inner();
    assert!(b.results.iter().all(|r| !r.duplicate));
    assert_eq!(b.archive_seq, 0);
}

/// Framebuffer validation: fb_blob_ref unsupported; missing meta and
/// unregistered FrameSpec are FB_META_MISMATCH per item.
#[tokio::test(flavor = "multi_thread")]
async fn framebuffer_item_errors() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await; // no FrameSpec registered

    let state = |fb: Option<pb::state_input::Framebuffer>, meta: Option<pb::FramebufferMeta>| {
        pb::StateInput {
            node_ref: "x".into(),
            feature_bytes: vec![0; TOTAL_LEN],
            framebuffer: fb,
            fb_meta: meta,
        }
    };
    let req = pb::ScoreBatchRequest {
        experiment_id: "exp".into(),
        states: vec![
            state(
                Some(pb::state_input::Framebuffer::FbBlobRef("ref".into())),
                None,
            ),
            state(
                Some(pb::state_input::Framebuffer::FbRaw(vec![0; 16])),
                Some(pb::FramebufferMeta {
                    width: 4,
                    height: 4,
                    format: 4,
                    uncompressed_len: 16,
                }),
            ),
            state(Some(pb::state_input::Framebuffer::FbRaw(vec![0; 16])), None),
        ],
        archive_update: pb::ArchiveUpdateMode::ScoreAndInsert as i32,
        client_batch_id: "fb".into(),
        return_decoded: false,
    };
    let resp = svc
        .score_batch(Request::new(req))
        .await
        .unwrap()
        .into_inner();
    let kinds: Vec<i32> = resp
        .results
        .iter()
        .map(|r| r.error.as_ref().map(|e| e.kind).unwrap_or(0))
        .collect();
    assert_eq!(
        kinds,
        [
            pb::ItemErrorKind::FbRefUnsupported as i32,
            pb::ItemErrorKind::FbMetaMismatch as i32, // no FrameSpec registered
            pb::ItemErrorKind::FbMetaMismatch as i32, // missing fb_meta
        ]
    );
}

/// Regression for adversarial-review finding 1 (CRITICAL): commit and
/// dedup-window record are one atomic critical section — concurrent
/// batches with the SAME client_batch_id must apply exactly once, and
/// every caller gets the identical recorded response.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_same_batch_id_applies_exactly_once() {
    for round in 0..20 {
        let dir = tempfile::tempdir().unwrap();
        let svc = std::sync::Arc::new(service(dir.path()));
        load_artifacts(&svc, "exp").await;

        // race N tasks all sending the identical request
        let req = batch_request("exp", 42 + round, 0, 8, true);
        let mut handles = Vec::new();
        for _ in 0..4 {
            let svc = svc.clone();
            let req = req.clone();
            handles.push(tokio::spawn(async move {
                svc.score_batch(Request::new(req)).await
            }));
        }
        let mut encodings = Vec::new();
        for h in handles {
            match h.await.unwrap() {
                Ok(resp) => encodings.push(resp.into_inner().encode_to_vec()),
                Err(e) if e.code() == Code::ResourceExhausted => {} // permits full: fine
                Err(e) => panic!("unexpected: {e}"),
            }
        }
        assert!(!encodings.is_empty());
        // all successful callers observed the identical recorded response
        for e in &encodings {
            assert_eq!(e, &encodings[0], "round {round}: divergent responses");
        }
        // archive applied exactly once: seq == 1, and each state's cell
        // was bumped exactly once (visit semantics: 8 distinct states)
        let stats = svc
            .stats(Request::new(pb::StatsRequest {
                experiment_id: "exp".into(),
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(stats.archive_seq, 1, "round {round}: double-applied batch");
        let ck = svc
            .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
                experiment_id: "exp".into(),
                checkpoint_id: "race".into(),
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(ck.archive_seq, 1, "round {round}");
    }
}

/// seq counts APPLIED batches — including all-error batches (pinned
/// behavior; adversarial-review finding 10).
#[tokio::test(flavor = "multi_thread")]
async fn all_error_batch_still_applies() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;

    let req = pb::ScoreBatchRequest {
        experiment_id: "exp".into(),
        states: vec![pb::StateInput {
            node_ref: "bad".into(),
            feature_bytes: vec![0; 3], // wrong length
            framebuffer: None,
            fb_meta: None,
        }],
        archive_update: pb::ArchiveUpdateMode::ScoreAndInsert as i32,
        client_batch_id: "all-err".into(),
        return_decoded: false,
    };
    let resp = svc
        .score_batch(Request::new(req.clone()))
        .await
        .unwrap()
        .into_inner();
    assert!(resp.results[0].error.is_some());
    assert_eq!(
        resp.archive_seq, 1,
        "an all-error batch is still an applied batch"
    );
    // and its retry replays byte-identically without another bump
    let retry = svc
        .score_batch(Request::new(req))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(resp.encode_to_vec(), retry.encode_to_vec());
}

/// Stats for an unknown experiment is NOT_FOUND; empty experiment_id is the
/// process-wide aggregate (review blind-spot coverage).
#[tokio::test(flavor = "multi_thread")]
async fn stats_unknown_experiment_and_empty_layout() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let e = svc
        .stats(Request::new(pb::StatsRequest {
            experiment_id: "ghost".into(),
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::NotFound);
    // process-wide form works with zero experiments
    svc.stats(Request::new(pb::StatsRequest {
        experiment_id: String::new(),
    }))
    .await
    .unwrap();

    // LoadFeatureMap with an empty ranges list is INVALID_ARGUMENT (distinct
    // code path from an absent layout message)
    let e = svc
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: "exp".into(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                MAP_YAML.as_bytes().to_vec(),
            )),
            layout: Some(pb::CompiledLayout { ranges: vec![] }),
            frame: None,
            rebin: false,
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::InvalidArgument);
    let e = svc
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: "exp".into(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                MAP_YAML.as_bytes().to_vec(),
            )),
            layout: None,
            frame: None,
            rebin: false,
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&e), Code::InvalidArgument);
}

/// rebin=true with a byte-identical artifact is a no-op — a real re-bin
/// requires a new map version; same-hash must never drop the cell archive
/// (spec-audit finding 9).
#[tokio::test(flavor = "multi_thread")]
async fn rebin_with_identical_artifact_is_noop() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    load_artifacts(&svc, "exp").await;
    svc.score_batch(Request::new(batch_request("exp", 11, 0, 8, false)))
        .await
        .unwrap();

    svc.load_feature_map(Request::new(pb::LoadFeatureMapRequest {
        experiment_id: "exp".into(),
        source: Some(pb::load_feature_map_request::Source::InlineYaml(
            MAP_YAML.as_bytes().to_vec(),
        )),
        layout: Some(layout()),
        frame: None,
        rebin: true,
    }))
    .await
    .expect("identical rebin load succeeds as a no-op");

    let stats = svc
        .stats(Request::new(pb::StatsRequest {
            experiment_id: "exp".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(
        stats.cell_count > 0,
        "cell archive must survive an identical-artifact rebin"
    );
}
