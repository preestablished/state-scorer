# Current State (Evidence-Based, Assessed 2026-07-12)

## This Repo

`main` at `f3e3592` ("Phase 0 skeleton: workspace, crates, CI",
2026-06-09), clean, `origin` configured, `main == origin/main`. Contents:
a cargo workspace with four stub crates (`scorer-proto`, `scorer-core`,
`scorer-features`, `scorer-service` — `src/lib.rs` placeholders only),
`.github/workflows/ci.yaml`, README (two lines: aarch64 + CUDA target,
candle/cudarc, ONNX fallback). **No beads database** (`bd list` errors —
run `bd init` first), no `.agents/` directory before this packet, no
tests, no protos vendored.

## Owner Docs (The Spec This Request Executes)

`~/.agents/projects/determinism/docs/state-scorer/`: README,
ARCHITECTURE, API, INTEGRATION, IMPLEMENTATION-PLAN. The
IMPLEMENTATION-PLAN's M1–M4 sections carry the full build lists and
accept-when criteria this request adopts by reference; its M5 (pHash
CPU), M6 (GPU/Spark), M7 (hardening) are out of scope here — the phase
doc defers GPU tiers to Phase 8 and the first-boss milestone "needs none
of them."

Note the crate-name skew: the plan/ARCHITECTURE reference crates the
skeleton doesn't have yet (`scorer-dsl`, `scorer-novelty`,
`scorer-archive`) and the skeleton has `scorer-core`, which the plan's
M1–M4 text never names. Follow ARCHITECTURE §1's workspace layout;
renaming/adding crates in the skeleton is expected M1 work, not drift to
preserve.

## Protos: Published, Pinned, Verifiable

`control-plane` `crates/determinism-proto/proto/determinism/scorer/v1/scorer.proto`
exists (commit `261141b` "publish phase4 proto contracts", contained in
tag `proto-v0.2.0`) with exactly the eight service RPCs: `ScoreBatch`,
`LoadFeatureMap`, `LoadScoringProgram`, `CheckpointArchive`,
`RestoreArchive`, `ReplayCommits`, `Stats`, `Health`. API.md (lines 3–5)
says the proto tree in control-plane is the source of truth and **this
repo's API.md is the spec that file must implement** — the field-level
match has *not* been audited; that audit is M1 work. Control-plane's
buf breaking-change gate is live (their round-1 request resolved,
`proto-v0.2.0` published), so any correction goes through them.

## Inputs This Chain Consumes

- **Canonical feature-map schema** — reference-workload owns it
  (their API.md §1; `refwork-featuremap` crate + JSON schema exist on
  their `main` at `4bb7eba`).
- **Demo scoring program + feature map** — `scoring/demo-game.yaml` and
  `feature-maps/demo-game.yaml` exist in reference-workload with
  **placeholder offsets**. Fine for M2's compile/hand-computed-score
  acceptance; the real-offset private map is reference-workload's
  `refwork-20v` (open), not this repo's problem.
- **Real-capture corpus** (the M4 exit-gate evidence input) — being
  produced in parallel under
  `reference-workload/.agents/requests/phase4-real-capture-corpus-fast-follow/`.
  Live status per their beads (2026-07-11): exporter implementation
  `refwork-czi` in progress with gates green but final clean-checkout
  gate unrecorded; private map validation `refwork-20v` open; corpus
  production `refwork-5tk` explicitly **no-go pending operator
  approval**. Plan M1's golden tests are hand-written *synthetic*
  fixtures, so nothing before the exit-gate run blocks on this.
- **Consumer for the M4 joint smoke** — exploration-orchestrator has its
  loop working against fakes (M0–M5 done; 6 open beads remain, all
  P2/P3), so the "orchestrator loop against this build" smoke has a
  ready counterpart.

## Hosts

Development and CI: the Intel box (x86_64) plus the DGX Spark as the
aarch64 leg — cross-arch hash/cell-key assertions are acceptance items
from M1 on. Phase 4 is CPU-only; no CUDA anywhere in this request. The
phase doc lists "DGX Spark preflight from Phase 0" as an entry
requirement — we found no recorded preflight evidence; treat it as a
verify-don't-assume item (`02-`, entry conditions).
