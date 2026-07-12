//! Minimal gRPC smoke client for manual/runbook checks against a running
//! state-scorerd: bring-up → score → checkpoint (phase 1), then after a
//! process kill + fresh server: bring-up → restore → score (phase 2).

use clap::Parser;
use tonic::Request;

use scorer_proto::pb;
use scorer_proto::StateScorerClient;

const MAP_YAML: &str = include_str!("../../tests/common/e2e-map.yaml");
const PROGRAM_YAML: &str = include_str!("../../tests/common/e2e-program.yaml");
const TOTAL_LEN: usize = 10;

#[derive(Parser)]
struct Args {
    #[arg(long, default_value = "http://127.0.0.1:7440")]
    addr: String,
    /// 1 = bring-up + 5 batches + checkpoint; 2 = bring-up + restore + batch
    #[arg(long)]
    phase: u8,
    /// archive_ref printed by phase 1 (required for phase 2)
    #[arg(long, default_value = "")]
    archive_ref: String,
}

fn state(b: u64, i: u64) -> Vec<u8> {
    let mut bytes = vec![0u8; TOTAL_LEN];
    bytes[0] = 7;
    bytes[1] = ((b + i) % 13) as u8;
    bytes[2..4].copy_from_slice(&(((b * 31 + i * 7) % 900) as u16).to_le_bytes());
    bytes[4] = ((b + i) % 256) as u8;
    bytes
}

fn batch(b: u64) -> pb::ScoreBatchRequest {
    pb::ScoreBatchRequest {
        experiment_id: "smoke".into(),
        states: (0..32)
            .map(|i| pb::StateInput {
                node_ref: format!("s{b}-{i}"),
                feature_bytes: state(b, i),
                framebuffer: None,
                fb_meta: None,
            })
            .collect(),
        archive_update: pb::ArchiveUpdateMode::ScoreAndInsert as i32,
        client_batch_id: format!("smoke-{b}"),
        return_decoded: false,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let mut client = StateScorerClient::connect(args.addr.clone()).await?;

    let health = client
        .health(Request::new(pb::HealthRequest {}))
        .await?
        .into_inner();
    println!(
        "health: status={} version={}",
        health.status, health.version
    );

    client
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: "smoke".into(),
            source: Some(pb::load_feature_map_request::Source::InlineYaml(
                MAP_YAML.as_bytes().to_vec(),
            )),
            layout: Some(pb::CompiledLayout {
                ranges: vec![pb::ExtractRange {
                    region: "wram".into(),
                    layout_version: 1,
                    offset: 0,
                    len: TOTAL_LEN as u32,
                }],
            }),
            frame: None,
            rebin: false,
        }))
        .await?;
    client
        .load_scoring_program(Request::new(pb::LoadScoringProgramRequest {
            experiment_id: "smoke".into(),
            source: Some(pb::load_scoring_program_request::Source::InlineYaml(
                PROGRAM_YAML.as_bytes().to_vec(),
            )),
        }))
        .await?;
    println!("artifacts loaded");

    match args.phase {
        1 => {
            for b in 0..5 {
                let r = client
                    .score_batch(Request::new(batch(b)))
                    .await?
                    .into_inner();
                println!(
                    "batch {b}: seq={} first_score={}",
                    r.archive_seq, r.results[0].progress_score
                );
            }
            let ck = client
                .checkpoint_archive(Request::new(pb::CheckpointArchiveRequest {
                    experiment_id: "smoke".into(),
                    checkpoint_id: "manual-1".into(),
                }))
                .await?
                .into_inner();
            println!(
                "checkpoint: ref={} seq={} cells={}",
                ck.archive_ref, ck.archive_seq, ck.cell_count
            );
            println!("NOW: kill -9 the server, start a fresh one on the same data dir, run --phase 2 --archive-ref <ref>");
        }
        2 => {
            let restored = client
                .restore_archive(Request::new(pb::RestoreArchiveRequest {
                    experiment_id: "smoke".into(),
                    checkpoint_id: "manual-1".into(),
                    archive_ref: args.archive_ref,
                }))
                .await?
                .into_inner();
            println!(
                "restored: seq={} cells={}",
                restored.archive_seq, restored.cell_count
            );
            assert_eq!(
                restored.archive_seq, 5,
                "seq must equal batches applied before the kill"
            );
            let r = client
                .score_batch(Request::new(batch(5)))
                .await?
                .into_inner();
            println!(
                "post-restore batch: seq={} duplicates={}",
                r.archive_seq,
                r.results.iter().filter(|x| x.duplicate).count()
            );
            assert_eq!(r.archive_seq, 6);
        }
        p => return Err(format!("unknown phase {p}").into()),
    }
    Ok(())
}
