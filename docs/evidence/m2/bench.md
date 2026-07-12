# M2 bench evidence — ≤ 2 µs/state gate

- Bench: crates/scorer-dsl/benches/eval.rs (criterion), 20-stage program
  (mixed all/any/bit_set/compare predicates), 2 shaping terms, 1 penalty,
  goal — single core.
- Host: Intel dev box, x86_64, rustc 1.97.0, --release (criterion default)
- Date: 2026-07-12
- decode + validity + evaluate: 1.3160–1.4451 µs (median 1.3747 µs)
- evaluate only (pre-decoded):  1.3404–1.4307 µs (median 1.3808 µs)
- Gate: ≤ 2 µs/state — PASS
- Command: `cargo bench -p scorer-dsl`
