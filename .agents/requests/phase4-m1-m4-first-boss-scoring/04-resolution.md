# Resolution — Phase 4 M1→M4 Scorer Chain

Filed 2026-07-12 by the executing agent. Verification offer: `03-verification-offer.md`.

## Summary

M1–M4 are development-complete and CI-covered at the SHAs below. The two
externally-gated items remain open exactly as the request anticipated:
the joint smoke (needs the exploration-orchestrator counterpart scheduled)
and the exit-gate evidence run (needs the real-capture corpus —
`refwork-5tk` was no-go pending operator approval at execution time).
**Single open exit-gate item: the corpus-based evidence run.**

## Git SHAs per milestone

| Milestone | Commit | Contents |
|---|---|---|
| Plan + item 0 + proto pin | `3c00d84` | plan (2-subagent reviewed, `.agents/plans/…/07-review-log.md`), bd init + beads, workspace restructure per ARCHITECTURE §1, vendored proto pinned by blake3, audit doc, CI matrix |
| M1 | `29d86b9` | scorer-features: parse/validate/compile/decode + predicate core; 4 hand-written maps × 8 golden pairs; 33 rejection tests; fuzz target |
| M2 | `7fcfddd` | scorer-dsl: program compiler + evaluator; demo-game.yaml + 7 hand-computed states; proptest; 1.37 µs/state bench |
| M3 | `b9a6437` | scorer-novelty: canonical hash, discretize kinds, cell keys, CountArchive; golden value literals; exhaustive flip tests |
| M4 | `09439cf` | scorer-archive + scorer-service: full RPC surface, checkpoint/restore/replay, e2e suite incl. archive determinism in CI, load/soak harness |
| Review round 2 | `9c1e57a` | post-implementation two-reviewer pass (spec audit + adversarial): fixed a concurrent-retry double-apply race in ScoreBatch, trust-boundary hardening (overflow caps, lz4 allocation bound, checkpoint tmp-dir collision, retention spec rule, grid guard sentinel, rebin field-list check); tests 99 → 114. Adjudication: plan dir `07-review-log.md` round 2 |

## Beads

| Bead | Title | State |
|---|---|---|
| `state-scorer-hhu` | Proto audit | closed (evidence in reason) |
| `state-scorer-aon` | M1 | closed |
| `state-scorer-2eu` | M2 | closed |
| `state-scorer-0gy` | M3 | closed |
| `state-scorer-nx7` | M4 | closed |
| `state-scorer-wg0` | Joint smoke | open — blocked on orchestrator counterpart; runbook ready (`docs/joint-smoke-runbook.md`) |
| `state-scorer-v8n` | Exit-gate evidence run | open — blocked on corpus handoff (refwork fast-follow) |

## Proto audit

`docs/proto-audit-v0.2.0.md`: control-plane tag `proto-v0.2.0` (commit
`1a9fb946b48f6bf5b328823a5e2004aa075ff79c`, file blake3
`048fa5b98e9642d834f744c540ecb4da19b95e60a50ff99808fe818f8c368192`) against
this repo's API.md §1 — all 8 RPCs, every message/field/enum, both
directions. **Zero divergences; no control-plane change request needed.**
Pin enforced by unit test (`scorer-proto::pin`) + CI diff job at the tag ref.

## CI

`.github/workflows/ci.yaml`: fmt + clippy(-D warnings) + build + test on
`ubuntu-latest` AND `ubuntu-24.04-arm` (aarch64 leg), `proto-pin` diff job,
90 s fuzz smoke; `nightly.yaml`: 10-min fuzz. The archive determinism test
and all golden suites run inside the default `cargo test` — in CI, not just
locally. Full local run at the final SHA: 99 tests passed, 0 failed,
clippy clean.

