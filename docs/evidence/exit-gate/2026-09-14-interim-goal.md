# Interim-goal exit-gate run — 2026-09-14

Plan: `~/.agents/projects/state-scorer/plans/interim-goal-score-shaping-validation` (WP3).
Inputs: reference-workload plan 2 handoff of 2026-09-13
(`~/.agents/projects/reference-workload/requests/discovery-02-scorer-handoff/HANDOFF.md`;
reference-workload `main` @ `3afde31`). Private artifacts stay under `$PR`
(resolved only from `~/.agents/projects/reference-workload/private-root.path`).

```
scorer build:   0.1.0+b6662ad   (git b6662ad1c90aaec04fc6ef9aa1edc5b8ad27d318)
engine:         grpc (live state-scorerd on 127.0.0.1:7440, throwaway --data-dir, SCORE_ONLY)
bytes_source:   raw  (feature-bytes artifacts verified by len + blake3 per index row)
feature_map_hash: blake3:b811fabc28f7daddce8dd44b011bec0e788adc5fa8a76de4e67fd266534081a4
program_hash:     blake3:b11b07420d75b87ce57c0e1901fa9f2e39cef5a03d5f3c7f6a58a8dbc564f0da
layout_hash:      blake3:39b8946911334bb7f07d17b6e6cecf955661d7ac9ff4d8bb57a54e4be58f231a   (declared in layout.json; every index row carries it)
layout_file_hash: blake3:eca9372c6bb3ec3d655d06cd8dd01a9ee06608254b3827dbc5a39fdbc04a92f2
feature_bytes_len: 27  (= Σ layout.ranges.len = LoadFeatureMapResponse.feature_bytes_len)
stage_names:    ['capacity_upgrade', 'equipment_upgrade', 'first_boss', 'world1_boss', 'world1_clear']
warnings:       map 0, program 0 (none)
ladder rungs: 0 (no stage_names entry starts with score_; see stage_names in the JSON files)
```

Input hashes per trajectory (host index / trace JSONL, blake3 of file bytes):

| trajectory | captures_hash | trace_hash |
|---|---|---|
| main | `blake3:b635149ddea53fb2a67d895529516cb3cf83a435c65e4fc67ce9ee12324b4b26` | `blake3:220e05725c9f3305dbf24048e95e1cef911dbca039dea64438c56b9be0d8cb9b` |
| gameover-death | `blake3:cf04bda23099b6c82072ac4c6a9eb7b9cb7fb16a3245bca0a1474a4cd26e8457` | `blake3:0964eede6a2e4d0ee85fa812d588616298f0208c0417b7a9cb815c03cd94bb82` |
| gameover-timer | `blake3:19be201b0f123499cdd9186a1432a850678c370a2204a75f2a64d2f8ee1055e9` | `blake3:f52233151df1e9aa35220679e3f2e7cc4870c09a08bcaa792a7e97f857d351e4` |

These equal the host-index and trace-output hashes recorded in
reference-workload `GATE3-CLAIMS.md`, and the map/program/layout hashes
equal the handoff's.

## Property verdicts (`scorer_dsl::trajectory::check`)

| trajectory | captures | join_complete | no_item_errors | stage_monotone | progress_monotone_over_alive | strict_increase_at_transition | active_stages_match | highest_milestone_match | first_boss_coverage_match | prune_iff_label | goal_iff_label | PASS |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| main (first-boss.jsonl, kind main) | 1302 | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | **PASS** |
| gameover-death (negative-death.jsonl, kind sibling) | 262 | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | **PASS** |
| gameover-timer (negative-timer.jsonl, kind sibling) | 793 | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | PASS | **PASS** |

Detail (counts only): main — checked_pairs: 1301; first_progress: 0, last_progress: 1828, shaping_distinct_values: 12;
transitions: 3; frames_with_first_boss: 690;
prune_labels: 12 (in-level deaths, no game over); goal_labels: 151.
death — checked_pairs: 194 (alive-to-alive); prune_labels: 63; goal_labels: 0.
timer — checked_pairs: 773 (alive-to-alive); prune_labels: 17; goal_labels: 0.

Cross-checks performed in the same session: (1) the per-frame report of
this run agrees with plan 2's trace-only `gate3-eval-<k>.jsonl`
(`stage_score`, `prune`, `goal_hit`) on every capture: 0 mismatches over
1302 + 262 + 793 rows; (2) a dry run at the pre-commit build `8db51da`
produced identical verdicts; (3) the CI test
`crates/scorer-service/tests/trajeval.rs` asserts the in-process and gRPC
engines produce identical evaluations on synthetic bundles.

## Gate-3 statement (Phase 4 exit gate 3, interim form per decision 2026-09-13)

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

Not exercised by these trajectories: stage `capacity_upgrade` (constant
max health, as plan 2 recorded). The timer negative is a life-lost
variant (its prune rows come from the death predicate); no distinct
timer-game-over state exists in this game.

## Machine-readable evidence

