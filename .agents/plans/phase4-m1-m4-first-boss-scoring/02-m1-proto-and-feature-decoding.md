# M1 — Proto Pin + Audit, Feature Decoding

Owner accept-when list: IMPLEMENTATION-PLAN §M1. Scope change from the plan
text (per request `02-requested-work.md` item 1): the proto already exists in
control-plane at tag `proto-v0.2.0` — **consume and verify, do not author**.

## 1. `scorer-proto` — pin and build

Decision: **vendor the proto file, pinned by hash** (ARCHITECTURE §1 sanctions
"git submodule or vendored copy pinned by hash"; vendoring beats a path dep on
the sibling checkout, whose `main` can drift, and beats a git dep since the
repo has no guaranteed fetchable remote for CI).

- Copy `determinism/scorer/v1/scorer.proto` from control-plane tag
  `proto-v0.2.0` into `crates/scorer-proto/proto/determinism/scorer/v1/`.
- Add `crates/scorer-proto/PROTO-PIN.md` recording: tag `proto-v0.2.0`,
  commit `1a9fb946b48f6bf5b328823a5e2004aa075ff79c`, file blake3
  `048fa5b98e9642d834f744c540ecb4da19b95e60a50ff99808fe818f8c368192`
  (sha256 `d8cda3e1ab818ba34f054425c161b2f636d7357ee26e60edf3b0dca023fb193a`),
  and the update procedure (any change = new control-plane tag through their
  buf gate, then re-vendor).
- `build.rs`: `tonic-prost-build` 0.14.6 + `prost-build` 0.14.4 with
  `protoc-bin-vendored` (mirror control-plane's
  `crates/determinism-proto/build.rs` — verified to build on this machine
  without a system protoc). Generate client + server.
- A unit test asserts blake3(vendored file) == the pinned hash, so a drive-by
  edit of the vendored file fails tests, not just the CI diff job.
- `lib.rs`: `pub mod pb { tonic::include_proto!("determinism.scorer.v1"); }`
  plus re-exports used downstream.

## 2. Proto audit (its own bead; record a table)

Field-by-field comparison of the vendored proto against this repo's spec
`~/.agents/projects/determinism/docs/state-scorer/API.md` §1: every RPC (8),
every message, every field (name, number, type, oneof membership), every enum
variant/value. Output: a markdown table in
`docs/proto-audit-v0.2.0.md` — rows `message/field → matches | diverges
(detail)`. Pre-read during planning found zero divergences, including
`LatencyHistogram`, `GpuInfo`, `ServingStatus` — but redo it methodically;
the audit is acceptance evidence, and "zero unresolved divergences" is an
acceptance criterion. If a divergence IS found: file a change request in
control-plane's request flow (their `.agents/requests/`, buf breaking-change
gate) and link it from the table; do not edit the vendored file.

## 3. `scorer-features` — canonical feature-map parse, validation, decoding

Pure crate (no tokio/I/O). Public surface (ARCHITECTURE §3.2–3.4):

- `parse_feature_map(yaml_bytes) -> Result<FeatureMapDoc, Vec<MapError>>` —
  serde_yaml against reference-workload API.md §1 (JSON accepted — YAML
  superset). Unknown optional keys ignored; unknown keys under
  `stability`/`discretize` and unknown `semantics` values surface as warnings
  (state-scorer API.md §3). Reject unknown `schema_version` majors and wrong
  `kind`.
- `compile(doc, layout: &[ExtractRange], frame: Option<FrameSpec>) ->
  Result<CompiledFeatureMap, Vec<MapError>>` implementing ALL load-time
  validation (state-scorer API.md §1.2 checks 1–4 and §3 hard checks;
  ARCHITECTURE §3.4), each rule with a distinct structured error variant:
  - names `[a-z][a-z0-9_]*` and unique; regions referenced exist
  - offset + width(type) within declared region size
  - `width` required for `bytes`, must equal derived width otherwise
  - `bitflags*` only with `discretize: bits|none` (refwork rule 2)
  - `grid`: x/y integer-scalar features, `room` stable, cell_w/cell_h ≥ 1,
    x/y features carry no other non-none discretize (refwork rule 7)
  - `valid_when` references a stable feature
  - layout: ranges non-overlapping per region, in-bounds of declared sizes
  - every feature fully contained in exactly one range; derive
    `buf_offset = packed_base(range) + (feature.offset − range.offset)`
  - `total_len = Σ ranges[].len`
