//! M4 latency + soak harness (plan 05 §3 test 9; NOT a merge gate).
//!
//! Drives K=32 RAM-only batches at 4 inflight over REAL loopback gRPC for
//! --duration seconds. Soak input is a bounded pre-generated state pool
//! (cycled) so the archive saturates during warmup; the heap gate is
//! numeric: jemalloc stats.allocated delta between end-of-warmup and end
//! < 16 MiB. Phase 4 exit-gate figures: p50 <= 1.5 ms, p99 <= 8 ms.
//!
//! Usage: cargo run --release -p scorer-service --bin loadtest -- \
//!   --duration-secs 600 --warmup-secs 120

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use hdrhistogram::Histogram;
use tikv_jemalloc_ctl::{epoch, stats};
use tokio::sync::Mutex;
use tokio_stream::StreamExt;
use tonic::Request;

use scorer_proto::pb;
use scorer_proto::{StateScorerClient, StateScorerServer};
use scorer_service::{Config, ScorerService};

#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[derive(Parser)]
struct Args {
    #[arg(long, default_value_t = 600)]
    duration_secs: u64,
    #[arg(long, default_value_t = 120)]
    warmup_secs: u64,
    #[arg(long, default_value_t = 32)]
    k: usize,
    #[arg(long, default_value_t = 4)]
    inflight: usize,
    #[arg(long, default_value_t = 50_000)]
    pool: usize,
}

const MAP_YAML: &str = include_str!("../../tests/common/e2e-map.yaml");
const PROGRAM_YAML: &str = include_str!("../../tests/common/e2e-program.yaml");
const TOTAL_LEN: usize = 10;

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

fn synth_state(i: u64) -> Vec<u8> {
    let r = splitmix64(i);
    let mut b = vec![0u8; TOTAL_LEN];
    b[0] = 7;
    b[1] = (r & 0x0F) as u8;
    b[2..4].copy_from_slice(&(((r >> 8) & 0x3FF) as u16).to_le_bytes());
    b[4] = ((r >> 20) & 0xFF) as u8;
    b[5..7].copy_from_slice(&(((r >> 28) & 0xFFFF) as u16).to_le_bytes());
    b[7..9].copy_from_slice(&(((r >> 44) & 0xFFFF) as u16).to_le_bytes());
    b[9] = ((r >> 60) & 0xFF) as u8;
    b
}

