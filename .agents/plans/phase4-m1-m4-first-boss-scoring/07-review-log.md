# Review Log — Two-Subagent Plan Review, 2026-07-12

Two independent reviews ran before implementation: (A) spec fidelity vs the
owner docs, (B) implementability/ordering/risk. Adjudication below; all
"applied" items are already folded into files 00–06.

## Applied

| # | Source | Finding | Disposition |
|---|---|---|---|
| 1 | A1 | `valid_when` must accept the full §2.3 grammar (ARCHITECTURE §4.2 + `FieldSpec.valid_when: Option<Bytecode>` contradict a leaf-only reading) | Applied — predicate core (AST/bytecode/eval) moves to `scorer-features::predicate`; scorer-dsl builds on it (02 §3) |
| 2 | A2 | `checkpoint_id`/`experiment_id` are path components; validate `[A-Za-z0-9._-]{1,128}` before filesystem access | Applied (05 §2 + status-code tests) |
| 3 | A3 + B4 | In-batch cell counts are visit semantics (bump per scored item, duplicates included); epoch API (`epoch()`/`commit_scored`) belongs in M3 with unit tests, M4 only wraps in the lock | Applied (04 §3) |
| 4 | A4 | Threshold edge-inclusivity is refwork-owned; decision (edge belongs to right interval) routed to them as a spec question | Applied (04 §4 + resolution obligations) |
| 5 | A5 | Failed-guard leaf ⇒ false is not conservative under `not{}`; pin with a test + file to refwork | Applied (03 §3) |
| 6 | A6 | bit-width check stricter than published schema — note as spec observation | Applied (03 §1) |
| 7 | A7 + B5 | "kill process" vs in-process drop: document interpretation + one manual bin-level kill/restore as evidence | Applied (05 §3 test 1) |
| 8 | A8 + B8 | Two-process key test: honor it literally but via `current_exe()` re-exec, never recursive `cargo test` | Applied (04 §4) |
| 9 | B1 | Pinned proto hash was mislabeled sha256 (it is blake3 `048fa5…`; sha256 is `d8cda3…`) | Applied — fixed in 00/02, PROTO-PIN.md, audit doc, pin test (was independently caught during vendoring) |
| 10 | B2 | Zero-heap-growth soak unpassable with fresh states; use bounded cycled state pool + numeric gate (<16 MiB allocated delta, epoch-advanced reads) | Applied (05 §3 test 9) |
| 11 | B3 | RESOURCE_EXHAUSTED test: deterministic write-lock-hold mechanism, permit acquired first and held whole-RPC | Applied (05 §2 step 4 + §3 test 5) |
| 12 | B5 | Clock trait decision made up front (scorer-archive, constructor-injected) | Applied (05 §1) |
| 13 | B6 | Workspace dep list completed (lz4_flex, jemalloc, hdrhistogram, axum, zstd, clap, build-deps…) | Applied (01 §2) |
| 14 | B7 | Fuzz crate needs workspace `exclude`; fuzz 90 s on PR / 10 min nightly; branch filter on push | Applied (01 §3, 02 §4) |
| 15 | B9 | arm runners public-repos-only; cross-repo checkout token caveat | Applied (01 §3) |
| 16 | B10 | Synthetic-state PRNG: dependency-free splitmix64, replayable from (seed, batch, item) | Applied (01 §2, 05 §3 test 1) |
| 17 | B11 | Inflight-limit vs dedup-replay ordering pinned: permit first, replays not exempt | Applied (05 §2) |
| 18 | B12 | git-sha stamping fallback to `unknown` without `.git` | Applied (05 §2) |

## Declined / modified

- B16 (rand/rand_chacha dep): superseded by the splitmix64 decision — no
  rand dependency at all.
- A8 originally suggested accepting golden literals as sufficient; B8's
  re-exec mechanism chosen instead so the accept-when bullet is honored
  literally. (The two reviewers disagreed; resolved toward the stricter
  reading with the non-flaky mechanism.)

Both reviewers confirmed full coverage of the IMPLEMENTATION-PLAN §M1–M4
accept-when lists and the request's acceptance criteria, and endorsed the
judgment calls on vendoring, scorer-core deletion, Clock/`created_unix_ms`,
inert visual tier, and the feature-flagged `artifact_ref` fetcher.

---

# Review Log — Round 2 (post-implementation), 2026-07-12

Two independent reviews of the SHIPPED code: (C) spec-conformance audit vs
the owner docs, (D) adversarial correctness/robustness review. The auditors
cross-confirmed each other's top finding. All fixes below are in the
"review round 2" commit; 114 tests green after.

## Applied

