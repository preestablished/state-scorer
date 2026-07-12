//! M1 fuzz smoke: arbitrary bytes into parse + compile; on success,
//! arbitrary tail bytes into decode. No panics, only typed errors.

#![no_main]

use libfuzzer_sys::fuzz_target;
use scorer_features::{compile, decode, parse_feature_map, ExtractRange};

fuzz_target!(|data: &[u8]| {
    // Split input: first part is the YAML artifact, the rest feature_bytes.
    let split = data.first().copied().unwrap_or(0) as usize;
    let (head, tail) = data.split_at(split.min(data.len()));

    let Ok(doc) = parse_feature_map(head) else { return };

    // Derive layouts from the input so offset/len arithmetic in compile is
    // actually fuzzed (adversarial-review finding 12: pinned offsets left
    // the overflow surface unreachable). Some derived ranges are wild —
    // compile must reject them with typed errors, never panic.
    let mut seed = tail.iter().fold(0u64, |a, &b| a.rotate_left(8) ^ b as u64);
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        seed
    };
    let layout: Vec<ExtractRange> = doc
        .regions
        .iter()
        .take(8)
        .flat_map(|r| {
            let a = next();
            let b = next();
            [
                ExtractRange {
                    region: r.name.clone(),
                    layout_version: 1,
                    offset: 0,
                    len: r.size.min(1 << 16) as u32,
                },
                ExtractRange {
                    region: r.name.clone(),
                    layout_version: 1,
                    offset: a, // arbitrary, possibly huge
                    len: (b & 0x1_FFFF) as u32,
                },
            ]
        })
        .collect();

    let Ok((map, _warnings)) = compile(&doc, head, &layout, None) else { return };
    let _ = decode(&map, tail);
    // Exercise raw-bytes access + validity on a correctly-sized buffer.
    let sized: Vec<u8> = tail.iter().copied().cycle().take(map.total_len).collect();
    if sized.len() == map.total_len {
        if let Ok(state) = decode(&map, &sized) {
            let _ = scorer_features::compute_validity(&map, &state);
        }
    }
});