fn allocated_bytes() -> u64 {
    epoch::advance().expect("jemalloc epoch");
    stats::allocated::read().expect("jemalloc stats") as u64
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let data_dir = tempfile::tempdir()?;

    // in-process server on an ephemeral loopback port (real gRPC transport)
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let config = Config {
        data_dir: data_dir.path().to_path_buf(),
        max_inflight_batches: args.inflight,
        ..Config::default()
    };
    let svc = ScorerService::new(config, Arc::new(scorer_archive::SystemClock));
    // serve_with_incoming leaves socket options to the caller: set
    // TCP_NODELAY per accepted socket or Nagle+delayed-ACK adds ~40 ms p50
    // on loopback HTTP/2.
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener).map(|s| {
        if let Ok(s) = &s {
            let _ = s.set_nodelay(true);
        }
        s
    });
    tokio::spawn(
        tonic::transport::Server::builder()
            .tcp_nodelay(true)
            .add_service(StateScorerServer::new(svc))
            .serve_with_incoming(incoming),
    );
    tokio::time::sleep(Duration::from_millis(200)).await;

    let mut client = StateScorerClient::connect(format!("http://{addr}")).await?;
    client
        .load_feature_map(Request::new(pb::LoadFeatureMapRequest {
            experiment_id: "soak".into(),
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
            experiment_id: "soak".into(),
            source: Some(pb::load_scoring_program_request::Source::InlineYaml(
                PROGRAM_YAML.as_bytes().to_vec(),
            )),
        }))
        .await?;

    // bounded pre-generated pool, cycled — archive saturates in warmup
    let pool: Arc<Vec<Vec<u8>>> = Arc::new((0..args.pool as u64).map(synth_state).collect());
    let hist = Arc::new(Mutex::new(Histogram::<u64>::new(3)?));
    let batch_counter = Arc::new(AtomicU64::new(0));
    let start = Instant::now();
    let warmup = Duration::from_secs(args.warmup_secs);
    let deadline = Duration::from_secs(args.duration_secs);
    let heap_after_warmup = Arc::new(AtomicU64::new(0));

    let mut workers = Vec::new();
    for w in 0..args.inflight {
        let pool = pool.clone();
        let hist = hist.clone();
        let counter = batch_counter.clone();
        let heap_mark = heap_after_warmup.clone();
        let mut client = StateScorerClient::connect(format!("http://{addr}")).await?;
        let k = args.k;
        workers.push(tokio::spawn(async move {
            let mut cursor = w * 7919; // de-phase workers
            while start.elapsed() < deadline {
                let b = counter.fetch_add(1, Ordering::Relaxed);
                let states: Vec<pb::StateInput> = (0..k)
                    .map(|i| {
                        cursor = (cursor + 1) % pool.len();
                        pb::StateInput {
                            node_ref: format!("n{b}-{i}"),
                            feature_bytes: pool[cursor].clone(),
                            framebuffer: None,
                            fb_meta: None,
                        }
                    })
                    .collect();
                let req = pb::ScoreBatchRequest {
                    experiment_id: "soak".into(),
                    states,
                    archive_update: pb::ArchiveUpdateMode::ScoreAndInsert as i32,
                    client_batch_id: format!("soak-{b}"),
                    return_decoded: false,
                };
                let t0 = Instant::now();
                let resp = client.score_batch(Request::new(req)).await;
                let us = t0.elapsed().as_micros() as u64;
                match resp {
                    Ok(_) => {
                        let past_warmup = start.elapsed() >= warmup;
                        if past_warmup {
                            if heap_mark.load(Ordering::Relaxed) == 0 {
                                heap_mark
                                    .compare_exchange(
                                        0,
                                        allocated_bytes(),
                                        Ordering::Relaxed,
                                        Ordering::Relaxed,
                                    )
                                    .ok();
                            }
                            hist.lock().await.record(us).ok();
                        }
                    }
                    Err(s) if s.code() == tonic::Code::ResourceExhausted => {
                        tokio::time::sleep(Duration::from_micros(200)).await;
                    }
                    Err(s) => panic!("score_batch failed: {s}"),
                }
            }
        }));
    }
    for w in workers {
        w.await?;
    }

    let heap_start = heap_after_warmup.load(Ordering::Relaxed);
    let heap_end = allocated_bytes();
    let hist = hist.lock().await;
    let batches = hist.len();
    println!("== M4 load/soak results ==");
    println!(
        "duration_secs={} warmup_secs={} k={} inflight={}",
        args.duration_secs, args.warmup_secs, args.k, args.inflight
    );
    println!(
        "measured_batches={batches} states={}",
        batches as u64 * args.k as u64
    );
    println!(
        "latency_us p50={} p90={} p99={} max={}",
        hist.value_at_quantile(0.50),
        hist.value_at_quantile(0.90),
        hist.value_at_quantile(0.99),
        hist.max()
    );
    let delta = heap_end as i64 - heap_start as i64;
    println!("jemalloc_allocated warmup_end={heap_start} end={heap_end} delta={delta}");
    let p50 = hist.value_at_quantile(0.50);
    let p99 = hist.value_at_quantile(0.99);
    println!(
        "gate p50<=1500us: {} | p99<=8000us: {} | heap_delta<16MiB: {}",
        if p50 <= 1500 { "PASS" } else { "FAIL" },
        if p99 <= 8000 { "PASS" } else { "FAIL" },
        if delta.unsigned_abs() < 16 * 1024 * 1024 {
            "PASS"
        } else {
            "FAIL"
        },
    );
    Ok(())
}
