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
