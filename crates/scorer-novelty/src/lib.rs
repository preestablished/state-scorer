#![forbid(unsafe_code)]
//! Canonical state hash (ARCHITECTURE §5), cell discretization (§6.2),
//! count-based novelty archive (§6), goal wired through a pure composition
//! helper. Pure crate: no tokio, no I/O.

pub mod archive;
pub mod cells;
pub mod hash;
pub mod pipeline;

pub use archive::{bonus, CountArchive, ReplayOutcome};
pub use cells::{cell_key, cell_tuple, INVALID_SENTINEL};
pub use hash::canonical_hash;
pub use pipeline::{score_state, ScoredState};
