# Request: Phase 4 Scorer Chain — M1→M4 to First-Boss-Ready

## Who Is Asking

The phases track, on behalf of Phase 4
(`~/.agents/projects/determinism/phases/phase-4-scoring-and-inputs.md`).
Filed 2026-07-12, the same day Phase 3 closed. This is the **first request
packet in this repo** — the "round 4 bootstrap request" some 07-07 records
mention was retracted by the 2026-07-10 audit
(`~/git/preestablished/REQUEST-WORK-ORDER-2026-07-07.md`, "Phase 0
Bootstrap — Complete, Not Queue Items"): no prior packet exists here, and
Phase 0 must not be recreated retroactively.

## Why Now

Phase 3's four exit gates went green 2026-07-12 (recorded in
reference-workload commit `4bb7eba` "Record gate-3 bridge cutover
verification: Phase 3 exit gates all green"; the gate-3 cutover record is
`~/git/preestablished/rom-operator-bridge/.agents/handoffs/2026-07-12-real-snapshot-cutover-confirmation.md`).
Phase 4's critical chain is verbatim this repo's M1→M4
(`phase-4-scoring-and-inputs.md`, "Work, by repo"): scorer M4 is Phase 4
exit gate 1, and reference-workload's M6 close-out is gated on scorer
M2–M3. Nothing gates the start of M1 — the chain is startable today,
in parallel with input-synthesizer's independent chain.

Two things changed since the owner docs were written; both **reduce** scope:

1. **The proto already exists.** M1's instruction to "author the proto
   there in the same change" is stale —
   `determinism/scorer/v1/scorer.proto` was published in control-plane
   (commit `261141b`, inside tag `proto-v0.2.0`) with all eight RPCs
   API.md names. M1 consumes the pinned tag and *verifies* it against
   API.md; divergences are change requests to control-plane through its
   buf breaking-change gate, not local edits.
2. **GPU tiers are formally deferred.** The phase doc pins M5/M6 GPU work
   to Phase 8. This request ends at M4.

## The Ask In One Paragraph

Stand up issue tracking (`bd init`), then execute the owner
IMPLEMENTATION-PLAN's M1→M4 in order — feature decoding with hand-written
goldens (M1), the predicate/scoring DSL (M2), canonical hash + count
novelty archive + goal predicate (M3), and the tonic service with archive
checkpointing (M4) — to each milestone's own accept-when list, with the
Phase 4 exit-gate figures (K=32 CPU-path p50 ≤ 1.5 ms / p99 ≤ 8 ms; the
archive determinism test; canonical-hash dedup semantics) treated as the
non-negotiables. M1–M3 and all of M4's development run against synthetic
states; only the final exit-gate evidence run needs the real-capture
corpus reference-workload is producing in parallel — do not block on it
before then.

## Files In This Request

| File | Contents |
|---|---|
| `00-overview.md` | This file — who/why/ask |
| `01-current-state.md` | Evidence: repo state, proto state, input availability |
| `02-requested-work.md` | Work items, entry conditions, acceptance criteria, out-of-scope |
| `03-verification-offer.md` | How we verify, handback shape, sibling choreography |
