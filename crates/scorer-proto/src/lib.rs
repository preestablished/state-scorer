//! Generated gRPC/protobuf types for `determinism.scorer.v1`.
//!
//! The proto source is NOT authored here: `proto/determinism/scorer/v1/scorer.proto`
//! is vendored verbatim from control-plane's versioned proto tree at tag
//! `proto-v0.2.0`, pinned by hash (see PROTO-PIN.md). Schema changes go through
//! control-plane's buf breaking-change gate, then get re-vendored with a new pin.

pub mod pb {
    tonic::include_proto!("determinism.scorer.v1");
}

pub use pb::state_scorer_client::StateScorerClient;
pub use pb::state_scorer_server::{StateScorer, StateScorerServer};

#[cfg(test)]
mod pin {
    /// blake3 of the vendored scorer.proto — must match PROTO-PIN.md and the
    /// control-plane tag `proto-v0.2.0` copy. A drive-by edit of the vendored
    /// file fails here, not just in the CI diff job.
    const PINNED_BLAKE3: &str = "048fa5b98e9642d834f744c540ecb4da19b95e60a50ff99808fe818f8c368192";

    #[test]
    fn vendored_proto_matches_pin() {
        let bytes = include_bytes!("../proto/determinism/scorer/v1/scorer.proto");
        let hash = blake3::hash(bytes);
        assert_eq!(hash.to_hex().as_str(), PINNED_BLAKE3);
    }
}
