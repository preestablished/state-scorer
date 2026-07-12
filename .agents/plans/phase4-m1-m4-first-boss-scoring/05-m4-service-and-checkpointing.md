# M4 — gRPC Service + Archive Checkpointing (first-boss-ready)

Owner accept-when list: IMPLEMENTATION-PLAN §M4. Two crates:
`scorer-archive` (serialization, checkpoint dir, restore) and
`scorer-service` (tonic server, registry, pipeline; bin `state-scorerd`).
CPU-only: no visual files in checkpoints, `visual_novelty = 0`.

## 1. `scorer-archive`

The `Archives` aggregate (ARCHITECTURE §8.1, minus phash/knn/rnd in v1 —
keep struct fields for count archive, seq, dedup window only; the checkpoint
format tolerates absent visual files by design "minus visual files"):

```rust
pub struct Archives {
    bound_map_hash: [u8; 32],
    bound_program_hash: [u8; 32],
    count: CountArchive,
    seq: u64,
    recent_batches: BatchDedupWindow,  // bounded 1024: client_batch_id → recorded
                                       // ScoreBatchResponse (serialized bytes)
}
```

Checkpoint dir format (API.md §5): `${data_dir}/checkpoints/<exp>/<ckpt_id>/`
with `MANIFEST.json` + `count.pc`.

- `count.pc` = `b"SCAR"` magic + u32 version + postcard body:
  cells sorted ascending by key, seen-set sorted ascending (byte order),
  `total_visits`, plus the dedup window (ids in insertion order + recorded
  response bytes) — the window is part of the checkpoint payload (API.md
  §1.1) and its serialization must be deterministic (ordered VecDeque, not a
  map iteration).
- `MANIFEST.json`: exactly the API.md §5 fields, canonical serialization
  (fixed key order, no float jitter).
  **Clock decision (make this the FIRST M4 task — it threads through
  constructors):** `Clock` trait defined in `scorer-archive`
  (`fn unix_ms(&self) -> u64`), constructor-injected through
  `scorer-service`; `SystemClock` in `state-scorerd`; fixed clock in tests.
  Rationale: `created_unix_ms` sits inside MANIFEST, which is inside the
  `archive_ref` hash — the archive determinism test requires the *next*
  checkpoint's ref byte-identical between restored and control runs, so
  both test runs inject the same fixed clock. Spec observation for the
  resolution (do not fork the format): a real post-crash re-checkpoint at a
  different wall time changes MANIFEST bytes hence `archive_ref` while file
  bytes stay identical; if refs were meant to be wall-time-independent,
  `created_unix_ms` belongs outside the hashed prefix.
- Atomic write: serialize to `<dir>.tmp`, fsync files, fsync dir, rename.
- zstd-3 compress files > 4 MiB (name gains `.zst`, reflected in files[]).
- `archive_ref = "scar:blake3:<64hex>"` over MANIFEST bytes ‖ each file's
  bytes in files[] order. Restore verifies ref, then per-file blake3, then
  magic/version, then bound hashes.
- Restore returns counts + seq; `DATA_LOSS` on hash mismatch, `NOT_FOUND` on
  missing dir.
- Retention: keep last 8 checkpoints per experiment (config), never delete
  newer than last successful restore.
- Checkpoint with same id: idempotent-by-overwrite (INTEGRATION §3.1
  straggler path).

## 2. `scorer-service`

### Registry & lifecycle (ARCHITECTURE §2)

`Registry { DashMap<String, Arc<ExperimentContext>> }`;
`ExperimentContext { feature_map, scoring, archives: RwLock<Archives>, stats }`
(no `visual` in v1). Lifecycle rules:

- ScoreBatch/Checkpoint/Restore/Replay before both artifacts loaded ⇒
  `FAILED_PRECONDITION`; unknown experiment on non-load RPCs ⇒ `NOT_FOUND`.
- LoadFeatureMap: compile+validate (M1), respond hash/field_count/
  feature_bytes_len/warnings. Re-load byte-identical + identical layout ⇒
  no-op success. Different artifact with non-empty bound archives ⇒
  `FAILED_PRECONDITION` ("archive bound to feature_map_hash X, got Y") —
  except the re-bin rule:
  - `rebin=true` + unchanged `stable_layout_hash` ⇒ drop cells+total_visits
    (log warning), retain seen, retain binding move to new map hash.
  - `rebin=true` + changed stable layout ⇒ `FAILED_PRECONDITION`.