**Entry condition 1 (aarch64):** no DGX Spark host is reachable from the
dev box (checked ssh config + DNS, 2026-07-12) and this environment cannot
execute GitHub-hosted runners; the arm CI leg is configured but its first
green run is **pending CI debt** — recorded per the entry condition, not
silently dropped. The cross-arch assertions are value-asserting golden
literals (hashes, cell keys), so they run on whatever arch executes them.
Note: `ubuntu-24.04-arm` hosted runners are free for public repos only;
if this repo is private, substitute a Spark-side `cargo test` run.

## Bench / latency / soak figures

- **M2 DSL bench** (gate ≤ 2 µs/state, 20-stage program, one core):
  1.37 µs/state median (decode+validity+evaluate 1.3747 µs; evaluate-only
  1.3808 µs) — `docs/evidence/m2/bench.md`.
- **M4 K=32 CPU path** (gate p50 ≤ 1.5 ms / p99 ≤ 8 ms at 4 inflight, real
  loopback gRPC, release): 10-min soak at the final SHA (`9c1e57a`,
  post-review race fix): p50 807 µs / p90 2329 µs / p99 5659 µs / max
  49.6 ms over 1,593,196 batches (51.0M states) — PASS; heap gate:
  jemalloc allocated delta between minute 2 and minute 10 = 40 KiB
  (gate < 16 MiB) — zero steady-state heap growth. Earlier runs at
  `09439cf` also passed — full table in `docs/evidence/m4/latency-soak.md`.
- **Fuzz:** parse_and_decode, 9.3M execs / 600 s, zero panics —
  `docs/evidence/m1/fuzz-smoke.md`.
- **Manual bin-level kill/restore** of `state-scorerd` (kill -9 → fresh
  process → verified restore → scoring continues at correct seq):
  `docs/evidence/m4/manual-kill-restore.md`.

## Joint smoke (request item 5)

Not yet run — requires the exploration-orchestrator counterpart. Our side
is ready: service verified end-to-end over real gRPC (smoke bin + manual
kill/restore), runbook at `docs/joint-smoke-runbook.md` with bring-up call
order, demo-map layout (feature_bytes_len = 106), and the INTEGRATION §3
lockstep contract. Bead `state-scorer-wg0` stays open; scheduling note:
distinct from reference-workload M6's exploration-readiness smoke, shared
operator window fine.

## Exit-gate evidence run (request item 6)

*Superseded in part: see "Interim-goal exit-gate run (2026-09-14)" below;
the corpus half remains open.*

Not run — the real-capture corpus had not been handed off
(`refwork-5tk` no-go pending operator approval; `refwork-20v` real-offset
pair open). Per entry condition 2, M4 closes development-complete with this
as the **single open exit-gate item**. Everything it needs is in place:
`state-scorerd` binary, inline-bytes artifact loading, `docs/evidence/exit-gate/`
reserved for corpus id + hashes.

## Interim-goal exit-gate run (2026-09-14)

Performed under plan `~/.agents/projects/state-scorer/plans/interim-goal-score-shaping-validation`
(WP3) against reference-workload plan 2's handoff (2026-09-13, `main` @
`3afde31`). Evidence: `docs/evidence/exit-gate/2026-09-14-interim-goal.md`
(+ the three `-main/-death/-timer.json` evidence files beside it). Build
`0.1.0+b6662ad`, engine grpc, `bytes_source: raw`; main 1302 / death 262 /
timer 793 captures, every property PASS on all three.

Gate-3 lines, verbatim from the evidence file:

- Monotone stage scoring on the hand-played trajectory — **PROVEN**
  (`stage_monotone` over all 1301 consecutive pairs; strict increases at
  the `first_boss`, `world1_boss` and `world1_clear` transitions).
- Score term: `progress_score` (stages + shaping `score_progress_10k` /
  `score_progress_1k`) non-decreasing over every frame pair and strictly
  higher at `session-end` than at the first frame — **PROVEN**
  (property `progress_monotone_over_alive`; the shaping term takes 12
  distinct values along the trajectory). The shaping sum
  `10·score_d10k + score_d1k` wraps at 100,000 points, so monotonicity of
  the score term is proven for scores below 100,000 (the recorded
  trajectory never exceeds it).
