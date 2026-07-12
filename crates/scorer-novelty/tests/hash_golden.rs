//! M3 accept-when: hash golden tests — fixed map + fixed bytes ⇒ fixed
//! 32-byte digests, asserted BY VALUE (recorded literals). The same
//! literals must pass on x86_64 and aarch64: this is the endianness
//! regression guard. Recorded 2026-07-12 on x86_64.

use scorer_features::{compile, compute_validity, decode, parse_feature_map, ExtractRange};
use scorer_novelty::{canonical_hash, cell_key, cell_tuple};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn parse_hex_bytes(s: &str) -> Vec<u8> {
    s.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect()
}

fn map_a() -> scorer_features::CompiledFeatureMap {
    let map_bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/feature-maps/map-a.yaml"
    ))
    .unwrap();
    let doc = parse_feature_map(&map_bytes).unwrap();
    let layout = vec![
        ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 32,
            len: 8,
        },
        ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 0,
            len: 8,
        },
    ];
    compile(&doc, &map_bytes, &layout, None).unwrap().0
}

fn map_d() -> scorer_features::CompiledFeatureMap {
    let map_bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/feature-maps/map-d.yaml"
    ))
    .unwrap();
    let doc = parse_feature_map(&map_bytes).unwrap();
    let layout = vec![
        ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 0x108,
            len: 4,
        },
        ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 0x100,
            len: 8,
        },
    ];
    compile(&doc, &map_bytes, &layout, None).unwrap().0
}

/// Golden VALUE assertions (not self-consistency): recorded once, asserted
/// forever, identical on every arch/process (the SipHash-trap guard).
#[test]
fn hash_and_key_golden_values() {
    let map = map_a();
    assert_eq!(
        hex(&map.stable_layout_hash),
        "db7b0688ef9ba6c5221f4f0ebb84092f22ebbac69e67272dc4f11c404c10ed31"
    );

    // (feature_bytes, expected canonical hash, expected cell tuple, key)
    // Tuple hand-derivation for case 1 (novelty fields in map order):
    //   counter_u8 identity = 7; mode identity = 0x19 = 25;
    //   health threshold [1,30,100,300], v=100 -> edges<=100 = 3;
    //   flags8 bits of 0xA5 = 10100101 -> b0..b7 = 1,0,1,0,0,1,0,1
    let cases: [(&str, &str, &[u64], u64); 3] = [
        (
            "07 42 34 12 12 34 FE 00 19 00 64 00 A5 00 00 00",
            "2b273fb84b8b8beeaed3ec50c59e867ce9c0b38424ec096a59e562ad28f143d0",
            &[7, 25, 3, 1, 0, 1, 0, 0, 1, 0, 1],
            11822636551547294034,
        ),
        (
            "00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00",
            "5d82c5cacb000445b2804fcd18685ae5ad76e382ed1593a99ac7a0b2934b70fb",
            &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            6647920759156764541,
        ),
        // counter 255; mode 7; health 65535 -> all 4 edges; flags 0xFF
        (
            "FF 99 FF FF FF FF 80 00 07 00 FF FF FF 00 00 00",
            "9651dc6c5cbd181947cc793d652c5e9d3e02dbd9c625c22582522ca3536bca21",
            &[255, 7, 4, 1, 1, 1, 1, 1, 1, 1, 1],
            4550814920731245012,
        ),
    ];
    for (bytes_hex, want_hash, want_tuple, want_key) in cases {
        let bytes = parse_hex_bytes(bytes_hex);
        assert_eq!(
            hex(&canonical_hash(&map, &bytes)),
            want_hash,
            "hash for {bytes_hex}"
        );
        let state = decode(&map, &bytes).unwrap();
        let validity = compute_validity(&map, &state);
        let tuple = cell_tuple(&map, &state, &validity);
        assert_eq!(&tuple[..], want_tuple, "tuple for {bytes_hex}");
        assert_eq!(cell_key(&tuple), want_key, "key for {bytes_hex}");
    }
}

