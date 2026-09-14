//! Service configuration (plan 05 §2): listen addrs, data_dir, limits.

use std::path::PathBuf;

/// Max items per ScoreBatch (API.md §1.1: 256). Single definition shared by
/// `Config::default()` and `trajeval::MAX_CHUNK` (the client-side chunk
/// size), so the two limits cannot silently drift apart.
pub const MAX_BATCH: usize = 256;

#[derive(Debug, Clone)]
pub struct Config {
    /// gRPC listen address (API.md: 0.0.0.0:7440).
    pub grpc_addr: std::net::SocketAddr,
    /// HTTP /healthz + /metrics (API.md: 0.0.0.0:7441).
    pub http_addr: std::net::SocketAddr,
    pub data_dir: PathBuf,
    /// Max items per ScoreBatch (API.md §1.1: 256).
    pub max_batch: usize,
    /// Server-side inflight ScoreBatch cap (ARCHITECTURE §9.5: 4).
    pub max_inflight_batches: usize,
    /// client_batch_id dedup window per experiment (API.md §1.1: 1024).
    pub batch_dedup_window: usize,
    /// ReplayCommits max items per call (API.md §1.3: 4096).
    pub max_replay_items: usize,
    /// Checkpoint retention per experiment (ARCHITECTURE §8.2: 8).
    pub keep_checkpoints: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            grpc_addr: "0.0.0.0:7440".parse().expect("static addr"),
            http_addr: "0.0.0.0:7441".parse().expect("static addr"),
            data_dir: PathBuf::from("./data"),
            max_batch: MAX_BATCH,
            max_inflight_batches: 4,
            batch_dedup_window: 1024,
            max_replay_items: 4096,
            keep_checkpoints: 8,
        }
    }
}
