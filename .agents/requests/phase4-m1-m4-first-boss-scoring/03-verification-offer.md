# Verification And Handoff Shape

## Phases-Track Verification

On your resolution we will:

1. From a clean checkout at your recorded SHA: `cargo test` (x86_64), and
   re-run the archive determinism test and the golden decode suite
   specifically; spot-check ≥3 golden fixtures by hand against the
   feature-map spec to confirm they are hand-written, not
   decoder-generated.
2. Re-run the M2 demo-program compile + hand-computed-score test and
   confirm the recorded ≤2 µs/state bench figure; spot-check the M3
   hash golden vectors (including the cross-arch value assertions) and
   the bonus-math cases (N=0 ⇒ 1.0, N=3 ⇒ 0.5, N=99 ⇒ 0.1) against the
   committed testdata.
3. Check the proto audit table against `proto-v0.2.0`'s
   `determinism/scorer/v1/scorer.proto` and this repo's API.md — every
   RPC and top-level message accounted for.
4. Verify the M4 latency evidence (bench/soak output committed or linked)
   states the K=32 CPU-path p50/p99 against the 1.5/8 ms Phase-4 gate,
   and that the determinism test runs in CI, not only locally.
5. Confirm bead states match the resolution (each milestone bead closed
   with an evidence-linking reason).
6. If the exit-gate evidence run happened: confirm the corpus id + hash
   match reference-workload's FULFILLMENT records.

## Choreography With Siblings

- **reference-workload `phase4-real-capture-corpus-fast-follow/`** —
  produces the corpus your item 6 consumes and the real-offset map. If a
  decode defect surfaces against real captures, determine which side owns
  it (their map vs your decoder) before filing; the map_hash binding
  makes this cheap.
- **reference-workload `phase4-m6-scoring-goal-integration/`** (filed
  today, gated) — consumes your M2–M3 crates and your M4 service; its
  gate opens when you close M3. Tell them when M2 lands so map/program
  authoring can validate early against your compiler.
- **input-synthesizer `phase4-m0-m2-v1-generators/`** (filed today) —
  fully independent chain; no shared state; safe to run in parallel with
  one agent each per the phase doc.
- **exploration-orchestrator** — counterpart for the M4 joint smoke; they
  are ahead (loop on fakes complete). Their bead
  `exploration-orchestrator-cww` (async synth transport) is about the
  *synth* client, not you; your integration point is INTEGRATION §3's
  lockstep/`archive_seq` contract. Your joint smoke and reference-workload
  M6's exploration-readiness smoke (their item 5) are *different tests*
  that both need the deployed stack up — they can share an operator
  window but must not be conflated; coordinate scheduling with the M6
  executor.
- **control-plane** — owns the proto tree and the buf gate; all schema
  corrections route there.

## Handback Shape

Append `04-resolution.md` here: git SHAs per milestone, bead IDs +
states, the proto audit table, CI run links, bench/soak numbers, joint
smoke evidence, and — if run — the exit-gate corpus id. We respond with
`05-verification.md` after the checks above. If the corpus wasn't
available, say so explicitly and name the single open exit-gate item;
we'll verify the rest without it.
