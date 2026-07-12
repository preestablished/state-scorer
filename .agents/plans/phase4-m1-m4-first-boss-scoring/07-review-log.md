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
