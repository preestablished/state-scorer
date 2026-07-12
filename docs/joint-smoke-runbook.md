# Joint Smoke Runbook — exploration-orchestrator × state-scorer

For the M4 platform milestone gate: the orchestrator's
select→fork→act→score→commit loop against a live scorer, using the
reference-workload first-room feature map. The orchestrator loop already
runs on fakes (their M0–M5); the delta on their side is pointing the scorer
client at a live endpoint. This runbook is the scorer side.

NOTE (03-verification-offer choreography): this smoke and
reference-workload M6's exploration-readiness smoke are DIFFERENT tests.
They can share an operator window but must not be conflated; coordinate
scheduling with the M6 executor.

## 1. Start the scorer

```bash
cargo build --release -p scorer-service
./target/release/state-scorerd \
  --grpc-addr 0.0.0.0:7440 \
  --http-addr 0.0.0.0:7441 \
  --data-dir /var/lib/state-scorer   # checkpoint blobs land under checkpoints/
```

Sanity: `curl http://<host>:7441/healthz` →
`{"status":"ok","version":"<crate>+<git sha>"}`. Metrics at `/metrics`.

This build is CPU-only (Phase 4): `visual_tier` other than `off` compiles
with an "inert" warning and `visual_novelty` is always 0. `artifact_ref`
sources return UNIMPLEMENTED — use `inline_yaml` (the fetcher is
feature-flagged off until control-plane's artifact API is consumed).

## 2. Bring-up call order (INTEGRATION §1)

1. Orchestrator compiles the canonical feature map into ONE ExtractRange
   list; the same list goes into the hypervisor CaptureSpec and into
   `LoadFeatureMap.layout` (one compilation, two consumers).
2. `LoadFeatureMap(experiment_id, inline_yaml, layout[, frame])` → verify
   the returned `feature_bytes_len` equals Σ CaptureSpec range lens (the
   map-version skew cross-check).
3. `LoadScoringProgram(experiment_id, inline_yaml)` → record both returned
   hashes in the experiment record.
4. Optional resume: `RestoreArchive` then `ReplayCommits` (INTEGRATION §3.2).

Example layout for the demo map (also used by this repo's M2 tests —
`crates/scorer-dsl/tests/demo_program.rs` documents the derived offsets):

```
ranges:
  - { region: wram, layout_version: 1, offset: 0x0798, len: 8 }    # room_id, area_id
  - { region: wram, layout_version: 1, offset: 0x0998, len: 0x50 } # mode, upgrades, health, credits
  - { region: wram, layout_version: 1, offset: 0x0AF0, len: 16 }   # player_x/y
  - { region: wram, layout_version: 1, offset: 0x7828, len: 2 }    # boss_flags
# feature_bytes_len = 106
```

## 3. The loop contract the scorer holds (INTEGRATION §3)

- `ScoreBatch` max 256 items; server-side inflight cap 4 —
  `RESOURCE_EXHAUSTED` means throttle, not error. Retries with the same
  `client_batch_id` replay byte-identically with zero archive mutation
  (window 1024, survives restore).
- Lockstep: every applied batch bumps `archive_seq`; `CheckpointArchive`
  returns it for the orchestrator's step-3 assertion; a straggler batch ⇒
  re-checkpoint the same `checkpoint_id` (idempotent-by-overwrite).
- `ReplayCommits` after restore: seen-gated max-once cell bumps, no seq
  change.

## 4. Scorer-side smoke (already verified against this build)

`crates/scorer-service/src/bin/smoke.rs` drives bring-up → 5×ScoreBatch →
checkpoint (phase 1), then after a `kill -9` + fresh server on the same
data dir: restore → next batch (phase 2). Verified 2026-07-12 — see
`docs/evidence/m4/manual-kill-restore.md`.

## 5. What we need from the orchestrator team

- The experiment id + window to run; we bring the service up (or hand over
  the binary + this runbook).
- Their loop pointed at `<host>:7440` with the first-room feature map.
- Pass criterion (owner plan §M4): the loop completes
  select→fork→act→score→commit expansions against this build with lockstep
  assertions green.
