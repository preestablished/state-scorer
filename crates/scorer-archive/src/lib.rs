#![forbid(unsafe_code)]
//! Archive checkpoint/restore (API.md §5, minus visual files in v1) and the
//! `Archives` aggregate (ARCHITECTURE §8) — count archive + lockstep seq +
//! batch dedup window.

pub mod checkpoint;
pub mod clock;
pub mod window;

pub use checkpoint::{
    checkpoint, prune_checkpoints, restore, ArchiveError, CheckpointInfo, RestoreInfo,
};
pub use clock::{Clock, FixedClock, SystemClock};
pub use window::BatchDedupWindow;

use scorer_novelty::CountArchive;

/// The mutable archive state of one experiment (ARCHITECTURE §8.1, v1:
/// count tier only — no phash/knn/rnd until Phase 8).
#[derive(Debug, Clone)]
pub struct Archives {
    pub bound_map_hash: [u8; 32],
    pub bound_program_hash: [u8; 32],
    pub count: CountArchive,
    /// Lockstep cursor: increments per APPLIED ScoreBatch; recorded in
    /// checkpoints. SCORE_ONLY, deduped retries, and ReplayCommits never
    /// bump it.
    pub seq: u64,
    /// client_batch_id → recorded response bytes; retry replay with zero
    /// mutation (API.md §1.1). Serialized inside the checkpoint.
    pub recent_batches: BatchDedupWindow,
}

impl Archives {
    pub fn new(bound_map_hash: [u8; 32], bound_program_hash: [u8; 32], window: usize) -> Self {
        Archives {
            bound_map_hash,
            bound_program_hash,
            count: CountArchive::new(bound_map_hash),
            seq: 0,
            recent_batches: BatchDedupWindow::new(window),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.count.seen.is_empty() && self.count.cells.is_empty() && self.seq == 0
    }
}
