# M4 latency + soak evidence — K=32 CPU path (Phase 4 exit-gate figures)

- Harness: `crates/scorer-service/src/bin/loadtest.rs` — release build,
  REAL loopback gRPC (TCP_NODELAY set; without it Nagle+delayed-ACK adds
  ~40 ms to p50), K=32 RAM-only states, 4 inflight workers, bounded
  50k-state pool cycled so the archive saturates during warmup, jemalloc
  `stats.allocated` (epoch-advanced) delta gate < 16 MiB between
  end-of-warmup (minute 2) and end (minute 10).
- Host: Intel dev box, x86_64, rustc 1.97.0. Gates: p50 ≤ 1500 µs,
  p99 ≤ 8000 µs, heap delta < 16 MiB.

## Runs

| Run | Conditions | p50 µs | p90 µs | p99 µs | max µs | heap Δ | Verdict |
|---|---|---|---|---|---|---|---|
| 60 s shakeout (15 s warmup) | quiet box | 676 | 1755 | 5347 | 42527 | 47.6 KiB | PASS/PASS/PASS |
| 600 s soak #1 (120 s warmup) | **contaminated**: full-workspace cargo clippy+test builds running concurrently on the same box | 1115 | 5427 | 17919 | 183551 | 158 KiB | p99 FAIL (CPU contention) |
| 600 s soak #2 (120 s warmup) | quiet box, M4 commit `09439cf` | 732 | 2415 | 7699 | 134655 | 113 KiB | PASS/PASS/PASS |
| 600 s soak #3 (120 s warmup) | quiet box, post-review-round-2 build `9c1e57a` — **the evidence run** | 807 | 2329 | 5659 | 49631 | 40 KiB | **PASS/PASS/PASS** |

Soak #1 is retained for honesty: its p99 failure is attributable to
concurrent full-workspace cargo builds on the measurement host, not the
service. Soak #3 re-validated the gates after the review-round-2 race fix
moved response encoding inside the commit critical section (1,593,196
measured batches, 50,982,272 states — p99 actually improved). Zero
steady-state heap growth held in every run (≤ 160 KiB drift, far under
the 16 MiB gate).

Command: `cargo run --release -p scorer-service --bin loadtest -- --duration-secs 600 --warmup-secs 120`
