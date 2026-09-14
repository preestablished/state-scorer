# Vendored test artifacts

| File | Source | Copied at |
|---|---|---|
| `feature-maps/demo-game.yaml` | reference-workload `feature-maps/demo-game.yaml`, main @ `4bb7eba` | 2026-07-12 |
| `scoring-programs/demo-game.yaml` | reference-workload `scoring/demo-game.yaml`, main @ `4bb7eba` | 2026-07-12 |

Both are the PLACEHOLDER-offset pair (semantics, not real addresses) — fine
for M2's compile/hand-computed-score acceptance per the request. The
real-offset private pair is reference-workload's refwork-20v and is used only
by the exit-gate evidence run. The `feature-maps/map-*.yaml` synthetic maps
and `golden/` fixtures are authored in THIS repo by hand for M1.

## v3-shape fixtures (interim-goal plan, WP1)

- `feature-maps/v3-shape.yaml`
- `scoring-programs/v3-shape-ladder.yaml`
- `scoring-programs/v3-shape-weight.yaml`
- `scoring-programs/v3-shape-coarse.yaml`
- `scoring-programs/v3-shape-coarse-u8.yaml`
- `scoring-programs/v3-shape-digits.yaml`

Authored in THIS repo for the interim-goal plan
(~/.agents/projects/state-scorer/plans/interim-goal-score-shaping-validation,
WP1); synthetic offsets; the shape mirrors reference-workload's private pair
v3 (never its values); validated by the owner validator `cargo run -p
refwork-featuremap -- validate <map> --scoring <program>` at
reference-workload main @ 3afde31 on 2026-09-14 (exit 0 for all five pairs).

## Interim-goal exit-gate run (2026-09-14)

The real-offset pair v3 (reference-workload private bundle; map
`blake3:b811fabc28f7daddce8dd44b011bec0e788adc5fa8a76de4e67fd266534081a4`, program
`blake3:b11b07420d75b87ce57c0e1901fa9f2e39cef5a03d5f3c7f6a58a8dbc564f0da`) was evaluated at state-scorer
`b6662ad` through a live `state-scorerd` by `trajeval --engine grpc`; the
redacted record is `docs/evidence/exit-gate/2026-09-14-interim-goal.md`.
The private pair is never vendored here: the `demo-game.yaml` pair above
remains the placeholder and the `v3-shape` fixtures remain synthetic.