`2026-09-14-interim-goal-{main,death,timer}.json` beside this file are
the unmodified `--evidence-out` files (blake3 of each:
main `6b51611d091e6dd8361fad2c6825aeb93b5aa6f84cfa32cf7e3053b72c1f2b9e`,
death `e03e6e3d2b2992709859504f81fe1a5ecf92665bf01751b183ddde1c49920875`,
timer `2c7d583145e038727e99add57e802deb69d0dd977bff31249ea20b51c800a113`).
They contain hashes, the build string, counts, stage names and verdicts
only. The private per-frame reports were written to `$PR/evidence/` and
are not committed.

Note: these three files were produced at build `b6662ad`, under evidence
`schema_version: 1`. They predate `program_warning_count`,
`layout_hash_declared`, `shaping_names`, `ladder_rung_count`,
`labeled_frame_count` and `evaluated_frame_count`, and carry the older keys
`layout_hash`, `program_warnings` and `capture_count` instead. They are
committed as-is and are never re-run, re-parsed or edited: `trajeval` reads
its own evidence output only as text (for the redaction assertions in
`tests/trajeval.rs`), never deserializes it back into `Evidence`, so these
three files staying on the v1 shape carries no compatibility burden.

Following the thermo-nuclear code quality review (finding I1), the
`Evidence`/`EvidenceProperty` types dropped `Deserialize` entirely — along
with the `#[serde(alias = "layout_hash")]` and five `#[serde(default)]`
annotations that existed only to keep pre-rename files parseable under a
code path nothing took — and `capture_count` (a duplicate of
`evaluated_frame_count` under its historical name) was deleted outright.
Per finding I6, each property's free-text `detail` string was replaced by
typed `counts` (ordered `(name, integer)` pairs, e.g. `checked_pairs`,
`prune_labels`, `shaping_distinct_values`) and `notes` (closed-set flags,
e.g. `no_shaping`); the evidence file's `properties[].detail` field is
`properties[].counts` / `properties[].notes` from this schema forward. Both
changes are shape-incompatible with v1, so `schema_version` moved to `2`
for every run after b6662ad. The `summary()` human-readable line is
unchanged — it renders `counts`/`notes` in the same `key: value, ...`
order `detail` used to carry.

## Commands (paths replaced by their `$PR`-relative form)

```
cargo build --release -p scorer-service            # at b6662ad
./target/release/state-scorerd --grpc-addr 127.0.0.1:7440 --http-addr 127.0.0.1:7441 --data-dir <scratch>
curl http://127.0.0.1:7441/healthz                 # {"status":"ok","version":"0.1.0+b6662ad"}
export SCORER_TRAJ_MAP=$PR/bundle/feature-map.yaml SCORER_TRAJ_PROGRAM=$PR/bundle/scoring-program.yaml \
       SCORER_TRAJ_LAYOUT=$PR/bundle/layout.json SCORER_TRAJ_ENGINE=grpc SCORER_TRAJ_ADDR=http://127.0.0.1:7440
# main
SCORER_TRAJ_KIND=main    SCORER_TRAJ_CAPTURES=$PR/host-index/main/index.jsonl  SCORER_TRAJ_ARTIFACTS_ROOT=$PR/host-index/main \
  SCORER_TRAJ_TRACE=$PR/bundle/trajectory/first-boss.jsonl     SCORER_TRAJ_EXPERIMENT_ID=exit-gate-main \
  SCORER_TRAJ_EVIDENCE_OUT=<scratch>/ev-main.json  SCORER_TRAJ_REPORT_OUT=$PR/evidence/trajeval-main.jsonl  ./target/release/trajeval
# death
SCORER_TRAJ_KIND=sibling SCORER_TRAJ_CAPTURES=$PR/host-index/death/index.jsonl SCORER_TRAJ_ARTIFACTS_ROOT=$PR/host-index/death \
  SCORER_TRAJ_TRACE=$PR/bundle/trajectory/negative-death.jsonl SCORER_TRAJ_EXPERIMENT_ID=exit-gate-death \
  SCORER_TRAJ_EVIDENCE_OUT=<scratch>/ev-death.json SCORER_TRAJ_REPORT_OUT=$PR/evidence/trajeval-death.jsonl ./target/release/trajeval
# timer
SCORER_TRAJ_KIND=sibling SCORER_TRAJ_CAPTURES=$PR/host-index/timer/index.jsonl SCORER_TRAJ_ARTIFACTS_ROOT=$PR/host-index/timer \
  SCORER_TRAJ_TRACE=$PR/bundle/trajectory/negative-timer.jsonl SCORER_TRAJ_EXPERIMENT_ID=exit-gate-timer \
  SCORER_TRAJ_EVIDENCE_OUT=<scratch>/ev-timer.json SCORER_TRAJ_REPORT_OUT=$PR/evidence/trajeval-timer.jsonl ./target/release/trajeval
```

Each run exited 0 (every property PASS). The throwaway data dir was
deleted after the run; `SCORE_ONLY` never mutated an archive.