- LoadScoringProgram: compile against loaded map (`INVALID_ARGUMENT` with
  structured details otherwise); same binding rules.
- `artifact_ref` source: **feature-flagged fetcher** (`artifact-fetch`
  cargo feature / config URL). In this phase implement inline-bytes fully;
  `artifact_ref` returns `UNIMPLEMENTED` with a clear message when the
  fetcher is off. That satisfies "feature-flag the fetcher if control-plane's
  artifact API isn't ready".

### ScoreBatch pipeline (ARCHITECTURE §9.3, normative order)

0. dedup window check → replay recorded response byte-identically (same
   encoded bytes — store the serialized response), zero mutation, no seq
   bump.
1. Read lock → snapshot epoch (seq + score against current counts).
2. Score all items against that epoch (rayon parallel): decode → DSL eval →
   hash → duplicate check → cell tuple/key → novelty lookup → goal.
   Per-item errors (`FEATURE_LEN_MISMATCH`, `DECODE_FAILED`,
   `FB_META_MISMATCH` when fb_meta missing/mismatched, `FB_DECOMPRESS_FAILED`
   — validate lz4 header/len cheaply if a framebuffer is present even though
   visual tier is off; `FB_REF_UNSUPPORTED` for fb_blob_ref) zero the other
   fields, don't fail the batch.
3. If SCORE_AND_INSERT: write lock → apply inserts in item order (seen
   insert, cell bump, total_visits), seq += 1, record (batch_id → response
   bytes) in window. SCORE_ONLY: no mutation, seq unchanged (response
   carries current seq).
4. Request-level errors: empty batch / >256 items ⇒ `INVALID_ARGUMENT`.
   Inflight limit ordering (review-pinned): the semaphore permit is
   `try_acquire`d **first, before the dedup-window lookup** (step 0), held
   for the whole RPC; failure ⇒ `RESOURCE_EXHAUSTED` immediately. Replays
   are not exempt.

`duplicate` and `novelty` are epoch-consistent: items in one batch don't see
each other's inserts; two same-hash items in one batch both read
duplicate=false and the seen-insert applies once (document; test).

Responses: `component_breakdown` in stages→shaping→penalties order;
`decoded` (map-order doubles, NaN for bytes/failed-guard) present iff
`return_decoded` && !error, and byte-identical in replayed responses.

### Other RPCs

- **Path-component validation (review-added):** `checkpoint_id` must match
  its documented pattern `[A-Za-z0-9._-]{1,128}` (API.md §1.3) and
  `experiment_id` gets the same filesystem-safety validation (it is also a
  path component) — `INVALID_ARGUMENT` otherwise, on CheckpointArchive AND
  RestoreArchive, before any filesystem access. Add to the status-code
  tests (a `checkpoint_id` of `..` or containing `/` must be rejected).
- CheckpointArchive: write-lock → scorer-archive write → response counts.
- RestoreArchive: verify + swap archives under write lock; response bound
  hashes; all failure modes per INTEGRATION §3.2 table.
- ReplayCommits: ≤4096 items (`INVALID_ARGUMENT` above), write lock, per-item
  seen-gated max-once bump, returns applied/skipped, **no seq change**, no
  dedup-window entry.
- Stats: per-experiment atomics (batches, states, item_errors, dedup_rate,
  goal_hits, mean_count_novelty_last_1k via ring buffer, latency histogram
  p50/p90/p99/max via HdrHistogram-style or simple sorted ring), gpu.present
  = false, backend "cpu"; loaded hashes.
- Health: SERVING + `version = crate_version + git sha` (build.rs runs
  `git rev-parse --short HEAD`, falls back to `unknown` when `.git` is
  absent — clean-checkout tarballs must still build — and emits
  `cargo:rerun-if-changed=.git/HEAD` so the sha tracks commits).
- HTTP 7441: axum `/healthz` + `/metrics` (prometheus text; ARCHITECTURE §10
  series minus GPU/visual ones). gRPC on 7440. Both configurable.

