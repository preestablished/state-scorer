# Item 0 + Workspace Prep — Tracking, Crates, CI

## 1. Beads tracking (request work item 0)

```bash
bd init          # prefix: state-scorer (accept default)
M1=$(bd create "M1: feature decoding + proto pin" -d "..." -p 0 -l impl -t task --silent)
AUDIT=$(bd create "Proto audit: proto-v0.2.0 vs API.md field-by-field" -d "..." -p 0 -l analysis -t task --silent)
M2=$(bd create "M2: predicate engine + scoring DSL" -d "..." -p 0 -l impl -t task --silent)
M3=$(bd create "M3: canonical hash, cells, count archive, goal" -d "..." -p 0 -l impl -t task --silent)
M4=$(bd create "M4: gRPC service + archive checkpointing (first-boss-ready)" -d "..." -p 0 -l impl -t task --silent)
SMOKE=$(bd create "Joint smoke with exploration-orchestrator" -d "..." -p 1 -l testing -t task --silent)
GATE=$(bd create "Exit-gate evidence run on real-capture corpus" -d "..." -p 1 -l testing -t task --silent)
bd dep add $M2 $M1; bd dep add $M3 $M2; bd dep add $M4 $M3
bd dep add $SMOKE $M4; bd dep add $GATE $M4
```

Fill each `-d` with the milestone's accept-when summary and doc pointers.
The AUDIT bead can run alongside M1 (no dep edge to M1, or dep only if you
prefer strict ordering — request says "first or alongside").

Also record in the AUDIT/M1 bead notes the two soft entry conditions from
`02-requested-work.md`: (a) aarch64 leg availability — attempt an aarch64
CI runner (`ubuntu-24.04-arm`) and/or the DGX Spark; if neither is reachable,
record cross-arch assertions as **pending CI debt**, do not drop them;
(b) the real-capture corpus gates only the final exit-gate evidence run.

## 2. Workspace restructure (expected M1 work, per the request's crate-name-skew note)

Target layout (ARCHITECTURE §1):

```
crates/
├── scorer-proto/      # exists (stub)
├── scorer-features/   # exists (stub)
├── scorer-dsl/        # NEW  (replaces scorer-core)
├── scorer-novelty/    # NEW
├── scorer-archive/    # NEW
└── scorer-service/    # exists (stub) — bin: state-scorerd
testdata/
├── feature-maps/      # synthetic canonical maps for golden tests
├── scoring-programs/
└── golden/            # hand-written (bytes → decoded → hash) fixtures
```

- **Delete `scorer-core`** (the plan's M1–M4 text never names it; keeping a
  dead crate is drift). `git rm -r crates/scorer-core`.
- `scorer-visual` is NOT created (M5+/Phase 8).
- Workspace `Cargo.toml`: keep `members = ["crates/*"]` (+ `exclude` for the
  cargo-fuzz crate); move shared deps to `[workspace.dependencies]`: serde,
  serde_yaml, serde_json, blake3, hashbrown, smallvec, thiserror, postcard,
  parking_lot, prost, tonic, tonic-prost, tokio, rayon, zstd, axum, clap,
  tracing(+subscriber), lz4_flex (M4 FB header validation),
  tikv-jemallocator + jemalloc-ctl (soak harness), hdrhistogram (Stats
  latency), criterion, proptest, tempfile. Build-deps per crate:
  prost-build 0.14.4, tonic-prost-build 0.14.6, protoc-bin-vendored 3.
  Match control-plane's pins where shared: prost 0.14.4, tonic 0.14.6,
  tonic-prost 0.14.6. Synthetic-state generation uses a dependency-free
  splitmix64 testutil (no rand dep needed).
- Remove the stale `determinism-proto` path entry from
  `[workspace.dependencies]` **if** the vendoring decision in
  `02-m1-proto-and-feature-decoding.md` §1 is taken (it is — see there).

## 3. CI (`.github/workflows/ci.yaml`)

Replace the current job with:

```yaml
jobs:
  rust:
    strategy:
      matrix:
        runner: [ubuntu-latest, ubuntu-24.04-arm]   # aarch64 leg = entry condition 1
    runs-on: ${{ matrix.runner }}
    steps:
      - checkout (self)
      - rust-toolchain@stable
      - cargo fmt --all -- --check
      - cargo clippy --workspace --all-targets -- -D warnings
      - cargo build --workspace
      - cargo test --workspace          # includes archive determinism test + goldens
  proto-pin:
    runs-on: ubuntu-latest
    steps:
      - checkout self + checkout control-plane at ref proto-v0.2.0
      - diff vendored scorer.proto against the tag's copy (byte-identical)
  fuzz-smoke:
    runs-on: ubuntu-latest
    steps:
      - install cargo-fuzz + nightly; run parse+decode target ~90 s on PRs
      - (nightly `schedule` workflow runs the full 10-min smoke)
```

Add a branch filter on `push` (e.g. `branches: [main]`) so PR pushes don't
double-run every job.

Notes:
- The control-plane sibling checkout is no longer needed for the build once
  the proto is vendored — only the `proto-pin` job references it, pinned at
  the tag.
- `ubuntu-24.04-arm` GitHub runners are free for **public** repos only —
  verify repo visibility during M1, not when the matrix leg sits queued.
  If unavailable, fall back to a local `cargo test` run on the DGX Spark
  recorded in the resolution, and note the CI aarch64 leg as pending debt
  (entry condition 1; note: no Spark host is reachable from this dev box —
  checked ssh config/DNS 2026-07-12). Do not silently drop the cross-arch
  assertions — they exist as value-asserting tests that run on whatever
  arch executes them. The `proto-pin` job's cross-repo checkout of a
  private control-plane needs a token with cross-repo read (default
  GITHUB_TOKEN won't); if unavailable, keep the pin enforced by the local
  blake3 unit test and mark the CI diff job pending alongside the arm leg.
- Benches (criterion) and the 10-min soak are NOT merge gates; run them
  locally/nightly and commit their output under `docs/evidence/` (plan
  testing-strategy table: perf gates are nightly). The archive determinism
  test IS a merge gate (runs in `cargo test`).
- Keep total `cargo test` wall time sane: the 1000-batch determinism e2e and
  the soak are `#[ignore]`-by-default? **No** — the determinism test must run
  in CI per the request; budget it (1000 batches × K=32 synthetic states is
  seconds of work). Only the 10-min soak and criterion benches stay out of
  the default test run (`--ignored` / bench profile).
