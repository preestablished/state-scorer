# Items 5–6 + Handback — Joint Smoke, Exit-Gate Run, Resolution

## Item 5 — Joint smoke with exploration-orchestrator

What it is: their select→fork→act→score→commit loop pointed at a live
`state-scorerd` using the reference-workload first-room feature map
(IMPLEMENTATION-PLAN §M4 platform milestone gate). Their loop already runs
against fakes (M0–M5 done), so the delta is theirs: swap fake scorer for
live endpoint.

What WE do in this pass:

1. After M4 closes, verify `state-scorerd` serves the demo map/program pair
   end-to-end (we already do this in M4's manual check).
2. Write a short integration note for the orchestrator team:
   endpoint/ports, bring-up call order (INTEGRATION §1), example
   `CompiledLayout` for the demo map, and the INTEGRATION §3 lockstep
   contract (`archive_seq` assertions). Place it in this repo
   `docs/joint-smoke-runbook.md` and reference it from their coordination
   channel (a note in their `.agents/` inbox if the convention exists, else
   record the pointer in the bead).
3. Keep the SMOKE bead open until the joint run happens; it is coordinated
   work — do not fabricate its evidence. If the orchestrator side is not
   scheduled within this execution window, record the bead as blocked-on-
   counterpart with the runbook linked. Note (03-verification-offer): the
   joint smoke and reference-workload M6's exploration-readiness smoke are
   different tests; don't conflate. Coordinate operator windows with the M6
   executor.

## Item 6 — Exit-gate evidence run (corpus-gated)

Per entry condition 2 and the request: runs only when reference-workload's
fast-follow hands off a real-capture corpus + the refwork-20v real-offset
map/program pair. Live status at planning time: corpus production explicitly
no-go pending operator approval — expect this to remain open.

- If the corpus lands during this execution: load real map+program into the
  running M4 service, ScoreBatch over K=32 real captures within budget,
  verify dedup on real states (volatile-byte-differing same-states ⇒ equal
  hashes; distinct ⇒ distinct). Record corpus id + map/program hashes used
  in `docs/evidence/exit-gate/`.
- Otherwise: close M4 development-complete; leave the GATE bead open as the
  single named open item, stated explicitly in the resolution.

## Handback — `04-resolution.md`

Append to `.agents/requests/phase4-m1-m4-first-boss-scoring/04-resolution.md`
(per `03-verification-offer.md`):

- git SHA per milestone commit; final SHA
- bead IDs + states (M1–M4 closed with evidence reasons; SMOKE/GATE state
  honestly reported)
- the proto audit table (or link to `docs/proto-audit-v0.2.0.md`)
- CI run links (or local `cargo test` transcript paths if CI is not
  reachable from this environment); aarch64 leg status per entry condition 1
- M2 bench figure (≤2 µs/state) and M4 latency/soak numbers with evidence
  paths
- joint smoke status + runbook link
- exit-gate run status: done-with-corpus-id or explicitly "single open item:
  corpus not yet available (refwork-5tk no-go)"
- any spec observations (e.g. the `created_unix_ms`-in-archive_ref
  determinism note from 05-…md) as flagged questions, not silent deviations

Verification expectations to keep in mind while implementing (the phases
track will re-run from a clean checkout at the recorded SHA): `cargo test`
green on x86_64; archive determinism + golden decode suites re-runnable;
≥3 golden fixtures hand-checkable against the spec; M2 demo compile +
hand-computed scores; M3 hash goldens incl. cross-arch value assertions and
bonus-math cases; proto audit complete over all RPCs/messages; M4 latency
evidence committed; bead states match.
