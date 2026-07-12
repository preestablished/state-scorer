# Requested Work

## Entry Conditions

None hard for M1–M3 — start immediately. Two soft items to clear along
the way, not before:

1. **Spark access check (before M1's cross-arch acceptance):** confirm
   you can run `cargo test` on the aarch64 host (the DGX Spark or any
   aarch64 runner). If no aarch64 leg is reachable, record that in the
   resolution and keep cross-arch assertions as pending CI debt — do not
   silently drop them.
2. **Real-capture corpus (before the M4 exit-gate evidence run only):**
   the reference-workload fast-follow request must have handed off a
   corpus (full or their recorded first-room-only v1 fallback). If M4 is
   otherwise done and the corpus isn't, close M4 development-complete
   with the exit-gate run recorded as the single open item — don't hold
   the whole milestone hostage.

## Work Items

0. **Tracking.** `bd init`; create one bead per milestone (M1–M4) plus
   beads for the proto-verification audit, the joint smoke (item 5), and
   the exit-gate evidence run (item 6), with dependency edges matching
   the M1→M2→M3→M4 chain. Short titles, details in `-d`.

1. **M1 — feature decoding** (owner plan §M1). One scope change from the
   plan text: do **not** author the proto in control-plane — it exists at
   tag `proto-v0.2.0`. Instead: pin the tag, build `scorer-proto` from
   it, and **audit it field-by-field against this repo's API.md**. Record
   the audit outcome (a table: message/field → matches / diverges). Any
   divergence is a change request against control-plane through their
   buf breaking-change gate; do not fork the schema locally. Everything
   else per the plan: canonical feature-map parse + validation
   (reference-workload API.md §1/§3), `CompiledFeatureMap`, full decoder,
   hand-written golden fixtures (≥4 synthetic maps × ≥8 pairs, all
   canonical `FieldType`s, multi-range layouts), rejection tests for
   every validation rule, fuzz smoke.

2. **M2 — predicate engine + scoring DSL** (plan §M2). Includes
   compiling reference-workload's `scoring/demo-game.yaml` (current
   placeholder-offset version — semantics, not real addresses) with
   hand-computed scores over ≥6 crafted states; the ≤2 µs/state bench.
   Spec-ownership rule for joint work: reference-workload's API.md
   governs DSL semantics — a divergence between your compiler and their
   spec is resolved by their spec (or a fix to it in their repo), not by
   local reinterpretation.

3. **M3 — canonical hash, cells, count archive, goal** (plan §M3). The
   volatile-byte-invariance and cross-arch key-value assertions are the
   Phase 4 exit-gate-2 semantics — treat them as P0.

4. **M4 — gRPC service + archive checkpointing** (plan §M4) ←
   **first-boss-ready**. Non-negotiables called out by the phase doc's
   exit gate 1: the archive determinism test (score → checkpoint → kill
   → restore → identical subsequent scores, byte-identical next
   `archive_ref`) in CI; K=32 CPU-path p50 ≤ 1.5 ms / p99 ≤ 8 ms at 4
   inflight with a 10-min zero-heap-growth soak (these CPU figures are
   the Phase 4 gate — the 6/25 ms numbers are GPU-inclusive Phase 8
   budget); retry idempotency + `ReplayCommits` + re-bin semantics per
   the plan's accept list. Feature-flag the `artifact_ref` fetcher if
   control-plane's artifact API isn't ready — inline-bytes loading is
   enough to close M4.

5. **Joint smoke (with exploration-orchestrator).** The plan's platform
   milestone gate: their loop runs select→fork→act→score→commit against
   this build using the reference-workload first-room feature map.
   Coordinate with their repo; their loop already runs against fakes, so
   the delta is pointing it at a live scorer endpoint.

6. **Exit-gate evidence run** (once the corpus lands): load the *real*
   feature map + scoring program (refwork-20v's private pair) into the
   running M4 service — the placeholder pair from M2 does not count for
   this run; ScoreBatch over K=32 *real* captures within the latency
   budget; canonical-hash dedup verified on real states (same
   room/position/inventory under different volatile bytes ⇒ equal
   hashes; distinct states ⇒ distinct). Record corpus id + hashes used.

## Suggested Sequencing (Yours To Overrule)

Strictly M1 → M2 → M3 → M4 (each consumes the previous crate's types).
The proto audit can run first or alongside M1. The exit-gate evidence
run happens whenever the corpus arrives — it does not gate M2, M3, M4,
or the joint smoke.

## Acceptance Criteria

Each milestone's **Accept when** list in
`~/.agents/projects/determinism/docs/state-scorer/IMPLEMENTATION-PLAN.md`
(§M1–§M4), adopted here by reference, plus:

- Proto audit table recorded; zero unresolved divergences (resolved =
  matches, or a filed control-plane change request linked by path).
- CI green on every commit; cross-arch legs green or explicitly recorded
  as pending per entry condition 1.
- The archive determinism test and golden decode tests run in CI per the
  plan's testing-strategy table — not just locally once.
- Beads closed with `-r` reasons linking evidence (test names, bench
  output, CI run).

## Out Of Scope

- M5 (pHash), M6 (GPU/RND/k-NN), M7 (hardening/soak) — Phase 8.
- Authoring the real-offset feature map or scoring program for the
  operator ROM — reference-workload's `refwork-20v`.
- Producing the capture corpus — reference-workload's fast-follow
  request.
- reference-workload M6 validation (their request; you supply the
  running scorer it needs).
- Any control-plane artifact-registry mirroring (plan M7 / v2 spike).
