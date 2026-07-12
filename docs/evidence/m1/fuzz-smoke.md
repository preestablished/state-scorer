# M1 fuzz smoke evidence

- Target: `parse_and_decode` (fuzz/fuzz_targets/parse_and_decode.rs)
- Host: Intel dev box, x86_64, rustc nightly via cargo-fuzz
- Date: 2026-07-12
- 90 s run: 1,636,448 execs, zero panics/crashes
- 600 s run: Done 9301472 runs in 601 second, zero panics/crashes
- Command: `cargo +nightly fuzz run parse_and_decode -- -max_total_time=600`
- CI: 90 s job on PRs (ci.yaml), 600 s nightly (nightly.yaml)
