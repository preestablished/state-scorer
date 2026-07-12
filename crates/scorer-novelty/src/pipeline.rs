//! Pure per-state scoring composition: decode → validity → DSL → hash →
//! cell → duplicate/novelty → goal. The M4 service maps `ScoredState` into
//! proto types and applies `commit_scored` under its write lock; this
//! module has no service dependencies (M3 "goal wired through").

use scorer_dsl::{evaluate, CompiledScoringProgram, Evaluation};
use scorer_features::{
    compute_validity, decode, CompiledFeatureMap, DecodeError, DecodedState, Validity,
};

use crate::archive::{bonus, CountArchive};
use crate::cells::{cell_key, cell_tuple};
use crate::hash::canonical_hash;

#[derive(Debug, Clone)]
pub struct ScoredState {
    pub decoded: DecodedState,
    pub validity: Validity,
    pub eval: Evaluation,
    /// 32-byte BLAKE3 canonical hash (dedup identity).
    pub state_hash: [u8; 32],
    /// Stable u64 cell key (frontier weighting).
    pub cell_key: u64,
    /// N(cell) BEFORE this batch's inserts (epoch read).
    pub cell_count: u32,
    /// 1/sqrt(N+1), pre-weight.
    pub count_novelty: f64,
    /// state_hash already in the seen-set before this batch.
    pub duplicate: bool,
    /// count_weight·count_novelty + visual_weight·visual_novelty; the
    /// visual tier is inert in this phase, so visual_novelty = 0.
    pub novelty_score: f64,
}

/// Score one state against an archive epoch (immutable read — items in the
/// same batch must not see each other's inserts; ARCHITECTURE §9.3).
pub fn score_state(
    map: &CompiledFeatureMap,
    program: &CompiledScoringProgram,
    epoch: &CountArchive,
    feature_bytes: &[u8],
) -> Result<ScoredState, DecodeError> {
    let decoded = decode(map, feature_bytes)?;
    let validity = compute_validity(map, &decoded);
    let eval = evaluate(program, &decoded, &validity);

    let state_hash = canonical_hash(map, feature_bytes);
    let tuple = cell_tuple(map, &decoded, &validity);
    let key = cell_key(&tuple);

    let n = epoch.cell_count(key);
    let count_novelty = bonus(n);
    let duplicate = epoch.is_duplicate(&state_hash);
    let novelty_score =
        program.novelty_cfg.count_weight * count_novelty + program.novelty_cfg.visual_weight * 0.0;

    Ok(ScoredState {
        decoded,
        validity,
        eval,
        state_hash,
        cell_key: key,
        cell_count: n,
        count_novelty,
        duplicate,
        novelty_score,
    })
}