| # | Source | Finding | Fix |
|---|---|---|---|
| 1 | D1 + C1 | **CRITICAL**: dedup-window record was outside the commit critical section — a concurrent retry of the same client_batch_id could double-apply the archive (cells double-bumped, seq bumped twice, divergent responses) | Commit + response construction + window record now one write-lock critical section; regression test `concurrent_same_batch_id_applies_exactly_once` (20 racing rounds) |
| 2 | D2 | u64::MAX region sizes passed saturating bounds checks; later unchecked adds wrapped in release (validation bypass) / panicked in debug | `MAX_REGION_SIZE` (4 GiB) + `MAX_TOTAL_LEN` (256 MiB) caps; saturating end-offset comparisons; rejection tests |
| 3 | D3 | untrusted `uncompressed_len` (u32) drove up-front lz4 output allocations to 4 GiB/item — memory-DoS | bounded by registered stride×height, hard cap 64 MiB, FB_META_MISMATCH beyond |
| 4 | D4 | checkpoint id `"X.tmp"` collided with checkpoint `"X"`'s temp dir → silent deletion of a valid checkpoint; orphaned tmp dirs never cleaned | work dirs renamed `#tmp#<id>`/`#old#<id>` ('#' outside the id charset); prune cleans orphans; collision test |
| 5 | D5 | no rule forbade `discretize` on `bytes` fields — cells.rs assumed compile-checked; `bits` on a wide bytes field = 8·width tuple elements per state (CPU amplification) | `MapError::BytesDiscretize` + test |
| 6 | D6 | same-id overwrite deleted the old dir before renaming the new one (crash window with NO dir for the id) | old dir moved aside, tmp renamed in, aside deleted; tmp dir fsynced |
| 7 | D7 | restore trusted manifest `files[].name` (path traversal on read) | plain-file-name validation (no `/`, `\`, `..`) |
| 8 | D8 | dedup window: `==` eviction check degraded to unbounded growth on restored-blob desync; serialized capacity overrode config; silent truncation in rebuild_index | `>=` drain loop; `rebuild_index` returns Err on desync (→ DATA_LOSS); `set_capacity` clamps to config on restore; 5 unit tests |
| 9 | D9 | bucket size / grid cell dims > i64::MAX flipped the floor-division divisor negative | `MAX_DISCRETIZE_PARAM` (i64::MAX) + rejection test |
| 10 | D10 | all-error batch bumps seq — ambiguous | KEPT (seq counts applied batches; the batch consumed a client_batch_id and is replayable); pinned by test `all_error_batch_still_applies` |
| 11 | D11 | fsync-heavy checkpoint I/O under the write lock blocked the tokio worker thread | `block_in_place` around checkpoint/restore file I/O (the per-experiment lock fence stays — intentional) |
| 12 | D12 + C11 | test blind spots: zstd path, window eviction, concurrent retry, Stats NOT_FOUND, empty layout via gRPC; fuzz never reached layout arithmetic | zstd roundtrip + corruption test; window unit tests; race test; NOT_FOUND/empty-layout tests; fuzz target now derives adversarial offsets/lens from input (2.58M execs clean) |
| 13 | C4 | `novelty` block is `additionalProperties: false` in API.md §4 but unknown keys were silently ignored | `deny_unknown_fields` on NoveltyDoc |
| 14 | C6 | grid triple used raw values of guard-failed x/y/room features (guard-failed room minted fake per-room cells) | triple is the INVALID sentinel when ANY of carrying/x/y/room guards fail; test |
| 15 | C7 | retention deleted checkpoints newer than the restore point (ARCHITECTURE §8.2 violation) | prune keeps the restore point AND everything with mtime ≥ it; test updated to the spec rule |
| 16 | C9 | rebin gated only on stable_layout_hash: volatile-field insertion could shift FieldIds under kept program bytecode; rebin with byte-identical map dropped cells | rebin now requires the full field list unchanged except discretize (+ unchanged layout); identical-artifact rebin is a no-op; tests |
| 17 | C12 | Prometheus series deviated from ARCHITECTURE §10 (µs units, missing HELP/TYPE, no novelty-mean gauge) | seconds units, HELP/TYPE headers, `scorer_cell_novelty_mean` added; {stage} breakdown / archive_bytes / error-kind labels deferred to M7 (noted in code) |

## Acknowledged, no code change

- C2 (clock-dependent `archive_ref` means production refs are not
  reproducible across wall time): already flagged as spec observation 1 in
  04-resolution.md — the fix belongs in the spec (move `created_unix_ms`
  out of the hashed prefix), not a local format fork.
- C3/C5 + informational items (bit-width strictness, threshold edges,
  failed-guard `not{}` semantics): already spec observations 2–4 in the
  resolution; awaiting ratification by the owning specs.
- C10 (fuzz "10 min CI smoke" vs 90 s PR + 600 s nightly): deliberate
  round-1 review decision (B7); noted in the resolution.
- C13 (no rayon/bumpalo, 16 MiB heap gate vs "zero growth" wording): the
  gated numbers pass with wide margin; ARCHITECTURE §9.1/§9.4 mechanics are
  means, not acceptance criteria — recorded as an observation.
- C14 (unknown discretize kind errors as whole-doc parse failure instead of
  a structured warning/BadDiscretize): accepted UX gap; needs a custom
  deserializer — deferred, noted.