#[test]
fn grid_golden_values() {
    let map = map_d();
    // room=3, px=69, py=33, coins=1234, boss=0x01, depth=2.
    // Grid (cell_w 32, cell_h 16): (room 3, floor(69/32)=2, floor(33/16)=2).
    // Tuple: room identity 3, grid triple (3,2,2), boss bits 0x01.
    let bytes = parse_hex_bytes("01 00 00 02 03 00 45 00 21 00 34 12");
    assert_eq!(
        hex(&canonical_hash(&map, &bytes)),
        "5aee40794ed8de2a2f9fbf05831d594b9cc66127f033fb77c1f3bf6f56ab35a5"
    );
    let state = decode(&map, &bytes).unwrap();
    let validity = compute_validity(&map, &state);
    let tuple = cell_tuple(&map, &state, &validity);
    assert_eq!(&tuple[..], &[3, 3, 2, 2, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(cell_key(&tuple), 17645372971877753569);
}

/// M3 accept-when: keys identical across TWO PROCESSES (and both arches via
/// the value literals above). Re-execs the test binary itself — never a
/// recursive `cargo test` (target-dir lock).
#[test]
fn cell_keys_identical_across_processes() {
    let map = map_a();
    let bytes = parse_hex_bytes("07 42 34 12 12 34 FE 00 19 00 64 00 A5 00 00 00");
    let state = decode(&map, &bytes).unwrap();
    let validity = compute_validity(&map, &state);
    let my_key = cell_key(&cell_tuple(&map, &state, &validity));
    let my_hash = hex(&canonical_hash(&map, &bytes));

    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .args([
            "--exact",
            "child_emit_keys",
            "--nocapture",
            "--include-ignored",
        ])
        .env("SCORER_KEY_EMIT", "1")
        .output()
        .expect("spawn child test process");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .find(|l| l.starts_with("KEYS:"))
        .unwrap_or_else(|| panic!("child produced no KEYS line:\n{stdout}"));
    assert_eq!(line, format!("KEYS: {my_key} {my_hash}"));
}

/// Child leg of the two-process test (ignored in normal runs; executed by
/// the parent via --exact --include-ignored in a fresh process).
#[test]
#[ignore]
fn child_emit_keys() {
    if std::env::var_os("SCORER_KEY_EMIT").is_none() {
        return;
    }
    let map = map_a();
    let bytes = parse_hex_bytes("07 42 34 12 12 34 FE 00 19 00 64 00 A5 00 00 00");
    let state = decode(&map, &bytes).unwrap();
    let validity = compute_validity(&map, &state);
    let key = cell_key(&cell_tuple(&map, &state, &validity));
    let hash = hex(&canonical_hash(&map, &bytes));
    println!("KEYS: {key} {hash}");
}

/// Volatile-byte invariance + stable-bit sensitivity, exhaustive on map-a
/// (M3 accept-when / Phase 4 exit-gate-2 semantics).
#[test]
fn volatile_flips_never_change_hash_stable_flips_always_do() {
    let map = map_a();
    let base = parse_hex_bytes("07 42 34 12 12 34 FE 00 19 00 64 00 A5 00 00 00");
    let base_hash = canonical_hash(&map, &base);

    // volatile fields in map-a: pos_x (buf 2..4). Flip EVERY byte value.
    for buf_off in [2usize, 3] {
        for v in 0..=255u8 {
            let mut b = base.clone();
            b[buf_off] = v;
            assert_eq!(
                canonical_hash(&map, &b),
                base_hash,
                "volatile byte at buf[{buf_off}]={v} changed the hash"
            );
        }
    }

    // stable fields: counter_u8 0, score_bcd 1, big_end 4..6, delta 6,
    // mode 8, health 10..12, flags8 12. Flip every BIT of every byte.
    for buf_off in [0usize, 1, 4, 5, 6, 8, 10, 11, 12] {
        for bit in 0..8 {
            let mut b = base.clone();
            b[buf_off] ^= 1 << bit;
            assert_ne!(
                canonical_hash(&map, &b),
                base_hash,
                "stable bit {bit} at buf[{buf_off}] did NOT change the hash"
            );
        }
    }

    // unused range padding (buf 7, 9, 13..16) is NOT hashed either way —
    // it belongs to no field. Flips must not change the hash.
    for buf_off in [7usize, 9, 13, 14, 15] {
        let mut b = base.clone();
        b[buf_off] ^= 0xFF;
        assert_eq!(
            canonical_hash(&map, &b),
            base_hash,
            "padding buf[{buf_off}] affected hash"
        );
    }
}

/// Hash is binning-independent: a discretize-only revision (re-bin, new
/// meta.version) leaves every canonical hash unchanged (ARCHITECTURE §5).
#[test]
fn discretize_only_revision_preserves_hashes() {
    let map_bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/feature-maps/map-a.yaml"
    ))
    .unwrap();
    let rebinned = String::from_utf8(map_bytes.clone())
        .unwrap()
        .replace("  version: 1", "  version: 2")
        .replace("edges: [1, 30, 100, 300]", "edges: [50]");
    let layout = vec![
        ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 32,
            len: 8,
        },
        ExtractRange {
            region: "wram".into(),
            layout_version: 1,
            offset: 0,
            len: 8,
        },
    ];
    let map1 = compile(
        &parse_feature_map(&map_bytes).unwrap(),
        &map_bytes,
        &layout,
        None,
    )
    .unwrap()
    .0;
    let map2 = compile(
        &parse_feature_map(rebinned.as_bytes()).unwrap(),
        rebinned.as_bytes(),
        &layout,
        None,
    )
    .unwrap()
    .0;
    assert_eq!(map1.stable_layout_hash, map2.stable_layout_hash);
    assert_ne!(map1.map_hash, map2.map_hash);
    let bytes = parse_hex_bytes("07 42 34 12 12 34 FE 00 19 00 64 00 A5 00 00 00");
    assert_eq!(canonical_hash(&map1, &bytes), canonical_hash(&map2, &bytes));
}
