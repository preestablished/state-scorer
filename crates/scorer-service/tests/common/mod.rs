//! Shared test harness: in-process service construction, a small synthetic
//! map/program pair, and a splitmix64 state generator replayable from
//! (seed, batch_index, item_index) — control and restored runs consume
//! identical sequences by construction (plan 05 §3 test 1).

use std::path::Path;
use std::sync::Arc;

use tonic::Request;

use scorer_archive::FixedClock;
use scorer_proto::pb;
use scorer_proto::StateScorer;
use scorer_service::{Config, ScorerService};

pub const MAP_YAML: &str = include_str!("e2e-map.yaml");
pub const PROGRAM_YAML: &str = include_str!("e2e-program.yaml");

pub const TOTAL_LEN: usize = 10;

pub fn layout() -> pb::CompiledLayout {
    pb::CompiledLayout {
        ranges: vec![pb::ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 0,
            len: TOTAL_LEN as u32,
        }],
    }
}

pub fn service(data_dir: &Path) -> ScorerService {
    let config = Config {
        data_dir: data_dir.to_path_buf(),
        ..Config::default()
    };
    // Fixed clock: created_unix_ms sits inside the archive_ref hash; the
    // determinism test compares refs across runs (plan 05 §1).
    ScorerService::new(config, Arc::new(FixedClock(1_780_000_000_000)))
}

pub async fn load_artifacts(svc: &ScorerService, experiment: &str) {
    let resp = svc
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: experiment.into(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                MAP_YAML.as_bytes().to_vec(),
            )),
            layout: Some(layout()),
            frame: None,
            rebin: false,
        }))
        .await
        .expect("load map")
        .into_inner();
    assert_eq!(resp.feature_bytes_len as usize, TOTAL_LEN);
    svc.load_scoring_program(Request::new(pb::LoadScoringProgramRequest {
        experiment_id: experiment.into(),
        source: Some(pb::load_scoring_program_request::Source::InlineYaml(
            PROGRAM_YAML.as_bytes().to_vec(),
        )),
    }))
    .await
    .expect("load program");
}

/// splitmix64 — dependency-free, replayable from (seed, batch, item).
pub fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

/// Deterministic synthetic state bytes for (seed, batch, item).
pub fn synth_state(seed: u64, batch: u64, item: u64) -> Vec<u8> {
    let r = splitmix64(seed ^ splitmix64(batch) ^ splitmix64(item.wrapping_mul(0x1234_5678)));
    let mut b = vec![0u8; TOTAL_LEN];
    b[0] = 7; // gameplay mode (guard holds; no prune)
    b[1] = (r & 0x0F) as u8; // area
    b[2..4].copy_from_slice(&(((r >> 8) & 0x3FF) as u16).to_le_bytes()); // progress
    b[4] = ((r >> 20) & 0xFF) as u8; // flags
    b[5..7].copy_from_slice(&(((r >> 28) & 0xFFFF) as u16).to_le_bytes()); // volatile frame ctr
    b[7..9].copy_from_slice(&(((r >> 44) & 0xFFFF) as u16).to_le_bytes()); // blob
    b[9] = ((r >> 60) & 0xFF) as u8; // gated
    b
}

pub fn batch_request(
    experiment: &str,
    seed: u64,
    batch: u64,
    k: u64,
    return_decoded: bool,
) -> pb::ScoreBatchRequest {
    pb::ScoreBatchRequest {
        experiment_id: experiment.into(),
        states: (0..k)
            .map(|i| pb::StateInput {
                node_ref: format!("n-{batch}-{i}"),
                feature_bytes: synth_state(seed, batch, i),
                framebuffer: None,
                fb_meta: None,
            })
            .collect(),
        archive_update: pb::ArchiveUpdateMode::ScoreAndInsert as i32,
        client_batch_id: format!("batch-{batch}"),
        return_decoded,
    }
}
