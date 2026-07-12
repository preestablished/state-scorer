# Proto pin

`proto/determinism/scorer/v1/scorer.proto` is vendored verbatim from
control-plane (the proto tree's owner — MAP.md: shared protobuf schemas are
owned by control-plane).

| | |
|---|---|
| Source | `control-plane` `crates/determinism-proto/proto/determinism/scorer/v1/scorer.proto` |
| Tag | `proto-v0.2.0` |
| Commit | `1a9fb946b48f6bf5b328823a5e2004aa075ff79c` |
| blake3 | `048fa5b98e9642d834f744c540ecb4da19b95e60a50ff99808fe818f8c368192` |
| sha256 | `d8cda3e1ab818ba34f054425c161b2f636d7357ee26e60edf3b0dca023fb193a` |
| Audit | `docs/proto-audit-v0.2.0.md` (field-by-field vs API.md — zero divergences) |

## Updating

1. Never edit the vendored file. Corrections are change requests against
   control-plane, through their buf breaking-change gate.
2. When control-plane publishes a new tag: re-copy the file
   (`git show <tag>:crates/determinism-proto/proto/determinism/scorer/v1/scorer.proto`),
   update this table, update `PINNED_BLAKE3` in `src/lib.rs`, update the
   `proto-pin` CI job's ref, and re-run the API.md audit.

The pin is enforced twice: a unit test (`pin::vendored_proto_matches_pin`)
asserts the blake3, and the CI `proto-pin` job diffs against the control-plane
tag checkout byte-for-byte.