- `CompiledFeatureMap`, `FieldSpec`, `FieldType`, `Stability`, `FeatureValue`
  exactly per ARCHITECTURE §3.2, including `map_hash` (blake3 of the exact
  artifact bytes as loaded — no re-serialization) and `stable_layout_hash`
  (blake3 over canonical serialization of `regions[].{name,size}` + every
  stable feature's `{name, region, offset, type}` in map order — define the
  canonical serialization precisely in code docs; it feeds the M3 hash).
- `decode(&CompiledFeatureMap, feature_bytes) -> Result<DecodedState,
  DecodeError>` per ARCHITECTURE §3.3: length check
  (`FEATURE_LEN_MISMATCH` semantics), per-field typed reads with explicit
  endianness, sign extension for `i*`, `Flags(u64)` for bitflags, BCD
  (`bcd8`: one byte; `bcd16le`: two bytes little-endian digit-pair order;
  each byte b ⇒ `10*(b>>4)+(b&0x0F)`, nibble > 9 ⇒ `DecodeError::BadBcd`),
  `Bytes` ⇒ `Raw` (value never materialized; hash path reads raw bytes by
  offset). `valid_when` evaluation lands in M2 (needs the predicate
  compiler); in M1, store the raw predicate AST for later compilation and
  expose per-field raw-byte access (`raw_bytes(field) -> &[u8]`) for the M3
  hash path.

Note on `valid_when` grammar and crate placement (review-amended):
`valid_when` accepts the **full** §2.3 predicate grammar (`all`/`any`/`not`
included) — ARCHITECTURE §4.2 explicitly lists "the feature map's
`valid_when`" among predicates using the full structured grammar, and
`FieldSpec.valid_when: Option<Bytecode>` (§3.2) is a compiled full-grammar
guard; refwork §1.2's leaf example is illustrative, not restrictive. Since
scorer-dsl depends on scorer-features, the predicate core (AST, type
checking against fields, postfix bytecode compiler, stack evaluator) lives
in a `predicate` module of **scorer-features**; scorer-dsl re-exports it and
builds program-level compilation on top. `valid_when`-specific extra checks
stay per refwork rules (referenced features must be stable).

## 4. Golden fixtures (`testdata/`)

≥4 synthetic canonical feature maps in `testdata/feature-maps/`, together
covering **every** canonical `FieldType`: u8, u16le, u16be, u32le, u32be, i8,
i16le, i16be, i32le, i32be, bitflags8, bitflags16le, bitflags32le, bcd8,
bcd16le, bytes. Each map has a compiled layout with **multiple ExtractRanges,
deliberately out of region-address order** (packing order ≠ address order) —
at least two maps must exercise multi-range packing.

Each map: ≥8 golden pairs in `testdata/golden/` —
`(layout, feature_bytes hex, expected DecodedState values)` as YAML/JSON with
a hand-derivation comment per field. Include: negative i16be/i32le values,
BCD boundary digits (0x99), bitflags with high bits, max-offset fields, and
at least one pair per map exercising every field.

Rejection tests: every validation rule above gets a fixture that violates
exactly that rule + an assertion on the structured error detail. Also decode
rejections: wrong length, bad BCD nibble.

Fuzz: `fuzz/` with `cargo-fuzz` target `parse_and_decode` — arbitrary bytes →
parse; on success, arbitrary tail bytes → decode. No panics, only typed
errors. Add `exclude = ["fuzz"]` (or the fuzz crate's path) to the root
workspace — cargo errors on an unlisted nested crate otherwise. CI: ~90 s
fuzz on PRs, the full 10-min smoke on a nightly `schedule` job.

## 5. Accept-when checklist (IMPLEMENTATION-PLAN §M1 + request additions)

- [ ] Golden decode tests green (≥4 maps × ≥8 pairs, all FieldTypes,
      multi-range layouts, hand-written)
- [ ] Every validation rule has a rejection test with structured detail
- [ ] `cargo test` green on x86_64 and aarch64 (or aarch64 recorded as
      pending debt per entry condition 1)
- [ ] Fuzz smoke: 10 min, no panics
- [ ] Proto pinned + hash-asserted; audit table recorded, zero unresolved
      divergences
- [ ] Close M1 + audit beads with `-r` evidence