- `prune` fires on every labeled death / game-over frame and on no alive
  frame of the two negative trajectories, and on the main trajectory's
  in-level death windows — **PROVEN** (`prune_iff_label`, 0 violations).
- `goal_hit` fires only on the interim latch (world 1 cleared / world 2
  reached): true on exactly the 151 labeled captures of the main
  trajectory, never on a negative trajectory — **PROVEN** on this
  trajectory (both directions).
- `goal_hit` fires on credits — **UNDECLARABLE** (no credits-positive frame
  exists; credits remains the Phase 8 goal).

This closes the first half of request item 6 (the labeled-trajectory
half of Phase 4 gate 3, in its interim form per reference-workload
decision 2026-09-13). The corpus half — in-VM real-capture corpus and
dedup/novelty evidence over real captures (`refwork-5tk`) — is still open
and deferred by plan 2 (STOP #2 stack prerequisites); nothing here
reopens it.

Beads: this repo's beads database is not initialized (`bd create` →
"database not initialized"), and the plan says not to `bd init` here;
the reference-workload bead `refwork-5be` is to be commented by plan 2's
executor with:
`bd comment refwork-5be "state-scorer interim-goal run 2026-09-14: build 0.1.0+b6662ad, main/death/timer = PASS/PASS/PASS, evidence docs/evidence/exit-gate/2026-09-14-interim-goal.md"`.

## Spec observations (flagged, not forked)

1. **`created_unix_ms` sits inside the `archive_ref` hash** (API.md §5): a
   re-checkpoint of identical archive state at a different wall time yields
   a different ref while file bytes are identical. Tests inject a fixed
   Clock; production uses wall time. If refs were meant to be
   wall-time-independent, the field belongs outside the hashed prefix —
   control-plane/spec question.
2. **Threshold edge inclusivity** (refwork API.md §1.2 "bin by edge
   intervals"): we implemented bin = number of edges ≤ v (an edge value
   belongs to the interval to its right), documented + pinned by test. A
   later opposite clarification would silently re-bin — please confirm
   with reference-workload.
3. **Predicate over a failed `valid_when` guard** (refwork §1.2 "Scorer
   skips it otherwise"): a leaf referencing a failed-guard feature
   evaluates false — note `not{leaf}` therefore evaluates TRUE (pinned by
   test `failed_guard_leaf_evaluates_false_and_not_leaf_true`). Refwork
   should ratify or amend.
4. **bit range stricter than the published JSON Schema**: `bit_set`/
   `bit_clear` beyond the field's width (e.g. bit 9 on `bitflags8`) is a
   compile error here; the schema allows 0..=31. Catches authoring bugs;
   flag if refwork prefers schema-exact behavior.
5. **`fb_lz4` items are integrity-checked (decompressed) even with visual
   tiers off** — cheap, surfaces FB_DECOMPRESS_FAILED early; noted since
   the CPU-only phase could also have skipped it.

## Verification pointers (per your checklist)

1. Clean checkout at final SHA → `cargo test` (x86_64). Archive
   determinism: `cargo test -p scorer-service --test e2e archive_determinism`.
   Golden decode: `cargo test -p scorer-features --test golden`. Fixtures
   are hand-written with per-field derivation comments
   (`testdata/golden/map-*.yaml`).
2. M2 demo compile + hand-computed scores:
   `cargo test -p scorer-dsl --test demo_program` (bench figure:
   `cargo bench -p scorer-dsl`). M3 hash goldens + bonus math:
   `cargo test -p scorer-novelty`.
3. Audit table: `docs/proto-audit-v0.2.0.md`.
4. Latency evidence: `docs/evidence/m4/latency-soak.md` (+ this file's
   figures); determinism test lives in the default CI test run.
5. Bead states: `bd list` (see table above).
6. Exit-gate run: not performed; single open item as stated.
