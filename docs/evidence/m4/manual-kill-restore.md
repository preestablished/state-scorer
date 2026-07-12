# M4 manual bin-level kill/restore evidence

The archive determinism test runs in-process in CI (documented
interpretation of the owner plan's "kill process → new process" — the same
sentence specifies "in-process tonic"); this is the complementary
real-process check (review log item 7).

- Date: 2026-07-12, Intel dev box (x86_64), release build `0.1.0+b9a6437`
- Procedure (`crates/scorer-service/src/bin/smoke.rs`):
  1. `state-scorerd` started (gRPC 127.0.0.1:17440, fresh data dir)
  2. phase 1: bring-up → 5 × ScoreBatch(K=32) → CheckpointArchive
     → `ref=scar:blake3:a4c128b9ca28d07d350abf99b7ade4080bc2c87116029d40423bbb45d5a9a1e8`,
     `seq=5`, `cells=84`
  3. `kill -9` the server process
  4. fresh `state-scorerd` on the same data dir
  5. phase 2: bring-up → RestoreArchive(ref) → `seq=5, cells=84` (asserted)
     → next ScoreBatch → `seq=6` (asserted)
- Result: PASS — post-kill restore verified the blob hash, rebound to the
  same artifacts, and scoring continued at the correct lockstep cursor.
