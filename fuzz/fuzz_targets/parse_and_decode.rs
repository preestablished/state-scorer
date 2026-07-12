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

    // Derive a layout that covers each declared region wholesale (one range
    // per region, capped) so compile exercises coverage/derivation paths.
    let layout: Vec<ExtractRange> = doc
        .regions
        .iter()
        .take(8)
        .map(|r| ExtractRange {
            region: r.name.clone(),
            layout_version: 1,
            offset: 0,
            len: r.size.min(1 << 16) as u32,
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