### Config

Minimal config (clap/env): listen addrs, data_dir, max_batch=256,
max_inflight=4, dedup_window=1024, keep_checkpoints=8.

## 3. Tests (accept-when — each maps to a listed criterion)

In-process tonic harness (`scorer-service/tests/`): spawn server on ephemeral
port or use `tower::Service` directly via in-memory channel.

1. **Archive determinism (CI):** bring-up → 1000 × ScoreBatch(K=32
   synthetic) → checkpoint → drop service instance → new instance (same
   data_dir) → restore → next batch + next checkpoint: scores/hashes/cell
   counts and next `archive_ref` byte-identical vs a never-killed control
   run (fixed Clock in both). Synthetic states come from a dependency-free
   splitmix64 helper in a shared `testutil` module, replayable from
   `(seed, batch_index, item_index)` — never shared mutable PRNG state, so
   control and restored runs consume identical sequences by construction.
   Runs in default `cargo test` (expect tens of seconds in debug; if it
   drags, set test-profile `opt-level = 1`). Note in the resolution: the
   in-process drop/new-instance is our CI reading of the plan's
   "kill process → new process" (same sentence says "in-process tonic");
   additionally run ONE manual bin-level kill/restore of `state-scorerd`
   and record it as evidence.
2. **Lockstep straggler:** batch after drain → re-checkpoint same
   checkpoint_id → second response's archive_seq matches (INTEGRATION §3.1).
3. **Retry idempotency:** re-send applied client_batch_id ⇒ byte-identical
   response bytes, zero mutation, no seq bump; window survives
   checkpoint→restore.
4. **stage/prune end-to-end** via demo program semantics.
5. **Status codes:** FAILED_PRECONDITION (not loaded; bound-hash mismatch),
   INVALID_ARGUMENT (empty, >max, bad checkpoint_id/experiment_id),
   NOT_FOUND (unknown experiment; missing checkpoint), DATA_LOSS (corrupt
   blob byte-flip). RESOURCE_EXHAUSTED deterministically (review-pinned
   mechanism, no timing): the in-process harness constructs the Registry
   itself; the test takes and holds `archives.write()`, spawns 4 batches —
   each acquires its permit up front then parks on the commit-phase write
   lock — polls until available permits == 0 (expose a permit-count getter
   for tests), then asserts the 5th call returns RESOURCE_EXHAUSTED, then
   releases the lock and asserts the 4 parked batches complete.
6. **Re-bin path:** rebin=true drop-counts/keep-seen (pre-rebin state
   re-scored ⇒ duplicate=true), changed stable layout rejected.
7. **return_decoded round-trip:** map order, NaN rules, absent when off or
   errored, byte-identical in replayed responses.
8. **ReplayCommits semantics:** no-op on seen, exactly-once bump, list
   replayed twice ⇒ identical state, no seq change.
9. **Load/perf evidence (not a merge gate):** a `--release` harness bin
   driving K=32, 4 inflight, RAM-only states over loopback gRPC for 10 min:
   record p50/p99 vs 1.5/8 ms. Soak input (review-fixed — fresh states
   would grow the archive legitimately and forever): a bounded pre-generated
   pool (e.g. 50k states) cycled, so seen-set/cells saturate during a
   2-min warmup; heap gate is numeric, not "≈0": `jemalloc-ctl`
   `stats.allocated` (after an `epoch` advance before each read) delta
   between minute 2 and minute 10 < 16 MiB. Use `tikv-jemallocator` in the
   harness bin (and optionally the service bin). Commit output to
   `docs/evidence/m4/` (numbers, host, commit SHA, command line).

## 4. Accept-when checklist

- [ ] all §3 tests green in CI (x86_64 + aarch64 leg or recorded debt)
- [ ] latency + soak evidence recorded (p50 ≤ 1.5 ms, p99 ≤ 8 ms, zero heap
      growth)
- [ ] `state-scorerd` binary runs: bring-up → score → checkpoint → restore
      cycle manually verified once against the demo map/program
- [ ] close M4 bead with `-r` evidence; notify choreography parties
      (06-…md)
