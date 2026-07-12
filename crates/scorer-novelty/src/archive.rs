//! `CountArchive` — count-based novelty tier 1 (ARCHITECTURE §6) plus the
//! canonical-hash seen-set backing the `duplicate` verdict.
//!
//! Epoch semantics live HERE (review decision): scoring reads the archive
//! immutably (the "epoch"); `commit_scored` applies a batch's inserts in
//! item order. Counts are VISIT semantics — every scored state bumps its
//! cell, duplicates included (ARCHITECTURE §6.2: "Counts increment on every
//! scored state"). Only `replay` (ReplayCommits) is seen-gated max-once.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CountArchive {
    pub version: u32,
    pub bound_map_hash: [u8; 32],
    /// cell_key → visit count.
    pub cells: hashbrown::HashMap<u64, u32>,
    /// Canonical state hashes ever scored; backs the per-item `duplicate`
    /// flag. Binning-independent (ARCHITECTURE §5): retained across re-bins
    /// while `cells`/`total_visits` reset (API.md §1.2 re-bin rule).
    pub seen: hashbrown::HashSet<[u8; 32]>,
    pub total_visits: u64,
}

/// The count-based exploration bonus: 1/sqrt(N+1), N = count before the
/// batch's inserts. N=0 ⇒ 1.0; N=3 ⇒ 0.5; N=99 ⇒ 0.1.
pub fn bonus(n: u32) -> f64 {
    1.0 / f64::sqrt(n as f64 + 1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayOutcome {
    /// Hash newly inserted: seen-set insert + exactly one cell bump.
    Applied,
    /// Hash already in the seen-set: full no-op.
    Skipped,
}

impl CountArchive {
    pub const VERSION: u32 = 1;

    pub fn new(bound_map_hash: [u8; 32]) -> Self {
        CountArchive {
            version: Self::VERSION,
            bound_map_hash,
            cells: hashbrown::HashMap::new(),
            seen: hashbrown::HashSet::new(),
            total_visits: 0,
        }
    }

    // ---- epoch reads (scoring phase: archive state at batch start) --------

    /// N(cell) BEFORE this batch's inserts.
    pub fn cell_count(&self, cell_key: u64) -> u32 {
        self.cells.get(&cell_key).copied().unwrap_or(0)
    }

    /// `duplicate` verdict: hash seen before this batch.
    pub fn is_duplicate(&self, state_hash: &[u8; 32]) -> bool {
        self.seen.contains(state_hash)
    }

    // ---- commit (write phase) --------------------------------------------

    /// Apply one scored item's insert (call in item order for the batch).
    /// VISIT semantics: the cell bumps unconditionally — a duplicate state
    /// still counts as a visit; the seen-set insert is naturally idempotent.
    pub fn commit_scored(&mut self, state_hash: &[u8; 32], cell_key: u64) {
        self.seen.insert(*state_hash);
        *self.cells.entry(cell_key).or_insert(0) += 1;
        self.total_visits += 1;
    }

    /// ReplayCommits semantics (API.md §1.3): seen-set membership gates the
    /// cell bump — max-once-per-hash; replaying the same list twice is
    /// idempotent. No scoring, no seq change (seq lives in scorer-archive).
    pub fn replay(&mut self, state_hash: &[u8; 32], cell_key: u64) -> ReplayOutcome {
        if self.seen.contains(state_hash) {
            return ReplayOutcome::Skipped;
        }
        self.seen.insert(*state_hash);
        *self.cells.entry(cell_key).or_insert(0) += 1;
        ReplayOutcome::Applied
    }

    // ---- re-bin (API.md §1.2 re-bin rule) ----------------------------------

    /// Fresh cell namespace: cells + total_visits dropped, the seen-set
    /// RETAINED (binning-independent), binding moved to the new map hash.
    pub fn rebin(&mut self, new_map_hash: [u8; 32]) {
        self.cells.clear();
        self.total_visits = 0;
        self.bound_map_hash = new_map_hash;
    }
}
