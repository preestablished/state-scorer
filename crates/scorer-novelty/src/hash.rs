//! Canonical state hash — exact dedup (ARCHITECTURE §5, normative).
//!
//! ```text
//! H = BLAKE3-256(
//!       "determinism.state-scorer.canonical.v1" ||   // domain sep, fixed ASCII
//!       feature_map.stable_layout_hash ||             // binds hash-relevant layout
//!       for f in stable features (map order): raw_bytes(f)  // as captured
//!     )
//! ```
//!
//! Raw captured bytes, pre-decode. Binning-independent: `discretize` and
//! `meta.version` changes never touch `stable_layout_hash`, so hashes (and
//! the seen-set) survive re-bins. `valid_when` guards do NOT affect the
//! hash — stable-field raw bytes are always hashed.

use scorer_features::CompiledFeatureMap;

pub const DOMAIN_SEP: &[u8] = b"determinism.state-scorer.canonical.v1";

/// `feature_bytes` must already be length-checked (== map.total_len);
/// callers go through decode first, which enforces it.
pub fn canonical_hash(map: &CompiledFeatureMap, feature_bytes: &[u8]) -> [u8; 32] {
    debug_assert_eq!(feature_bytes.len(), map.total_len);
    let mut h = blake3::Hasher::new();
    h.update(DOMAIN_SEP);
    h.update(&map.stable_layout_hash);
    for &id in &map.stable_fields {
        h.update(map.raw_bytes(id, feature_bytes));
    }
    *h.finalize().as_bytes()
}
